//! The thread of the translator with the real engine and the models of the old Tyts, which are only read.
//! `cargo test -p tyts-translate --test translator -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tyts_translate::{Ask, Models, Place, Told, Translator};

struct Bench {
    translator: Translator,
    told: Receiver<(u64, Told)>,
}

fn start(cache: &Path) -> Bench {
    let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/translate/bergamot.wasm");
    let home = PathBuf::from(std::env::var_os("HOME").expect("a home folder"));
    let models = Arc::new(Models::new(home.join("Library/Local/Tyts/models")));
    let (sender, told) = channel();
    let translator = Translator::start(wasm, cache.into(), models, move |_, number, told| {
        let _ = sender.send((number, told));
    });
    Bench { translator, told }
}

impl Bench {
    fn ask(&self, number: u64, text: &str, from: &str, to: &str) {
        let ask = Ask {
            text: text.into(),
            from: from.into(),
            to: to.into(),
        };
        self.translator.ask(Place::Card, number, ask);
    }

    fn next(&self) -> (u64, String) {
        let told = self.told.recv_timeout(Duration::from_secs(180));
        match told.expect("an answer") {
            (number, Told::Done(done)) => (number, done.text()),
            (_, other) => panic!("{other:?}"),
        }
    }
}

const TRAIN: &str = "Поезд уже ушёл.";

#[test]
#[ignore = "needs the engine and the models"]
fn there_and_back_and_only_the_last_question_is_answered() {
    let b = start(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("translator"));
    b.ask(1, TRAIN, "ru", "en");
    let (_, english) = b.next();
    assert!(english.contains("train"));
    b.ask(2, &english, "en", "ru");
    assert!(b.next().1.to_lowercase().contains("поезд"));

    for number in 3..=6 {
        b.ask(number, TRAIN, "ru", "en");
    }
    assert_eq!(b.next(), (6, english));
    assert!(b.told.try_recv().is_err());
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// The file with the machine code.
fn code(cache: &Path) -> PathBuf {
    let largest = |path: &PathBuf| fs::metadata(path).unwrap().len();
    files(cache).into_iter().max_by_key(largest).unwrap()
}

#[test]
#[ignore = "needs the engine and the models"]
fn damaged_machine_code_is_made_again() {
    let folder = tempfile::tempdir().unwrap();
    let cache = folder.path().join("engine");
    let answer = || {
        let b = start(&cache);
        b.ask(1, TRAIN, "ru", "en");
        b.next().1
    };
    let good = answer();
    let code = code(&cache);
    let made = || fs::metadata(&code).unwrap().modified().unwrap();
    let first = made();
    assert_eq!(answer(), good);
    // Used again, not made again.
    assert_eq!(made(), first);
    let whole = fs::read(&code).unwrap();
    let mut changed = whole;
    // Here a changed byte ends the program when the engine starts, if nobody looks at the file before.
    let place = changed.len() / 200;
    changed[place] ^= 0xff;
    fs::write(&code, changed).unwrap();
    assert_eq!(answer(), good);
}

/// Lets the folder be changed again, in a failed test too.
#[cfg(unix)]
struct ReadOnly(PathBuf);

#[cfg(unix)]
impl ReadOnly {
    fn new(folder: &Path) -> ReadOnly {
        allow(folder, 0o500);
        ReadOnly(folder.into())
    }
}

#[cfg(unix)]
impl Drop for ReadOnly {
    fn drop(&mut self) {
        allow(&self.0, 0o700);
    }
}

#[cfg(unix)]
fn allow(folder: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "needs the engine and the models"]
fn damaged_machine_code_that_cannot_be_deleted_is_not_run() {
    let folder = tempfile::tempdir().unwrap();
    let cache = folder.path().join("engine");
    let answer = || {
        let b = start(&cache);
        b.ask(1, TRAIN, "ru", "en");
        b.next().1
    };
    let good = answer();
    let code = code(&cache);
    let mut changed = fs::read(&code).unwrap();
    let place = changed.len() / 200;
    changed[place] ^= 0xff;
    fs::write(&code, &changed).unwrap();
    let sum = fs::read(cache.join("sum")).unwrap();
    let _held = ReadOnly::new(code.parent().unwrap());
    assert_eq!(answer(), good);
    assert!(fs::read(&code).unwrap() == changed);
    // No sum that would call the damaged code good.
    assert!(fs::read(cache.join("sum")).map_or(true, |now| now == sum));
}
