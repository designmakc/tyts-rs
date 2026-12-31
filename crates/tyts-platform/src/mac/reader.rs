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
use std::time::{Duration, Instant};

use super::ocr;
use crate::ocr::{Readings, size_of_png};
use crate::{OcrError, SeenLine};

const ASKED: &str = "--read-picture";
/// For all the readings of a picture. The first by a new build took up to 80 s.
const MOST: Duration = Duration::from_secs(180);
/// Vision's `VNErrorRequestCancelled`. We cancel nothing: it says so when the system is still
/// making its model ready.
const CANCELLED: i32 = 1;
/// Before the picture is read again.
const PAUSE: Duration = Duration::from_secs(1);
/// How often to ask whether the picture is still wanted.
const LOOK: Duration = Duration::from_millis(50);

pub fn recognize_while(
    png: &[u8],
    _size: (u32, u32),
    languages: &[String],
    wanted: &dyn Fn() -> bool,
) -> Option<Result<Readings, OcrError>> {
    match std::env::current_exe() {
        Ok(program) => ask(&program, MOST, png, languages, wanted),
        Err(e) => Some(Err(system(&e))),
    }
}

/// None when it is not wanted any more. `program` is ended after `most`, however many times it was
/// started.
fn ask(
    program: &Path,
    most: Duration,
    png: &[u8],
    languages: &[String],
    wanted: &dyn Fn() -> bool,
) -> Option<Result<Readings, OcrError>> {
    let by = Instant::now() + most;
    loop {
        let answer = match ask_once(program, by, png, languages, wanted) {
            Ok(answer) => answer?,
            // Its number may be the same as Vision's, and means another thing.
            Err(e) => return Some(Err(system(&e))),
        };
        let again = Instant::now() + PAUSE;
        if !matches!(answer, Err(OcrError::System(CANCELLED))) || again >= by {
            return Some(answer);
        }
        while Instant::now() < again {
            if !wanted() {
                return None;
            }
            thread::sleep(LOOK);
        }
    }
}

/// An error when the program did not start. None when it is not wanted any more.
fn ask_once(
    program: &Path,
    by: Instant,
    png: &[u8],
    languages: &[String],
    wanted: &dyn Fn() -> bool,
) -> io::Result<Option<Result<Readings, OcrError>>> {
    if !wanted() {
        return Ok(None);
    }
    let mut reader = Command::new(program)
        .arg(ASKED)
        .args(languages)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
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
        let answer = loop {
            let left = by.saturating_duration_since(Instant::now());
            match answer.recv_timeout(left.min(LOOK)) {
                Ok(answer) => break Some(answer),
                Err(_) if left.is_zero() => break Some(None),
                Err(_) if !wanted() => break None,
                Err(_) => {}
            }
        };
        // It has ended, or has to; then the thread is not held by its pipes either.
        let _ = reader.kill();
        let _ = reader.wait();
        Ok(answer.map(|answer| answer.unwrap_or(Err(OcrError::System(0)))))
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
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};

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
            let answer = ask(&self.0.join("program"), most, png, &languages, &|| true);
            answer.expect("no one cancelled")
        }

        /// The person cancels as soon as `when` is true. How long the answer took from then.
        fn cancelled(&self, when: impl Fn() -> bool + Sync) -> Duration {
            let since = OnceLock::new();
            thread::scope(|scope| {
                scope.spawn(|| {
                    let by = Instant::now() + LONG;
                    while !when() && Instant::now() < by {
                        thread::sleep(Duration::from_millis(5));
                    }
                    since.set(Instant::now()).unwrap();
                });
                let wanted = || since.get().is_none();
                let answer = ask(&self.0.join("program"), LONG, b"picture", &[], &wanted);
                assert!(answer.is_none());
                since.get().unwrap().elapsed()
            })
        }

        /// How many times it was started, by a script that begins with `COUNTS`.
        fn starts(&self) -> usize {
            fs::read_to_string(self.0.join("id")).map_or(0, |ids| ids.lines().count())
        }

        fn is_gone(&self) -> bool {
            let ids = String::from_utf8(self.file("id")).unwrap();
            ids.lines().all(|id| {
                let alive = Command::new("ps").args(["-p", id]).output();
                !alive.unwrap().status.success()
            })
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

    const LONG: Duration = Duration::from_secs(20);
    const COUNTS: &str = "echo $$ >> $HERE/id; ";
    /// Busy as the computer may be; a reader that hangs would take longer.
    const AT_ONCE: Duration = Duration::from_secs(2);

    fn cancelled_by_the_system() -> Vec<u8> {
        packed(&Err(OcrError::System(1)))
    }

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
        let told = ask(Path::new("/none"), LONG, b"picture", &[], &|| true);
        assert_eq!(told.unwrap().err(), Some(OcrError::System(2)));
    }

    #[test]
    fn a_reading_the_system_cancelled_is_begun_again() {
        let script = format!(
            "{COUNTS} head -c 15 > $HERE/got; \
             [ $(wc -l < $HERE/id) = 3 ] && cat $HERE/last || cat $HERE/answer"
        );
        let fake = Fake::new(&script, &cancelled_by_the_system());
        fs::write(fake.0.join("last"), packed(&Ok(some()))).unwrap();
        let began = Instant::now();
        assert!(fake.asked(LONG, b"picture") == Ok(some()));
        assert_eq!(fake.starts(), 3);
        assert!(began.elapsed() >= PAUSE * 2);
        assert_eq!(fake.file("got"), b"\x07\0\0\0\0\0\0\0picture");
    }

    #[test]
    fn a_reading_that_is_always_cancelled_is_refused_in_time() {
        let script = format!("{COUNTS} head -c 15 > /dev/null; cat $HERE/answer");
        let fake = Fake::new(&script, &cancelled_by_the_system());
        let most = PAUSE * 5 / 2;
        let began = Instant::now();
        assert_eq!(
            fake.asked(most, b"picture").err(),
            Some(OcrError::System(1))
        );
        // No pause that nothing would follow.
        assert!(began.elapsed() < most);
        assert!((2..=3).contains(&fake.starts()));
    }

    /// The limit is of all the readings, not of each.
    #[test]
    fn a_reading_begun_again_has_only_the_time_that_is_left() {
        let script = format!(
            "{COUNTS} head -c 15 > /dev/null; \
             [ $(wc -l < $HERE/id) = 2 ] && exec sleep 30; sleep 1; cat $HERE/answer"
        );
        let fake = Fake::new(&script, &cancelled_by_the_system());
        let began = Instant::now();
        let told = fake.asked(Duration::from_secs(4), b"picture");
        assert_eq!(told.err(), Some(OcrError::System(0)));
        assert_eq!(fake.starts(), 2);
        assert!(began.elapsed() < Duration::from_millis(4900));
        assert!(fake.is_gone());
    }

    #[test]
    fn another_error_is_told_at_once() {
        for error in [
            OcrError::System(0),
            OcrError::System(9),
            OcrError::Picture,
            OcrError::NoEngine,
        ] {
            let script = format!("{COUNTS} head -c 15 > /dev/null; cat $HERE/answer");
            let fake = Fake::new(&script, &packed(&Err(error)));
            assert_eq!(fake.asked(LONG, b"picture").err(), Some(error));
            assert_eq!(fake.starts(), 1);
        }
    }

    #[test]
    fn who_cancels_does_not_wait_for_the_reader() {
        let fake = Fake::new(&format!("{COUNTS} exec sleep 30"), &[]);
        assert!(fake.cancelled(|| fake.starts() == 1) < AT_ONCE);
        assert!(fake.is_gone());
    }

    #[test]
    fn who_cancels_in_the_pause_does_not_wait_either() {
        let script =
            format!("{COUNTS} head -c 15 > /dev/null; cat $HERE/answer; echo > $HERE/told");
        let fake = Fake::new(&script, &cancelled_by_the_system());
        let told = fake.0.join("told");
        let took = fake.cancelled(|| told.exists() && fake.is_gone());
        assert!(took < PAUSE / 2, "{took:?}");
        assert_eq!(fake.starts(), 1);
    }

    #[test]
    fn what_is_not_wanted_from_the_start_is_not_begun() {
        // It would fail to start.
        assert!(ask(Path::new("/none"), LONG, b"picture", &[], &|| false).is_none());
    }
}
