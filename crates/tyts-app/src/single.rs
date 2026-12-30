//! One Tyts at a time for one data folder: a second start opens the first one's window and leaves.

use std::fs::{self, File, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use interprocess::local_socket::{
    GenericFilePath, Listener, ListenerOptions, Name, Stream, prelude::*,
};

const LOCK: &str = "tyts.lock";
const SOCKET: &str = "tyts.sock";
/// The longest path of a socket on a Mac, in bytes.
const LONGEST: usize = 103;
const OPEN: &[u8] = b"open";
const HEARD: &[u8] = b"ok";
/// As long as `HEARD`.
const LEAVES: &[u8] = b"no";
/// Between two looks at whether the one that leaves is gone.
const AGAIN: Duration = Duration::from_millis(100);
/// Longer than a busy first copy needs; a hung one must not keep the second forever.
const PATIENCE: Duration = Duration::from_secs(3);

pub enum Start {
    First(First),
    /// Another Tyts works with this folder. Whether it was asked to open its window.
    Second {
        asked: io::Result<()>,
    },
    /// No lock could be taken anywhere: another Tyts may be running or not.
    Refused(io::Error),
}

/// The locks are held while this lives, and fall with the process however it ends.
pub struct First {
    _locks: Vec<File>,
}

/// Where the copies of Tyts for one data folder meet.
#[derive(Clone)]
struct Place {
    lock: PathBuf,
    socket: PathBuf,
}

/// `dir` is the data folder, if the system names one.
/// `open` runs on another thread each time a second Tyts starts; false: this one was asked to quit.
/// The second then waits up to `leaves_in` for it to be gone, and starts in its place.
pub fn start(
    dir: Option<&Path>,
    leaves_in: Duration,
    open: impl Fn() -> bool + Send + Sync + 'static,
) -> Start {
    start_in(dir, &std::env::temp_dir(), leaves_in, open)
}

/// `temp` is the system's folder for passing files.
///
/// Both locks are taken, always in this order, and either one busy means another Tyts:
/// a place that takes no lock now may take one at the next start, or the other way round.
fn start_in(
    dir: Option<&Path>,
    temp: &Path,
    leaves_in: Duration,
    open: impl Fn() -> bool + Send + Sync + 'static,
) -> Start {
    let mut places = Vec::new();
    if let Some(dir) = dir {
        // When this fails, the lock tells why.
        let _ = fs::create_dir_all(dir);
        places.push(Place::main(dir, temp));
    }
    places.push(Place::spare(dir, temp));

    let by = Instant::now() + leaves_in;
    let mut leaves = false;
    let taken = loop {
        let mut taken = Vec::new();
        let mut error = None;
        let mut busy = false;
        for place in &places {
            match lock(&place.lock) {
                Ok(Some(lock)) => taken.push((lock, place)),
                Ok(None) => {
                    busy = true;
                    break;
                }
                Err(e) => error = Some(e),
            }
        }
        if !busy {
            match error {
                Some(e) if taken.is_empty() => return Start::Refused(e),
                _ => break taken,
            }
        }
        drop(taken);
        // One that leaves is waited for. Once it has gone, another start may be there before this one:
        // so it is asked anew each time, and until it listens that is an error.
        match ask(places.clone(), if leaves { AGAIN } else { PATIENCE }) {
            Ok(Answer::Opened) => return Start::Second { asked: Ok(()) },
            Ok(Answer::Leaves) => leaves = true,
            Err(_) if leaves => {}
            Err(e) => return Start::Second { asked: Err(e) },
        }
        if Instant::now() >= by {
            let late = io::ErrorKind::TimedOut.into();
            return Start::Second { asked: Err(late) };
        }
        std::thread::sleep(AGAIN);
    };

    let open = Arc::new(open);
    let locks = taken.into_iter().map(|(lock, place)| {
        serve(place, open.clone());
        lock
    });
    Start::First(First {
        _locks: locks.collect(),
    })
}

/// Opens the window for each Tyts that asks at `place`, whose lock is held.
fn serve(place: &Place, open: Arc<impl Fn() -> bool + Send + Sync + 'static>) {
    match listen(place) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for asking in listener.incoming().flatten() {
                    let open = open.clone();
                    // Each on its own: one that says nothing keeps no other waiting.
                    let answers = std::thread::Builder::new().spawn(move || answer(asking, &*open));
                    if let Err(e) = answers {
                        eprintln!("tyts: a second start is not answered: {}", e.kind());
                    }
                }
            });
        }
        Err(e) => eprintln!("tyts: a second start may not open this one's window: {e}"),
    }
}

/// None: another process holds it. The file stays when Tyts quits: removing it could free
/// the name for a third copy while a second waits on the old file.
fn lock(path: &Path) -> io::Result<Option<File>> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn answer(mut asking: Stream, open: &impl Fn() -> bool) {
    if asked_to_open(&mut asking).is_ok_and(|asked| asked) {
        let said = if open() { HEARD } else { LEAVES };
        let _ = asking.write_all(said);
    }
}

/// Waits no longer than the one that asks would: it may say less and stay.
fn asked_to_open(asking: &mut Stream) -> io::Result<bool> {
    let by = Instant::now() + PATIENCE;
    let mut said = [0; OPEN.len()];
    let mut so_far = 0;
    // A pipe on Windows knows no time limits, only this.
    asking.set_nonblocking(true)?;
    while so_far < said.len() {
        match asking.read(&mut said[so_far..]) {
            // On Windows an empty pipe looks the same as a closed one.
            Ok(0) if cfg!(unix) => return Ok(false),
            Ok(0) => {}
            Ok(more) => {
                so_far += more;
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        if Instant::now() >= by {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    asking.set_nonblocking(false)?;
    Ok(said == OPEN)
}

#[derive(Clone, Copy)]
enum Answer {
    Opened,
    /// It was asked to quit, and opens no window any more.
    Leaves,
}

/// Asks at each place until one answers.
/// A pipe on Windows has no time limits of its own, so the waiting is done from outside.
fn ask(places: Vec<Place>, patience: Duration) -> io::Result<Answer> {
    let (done, asked) = channel();
    std::thread::spawn(move || {
        let talk = |place: &Place| {
            let mut first = Stream::connect(place.name()?)?;
            first.write_all(OPEN)?;
            let mut said = [0; HEARD.len()];
            first.read_exact(&mut said)?;
            match &said[..] {
                HEARD => Ok(Answer::Opened),
                LEAVES => Ok(Answer::Leaves),
                _ => Err(io::ErrorKind::InvalidData.into()),
            }
        };
        let nobody = Err(io::ErrorKind::NotFound.into());
        let _ = done.send(
            places
                .iter()
                .fold(nobody, |said, p| said.or_else(|_| talk(p))),
        );
    });
    asked
        .recv_timeout(patience)
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// Called with the lock held, so a socket already there was left by a Tyts that crashed.
fn listen(place: &Place) -> io::Result<Listener> {
    if cfg!(unix) {
        let _ = fs::remove_file(&place.socket);
    }
    ListenerOptions::new().name(place.name()?).create_sync()
}

impl Place {
    /// The data folder itself; the socket goes to `temp` when its path would be too long.
    fn main(dir: &Path, temp: &Path) -> Place {
        let beside = dir.join(SOCKET);
        let fits = cfg!(unix) && beside.as_os_str().len() <= LONGEST;
        Place {
            lock: dir.join(LOCK),
            socket: if fits {
                beside
            } else {
                passing(temp, &id(dir))
            },
        }
    }

    /// For a data folder that is missing or takes no lock, now or at another start.
    /// A Mac clears `temp` of files untouched for days, and this lock with them: accepted.
    fn spare(dir: Option<&Path>, temp: &Path) -> Place {
        let id = format!("{}-spare", dir.map_or("none".into(), id));
        Place {
            lock: temp.join(format!("tyts-rs-{id}.lock")),
            socket: passing(temp, &id),
        }
    }

    fn name(&self) -> io::Result<Name<'static>> {
        self.socket.clone().to_fs_name::<GenericFilePath>()
    }
}

/// The same for a folder by any of its names, and before it is made as after.
fn id(dir: &Path) -> String {
    let real = dir.ancestors().find_map(|made| {
        let rest = dir.strip_prefix(made).ok()?;
        Some(fs::canonicalize(made).ok()?.join(rest))
    });
    let mut hasher = DefaultHasher::new();
    real.as_deref().unwrap_or(dir).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// A socket outside the data folder; Windows keeps its pipes in one place of their own.
fn passing(temp: &Path, id: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!(r"\\.\pipe\tyts-rs-{id}"))
    } else {
        temp.join(format!("tyts-rs-{id}.sock"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;
    use tempfile::TempDir;

    fn first(dir: &Path, temp: &Path) -> (First, Receiver<()>) {
        let (sender, opened) = channel();
        match start_in(Some(dir), temp, PATIENCE, move || {
            sender.send(()).unwrap();
            true
        }) {
            Start::First(first) => (first, opened),
            _ => panic!("not the first"),
        }
    }

    fn second(dir: &Path, temp: &Path) -> io::Result<()> {
        match start_in(Some(dir), temp, PATIENCE, || true) {
            Start::Second { asked } => asked,
            _ => panic!("not the second"),
        }
    }

    fn place(dir: &Path) -> Place {
        Place::main(dir, dir)
    }

    fn held(dir: &Path) -> File {
        lock(&place(dir).lock).unwrap().unwrap()
    }

    #[test]
    fn a_second_start_opens_the_first_one_s_window() {
        let dir = TempDir::new().unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        for _ in 0..2 {
            second(dir.path(), dir.path()).unwrap();
            opened.recv_timeout(PATIENCE).unwrap();
        }
    }

    #[test]
    fn a_folder_with_a_long_path_works_too() {
        let dir = TempDir::new().unwrap();
        let long = dir.path().join("д".repeat(60));
        assert!(long.join(SOCKET).as_os_str().len() > LONGEST);
        let (_first, opened) = first(&long, dir.path());
        assert!(
            cfg!(windows) || Place::main(&long, dir.path()).socket.as_os_str().len() <= LONGEST
        );
        second(&long, dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn folders_do_not_disturb_each_other() {
        let (a, b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (_a, opened) = first(a.path(), a.path());
        let (_b, _) = first(b.path(), a.path());
        assert!(opened.try_recv().is_err());
    }

    #[test]
    fn after_the_first_ends_or_crashes_another_may_start() {
        let dir = TempDir::new().unwrap();
        drop(held(dir.path()));
        // What a crash leaves behind.
        fs::write(dir.path().join(SOCKET), "").unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn one_that_asks_nothing_keeps_no_other_waiting() {
        let dir = TempDir::new().unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        let _silent = Stream::connect(place(dir.path()).name().unwrap()).unwrap();
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn one_that_asks_by_halves_is_let_go_in_time() {
        let dir = TempDir::new().unwrap();
        let held = held(dir.path());
        let listener = listen(&place(dir.path())).unwrap();
        for hangs_up in [false, true] {
            let mut halves = Stream::connect(place(dir.path()).name().unwrap()).unwrap();
            halves.write_all(&OPEN[..OPEN.len() - 1]).unwrap();
            let asking = listener.accept().unwrap();
            if hangs_up {
                drop(halves);
            }
            let (done, answered) = channel();
            let began = Instant::now();
            std::thread::spawn(move || {
                answer(asking, &|| -> bool { panic!("nobody asked") });
                done.send(()).unwrap();
            });
            let answered = answered.recv_timeout(PATIENCE * 2);
            assert!(answered.is_ok(), "hangs up: {hangs_up}");
            assert!(!hangs_up || cfg!(windows) || began.elapsed() < PATIENCE);
        }
        drop(held);
    }

    #[test]
    fn one_that_asks_in_pieces_is_heard() {
        let dir = TempDir::new().unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        let mut slow = Stream::connect(place(dir.path()).name().unwrap()).unwrap();
        for byte in OPEN {
            slow.write_all(&[*byte]).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        slow.read_exact(&mut [0; HEARD.len()]).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn a_first_that_hangs_is_an_error_in_time() {
        let dir = TempDir::new().unwrap();
        let _held = held(dir.path());
        let _deaf = listen(&place(dir.path())).unwrap();
        let error = second(dir.path(), dir.path()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_first_that_does_not_answer_is_an_error() {
        let dir = TempDir::new().unwrap();
        let _held = held(dir.path());
        assert!(second(dir.path(), dir.path()).is_err());
    }

    /// Two starts for a `dir` that takes no lock: the second must find the first.
    fn two_starts(dir: Option<&Path>) {
        let temp = TempDir::new().unwrap();
        let (sender, opened) = channel();
        let one = start_in(dir, temp.path(), PATIENCE, move || {
            sender.send(()).unwrap();
            true
        });
        assert!(matches!(one, Start::First(_)));
        let two = start_in(dir, temp.path(), PATIENCE, || true);
        assert!(matches!(two, Start::Second { asked: Ok(()) }));
        opened.recv_timeout(PATIENCE).unwrap();
    }

    /// A file where the data folder should be: nothing can be made in it.
    fn no_folder(dir: &TempDir) -> PathBuf {
        let file = dir.path().join("file");
        fs::write(&file, "in the way").unwrap();
        file
    }

    #[test]
    fn a_folder_that_takes_no_lock_still_has_one_tyts() {
        let dir = TempDir::new().unwrap();
        two_starts(Some(&no_folder(&dir)));
    }

    #[test]
    fn without_a_folder_there_is_still_one_tyts() {
        two_starts(None);
    }

    #[test]
    fn with_no_lock_anywhere_tyts_does_not_start() {
        let dir = TempDir::new().unwrap();
        let file = no_folder(&dir);
        for dir in [None, Some(file.as_path())] {
            assert!(matches!(
                start_in(dir, &file, PATIENCE, || true),
                Start::Refused(_)
            ));
        }
    }

    /// Something in the way of the data folder's lock.
    fn block(dir: &Path) {
        let _ = fs::remove_file(place(dir).lock);
        fs::create_dir(place(dir).lock).unwrap();
    }

    #[test]
    fn a_folder_that_takes_locks_again_still_has_one_tyts() {
        let dir = TempDir::new().unwrap();
        block(dir.path());
        let (_first, opened) = first(dir.path(), dir.path());
        fs::remove_dir(place(dir.path()).lock).unwrap();
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn a_folder_that_takes_no_locks_any_more_still_has_one_tyts() {
        let dir = TempDir::new().unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        block(dir.path());
        let _ = fs::remove_file(place(dir.path()).socket);
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_closed_after_the_first_start_still_has_one_tyts() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let (_first, opened) = first(dir.path(), dir.path());
        fs::set_permissions(place(dir.path()).lock, fs::Permissions::from_mode(0o0)).unwrap();
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn a_cleared_temp_still_has_one_tyts() {
        let (dir, temp) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (_first, opened) = first(dir.path(), temp.path());
        for file in fs::read_dir(temp.path()).unwrap() {
            fs::remove_file(file.unwrap().path()).unwrap();
        }
        second(dir.path(), temp.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn a_second_that_leaves_holds_nothing() {
        let dir = TempDir::new().unwrap();
        let spare = Place::spare(Some(dir.path()), dir.path());
        let _held = lock(&spare.lock).unwrap().unwrap();
        assert!(second(dir.path(), dir.path()).is_err());
        assert!(lock(&place(dir.path()).lock).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_made_later_behind_a_link_still_has_one_tyts() {
        let (real, temp) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let blocker = real.path().join("tyts");
        fs::write(&blocker, "in the way").unwrap();
        let dir = link.join("tyts").join("data");
        let (_first, opened) = first(&dir, temp.path());
        fs::remove_file(&blocker).unwrap();
        second(&dir, temp.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    /// A Tyts that was asked to quit and still holds its locks.
    fn leaving(dir: &Path) -> First {
        match start_in(Some(dir), dir, PATIENCE, || false) {
            Start::First(first) => first,
            _ => panic!("not the first"),
        }
    }

    #[test]
    fn a_start_while_the_first_leaves_takes_its_place() {
        let dir = TempDir::new().unwrap();
        let first = leaving(dir.path());
        let leaves = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            drop(first);
        });
        let next = start_in(Some(dir.path()), dir.path(), PATIENCE, || true);
        assert!(matches!(next, Start::First(_)));
        leaves.join().unwrap();
        second(dir.path(), dir.path()).unwrap();
    }

    #[test]
    fn a_first_that_never_leaves_is_an_error_in_time() {
        let dir = TempDir::new().unwrap();
        let _first = leaving(dir.path());
        let began = Instant::now();
        let limit = Duration::from_millis(600);
        let next = start_in(Some(dir.path()), dir.path(), limit, || true);
        let Start::Second { asked: Err(e) } = next else {
            panic!("no error");
        };
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        let took = began.elapsed();
        assert!(took >= limit && took < limit * 3, "{took:?}");
    }

    #[test]
    fn another_that_took_the_place_meanwhile_opens_its_window() {
        let dir = TempDir::new().unwrap();
        let first = leaving(dir.path());
        let (sender, opened) = channel();
        let folder = dir.path().to_owned();
        let waits = std::thread::spawn(move || {
            start_in(Some(&folder), &folder, PATIENCE, move || {
                sender.send(()).unwrap();
                true
            })
        });
        std::thread::sleep(Duration::from_millis(300));
        drop(first);
        let Start::First(_next) = waits.join().unwrap() else {
            panic!("not taken over");
        };
        second(dir.path(), dir.path()).unwrap();
        opened.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn an_answer_that_is_neither_is_no_answer() {
        let dir = TempDir::new().unwrap();
        let _held = held(dir.path());
        let listener = listen(&place(dir.path())).unwrap();
        std::thread::spawn(move || {
            let mut asking = listener.accept().unwrap();
            asking.read_exact(&mut [0; OPEN.len()]).unwrap();
            asking.write_all(b"??").unwrap();
        });
        assert!(second(dir.path(), dir.path()).is_err());
    }
}
