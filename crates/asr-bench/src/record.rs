//! Records the phrases of a list from the microphone, one by one, into `samples/`.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use tyts_speech::RATE;

use crate::manifest::{self, Recording};

/// A forgotten recording stops growing here, s.
const LONGEST: usize = 60;
/// Quieter than this, the loudest sample means that the microphone is far or turned down.
const QUIET: f32 = 0.03;
/// Louder than this, the sound is cut off at the top.
const TOO_LOUD: f32 = 0.99;

/// Held while a program records into `samples/`.
const LOCK: &str = ".record.lock";

/// The list: `id⇥group⇥lang⇥text`. Each phrase is a recording to be made, `<id>.wav`.
pub fn phrases(list: &str) -> Result<Vec<Recording>, String> {
    let mut lines = String::new();
    for (i, line) in list.lines().enumerate() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, group, lang, text] = fields[..] else {
            return Err(format!("line {}: {} fields, not 4", i + 1, fields.len()));
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if !id.chars().all(plain) || text.trim().is_empty() {
            return Err(format!(
                "line {}: the id is not letters, digits and -, or there is no text",
                i + 1
            ));
        }
        lines += &format!("{id}\t{group}\t{lang}\t{id}.wav\t{text}\n");
    }
    manifest::parse(&lines)
}

pub fn record(phrases: &[Recording], samples: &Path) -> Result<(), String> {
    session(
        phrases,
        samples,
        &mut io::stdin().lock(),
        &mut io::stdout(),
        &mut from_microphone,
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Enter,
    Again,
    Quit,
}

/// Asks until one of the `allowed` keys comes, so a typo decides nothing. The end of the input is the same as `q`.
fn ask(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    question: &str,
    allowed: &[Key],
) -> Result<Key, String> {
    loop {
        say(out, question)?;
        let mut line = String::new();
        if input.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(Key::Quit);
        }
        // The same keys in the Russian and the Ukrainian layout.
        let key = match line.trim_end_matches(['\r', '\n']).to_lowercase().as_str() {
            "" => Some(Key::Enter),
            "q" | "й" => Some(Key::Quit),
            "r" | "к" => Some(Key::Again),
            _ => None,
        };
        if let Some(key) = key.filter(|k| allowed.contains(k)) {
            return Ok(key);
        }
    }
}

fn say(out: &mut dyn Write, text: &str) -> Result<(), String> {
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

type Capture<'a> = dyn FnMut(&mut dyn BufRead, &mut dyn Write) -> Result<Vec<f32>, String> + 'a;

/// Asks for every phrase that is not recorded yet. `capture` records until the person ends it.
fn session(
    phrases: &[Recording],
    samples: &Path,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    capture: &mut Capture,
) -> Result<(), String> {
    let _lock = lock(samples)?; // until the end
    let done = manifest::parse(&manifest_text(samples)?)
        .map_err(|e| format!("samples/manifest.tsv, {e}"))?;
    for phrase in phrases {
        // On most disks names that differ only in case are one file.
        let taken = done.iter().find(|d| {
            d.id != phrase.id
                && (d.id.eq_ignore_ascii_case(&phrase.id)
                    || d.file.eq_ignore_ascii_case(&phrase.file))
        });
        if let Some(d) = taken {
            return Err(format!(
                "Имя занято: в списке {} ({}), в samples/manifest.tsv {} ({}). Измените id в списке.",
                phrase.id, phrase.file, d.id, d.file
            ));
        }
    }
    let mut recorded = Vec::new();
    for phrase in phrases {
        let file = samples.join(&phrase.file);
        let there = file
            .try_exists()
            .map_err(|e| format!("{}: {e}", file.display()))?;
        if there {
            check_whole(&file)?;
            recorded.push(&phrase.id);
        }
    }
    // A file appears only after the person has kept it: without its line it is still a good one.
    for phrase in phrases {
        if recorded.contains(&&phrase.id) && !done.iter().any(|d| d.id == phrase.id) {
            add_line(phrase, samples)?;
            say(
                out,
                &format!(
                    "{} уже записан, но его не было в manifest.tsv: строка добавлена.",
                    phrase.file
                ),
            )?;
        }
    }
    for (i, phrase) in phrases.iter().enumerate() {
        if recorded.contains(&&phrase.id) {
            continue;
        }
        say(
            out,
            &format!(
                "\n{} из {}\n\n    {}\n",
                i + 1,
                phrases.len(),
                phrase.reference
            ),
        )?;
        loop {
            let start = ask(
                input,
                out,
                "Enter — начать, q — выйти",
                &[Key::Enter, Key::Quit],
            )?;
            if start == Key::Quit {
                return Ok(());
            }
            let sound = match capture(input, out).and_then(heard_something) {
                Ok(sound) => sound,
                Err(why) => {
                    say(out, &why)?;
                    continue;
                }
            };
            say(out, &about(&sound))?;
            let question = "Enter — сохранить, r — записать заново, q — выйти без сохранения";
            match ask(input, out, question, &[Key::Enter, Key::Again, Key::Quit])? {
                Key::Enter => {
                    keep(phrase, &sound, samples)?;
                    break;
                }
                Key::Again => {}
                Key::Quit => return Ok(()),
            }
        }
    }
    say(out, "\nВсе фразы записаны.")
}

/// macOS gives pure zeros, and no error, to a program that may not use the microphone.
fn heard_something(sound: Vec<f32>) -> Result<Vec<f32>, String> {
    if sound.iter().any(|x| *x != 0.0) {
        return Ok(sound);
    }
    Err("Микрофон молчит. Разрешите его программе, в которой открыт этот терминал: Системные настройки → \
         Конфиденциальность и безопасность → Микрофон. Потом перезапустите её."
        .into())
}

fn about(sound: &[f32]) -> String {
    let loudest = sound.iter().fold(0f32, |m, x| m.max(x.abs()));
    let volume = if loudest < QUIET {
        "очень тихо, лучше заново и ближе к микрофону"
    } else if loudest > TOO_LOUD {
        "слишком громко, лучше заново и дальше от микрофона"
    } else {
        "громкость хорошая"
    };
    let seconds = format!("{:.1}", sound.len() as f32 / RATE as f32).replace('.', ",");
    format!("{seconds} с, {volume}")
}

fn manifest_text(samples: &Path) -> Result<String, String> {
    let path = samples.join("manifest.tsv");
    match fs::read_to_string(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => read.map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// One program at a time: two would write over each other's recordings.
fn lock(samples: &Path) -> Result<fs::File, String> {
    let path = samples.join(LOCK);
    let failed = |e: io::Error| format!("{}: {e}", path.display());
    fs::create_dir_all(samples).map_err(failed)?;
    let file = fs::File::create(&path).map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err("Запись уже идёт в другом окне. Закончите там и запустите снова.".into())
        }
        Err(fs::TryLockError::Error(e)) => Err(failed(e)),
    }
}

/// A recording as `keep` writes it, to the last byte. A damaged one is left for the person to look at.
fn check_whole(file: &Path) -> Result<(), String> {
    let name = file.display();
    // Read apart from being understood: a file that cannot be read may be a good one.
    let bytes = fs::read(file).map_err(|e| format!("{name}: {e}"))?;
    let whole = hound::WavReader::new(&bytes[..]).is_ok_and(|wav| {
        wav.spec() == WAV
            && wav.duration() > 0
            && bytes.len() as u64 == 44 + 2 * u64::from(wav.duration())
    });
    if whole {
        return Ok(());
    }
    Err(format!(
        "{name}: файл повреждён или записан не этой программой. Переложите его в другую папку и запустите снова: фраза запишется заново."
    ))
}

/// Our recordings; before the samples such a file has 44 bytes.
const WAV: hound::WavSpec = hound::WavSpec {
    channels: 1,
    sample_rate: RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
};

/// The file first, then its line: Both appear whole or not at all,
/// and the next start adds the line that is missing. A file that is already there is never replaced.
fn keep(phrase: &Recording, sound: &[f32], samples: &Path) -> Result<(), String> {
    let file = samples.join(&phrase.file);
    let part = part_of(&file);
    let failed = |e: io::Error| format!("{}: {e}", file.display());
    // It may be a second name of a good recording: writing into it would spoil that one.
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(e)),
        _ => {}
    }
    write_wav(&part, sound).map_err(|e| format!("{}: {e}", file.display()))?;
    // Unlike a rename, a link does not replace.
    fs::hard_link(&part, &file).map_err(|e| {
        format!(
            "{}: {e}. Готовый файл не заменяется, новая запись осталась в {}.",
            file.display(),
            part.display()
        )
    })?;
    fs::remove_file(&part).map_err(failed)?;
    add_line(phrase, samples)
}

fn write_wav(path: &Path, sound: &[f32]) -> Result<(), hound::Error> {
    let mut wav = hound::WavWriter::create(path, WAV)?;
    for x in sound {
        wav.write_sample((x * 32768.0).clamp(-32768.0, 32767.0) as i16)?;
    }
    wav.finalize()
}

/// Adds the phrase to `manifest.tsv`, in place of its old line.
fn add_line(phrase: &Recording, samples: &Path) -> Result<(), String> {
    let own = format!("{}\t", phrase.id);
    let mut lines: String = manifest_text(samples)?
        .lines()
        .filter(|l| !l.starts_with(&own))
        .map(|l| format!("{l}\n"))
        .collect();
    lines += &format!(
        "{own}{}\t{}\t{}\t{}\n",
        phrase.group.code(),
        phrase.lang.code(),
        phrase.file,
        phrase.reference
    );
    let path = samples.join("manifest.tsv");
    let part = part_of(&path);
    fs::write(&part, lines)
        .and_then(|()| fs::rename(&part, &path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Where a file is written before it is whole.
fn part_of(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    part.into()
}

/// Records with the system's microphone until Enter.
fn from_microphone(input: &mut dyn BufRead, out: &mut dyn Write) -> Result<Vec<f32>, String> {
    let failed = |e: cpal::Error| format!("Микрофон не работает: {e}");
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("Микрофон не найден.")?;
    let config = device.default_input_config().map_err(failed)?;
    let (channels, rate) = (usize::from(config.channels()), config.sample_rate());
    let limit = LONGEST * rate as usize * channels;

    let (send, sound) = mpsc::channel();
    let stream = match config.sample_format() {
        SampleFormat::F32 => listen::<f32>(&device, config.into(), limit, send),
        SampleFormat::I16 => listen::<i16>(&device, config.into(), limit, send),
        SampleFormat::I32 => listen::<i32>(&device, config.into(), limit, send),
        other => return Err(format!("Микрофон пишет в неизвестном виде: {other}")),
    }
    .map_err(failed)?;
    stream.play().map_err(failed)?;

    // Speaking before the first sound arrives would lose the beginning.
    let mut all: Vec<f32> = sound
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "Микрофон не отвечает.")??;
    say(out, "● Говорите. Enter — закончить")?;
    input
        .read_line(&mut String::new())
        .map_err(|e| e.to_string())?;
    drop(stream);
    // What has already arrived: waiting for more could wait forever.
    for part in sound.try_iter() {
        all.extend(part?);
    }
    if all.len() >= limit {
        return Err(format!(
            "Запись длиннее {LONGEST} с и обрезана. Запишите заново."
        ));
    }
    to_16k_mono(&all, channels, rate)
}

type Part = Result<Vec<f32>, String>;

/// Sends what the microphone hears, up to `limit` samples, and what went wrong.
fn listen<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    limit: usize,
    send: mpsc::Sender<Part>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let errors = send.clone();
    let mut left = limit;
    device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let part = &data[..data.len().min(left)];
            left -= part.len();
            if !part.is_empty() {
                let part = part.iter().map(|x| f32::from_sample_(*x)).collect();
                let _ = send.send(Ok(part)); // no one listens: the recording is over
            }
        },
        move |e: cpal::Error| {
            // Only a wish for a faster thread; the sound is whole.
            if e.kind() != ErrorKind::RealtimeDenied {
                let _ = errors.send(Err(format!("Звук прервался: {e}. Запишите заново.")));
            }
        },
        None,
    )
}

/// Interleaved sound of a device as the models take it.
fn to_16k_mono(sound: &[f32], channels: usize, rate: u32) -> Result<Vec<f32>, String> {
    let mono: Vec<f32> = sound
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    if rate == RATE || mono.is_empty() {
        return Ok(mono);
    }
    let mut resampler = Fft::<f32>::new(rate as usize, RATE as usize, 1024, 1, FixedSync::Both)
        .map_err(|e| e.to_string())?;
    let frames = InterleavedSlice::new(&mono, 1, mono.len()).map_err(|e| e.to_string())?;
    Ok(resampler
        .process_all(&frames, mono.len(), None)
        .map_err(|e| e.to_string())?
        .take_data())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{self, Group};

    /// An empty folder, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let path =
                std::env::temp_dir().join(format!("tyts-record-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn manifest(&self) -> String {
            fs::read_to_string(self.0.join("manifest.tsv")).unwrap_or_default()
        }

        /// What is in it, but for the lock.
        fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .filter(|name| name != LOCK)
                .collect();
            names.sort();
            names
        }

        fn ids(&self) -> Vec<String> {
            manifest::parse(&self.manifest())
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const LIST: &str = "a\tru\tru\tДа\nb\tuk\tuk\tТак\nc\ten\ten\tGood\n";

    /// Runs a session with the given keys; every capture gives half a second of a tone. How many captures, the screen.
    fn play(folder: &Folder, keys: &str) -> (Result<(), String>, usize, String) {
        let mut captures = 0;
        let mut out = Vec::new();
        let done = session(
            &phrases(LIST).unwrap(),
            &folder.0,
            &mut keys.as_bytes(),
            &mut out,
            &mut |_, _| {
                captures += 1;
                Ok(tone(8_000, 16_000, 1))
            },
        );
        (done, captures, String::from_utf8(out).unwrap())
    }

    fn tone(frames: usize, rate: u32, channels: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let at = i as f32 / rate as f32;
                std::iter::repeat_n((at * 440.0 * std::f32::consts::TAU).sin() * 0.5, channels)
            })
            .collect()
    }

    #[test]
    fn a_second_of_sound_stays_a_second_at_16k() {
        for (rate, channels) in [(48_000, 2), (44_100, 2), (48_000, 1), (24_000, 1)] {
            let sound = to_16k_mono(&tone(rate as usize, rate, channels), channels, rate).unwrap();
            assert!(
                sound.len().abs_diff(16_000) <= 160,
                "{rate}: {}",
                sound.len()
            );
            let periods = sound
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            assert!(periods.abs_diff(440) <= 5, "{rate}: {periods}");
            let loudest = sound[1_000..15_000]
                .iter()
                .fold(0f32, |m, x| m.max(x.abs()));
            assert!((loudest - 0.5).abs() < 0.03, "{rate}: {loudest}");
        }
    }

    #[test]
    fn sound_already_at_16k_and_no_sound_stay_as_they_are() {
        let sound = tone(1_000, 16_000, 1);
        assert_eq!(to_16k_mono(&sound, 1, 16_000).unwrap(), sound);
        assert!(to_16k_mono(&[], 2, 48_000).unwrap().is_empty());
    }

    #[test]
    fn channels_are_averaged() {
        assert_eq!(
            to_16k_mono(&[1.0, 0.0, -0.5, 0.5], 2, 16_000).unwrap(),
            [0.5, 0.0]
        );
    }

    #[test]
    fn a_bad_line_of_the_list_is_named() {
        for bad in [
            "x\tru\tДа",
            "x\tru\ten\tДа",
            "../x\tru\tru\tДа",
            "x\tru\tru\t ",
        ] {
            let error = phrases(&format!("a\tru\tru\tДа\n{bad}\n")).unwrap_err();
            assert!(error.contains("line 2"), "{error}");
        }
    }

    #[test]
    fn the_list_of_the_speech_check_is_whole() {
        let list = phrases(include_str!("../../../docs/speech-check/phrases.tsv")).unwrap();
        let of = |group| list.iter().filter(|p| p.group == group).count();
        assert_eq!(
            [Group::Ru, Group::Uk, Group::En, Group::Mixed, Group::Call].map(of),
            [12, 10, 6, 12, 0]
        );
        assert!(
            list.iter()
                .all(|p| !p.reference.contains(|c: char| c.is_ascii_digit())),
            "numbers are written as they are said"
        );
    }

    #[test]
    fn a_kept_phrase_has_its_file_and_its_line() {
        let folder = Folder::new("kept");
        let (done, captures, screen) = play(&folder, "\n\nq\n");
        done.unwrap();
        assert_eq!(captures, 1);
        assert!(
            screen.contains("1 из 3") && screen.contains("Да"),
            "{screen}"
        );
        assert_eq!(folder.manifest(), "a\tru\tru\ta.wav\tДа\n");
        let wav = hound::WavReader::open(folder.0.join("a.wav")).unwrap();
        assert_eq!((wav.spec().sample_rate, wav.duration()), (16_000, 8_000));
        assert_eq!(folder.files(), ["a.wav", "manifest.tsv"]);
    }

    #[test]
    fn again_and_quit_keep_nothing() {
        let folder = Folder::new("again");
        // start, again, start, quit instead of keeping
        let (done, captures, _) = play(&folder, "\nr\n\nq\n");
        done.unwrap();
        assert_eq!(captures, 2);
        assert!(folder.files().is_empty());
        // the input ends: the same as quitting
        play(&folder, "\n").0.unwrap();
        assert!(folder.files().is_empty());
    }

    #[test]
    fn recorded_phrases_are_skipped() {
        let folder = Folder::new("skipped");
        play(&folder, "\n\nq\n").0.unwrap();
        let (done, captures, screen) = play(&folder, "\n\n\n\n");
        done.unwrap();
        assert_eq!(captures, 2);
        assert!(
            screen.contains("2 из 3") && !screen.contains("1 из 3"),
            "{screen}"
        );
        assert_eq!(folder.ids(), ["a", "b", "c"]);
    }

    #[test]
    fn a_line_without_its_file_is_recorded_again() {
        let folder = Folder::new("line");
        fs::write(
            folder.0.join("manifest.tsv"),
            // and the last line has no end
            "call-1\tcall\tuk\tcall-1.wav\tодин\nb\tuk\tuk\tb.wav\tТак",
        )
        .unwrap();
        let (done, captures, _) = play(&folder, "\n\n\n\n\n\n");
        done.unwrap();
        assert_eq!(captures, 3);
        assert_eq!(folder.ids(), ["call-1", "a", "b", "c"]);
        assert!(
            folder
                .manifest()
                .starts_with("call-1\tcall\tuk\tcall-1.wav\tодин\n")
        );
    }

    #[test]
    fn a_file_without_its_line_is_kept_and_gets_the_line() {
        let folder = Folder::new("file");
        play(&folder, "\n\nq\n").0.unwrap();
        let before = fs::read(folder.0.join("a.wav")).unwrap();
        fs::remove_file(folder.0.join("manifest.tsv")).unwrap();
        let (done, captures, screen) = play(&folder, "q\n");
        done.unwrap();
        assert_eq!(captures, 0);
        assert!(
            screen.contains("a.wav") && screen.contains("2 из 3"),
            "{screen}"
        );
        assert_eq!(folder.ids(), ["a"]);
        assert_eq!(fs::read(folder.0.join("a.wav")).unwrap(), before);
    }

    #[test]
    fn a_damaged_file_stops_everything_and_stays() {
        let folder = Folder::new("damaged");
        // the last phrase: it is found before the first one is asked for
        let file = folder.0.join("c.wav");
        play(&folder, "\n\n\n\n\n\n").0.unwrap();
        fs::remove_file(folder.0.join("a.wav")).unwrap();
        let whole = fs::read(&file).unwrap();
        let longer = [&whole[..], &[0; 100]].concat();
        let silent = &whole[..44];
        for bad in [
            &[][..],
            &whole[..whole.len() - 100],
            &longer,
            silent,
            b"text",
        ] {
            fs::write(&file, bad).unwrap();
            let (done, captures, _) = play(&folder, "\n\n");
            let error = done.unwrap_err();
            assert!(
                error.contains("c.wav") && error.contains("Переложите"),
                "{error}"
            );
            assert_eq!(captures, 0);
            assert_eq!(fs::read(&file).unwrap(), bad);
        }
        assert_eq!(folder.ids(), ["a", "b", "c"]);
    }

    /// On most disks of a Mac and of Windows `A.wav` and `a.wav` are one file.
    #[test]
    fn names_that_differ_only_in_case_are_refused_before_recording() {
        let error = phrases("a\tru\tru\tДа\nA\tru\tru\tНет\n").unwrap_err();
        assert!(error.contains("line 2"), "{error}");

        for line in ["A\tru\tru\tA.wav\tтайна\n", "other\tru\tru\tA.wav\tтайна\n"] {
            let folder = Folder::new("case");
            fs::write(folder.0.join("manifest.tsv"), line).unwrap();
            let (done, captures, _) = play(&folder, "\n\nq\n");
            let error = done.unwrap_err();
            assert!(
                error.contains("a.wav") && error.contains("A.wav"),
                "{error}"
            );
            assert!(!error.contains("тайна"), "{error}");
            assert_eq!(captures, 0);
            assert_eq!(folder.manifest(), line);
            assert_eq!(folder.files(), ["manifest.tsv"]);
        }
    }

    #[test]
    fn a_file_that_appeared_meanwhile_is_not_replaced() {
        let folder = Folder::new("appeared");
        let file = folder.0.join("a.wav");
        let error = session(
            &phrases(LIST).unwrap(),
            &folder.0,
            &mut "\n\nq\n".as_bytes(),
            &mut Vec::new(),
            &mut |_, _| {
                fs::write(&file, "good").unwrap();
                Ok(tone(8_000, 16_000, 1))
            },
        )
        .unwrap_err();
        assert!(error.contains("a.wav.part"), "{error}");
        assert_eq!(fs::read(&file).unwrap(), b"good");
        assert_eq!(folder.files(), ["a.wav", "a.wav.part"]);
        check_whole(&folder.0.join("a.wav.part")).unwrap();
    }

    /// A stop between the two steps of `keep` leaves two names of one file.
    #[test]
    fn an_old_part_is_not_written_through() {
        let folder = Folder::new("part");
        let moved = folder.0.join("moved.wav");
        fs::write(&moved, "good").unwrap();
        fs::hard_link(&moved, folder.0.join("a.wav.part")).unwrap();
        play(&folder, "\n\nq\n").0.unwrap();
        assert_eq!(fs::read(&moved).unwrap(), b"good");
        assert_eq!(folder.files(), ["a.wav", "manifest.tsv", "moved.wav"]);
    }

    /// It may be a good one: nothing is advised to be done with it.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_called_damaged() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("unreadable");
        play(&folder, "\n\nq\n").0.unwrap();
        let file = folder.0.join("a.wav");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        let (done, captures, _) = play(&folder, "\n\n");
        let error = done.unwrap_err();
        assert!(
            error.contains("a.wav") && !error.contains("повреждён"),
            "{error}"
        );
        assert_eq!(captures, 0);
    }

    #[test]
    fn a_second_program_waits_for_its_turn() {
        let folder = Folder::new("second");
        let first = fs::File::create(folder.0.join(LOCK)).unwrap();
        first.try_lock().unwrap();
        let (done, captures, _) = play(&folder, "\n\n");
        assert!(done.unwrap_err().contains("уже"));
        assert_eq!(captures, 0);
        assert!(folder.files().is_empty());
        drop(first);
        play(&folder, "\n\nq\n").0.unwrap();
        assert_eq!(folder.ids(), ["a"]);
    }

    #[test]
    fn only_an_empty_line_confirms() {
        let folder = Folder::new("confirm");
        // start: a typo, r (nothing to repeat), Enter; keep: typos, r; start; keep: Ukrainian or Russian q
        let (done, captures, _) = play(&folder, "x\nr\n\nда\nrr\nк\n\nЙ\n");
        done.unwrap();
        assert_eq!(captures, 2);
        assert!(folder.files().is_empty());
        let (done, captures, _) = play(&folder, "\nok\n \n\nq\n");
        done.unwrap();
        assert_eq!(captures, 1);
        assert_eq!(folder.ids(), ["a"]);
    }

    #[test]
    fn a_broken_manifest_is_left_alone() {
        let folder = Folder::new("broken");
        fs::write(folder.0.join("manifest.tsv"), "what is this\n").unwrap();
        let (done, captures, _) = play(&folder, "\n\n");
        assert!(done.unwrap_err().contains("line 1"));
        assert_eq!(captures, 0);
        assert_eq!(folder.manifest(), "what is this\n");
    }

    #[test]
    fn silence_from_the_microphone_is_not_kept() {
        let folder = Folder::new("silence");
        let mut out = Vec::new();
        session(
            &phrases(LIST).unwrap(),
            &folder.0,
            &mut "\nq\n".as_bytes(),
            &mut out,
            &mut |_, _| Ok(vec![0.0; 16_000]),
        )
        .unwrap();
        let screen = String::from_utf8(out).unwrap();
        assert!(screen.contains("Микрофон"), "{screen}");
        assert!(folder.files().is_empty());
    }
}
