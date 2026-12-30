//! Recognizes every recording of the set and keeps the answers, the times and the memory.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use tyts_core::Lang;
use tyts_speech::{LanguageGuess, RATE, Recognizer, Speech, SpeechError};

use crate::answers::{self, Answer};
use crate::manifest::{Group, Recording};

/// The fast cores of an Apple M1.
const THREADS: usize = 4;
const TIMES: usize = 3;
/// The owner's languages, the native one first.
const LANGUAGES: [Lang; 3] = [Lang::Ru, Lang::Uk, Lang::En];
/// tinyasr looks at this many of the person's words and drops the rest silently.
const MOST_WORDS: usize = 64;

pub struct Options<'a> {
    pub name: &'a str,
    /// The language comes from the set and is not guessed; the number is the beam. None: as the program does it.
    pub known_language: Option<usize>,
    /// A file with the person's own words, one per line.
    pub words: Option<&'a Path>,
}

pub fn run(
    set: &[Recording],
    samples: &Path,
    models: &Path,
    options: &Options,
) -> Result<(), String> {
    let words = match options.words {
        Some(file) => fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?,
        None => String::new(),
    };
    for recording in set {
        open(&samples.join(&recording.file))?; // a bad file is found before the long work
    }
    let words = own_words(&words)?;
    let models = Loaded::load(models, options.known_language).map_err(|e| e.to_string())?;

    let first = set.first().ok_or("manifest.tsv has no recordings")?;
    models.hear(first, &sound(&samples.join(&first.file))?, &words)?; // the first one is slower

    let mut heard = Vec::new();
    for recording in set {
        let sound = sound(&samples.join(&recording.file))?;
        let mut times = Vec::new();
        let mut last = Heard::default();
        for _ in 0..TIMES {
            let start = Instant::now();
            last = models.hear(recording, &sound, &words)?;
            times.push(start.elapsed().as_secs_f64());
        }
        let seconds = median(&mut times);
        eprintln!("{}: {seconds:.2} s", recording.id);
        heard.push(Answer {
            id: recording.id.clone(),
            seconds,
            guessed: last.guessed.join(","),
            heard: last.texts.join(" "),
        });
    }

    let memory = peak_of_this_process()?;
    let results = samples.join("results");
    let write = |file: String, text: String| {
        let path = results.join(file);
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    fs::create_dir_all(&results).map_err(|e| format!("{}: {e}", results.display()))?;
    write(format!("{}.tsv", options.name), answers::write(&heard))?;
    write(format!("{}.memory", options.name), format!("{memory:.1}\n"))
}

/// Only what the run needs, so that its memory is the program's.
enum Loaded {
    Program(Speech),
    KnownLanguage {
        recognizer: Recognizer,
        languages: LanguageGuess,
        beam: usize,
    },
}

#[derive(Default)]
struct Heard {
    guessed: Vec<&'static str>,
    texts: Vec<String>,
}

impl Loaded {
    fn load(models: &Path, known_language: Option<usize>) -> Result<Loaded, SpeechError> {
        Ok(match known_language {
            None => Loaded::Program(Speech::load(models, THREADS)?),
            Some(beam) => Loaded::KnownLanguage {
                recognizer: Recognizer::load(models, THREADS)?,
                languages: LanguageGuess::load(models)?,
                beam,
            },
        })
    }

    fn hear(&self, recording: &Recording, sound: &[f32], words: &[&str]) -> Result<Heard, String> {
        let error = |e: SpeechError| format!("{}: {e}", recording.id);
        let mut heard = Heard::default();
        match self {
            Loaded::Program(speech) => {
                for piece in speech.phrase(sound, &LANGUAGES, words).map_err(error)? {
                    heard.guessed.push(piece.lang.code());
                    heard.texts.push(tyts_speech::text(&piece.words));
                }
            }
            Loaded::KnownLanguage {
                recognizer,
                languages,
                beam,
            } => {
                let pieces = if recording.group == Group::Call {
                    languages.pieces(sound)
                } else {
                    std::iter::once(0..sound.len()).collect()
                };
                for piece in pieces {
                    let words = recognizer
                        .recognize(&sound[piece], recording.lang, words, *beam)
                        .map_err(error)?;
                    heard.texts.push(tyts_speech::text(&words));
                }
            }
        }
        Ok(heard)
    }
}

/// The length of a recording, s.
pub fn length(file: &Path) -> Result<f64, String> {
    Ok(f64::from(open(file)?.duration()) / f64::from(RATE))
}

fn sound(file: &Path) -> Result<Vec<f32>, String> {
    open(file)?
        .into_samples::<i16>()
        .map(|s| s.map(|s| f32::from(s) / 32768.0))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", file.display()))
}

fn open(file: &Path) -> Result<hound::WavReader<std::io::BufReader<fs::File>>, String> {
    let name = file.display();
    let convert = format!(
        "convert it: afconvert -f WAVE -d LEI16@16000 -c 1 \"{name}\" \"{}\"",
        file.with_extension("16k.wav").display()
    );
    let wav = hound::WavReader::open(file).map_err(|e| match e {
        hound::Error::IoError(e) => format!("{name}: {e}"),
        e => format!("{name}: {e}; {convert}"),
    })?;
    let spec = wav.spec();
    let fits = spec.channels == 1
        && spec.sample_rate == RATE
        && spec.bits_per_sample == 16
        && spec.sample_format == hound::SampleFormat::Int;
    if fits {
        Ok(wav)
    } else {
        Err(format!("{name}: not 16 kHz mono 16-bit; {convert}"))
    }
}

/// The most memory this process has held, MB.
fn peak_of_this_process() -> Result<f64, String> {
    let out = Command::new("/usr/bin/footprint")
        .args(["-f", "bytes", &std::process::id().to_string()])
        .output()
        .map_err(|e| format!("/usr/bin/footprint (macOS only): {e}"))?;
    peak(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| "/usr/bin/footprint did not tell the peak".into())
}

/// The peak in the output of `/usr/bin/footprint -f bytes`, MB.
fn peak(footprint: &str) -> Option<f64> {
    let line = footprint
        .lines()
        .find_map(|l| l.trim().strip_prefix("phys_footprint_peak:"))?;
    let bytes: f64 = line.trim().strip_suffix(" B")?.parse().ok()?;
    Some(bytes / 1024.0 / 1024.0)
}

/// `times` is never empty.
pub fn median(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    let half = times.len() / 2;
    if times.len() % 2 == 1 {
        times[half]
    } else {
        (times[half - 1] + times[half]) / 2.0
    }
}

/// One word of the person per line.
fn own_words(text: &str) -> Result<Vec<&str>, String> {
    let words: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() > MOST_WORDS {
        return Err(format!(
            "{} own words; tinyasr takes up to {MOST_WORDS}",
            words.len()
        ));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peak_is_read_and_not_the_present_use() {
        let out =
            "Auxiliary data:\n    phys_footprint: 5 B\n    phys_footprint_peak: 104857600 B\n";
        assert_eq!(peak(out), Some(100.0));
        assert_eq!(peak("nothing"), None);
    }

    #[test]
    fn the_middle_time_is_taken() {
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&mut [4.0, 1.0]), 2.5);
    }

    #[test]
    fn too_many_own_words_are_an_error() {
        assert_eq!(
            own_words(" Figma \n\nauto layout\n").unwrap(),
            ["Figma", "auto layout"]
        );
        assert_eq!(own_words(&"word\n".repeat(64)).unwrap().len(), 64);
        assert!(own_words(&"word\n".repeat(65)).unwrap_err().contains("65"));
    }

    #[test]
    fn a_recording_of_another_kind_says_how_to_convert_it() {
        let file = std::env::temp_dir().join(format!("tyts-48k-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&file, spec).unwrap();
        wav.write_sample(0i16).unwrap();
        wav.finalize().unwrap();
        let error = open(&file).err().unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(
            error.contains("tyts-48k") && error.contains("afconvert -f WAVE -d LEI16@16000 -c 1"),
            "{error}"
        );
    }
}
