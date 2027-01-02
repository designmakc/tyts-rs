//! Compares speech models on the recordings in `samples/`. Only numbers and ids leave it, unless `--texts` is given.

mod answers;
mod manifest;
mod record;
mod report;
mod run;
mod score;

use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use report::{Run, Sample};

const USAGE: &str = "\
asr-bench run --name <name> [--words <file>] [--known-language [--beam 4]]
asr-bench report [--texts] <name>...
asr-bench record <phrases.tsv>";

/// tinyasr takes any number and sets aside memory for it: a huge one is a panic.
const BEAMS: RangeInclusive<usize> = 1..=64;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.split_first() {
        Some((&"run", rest)) => run(rest),
        Some((&"report", rest)) => report(rest),
        Some((&"record", [list])) => record(Path::new(list)),
        _ => Err(USAGE.into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate is in crates/")
        .into()
}

fn read(file: &Path) -> Result<String, String> {
    fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))
}

fn the_set(samples: &Path) -> Result<Vec<manifest::Recording>, String> {
    let file = samples.join("manifest.tsv");
    manifest::parse(&read(&file)?).map_err(|e| format!("{}, {e}", file.display()))
}

fn record(list: &Path) -> Result<(), String> {
    let phrases = record::phrases(&read(list)?).map_err(|e| format!("{}, {e}", list.display()))?;
    record::record(&phrases, &root().join("samples"))
}

/// A name becomes a file in `samples/results/`.
fn check_name(name: &str) -> Result<&str, String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.is_empty() && !name.starts_with('-') && name.chars().all(plain) {
        Ok(name)
    } else {
        Err(format!(
            "{name:?} is not a name: letters, digits, - and _\n{USAGE}"
        ))
    }
}

fn run(args: &[&str]) -> Result<(), String> {
    let options = options(args)?;
    let samples = root().join("samples");
    let set = the_set(&samples)?;
    run::run(&set, &samples, &root().join("models"), &options)
}

fn options<'a>(args: &[&'a str]) -> Result<run::Options<'a>, String> {
    let (mut name, mut words, mut beam, mut known_language) = ("", None, None, false);
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value\n{USAGE}"));
        match arg {
            "--name" => name = value()?,
            "--beam" => {
                let number = value()?.parse().ok().filter(|b| BEAMS.contains(b));
                beam = Some(number.ok_or_else(|| {
                    format!(
                        "--beam needs a number from {} to {}",
                        BEAMS.start(),
                        BEAMS.end()
                    )
                })?);
            }
            "--known-language" => known_language = true,
            "--words" => words = Some(Path::new(value()?)),
            _ => return Err(format!("{arg}: unknown\n{USAGE}")),
        }
    }
    if beam.is_some() && !known_language {
        return Err(format!(
            "--beam goes only with --known-language: otherwise the program's own beam is used\n{USAGE}"
        ));
    }
    Ok(run::Options {
        name: check_name(name)?,
        words,
        known_language: known_language.then(|| beam.unwrap_or(4)),
    })
}

fn report(args: &[&str]) -> Result<(), String> {
    let texts = args.contains(&"--texts");
    let names: Vec<&str> = args.iter().copied().filter(|a| *a != "--texts").collect();
    if names.is_empty() {
        return Err(USAGE.into());
    }
    let samples = root().join("samples");
    let set = the_set(&samples)?
        .into_iter()
        .map(|recording| {
            let length = run::length(&samples.join(&recording.file))?;
            Ok(Sample { recording, length })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let runs = names
        .into_iter()
        .map(|name| {
            let file = samples.join("results").join(check_name(name)?);
            let answers = file.with_extension("tsv");
            Ok(Run {
                name: name.into(),
                answers: answers::parse(&read(&answers)?)
                    .map_err(|e| format!("{}, {e}", answers.display()))?,
                memory: read(&file.with_extension("memory"))?.trim().parse().ok(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    print!("{}", report::report(&set, &runs, texts)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beam_is_chosen_only_with_a_known_language() {
        let beam = |args: &[&str]| options(args).map(|o| o.known_language);
        assert_eq!(beam(&["--name", "a"]), Ok(None));
        assert_eq!(beam(&["--name", "a", "--known-language"]), Ok(Some(4)));
        assert_eq!(
            beam(&["--beam", "1", "--name", "a", "--known-language"]),
            Ok(Some(1))
        );
        let error = beam(&["--name", "a", "--beam", "4"]).unwrap_err();
        assert!(error.contains("--known-language"), "{error}");
        assert!(beam(&["--name", "a", "--known-language", "--beam", "0"]).is_err());
        assert!(beam(&["--known-language"]).is_err());
    }

    #[test]
    fn a_beam_is_from_1_to_64() {
        let beam = |number: &str| {
            options(&["--name", "a", "--known-language", "--beam", number])
                .map(|o| o.known_language)
        };
        assert_eq!(beam("64"), Ok(Some(64)));
        for bad in ["0", "65", &usize::MAX.to_string(), "-1", "four"] {
            let error = beam(bad).unwrap_err();
            assert!(error.contains("from 1 to 64"), "{bad}: {error}");
        }
    }
}
