//! What went wrong and when, a line each: tyts.log in Tyts's folder, and the one before it.
//!
//! A line holds nothing of the person's: no text, speech, translation, title or list, only counts and codes.
//! Whoever writes one never waits, not even the thread that holds the keys: a thread of the log's own has the file.

use std::fmt::Arguments;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;

pub(crate) const LOG: &str = "tyts.log";
pub(crate) const OLD_LOG: &str = "tyts.old.log";

/// How big a log gets before the next is begun.
const MOST: u64 = 1_000_000;
/// Lines that wait for the disk; the next are lost, and counted.
const WAITING: usize = 1000;
const LONGEST: usize = 1000;
/// Written at a time.
const PIECE: usize = 64 * 1024;
const THREAD: &str = "log";

static STARTED: OnceLock<Option<Sender>> = OnceLock::new();
static LOST: AtomicUsize = AtomicUsize::new(0);

/// A line for the log, written as `format!` is. Before `start_log` it goes to stderr alone.
#[macro_export]
macro_rules! log {
    ($($line:tt)*) => {
        $crate::write_log(::std::format_args!($($line)*))
    };
}

/// From now on the lines go into the log in `dir`. Once, by the Tyts that is the only one running.
///
/// A panic is told by its place in the code alone: what Rust says of one may quote the person's text.
pub fn start_log(dir: &Path) {
    let mut first = false;
    STARTED.get_or_init(|| {
        first = true;
        Sender::start(dir, &LOST).ok()
    });
    if !first {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let thread = thread::current();
        write_log(format_args!(
            "a panic in {}",
            place(thread.name(), panic.location())
        ));
        // The log's own thread would wait for itself.
        if thread.name() != Some(THREAD) {
            flush_log();
        }
        if cfg!(debug_assertions) {
            before(panic);
        }
    }));
}

/// How long a panic waits for its line. A test's disk may be slower.
const FLUSH: Duration = Duration::from_secs(if cfg!(test) { 20 } else { 1 });

/// Waits until the lines so far are on the disk, a second at most.
pub fn flush_log() {
    if let Some(Some(sender)) = STARTED.get() {
        sender.flush(FLUSH);
    }
}

/// What `log!` calls.
#[doc(hidden)]
pub fn write_log(line: Arguments) {
    match STARTED.get() {
        Some(Some(sender)) => sender.send(line.to_string()),
        _ => say(&line),
    }
}

fn place(thread: Option<&str>, at: Option<&Location>) -> String {
    let thread = thread.unwrap_or("a thread");
    match at {
        Some(at) => format!("{thread}: {}:{}", at.file(), at.line()),
        None => thread.into(),
    }
}

/// `eprintln!` would panic when nobody reads it.
fn say(line: &Arguments) {
    if !cfg!(test) {
        let _ = writeln!(io::stderr(), "tyts: {line}");
    }
}

enum Message {
    Line(Timestamp, String),
    /// Answered when all before it is written.
    Flush(SyncSender<()>),
}

struct Sender {
    to: SyncSender<Message>,
    lost: &'static AtomicUsize,
}

impl Sender {
    fn start(dir: &Path, lost: &'static AtomicUsize) -> io::Result<Sender> {
        let (to, from) = sync_channel(WAITING);
        let mut file = LogFile {
            file: dir.join(LOG),
            old: dir.join(OLD_LOG),
            cut: false,
        };
        thread::Builder::new()
            .name(THREAD.into())
            .spawn(move || write(&from, &mut file, lost))?;
        Ok(Sender { to, lost })
    }

    fn send(&self, line: String) {
        if self
            .to
            .try_send(Message::Line(Timestamp::now(), line))
            .is_err()
        {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self, most: Duration) {
        let until = Instant::now() + most;
        let (done, written) = sync_channel(1);
        let mut message = Message::Flush(done);
        while let Err(TrySendError::Full(back)) = self.to.try_send(message) {
            if Instant::now() >= until {
                return;
            }
            message = back;
            thread::sleep(Duration::from_millis(5));
        }
        let _ = written.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

/// The log's thread, until nobody can send any more.
fn write(from: &Receiver<Message>, file: &mut LogFile, lost: &AtomicUsize) {
    while let Ok(first) = from.recv() {
        let mut piece = Vec::new();
        let mut lines = 0;
        let mut done = None;
        let mut next = Some(first);
        while let Some(message) = next {
            match message {
                Message::Line(at, line) => {
                    add(&mut piece, at, &line);
                    lines += 1;
                }
                Message::Flush(ask) => {
                    done = Some(ask);
                    break;
                }
            }
            if piece.len() >= PIECE {
                break;
            }
            next = from.try_recv().ok();
        }
        let missing = lost.swap(0, Ordering::Relaxed);
        if missing > 0 {
            add(
                &mut piece,
                Timestamp::now(),
                &format!("{missing} lines lost"),
            );
        }
        // The log is a help and never a fault: the lines are told of when it can be written again.
        if !piece.is_empty() && file.append(&piece).is_err() {
            lost.fetch_add(lines + missing, Ordering::Relaxed);
        }
        if let Some(done) = done {
            let _ = done.try_send(());
        }
    }
}

/// One line, whatever `line` holds; on stderr too.
fn add(piece: &mut Vec<u8>, at: Timestamp, line: &str) {
    let line = line.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    let mut chars = line.chars();
    let mut one: String = chars
        .by_ref()
        .take(LONGEST)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        one.push('…');
    }
    say(&format_args!("{one}"));
    piece.extend_from_slice(format!("{at:.3} {one}\n").as_bytes());
}

struct LogFile {
    file: PathBuf,
    old: PathBuf,
    /// The last write broke off, perhaps amid a line.
    cut: bool,
}

impl LogFile {
    /// Opened anew each time: the person may have deleted it.
    fn append(&mut self, piece: &[u8]) -> io::Result<()> {
        let size = match fs::metadata(&self.file) {
            Ok(there) => there.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        // One more: the line's end that may follow what broke off.
        if size > 0 && size + piece.len() as u64 + 1 > MOST {
            // Held by another program, it grows no more: the lines are lost.
            fs::rename(&self.file, &self.old)?;
            self.cut = false;
        }
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = File::options().append(true).create(true).open(&self.file)?;
        if self.cut {
            file.write_all(b"\n")?;
        }
        let written = file.write_all(piece);
        self.cut = written.is_err();
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sender(dir: &TempDir) -> Sender {
        let lost = Box::leak(Box::new(AtomicUsize::new(0)));
        Sender::start(dir.path(), lost).unwrap()
    }

    /// A log whose disk does not answer: nobody takes its lines.
    fn stuck() -> (Sender, Receiver<Message>) {
        let (to, from) = sync_channel(WAITING);
        let lost = Box::leak(Box::new(AtomicUsize::new(0)));
        (Sender { to, lost }, from)
    }

    fn flushed(sender: &Sender) {
        sender.flush(Duration::from_secs(20));
    }

    /// The lines without their times.
    fn lines(dir: &TempDir, name: &str) -> Vec<String> {
        let text = fs::read_to_string(dir.path().join(name)).unwrap_or_default();
        assert!(text.is_empty() || text.ends_with('\n'));
        text.lines()
            .map(|line| {
                let (at, line) = line.split_once(' ').unwrap();
                assert!(at.len() == 24 && at.parse::<Timestamp>().is_ok(), "{at}");
                line.to_owned()
            })
            .collect()
    }

    #[test]
    fn a_line_is_one_line_with_its_time() {
        let dir = tempfile::tempdir().unwrap();
        let sender = sender(&dir);
        sender.send("the badge did not open".into());
        sender.send(" two\r\nlines\u{0}\n".into());
        sender.send("ї".repeat(5000));
        flushed(&sender);
        let lines = lines(&dir, LOG);
        assert_eq!(lines[..2], ["the badge did not open", "two  lines"]);
        assert_eq!(lines[2].chars().count(), LONGEST + 1);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn a_folder_that_is_not_there_is_made_and_a_deleted_log_begun_anew() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("deeper");
        let lost = Box::leak(Box::new(AtomicUsize::new(0)));
        let sender = Sender::start(&home, lost).unwrap();
        for _ in 0..2 {
            sender.send("a".into());
            flushed(&sender);
            assert!(home.join(LOG).exists());
            fs::remove_dir_all(&home).unwrap();
        }
    }

    #[test]
    fn past_a_megabyte_the_next_is_begun_and_the_last_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(OLD_LOG), "the one before the last").unwrap();
        let sender = sender(&dir);
        let long = "x".repeat(900);
        for i in 0..3000 {
            sender.send(format!("{i} {long}"));
            if i % 500 == 0 {
                flushed(&sender);
            }
        }
        flushed(&sender);
        for name in [LOG, OLD_LOG] {
            let size = fs::metadata(dir.path().join(name)).unwrap().len();
            assert!(size > 0 && size <= MOST, "{name}: {size}");
        }
        // No line is lost or cut between the two.
        let all = [lines(&dir, OLD_LOG), lines(&dir, LOG)].concat();
        let numbers: Vec<usize> = all
            .iter()
            .map(|line| line.split_once(' ').unwrap().0.parse().unwrap())
            .collect();
        assert!(numbers.windows(2).all(|two| two[1] == two[0] + 1));
        assert_eq!(numbers.last(), Some(&2999));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_log_that_cannot_make_way_grows_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let (log, old) = (dir.path().join(LOG), dir.path().join(OLD_LOG));
        fs::create_dir(&old).unwrap();
        fs::write(old.join("x"), "").unwrap();
        fs::write(&log, "x".repeat(MOST as usize - 10) + "\n").unwrap();
        let sender = sender(&dir);
        for _ in 0..3 {
            sender.send("a line that has no room".into());
            flushed(&sender);
        }
        assert_eq!(fs::metadata(&log).unwrap().len(), MOST - 9);
        assert_eq!(sender.lost.load(Ordering::Relaxed), 3);

        fs::remove_file(old.join("x")).unwrap();
        fs::remove_dir(&old).unwrap();
        sender.send("there is room".into());
        flushed(&sender);
        let text = fs::read_to_string(&log).unwrap();
        assert!(text.contains("there is room") && text.contains("3 lines lost"));
        assert_eq!(fs::metadata(&old).unwrap().len(), MOST - 9);
    }

    #[test]
    fn nobody_waits_for_a_disk_that_does_not_answer() {
        let (sender, from) = stuck();
        let began = Instant::now();
        for i in 0..WAITING + 5000 {
            sender.send(format!("line {i}"));
        }
        // A few milliseconds for each would be more.
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_eq!(sender.lost.load(Ordering::Relaxed), 5000);
        // Nor for ever at the end.
        let began = Instant::now();
        sender.flush(Duration::from_millis(50));
        assert!(began.elapsed() < Duration::from_secs(10));

        // The disk answers again: the lines that waited come, and what was lost is told.
        let dir = tempfile::tempdir().unwrap();
        let mut file = LogFile {
            file: dir.path().join(LOG),
            old: dir.path().join(OLD_LOG),
            cut: false,
        };
        let lost = sender.lost;
        drop(sender);
        write(&from, &mut file, lost);
        let lines = lines(&dir, LOG);
        assert_eq!(lines.len(), WAITING + 1);
        assert!(lines.contains(&"5000 lines lost".into()));
    }

    #[test]
    fn a_log_that_cannot_be_written_is_no_fault() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(LOG)).unwrap();
        let sender = sender(&dir);
        for _ in 0..3 {
            sender.send("a".into());
            flushed(&sender);
        }
        fs::remove_dir(dir.path().join(LOG)).unwrap();
        sender.send("b".into());
        flushed(&sender);
        assert_eq!(lines(&dir, LOG), ["b", "3 lines lost"]);
    }

    #[test]
    fn lines_of_many_threads_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let sender = sender(&dir);
        thread::scope(|threads| {
            for name in ["a", "b", "c", "d"] {
                let sender = &sender;
                threads
                    .spawn(move || (0..200).for_each(|i| sender.send(format!("{name} {i} end"))));
            }
        });
        flushed(&sender);
        let lines = lines(&dir, LOG);
        assert_eq!(lines.len(), 800);
        for name in ["a", "b", "c", "d"] {
            let own = lines.iter().filter(|line| line.starts_with(name));
            assert!(
                own.enumerate()
                    .all(|(i, line)| *line == format!("{name} {i} end"))
            );
        }
    }

    /// The only test of the log every thread shares: it begins once.
    #[test]
    fn a_panic_is_told_by_its_place_and_not_by_its_words() {
        let dir = tempfile::tempdir().unwrap();
        start_log(dir.path());
        start_log(&dir.path().join("another"));
        crate::log!("{} models", 2);
        let secret = String::from("тайна");
        let fell = thread::Builder::new()
            .name("worker".into())
            .spawn(move || secret[..1].len());
        assert!(fell.unwrap().join().is_err());
        // The panic itself has brought its line to the disk.
        let lines = lines(&dir, LOG);
        assert!(lines.contains(&"2 models".into()));
        let panic = lines.iter().find(|line| line.contains("in worker"));
        let place = format!("a panic in worker: {}:", file!());
        assert!(panic.unwrap().starts_with(&place), "{panic:?}");
        assert!(!lines.concat().contains("тайна"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
