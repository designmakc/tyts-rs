//! Compares speech models on the recordings in `samples/`. Only numbers and ids leave it, unless `--texts` is given.

mod answers;
mod manifest;
mod record;
mod report;
mod run;
mod score;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use report::{Run, Sample};

const USAGE: &str = "\
asr-bench run --name <name> [--beam 4] [--known-language] [--words <file>]
asr-bench report [--texts] <name>...
asr-bench record <phrases.tsv>";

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
    let mut options = run::Options {
        name: "",
        beam: 4,
        known_language: false,
        words: None,
    };
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value\n{USAGE}"));
        match arg {
            "--name" => options.name = value()?,
            "--beam" => {
                options.beam = value()?
                    .parse()
                    .ok()
                    .filter(|b| *b > 0)
                    .ok_or("--beam needs a number from 1")?;
            }
            "--known-language" => options.known_language = true,
            "--words" => options.words = Some(Path::new(value()?)),
            _ => return Err(format!("{arg}: unknown\n{USAGE}")),
        }
    }
    check_name(options.name)?;
    let samples = root().join("samples");
    let set = the_set(&samples)?;
    run::run(&set, &samples, &root().join("models"), &options)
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
