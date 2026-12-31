//! Reading a picture in a process of its own: what Vision takes goes away with it.
//!
//! Tyts starts itself with `ASKED` and the languages. The picture goes to its stdin after its
//! length, and the answer comes from its stdout. Neither is ever in the arguments or on the disk.
//! Stdin stays open until the answer is there: when it closes, the one who asked is gone.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::ocr;
use crate::ocr::size_of_png;
use crate::{OcrError, SeenLine};

const ASKED: &str = "--read-picture";
/// The first reading by a new build took up to 80 s.
const MOST: Duration = Duration::from_secs(180);

type Readings = Vec<(String, Vec<SeenLine>)>;

pub fn recognize(
    png: &[u8],
    _size: (u32, u32),
    languages: &[String],
) -> Result<Readings, OcrError> {
    let program = std::env::current_exe().map_err(|e| system(&e))?;
    ask(&program, MOST, png, languages)
}

/// `program` is ended after `most`.
fn ask(
    program: &Path,
    most: Duration,
    png: &[u8],
    languages: &[String],
) -> Result<Readings, OcrError> {
    let mut reader = Command::new(program)
        .arg(ASKED)
        .args(languages)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| system(&e))?;
    let pipes = reader.stdin.take().zip(reader.stdout.take());
    let (told, answer) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            let talk = || {
                let (mut stdin, mut stdout) = pipes?;
                stdin.write_all(&(png.len() as u64).to_le_bytes()).ok()?;
                stdin.write_all(png).ok()?;
                let mut answer = vec![];
                stdout.read_to_end(&mut answer).ok()?;
                unpacked(&answer)
            };
            let _ = told.send(talk()); // no one waits any more
        });
        let answer = answer.recv_timeout(most).ok().flatten();
        // It has ended, or has to; then the thread is not held by its pipes either.
        let _ = reader.kill();
        let _ = reader.wait();
        answer.unwrap_or(Err(OcrError::System(0)))
    })
}

pub fn read_picture_if_asked() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != ASKED) {
        return false;
    }
    let languages: Vec<_> = args
        .map(|code| code.to_string_lossy().into_owned())
        .collect();
    if let Some(png) = picture(&mut io::stdin()) {
        thread::spawn(|| {
            let _ = io::copy(&mut io::stdin(), &mut io::sink()); // closed or broken: the same
            _exit(0);
        });
        let readings = size_of_png(&png)
            .ok_or(OcrError::Picture)
            .and_then(|size| ocr::recognize(&png, size, &languages));
        let mut stdout = io::stdout();
        // It fails when the one who asked is gone.
        let _ = stdout
            .write_all(&packed(&readings))
            .and_then(|()| stdout.flush());
    }
    true
}

unsafe extern "C" {
    /// Ends the process at once: `std::process::exit` cleans up first, and Vision may be at work.
    safe fn _exit(status: i32) -> !;
}

/// None when not all of it came.
fn picture(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut length = [0; 8];
    from.read_exact(&mut length).ok()?;
    let length = u64::from_le_bytes(length);
    let mut png = vec![];
    from.take(length).read_to_end(&mut png).ok()?;
    (png.len() as u64 == length).then_some(png)
}

fn system(error: &io::Error) -> OcrError {
    OcrError::System(error.raw_os_error().unwrap_or(0))
}

/// First what came of it: 0 and the readings, or the number of the error. A text and a list begin
/// with their length.
fn packed(answer: &Result<Readings, OcrError>) -> Vec<u8> {
    let mut out = vec![];
    let length = |out: &mut Vec<u8>, length: usize| out.extend((length as u64).to_le_bytes());
    let text = |out: &mut Vec<u8>, text: &str| {
        length(out, text.len());
        out.extend(text.as_bytes());
    };
    match answer {
        Err(OcrError::NoEngine) => out.push(1),
        Err(OcrError::Picture) => out.push(2),
        Err(OcrError::System(code)) => {
            out.push(3);
            out.extend(code.to_le_bytes());
        }
        Ok(readings) => {
            out.push(0);
            length(&mut out, readings.len());
            for (language, lines) in readings {
                text(&mut out, language);
                length(&mut out, lines.len());
                for line in lines {
                    text(&mut out, &line.text);
                    for number in [line.x, line.y, line.w, line.h] {
                        out.extend(number.to_le_bytes());
                    }
                }
            }
        }
    }
    out
}

/// None when it is not a whole answer and nothing more.
fn unpacked(answer: &[u8]) -> Option<Result<Readings, OcrError>> {
    let mut rest = answer;
    let [kind] = taken(&mut rest)?;
    let answer = match kind {
        0 => Ok(list(&mut rest, |rest| {
            let language = text(rest)?;
            let lines = list(rest, |rest| {
                Some(SeenLine {
                    text: text(rest)?,
                    x: f64::from_le_bytes(taken(rest)?),
                    y: f64::from_le_bytes(taken(rest)?),
                    w: f64::from_le_bytes(taken(rest)?),
                    h: f64::from_le_bytes(taken(rest)?),
                })
            })?;
            Some((language, lines))
        })?),
        1 => Err(OcrError::NoEngine),
        2 => Err(OcrError::Picture),
        3 => Err(OcrError::System(i32::from_le_bytes(taken(&mut rest)?))),
        _ => return None,
    };
    rest.is_empty().then_some(answer)
}

fn taken<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (first, others) = rest.split_first_chunk()?;
    *rest = others;
    Some(*first)
}

fn length(rest: &mut &[u8]) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(taken(rest)?)).ok()
}

fn text(rest: &mut &[u8]) -> Option<String> {
    let length = length(rest)?;
    let (text, others) = rest.split_at_checked(length)?;
    *rest = others;
    String::from_utf8(text.to_vec()).ok()
}

fn list<T>(rest: &mut &[u8], item: impl Fn(&mut &[u8]) -> Option<T>) -> Option<Vec<T>> {
    (0..length(rest)?).map(|_| item(rest)).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Instant;

    use super::*;

    /// A program in place of Tyts, in a folder that goes away with it.
    struct Fake(PathBuf);

    impl Fake {
        /// `script`: with `$HERE` for the folder, where `answer` is what is to be said.
        fn new(script: &str, answer: &[u8]) -> Fake {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("tyts-reader-test-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir(&folder).unwrap();
            let program = folder.join("program");
            let here = folder.display();
            fs::write(&program, format!("#!/bin/sh\nHERE='{here}'\n{script}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(folder.join("answer"), answer).unwrap();
            Fake(folder)
        }

        fn asked(&self, most: Duration, png: &[u8]) -> Result<Readings, OcrError> {
            let languages = ["ru".into(), "en".into()];
            ask(&self.0.join("program"), most, png, &languages)
        }

        fn file(&self, name: &str) -> Vec<u8> {
            fs::read(self.0.join(name)).unwrap()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const LONG: Duration = Duration::from_secs(10);

    fn some() -> Readings {
        let line = |text: &str, x| SeenLine {
            text: text.into(),
            x,
            y: 0.1,
            w: 1e3,
            h: 12.5,
        };
        let lines = vec![line("Привіт, world\n", -0.5), line("", 7.0)];
        vec![("ru".into(), lines), ("en".into(), vec![])]
    }

    #[test]
    fn an_answer_is_the_same_on_the_other_side() {
        for answer in [
            Ok(some()),
            Ok(vec![]),
            Err(OcrError::NoEngine),
            Err(OcrError::Picture),
            Err(OcrError::System(-5)),
        ] {
            let sent = packed(&answer);
            assert!(unpacked(&sent).unwrap() == answer);
            // A part of it, or more than it, is no answer.
            for cut in 0..sent.len() {
                assert!(unpacked(&sent[..cut]).is_none(), "{cut} of {}", sent.len());
            }
            assert!(unpacked(&[&sent[..], b"\n"].concat()).is_none());
        }
    }

    #[test]
    fn the_picture_goes_by_stdin_and_only_the_languages_are_arguments() {
        let script = "echo \"$@\" > $HERE/args; head -c 15 > $HERE/got; cat $HERE/answer";
        let fake = Fake::new(script, &packed(&Ok(some())));
        assert!(fake.asked(LONG, b"picture") == Ok(some()));
        assert_eq!(fake.file("args"), b"--read-picture ru en\n");
        assert_eq!(fake.file("got"), b"\x07\0\0\0\0\0\0\0picture");
    }

    #[test]
    fn what_the_reader_could_not_do_is_told() {
        let answer = packed(&Err(OcrError::NoEngine));
        let fake = Fake::new("head -c 15 > /dev/null; cat $HERE/answer", &answer);
        assert_eq!(fake.asked(LONG, b"picture").err(), Some(OcrError::NoEngine));
    }

    #[test]
    fn a_reader_that_falls_or_talks_nonsense_is_an_error() {
        let large = vec![0; 1 << 20]; // more than a pipe holds
        for script in [
            "exit 1",
            "kill -9 $$",
            "cat > /dev/null & exit 0",
            "head -c 1048584 > /dev/null; echo nonsense",
            "head -c 1048584 > /dev/null; head -c 20 $HERE/answer",
        ] {
            let fake = Fake::new(script, &packed(&Ok(some())));
            let told = fake.asked(LONG, &large).err();
            assert!(matches!(told, Some(OcrError::System(_))), "{script}");
        }
    }

    #[test]
    fn a_reader_that_hangs_is_ended() {
        for script in ["", "head -c 1048584 > /dev/null;"] {
            let script = format!("echo $$ > $HERE/id; {script} exec sleep 30");
            let fake = Fake::new(&script, &[]);
            let began = Instant::now();
            let told = fake.asked(Duration::from_millis(700), &vec![0; 1 << 20]);
            assert_eq!(told.err(), Some(OcrError::System(0)));
            assert!(began.elapsed() < Duration::from_secs(5));
            let id = String::from_utf8(fake.file("id")).unwrap();
            let alive = Command::new("ps").args(["-p", id.trim()]).output();
            assert!(!alive.unwrap().status.success(), "it is still there");
        }
    }

    #[test]
    fn a_reader_that_does_not_start_is_an_error() {
        let told = ask(Path::new("/none"), LONG, b"picture", &[]);
        assert_eq!(told.err(), Some(OcrError::System(2)));
    }
}
