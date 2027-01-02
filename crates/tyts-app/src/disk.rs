//! The slow work with the disk that translation has: the log of the translations, and the models
//! that are deleted. One thread does it, one thing after another. It alone has the log; the window
//! shows the list as it was after the last change.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use tyts_core::{Translated, TranslationLog};

/// How long the end of Tyts waits for what is not written yet.
pub const WRITING: Duration = Duration::from_secs(10);

/// And once that is over, for the last try.
pub const LAST_TRY: Duration = Duration::from_secs(1);

type OnLog = Box<dyn FnOnce(&mut TranslationLog) -> io::Result<()> + Send>;

enum Work {
    Log(OnLog),
    Other(Box<dyn FnOnce() + Send>),
}

/// The log after a change. No `Debug`: these are the person's texts.
pub struct Now {
    pub list: Vec<Translated>,
    /// The last change is not on the disk.
    pub not_saved: bool,
}

pub struct Disk {
    pub now: Now,
    works: Option<Sender<Work>>,
    /// What was asked for and is not told of yet, in its order. True: it changes the log.
    asked: RefCell<VecDeque<bool>>,
    /// Ends with the thread.
    alive: Receiver<()>,
    patience: Duration,
}

impl Disk {
    /// `file`: of the log; it is read when it is first needed. `tell` is called after each
    /// work, with what it left if it was about the log; then `told` is to be.
    pub fn start(file: PathBuf, tell: impl Fn(Option<Now>) + Send + 'static) -> Disk {
        let (works, line) = channel();
        let (living, alive) = channel();
        thread::spawn(move || {
            let _living: Sender<()> = living;
            work(&file, &line, tell);
        });
        Disk {
            now: Now {
                list: vec![],
                not_saved: false,
            },
            works: Some(works),
            asked: RefCell::default(),
            alive,
            patience: WRITING,
        }
    }

    /// Lends the log to `work`, after everything asked for before. What `work` says of the disk is
    /// told to the person. Nobody else writes the file meanwhile.
    pub fn lend(&self, work: impl FnOnce(&mut TranslationLog) -> io::Result<()> + Send + 'static) {
        self.give(Work::Log(Box::new(work)), true);
    }

    /// Reads the log, if nothing has yet.
    pub fn read(&self) {
        // Whatever could not be saved is still not.
        let not_saved = self.now.not_saved;
        if self.now.list.is_empty() && !not_saved {
            self.give(Work::Log(Box::new(|_| Ok(()))), false);
        }
    }

    /// The log as it is after everything asked for before.
    pub fn copy(&self) -> Receiver<TranslationLog> {
        let (give, copy) = channel();
        let work = move |log: &mut TranslationLog| {
            // Whoever wanted it may be gone.
            let _ = give.send(log.clone());
            Ok(())
        };
        self.give(Work::Log(Box::new(work)), false);
        copy
    }

    /// Lends the log to another thread, after everything asked for before. What is asked for later
    /// waits until it is given back.
    pub fn lend_out(&self) -> Lent {
        let (give, log) = channel();
        let (back, comes) = channel();
        let work = move |log: &mut TranslationLog| {
            // Not given back, it is as it was.
            if give.send(log.clone()).is_ok()
                && let Ok(new) = comes.recv()
            {
                *log = new;
            }
            Ok(())
        };
        self.give(Work::Log(Box::new(work)), false);
        Lent { log, back }
    }

    /// Something else that is slow and has to come in its turn.
    pub fn run(&self, work: impl FnOnce() + Send + 'static) {
        self.give(Work::Other(Box::new(work)), false);
    }

    /// What `tell` was called with, one for each work.
    pub fn told(&mut self, now: Option<Now>) {
        self.asked.get_mut().pop_front();
        if let Some(now) = now {
            self.now = now;
        }
    }

    /// Something asked for is not done yet.
    pub fn is_busy(&self) -> bool {
        !self.asked.borrow().is_empty()
    }

    /// How many changes of the log are not on the disk.
    pub fn unsaved(&self) -> usize {
        let waiting = self.asked.borrow().iter().filter(|c| **c).count();
        waiting.max(usize::from(self.now.not_saved))
    }

    /// It was waited for long enough: the end of Tyts gives it a moment, for a disk that works again.
    pub fn hurry(&mut self) {
        self.patience = LAST_TRY;
    }

    fn give(&self, work: Work, changes: bool) {
        if let Some(works) = &self.works {
            self.asked.borrow_mut().push_back(changes);
            // The thread ends only with this.
            let _ = works.send(work);
        }
    }
}

/// The log, for one work on another thread.
pub struct Lent {
    log: Receiver<TranslationLog>,
    back: Sender<TranslationLog>,
}

impl Lent {
    /// `work` gets the log, and gives back what it is from then on. None: there is no log to be had.
    pub fn with<T>(self, work: impl FnOnce(TranslationLog) -> (TranslationLog, T)) -> Option<T> {
        let (log, came) = work(self.log.recv().ok()?);
        // Tyts may have ended meanwhile.
        let _ = self.back.send(log);
        Some(came)
    }
}

impl Drop for Disk {
    /// What was asked for is done first.
    fn drop(&mut self) {
        self.works = None;
        if !self.is_busy() {
            return;
        }
        let waited = self.alive.recv_timeout(self.patience);
        if waited == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            tyts_core::log!("the disk does not answer, and the last translations may not be saved");
        }
    }
}

fn work(file: &std::path::Path, line: &Receiver<Work>, tell: impl Fn(Option<Now>)) {
    let mut log = None;
    for work in line {
        // One that breaks must not take the next ones with it.
        let now = match work {
            Work::Log(work) => {
                let done = catch_unwind(AssertUnwindSafe(|| {
                    let log = log.get_or_insert_with(|| TranslationLog::load(file));
                    let done = work(log);
                    let list = log.list().to_vec();
                    let not_saved = log.is_unsaved();
                    (Now { list, not_saved }, done)
                }));
                match done {
                    Ok((now, done)) => {
                        if let Err(e) = &done {
                            tyts_core::log!("the translations were not saved: {:?}", e.kind());
                        }
                        Some(now)
                    }
                    Err(_) => {
                        broke();
                        // It is read again.
                        log = None;
                        None
                    }
                }
            }
            Work::Other(work) => {
                if catch_unwind(AssertUnwindSafe(work)).is_err() {
                    broke();
                }
                None
            }
        };
        tell(now);
    }
}

fn broke() {
    tyts_core::log!("the work with the disk broke");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    const WAIT: Duration = Duration::from_secs(20);

    fn disk() -> (TempDir, Disk, Receiver<Now>) {
        let dir = tempfile::tempdir().unwrap();
        let (tell, told) = channel();
        let disk = Disk::start(dir.path().join("translations.json"), move |now| {
            // Of the works that have nothing to do with the log these tests are told nothing.
            now.map(|now| tell.send(now));
        });
        (dir, disk, told)
    }

    fn add(disk: &Disk, text: &'static str) {
        disk.lend(move |log| log.add("en", "uk", text, "чапля"));
    }

    fn texts(list: &[Translated]) -> Vec<&str> {
        list.iter().map(|t| t.text.as_str()).collect()
    }

    fn written(dir: &TempDir) -> Vec<String> {
        let log = TranslationLog::load(&dir.path().join("translations.json"));
        log.list().iter().map(|t| t.text.clone()).collect()
    }

    #[test]
    fn a_slow_disk_holds_no_one_and_the_order_stays() {
        let (dir, disk, told) = disk();
        let (go, wait) = channel::<()>();
        disk.run(move || wait.recv().unwrap());
        add(&disk, "heron");
        disk.lend(TranslationLog::clear);
        add(&disk, "fog");
        add(&disk, "reed");
        // All of it is asked for, and none is done.
        assert!(told.try_recv().is_err());
        go.send(()).unwrap();
        let came: Vec<Now> = (0..4).map(|_| told.recv_timeout(WAIT).unwrap()).collect();
        let lists: Vec<Vec<&str>> = came.iter().map(|now| texts(&now.list)).collect();
        let wanted: [&[&str]; 4] = [&["heron"], &[], &["fog"], &["reed", "fog"]];
        assert_eq!(lists, wanted);
        assert_eq!(written(&dir), ["reed", "fog"]);
    }

    #[test]
    fn the_end_waits_until_all_is_written() {
        let (dir, disk, _told) = disk();
        disk.run(|| thread::sleep(Duration::from_millis(200)));
        add(&disk, "heron");
        drop(disk);
        assert_eq!(written(&dir), ["heron"]);
    }

    #[test]
    fn the_end_does_not_wait_for_ever() {
        let (_dir, mut disk, _told) = disk();
        let (_go, wait) = channel::<()>();
        disk.patience = Duration::from_millis(50);
        disk.run(move || {
            let _ = wait.recv();
        });
        let began = std::time::Instant::now();
        drop(disk);
        assert!(began.elapsed() < WRITING);
    }

    #[test]
    fn what_was_not_saved_is_told_and_what_breaks_costs_only_itself() {
        let (dir, disk, told) = disk();
        let file = dir.path().join("translations.json");
        // It can be neither read nor replaced.
        fs::create_dir(&file).unwrap();
        fs::write(file.join("x"), "").unwrap();
        add(&disk, "heron");
        let now = told.recv_timeout(WAIT).unwrap();
        assert!(now.not_saved);
        assert_eq!(texts(&now.list), ["heron"]);
        fs::remove_dir_all(&file).unwrap();
        disk.lend(|_| panic!("broken on purpose"));
        disk.run(|| panic!("broken on purpose"));
        add(&disk, "fog");
        let now = told.recv_timeout(WAIT).unwrap();
        assert!(!now.not_saved);
        assert_eq!(texts(&now.list)[0], "fog");
    }

    #[test]
    fn a_log_that_is_lent_comes_back_changed_and_the_later_works_wait_for_it() {
        let (dir, disk, told) = disk();
        add(&disk, "heron");
        let lent = disk.lend_out();
        add(&disk, "fog");
        assert_eq!(texts(&told.recv_timeout(WAIT).unwrap().list), ["heron"]);
        let count = lent.with(|mut log| {
            // The one asked for later is not at the file.
            assert_eq!(written(&dir), ["heron"]);
            log.add("en", "uk", "reed", "чапля").unwrap();
            let count = log.list().len();
            (log, count)
        });
        assert_eq!(count, Some(2));
        assert_eq!(told.recv_timeout(WAIT).unwrap().list.len(), 2);
        let last = told.recv_timeout(WAIT).unwrap();
        assert_eq!(texts(&last.list), ["fog", "reed", "heron"]);
        assert_eq!(written(&dir), ["fog", "reed", "heron"]);
    }

    #[test]
    fn a_log_that_never_comes_back_is_as_it_was() {
        let (dir, disk, told) = disk();
        add(&disk, "heron");
        drop(disk.lend_out());
        let lent = disk.lend_out();
        let broke = thread::spawn(move || lent.with(|_| -> (_, ()) { panic!("on purpose") }));
        assert!(broke.join().is_err());
        add(&disk, "fog");
        let came = [(); 4].map(|()| told.recv_timeout(WAIT).unwrap());
        assert_eq!(texts(&came[3].list), ["fog", "heron"]);
        assert_eq!(written(&dir), ["fog", "heron"]);
    }

    #[test]
    fn a_copy_is_of_its_moment() {
        let (_dir, disk, _told) = disk();
        add(&disk, "heron");
        let copy = disk.copy();
        add(&disk, "fog");
        assert_eq!(texts(copy.recv_timeout(WAIT).unwrap().list()), ["heron"]);
    }

    #[test]
    fn what_is_not_done_is_counted_and_hurried_it_is_not_waited_for() {
        let (_dir, mut disk, told) = disk();
        let (_go, wait) = channel::<()>();
        disk.read();
        add(&disk, "heron");
        assert_eq!((disk.is_busy(), disk.unsaved()), (true, 1));
        for _ in 0..2 {
            let now = told.recv_timeout(WAIT).unwrap();
            disk.told(Some(now));
        }
        assert_eq!((disk.is_busy(), disk.unsaved()), (false, 0));
        disk.run(move || {
            let _ = wait.recv();
        });
        add(&disk, "fog");
        assert_eq!((disk.is_busy(), disk.unsaved()), (true, 1));
        disk.hurry();
        let began = std::time::Instant::now();
        drop(disk);
        assert!(began.elapsed() < WRITING);
    }
}
