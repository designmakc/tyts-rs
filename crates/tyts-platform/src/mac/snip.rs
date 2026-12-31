//! macOS' own selection, as ⇧⌘4 has it, into a file that is removed at once.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::access::access;
use crate::snip::SNIP_WAIT;
use crate::{Access, Permission, Snip, SnipError};

/// How often the program is asked whether it has ended.
const LOOK: Duration = Duration::from_millis(20);
/// The folders of the pictures begin with it. The old Tyts has files of its own there, `tyts-snip-`.
/// The number of the process follows, and one of the selection.
const FOLDER: &str = "tyts-rs-snip-";
const PICTURE: &str = "snip.png";
/// The selection of this process that is next, whoever asks.
static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct Snips {
    program: PathBuf,
    /// Where the folders for the pictures are made.
    place: PathBuf,
    allowed: fn() -> bool,
    most: Duration,
    running: Mutex<Running>,
}

#[derive(Default)]
struct Running {
    /// So many were started: the number of the latest.
    number: u64,
    selection: Option<Selection>,
}

/// The system's program at work. Dropping it ends the program and removes the picture.
struct Selection {
    child: Child,
    folder: Folder,
}

impl Drop for Selection {
    fn drop(&mut self) {
        let _ = self.child.kill(); // it has ended already
        let _ = self.child.wait(); // so that it writes no file after the folder is gone
    }
}

/// Only the person may look into it.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0); // tried again by `sweep`
    }
}

impl Snips {
    /// Removes what is left of the last run.
    pub fn new() -> Snips {
        let snips = Snips {
            program: "/usr/sbin/screencapture".into(),
            place: std::env::temp_dir(),
            // Without it the program itself would ask, or give a picture of the desktop alone.
            allowed: || access(Permission::ScreenRecording) == Access::Allowed,
            most: SNIP_WAIT,
            running: Mutex::default(),
        };
        snips.sweep();
        snips
    }

    /// `turn` is let go once the selection has begun.
    pub fn snip(&self, turn: impl Sized) -> Result<Snip, SnipError> {
        if !(self.allowed)() {
            return Err(SnipError::NotAllowed);
        }
        let by = Instant::now() + self.most;
        let number = {
            let mut running = self.running();
            running.selection = None;
            self.sweep();
            running.number += 1;
            running.selection = Some(self.start().map_err(system)?);
            running.number
        };
        drop(turn);
        loop {
            let mut running = self.running();
            if running.number != number {
                return Ok(Snip::Cancelled);
            }
            let Some(selection) = &mut running.selection else {
                return Ok(Snip::Cancelled);
            };
            let ended = selection.child.try_wait().map_err(system)?.is_some();
            if ended || Instant::now() >= by {
                let picture = ended.then(|| fs::read(selection.folder.0.join(PICTURE)));
                running.selection = None;
                return match picture {
                    Some(Ok(png)) => Ok(Snip::Picture(png)),
                    // Esc: it says so by making no file.
                    Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => Ok(Snip::Cancelled),
                    Some(Err(e)) => Err(system(e)),
                    None => Ok(Snip::Cancelled),
                };
            }
            drop(running);
            thread::sleep(LOOK);
        }
    }

    fn start(&self) -> io::Result<Selection> {
        let folder = self.folder()?;
        let child = Command::new(&self.program)
            .args(["-i", "-x"])
            .arg(folder.0.join(PICTURE))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Selection { child, folder })
    }

    /// A new one: what is there already is someone's.
    fn folder(&self) -> io::Result<Folder> {
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("{FOLDER}{}-{number}", std::process::id());
            let path = self.place.join(name);
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Folder(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Ends the selection that is going on: its `snip` gives `Cancelled`.
    pub fn end(&self) {
        self.running().selection = None;
    }

    /// Removes the pictures of a Tyts that did not live to do it.
    fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.place) else {
            return; // then no picture can be made there either
        };
        for entry in entries.flatten() {
            // Of a link this is false.
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let name = entry.file_name();
            if is_folder && name.to_str().and_then(maker).is_some_and(has_ended) {
                // Tried again the next time. With someone's file in it the folder stays.
                let _ = fs::remove_file(entry.path().join(PICTURE));
                let _ = fs::remove_dir(entry.path());
            }
        }
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The process that made the folder, if the name is one of ours.
fn maker(name: &str) -> Option<i32> {
    let (process, number) = name.strip_prefix(FOLDER)?.split_once('-')?;
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number(process) || !is_number(number) || number.is_empty() {
        return None;
    }
    process.parse().ok().filter(|&process| process > 0)
}

fn has_ended(process: i32) -> bool {
    const NO_SUCH_PROCESS: i32 = 3;
    // Signal 0 is not sent: it only asks whether the process is there.
    kill(process, 0) != 0 && io::Error::last_os_error().raw_os_error() == Some(NO_SUCH_PROCESS)
}

unsafe extern "C" {
    safe fn kill(process: i32, signal: i32) -> i32;
}

fn system(error: io::Error) -> SnipError {
    SnipError::System(error.raw_os_error().unwrap_or(0))
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicU32;

    use super::*;

    /// The selection with a program in place of the system's.
    pub struct Fake {
        pub snips: Snips,
        pub folder: Desk,
    }

    pub struct Desk(PathBuf);

    impl Fake {
        /// `script`: with the file for the picture as `$3`, and `$HERE` for the folder.
        pub fn new(script: &str) -> Fake {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("tyts-snip-test-{}-{number}", std::process::id());
            let folder = Desk(std::env::temp_dir().join(name));
            fs::create_dir_all(folder.place()).unwrap();
            let program = folder.0.join("program");
            let here = folder.0.display();
            fs::write(&program, format!("#!/bin/sh\nHERE='{here}'\n{script}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let snips = Snips {
                program,
                place: folder.place(),
                allowed: || true,
                most: Duration::from_secs(10),
                running: Mutex::default(),
            };
            Fake { snips, folder }
        }
    }

    impl Desk {
        fn place(&self) -> PathBuf {
            self.0.join("place")
        }

        /// How many things are where the pictures go.
        pub fn left(&self) -> usize {
            fs::read_dir(self.place()).unwrap().count()
        }

        fn has(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }

        pub fn waits_for(&self, name: &str) {
            let by = Instant::now() + Duration::from_secs(5);
            while !self.has(name) {
                assert!(Instant::now() < by, "the program has not started");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn picture(snip: Result<Snip, SnipError>) -> Option<Vec<u8>> {
        match snip.unwrap() {
            Snip::Picture(png) => Some(png),
            Snip::Cancelled => None,
        }
    }

    /// Has made its file, and waits as for the person.
    pub const WAITS: &str = "echo half > \"$3\"; touch $HERE/started; exec sleep 30";

    #[test]
    fn a_picture_is_given_and_its_file_is_gone() {
        let fake = Fake::new("[ \"$1 $2\" = '-i -x' ] && printf picture > \"$3\"");
        assert_eq!(picture(fake.snips.snip(())).unwrap(), b"picture");
        assert_eq!(fake.folder.left(), 0);
        // And once more.
        assert_eq!(picture(fake.snips.snip(())).unwrap(), b"picture");
    }

    #[test]
    fn no_one_else_may_look_into_the_folder() {
        let fake = Fake::new("stat -f %Lp \"$(dirname \"$3\")\" > \"$3\"");
        assert_eq!(picture(fake.snips.snip(())).unwrap(), b"700\n");
    }

    #[test]
    fn a_change_of_mind_leaves_no_file_and_is_no_error() {
        for script in ["touch $HERE/ran", "touch $HERE/ran; exit 1"] {
            let fake = Fake::new(script);
            assert!(picture(fake.snips.snip(())).is_none());
            assert!(fake.folder.has("ran"));
            assert_eq!(fake.folder.left(), 0);
        }
    }

    #[test]
    fn without_the_permission_nothing_is_started() {
        let mut fake = Fake::new("touch $HERE/ran");
        fake.snips.allowed = || false;
        assert_eq!(fake.snips.snip(()).err(), Some(SnipError::NotAllowed));
        assert!(!fake.folder.has("ran"));
        assert_eq!(fake.folder.left(), 0);
    }

    #[test]
    fn a_program_that_does_not_start_is_an_error() {
        let mut fake = Fake::new("");
        fake.snips.program = fake.folder.0.join("none");
        assert_eq!(fake.snips.snip(()).err(), Some(SnipError::System(2)));
        assert_eq!(fake.folder.left(), 0);
    }

    #[test]
    fn who_takes_too_long_is_not_waited_for() {
        let mut fake = Fake::new(WAITS);
        fake.snips.most = Duration::from_millis(700);
        let began = Instant::now();
        assert!(picture(fake.snips.snip(())).is_none());
        assert!(began.elapsed() >= Duration::from_millis(700));
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(fake.folder.has("started"));
        assert_eq!(fake.folder.left(), 0);
    }

    #[test]
    fn a_selection_ended_from_elsewhere_is_cancelled_and_leaves_nothing() {
        let fake = Fake::new(WAITS);
        thread::scope(|scope| {
            let snip = scope.spawn(|| picture(fake.snips.snip(())).is_none());
            fake.folder.waits_for("started");
            let ended = Instant::now();
            fake.snips.end();
            // The program is gone by now, not some time later.
            assert_eq!(fake.folder.left(), 0);
            assert!(snip.join().unwrap());
            assert!(ended.elapsed() < Duration::from_secs(1));
        });
    }

    #[test]
    fn a_new_selection_comes_in_place_of_the_old_one() {
        let script =
            format!("if [ -e $HERE/started ]; then printf second > \"$3\"; else {WAITS}; fi");
        let fake = Fake::new(&script);
        thread::scope(|scope| {
            let first = scope.spawn(|| picture(fake.snips.snip(())));
            fake.folder.waits_for("started");
            assert_eq!(picture(fake.snips.snip(())).unwrap(), b"second");
            assert!(first.join().unwrap().is_none());
        });
        assert_eq!(fake.folder.left(), 0);
    }

    /// The number of a process that has ended.
    fn dead() -> u32 {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        child.id()
    }

    #[test]
    fn a_picture_left_by_a_fall_is_removed_and_nothing_else() {
        let fake = Fake::new("");
        let place = &fake.snips.place;
        let (dead, own) = (dead(), std::process::id());
        let made = |name: &str| {
            fs::create_dir(place.join(name)).unwrap();
            fs::write(place.join(name).join("snip.png"), "x").unwrap();
        };
        // Of programs that are there, of this one, and not of ours by the name.
        let others = [
            "tyts-rs-snip-1-0".to_string(),
            format!("tyts-rs-snip-{own}-7000"),
            format!("tyts-rs-snip-{dead}"),
            format!("tyts-rs-snip-{dead}-x"),
            format!("tyts-rs-snip-{dead}-0-1"),
            format!("tyts-rs-snip-+{dead}-0"),
            format!("tyts-snip-{dead}-0"),
        ];
        others.iter().for_each(|name| made(name));
        fs::write(place.join("tyts-snip-1.png"), "x").unwrap();
        // A link by our name leads to someone's folder.
        let link = place.join(format!("tyts-rs-snip-{dead}-5"));
        std::os::unix::fs::symlink(place.join(&others[3]), link).unwrap();

        let left = format!("tyts-rs-snip-{dead}-3");
        let stays = others.len() + 2;
        made(&left);
        fake.snips.sweep();
        assert_eq!(fake.folder.left(), stays);
        made(&left);
        assert!(picture(fake.snips.snip(())).is_none());
        assert_eq!(fake.folder.left(), stays);
        for name in &others {
            assert!(place.join(name).join("snip.png").exists(), "{name}");
        }
        // Someone's file in a folder of ours stays, and so does the folder.
        made(&left);
        fs::write(place.join(&left).join("other"), "x").unwrap();
        fake.snips.sweep();
        assert!(!place.join(&left).join("snip.png").exists());
        assert!(place.join(&left).join("other").exists());
    }

    #[test]
    fn a_folder_that_is_there_already_is_not_touched() {
        let fake = Fake::new("printf picture > \"$3\"");
        let place = &fake.snips.place;
        // Of another selection of this program, or of an older one with its number.
        let next = NEXT.load(Ordering::Relaxed);
        let taken: Vec<_> = (next..next + 50)
            .map(|n| place.join(format!("tyts-rs-snip-{}-{n}", std::process::id())))
            .collect();
        for folder in &taken {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("snip.png"), "other").unwrap();
        }
        assert_eq!(picture(fake.snips.snip(())).unwrap(), b"picture");
        for folder in &taken {
            assert_eq!(fs::read(folder.join("snip.png")).unwrap(), b"other");
        }
    }
}
