//! The person's own files on the page of the calls: they are read one at a time, and the read ones join the same line
//! to be transcribed as the calls.
//!
//! The names of the files are the person's: they are on the page and in no log, and nothing here can be printed.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use tyts_calls::{MediaError, Taken, take_file};
use tyts_platform::free_space;

use crate::jobs::Job;
use crate::{App, AppWindow, CallsWish, Page, later};

use super::Wish;

enum At {
    Waits,
    /// How much of it is read.
    Reads(f64),
    /// The person does not want it any more, but its reading has not ended yet.
    Stops,
    Failed(MediaError),
}

struct Line {
    number: u64,
    file: PathBuf,
    at: At,
    stop: Arc<AtomicBool>,
}

/// A file as the page shows it.
pub struct Row<'a> {
    pub number: u64,
    pub file: &'a Path,
    pub now: Now,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Now {
    Waits,
    Reads(f64),
    Failed(MediaError),
}

/// A file to be read, and how to stop that.
pub struct Next {
    pub number: u64,
    pub file: PathBuf,
    pub stop: Arc<AtomicBool>,
}

/// What came of a file, once its reading is over.
#[derive(Debug, PartialEq, Eq)]
pub enum Over {
    /// This call waits to be transcribed.
    Read(String),
    /// Read to the end as the person gave it up: the call is to go.
    Unwanted(String),
    Nothing,
}

#[derive(Default)]
pub struct Files {
    lines: Vec<Line>,
    last: u64,
}

impl Files {
    /// One that is here already is not taken twice; one that failed is tried again.
    pub fn add(&mut self, files: Vec<PathBuf>) {
        for file in files {
            self.lines
                .retain(|line| line.file != file || !matches!(line.at, At::Failed(_)));
            let wanted = |line: &Line| line.file == file && !matches!(line.at, At::Stops);
            if self.lines.iter().any(wanted) {
                continue;
            }
            self.last += 1;
            self.lines.push(Line {
                number: self.last,
                file,
                at: At::Waits,
                stop: Arc::default(),
            });
        }
    }

    /// The next one to be read, when none is.
    pub fn next(&mut self) -> Option<Next> {
        if self.is_reading() {
            return None;
        }
        let mut lines = self.lines.iter_mut();
        let line = lines.find(|line| matches!(line.at, At::Waits))?;
        line.at = At::Reads(0.0);
        Some(Next {
            number: line.number,
            file: line.file.clone(),
            stop: line.stop.clone(),
        })
    }

    pub fn progress(&mut self, number: u64, share: f64) {
        for line in &mut self.lines {
            if let (true, At::Reads(now)) = (line.number == number, &mut line.at) {
                *now = share;
            }
        }
    }

    pub fn over(&mut self, number: u64, taken: Result<Taken, MediaError>) -> Over {
        let Some(i) = self.lines.iter().position(|line| line.number == number) else {
            return Over::Nothing;
        };
        let stopped = matches!(self.lines[i].at, At::Stops);
        match taken {
            Err(why) if !stopped && why != MediaError::Cancelled => {
                self.lines[i].at = At::Failed(why);
                Over::Nothing
            }
            taken => {
                self.lines.remove(i);
                match taken {
                    Ok(Taken { id, .. }) if stopped => Over::Unwanted(id),
                    Ok(Taken { id, .. }) => Over::Read(id),
                    Err(_) => Over::Nothing,
                }
            }
        }
    }

    /// "Cancel" at a file, or the person has seen why it is not read.
    pub fn cancel(&mut self, number: u64) {
        self.lines.retain_mut(|line| {
            line.number != number || {
                line.stop.store(true, Ordering::SeqCst);
                let reads = matches!(line.at, At::Reads(_) | At::Stops);
                line.at = At::Stops;
                reads
            }
        });
    }

    /// Tyts is asked to quit: nothing of what is not read to the end stays.
    pub fn leave(&mut self) {
        let unread = |line: &&Line| !matches!(line.at, At::Failed(_));
        let numbers: Vec<_> = self.lines.iter().filter(unread).map(|l| l.number).collect();
        for number in numbers {
            self.cancel(number);
        }
    }

    /// Something of a file is on the disk that may have to go yet.
    pub fn is_reading(&self) -> bool {
        let mut lines = self.lines.iter();
        lines.any(|line| matches!(line.at, At::Reads(_) | At::Stops))
    }

    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        self.lines.iter().filter_map(|line| {
            let now = match line.at {
                At::Waits => Now::Waits,
                At::Reads(share) => Now::Reads(share),
                At::Failed(why) => Now::Failed(why),
                At::Stops => return None,
            };
            Some(Row {
                number: line.number,
                file: &line.file,
                now,
            })
        })
    }
}

/// The phrase for why a file is not read.
pub fn why_not_read(why: MediaError) -> &'static str {
    match why {
        MediaError::NoSound => "files.noSound",
        MediaError::Unknown => "files.unknown",
        MediaError::NoDecoder => "files.noDecoder",
        MediaError::Disk(io::ErrorKind::StorageFull) => "files.noSpace",
        // The last two are no errors to the person.
        MediaError::Disk(_) | MediaError::Broken { .. } | MediaError::Cancelled => "files.notRead",
    }
}

pub fn percent(share: f64) -> u32 {
    (share.clamp(0.0, 1.0) * 100.0) as u32
}

impl App {
    /// Files dropped on the window, or picked.
    pub fn take_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() || !self.may_begin() {
            return;
        }
        self.calls.page.files.add(files);
        self.read_next();
        if self.calls.page.is_deep() {
            // They are seen in the list.
            let (what, text) = (CallsWish::Back, String::new());
            let number = 0;
            self.calls_asked(Wish { what, number, text });
        }
        self.open_calls();
    }

    fn open_calls(&mut self) {
        if let Some(ui) = &self.window {
            ui.invoke_go(Page::Calls);
        }
        self.show_calls();
    }

    /// The system's window for files. Every kind is offered: of one that is not read, Tyts says so.
    pub fn pick_files(&mut self) {
        let page = &mut self.calls.page;
        let Some(ui) = self.window.as_ref().filter(|_| page.picking.is_none()) else {
            return;
        };
        let turn = page.turn();
        page.picking = Some(turn);
        ask_for_files(ui, move |files| {
            later(move |app| {
                let picking = &mut app.calls.page.picking;
                if picking.take_if(|asked| *asked == turn).is_some() {
                    app.take_files(files);
                }
            });
        });
    }

    /// Reads the next file, if none is being read.
    pub fn read_next(&mut self) {
        // What is on the disk is still being put in order: what is half read would be cleared away.
        if !self.calling.caller.is_ready() {
            return;
        }
        let Some(Next { number, file, stop }) = self.calls.page.files.next() else {
            return;
        };
        let (calls, folder) = (Arc::clone(&self.calls.calls), self.calling.folder.clone());
        let job: Job = Box::new(move || {
            let mut told = 0;
            let go_on = |share| {
                let now = percent(share);
                if now != told {
                    told = now;
                    later(move |app| app.file_goes_on(number, share));
                }
                !stop.load(Ordering::SeqCst)
            };
            let title = file.file_stem().unwrap_or_default().to_string_lossy();
            let free = || free_space(&folder);
            let taken = catch_unwind(AssertUnwindSafe(|| {
                take_file(&calls, &file, &title, free, go_on)
            }));
            let taken = taken.unwrap_or(Err(MediaError::Unknown));
            Box::new(move |app| app.file_over(number, taken))
        });
        self.aside(job);
    }

    fn file_goes_on(&mut self, number: u64, share: f64) {
        self.calls.page.files.progress(number, share);
        self.show_recorded();
    }

    fn file_over(&mut self, number: u64, taken: Result<Taken, MediaError>) {
        match &taken {
            Ok(Taken { broken: false, .. }) | Err(MediaError::Cancelled) => {}
            Ok(_) => tyts_core::log!("a file breaks off, and what came before is read"),
            Err(why) => tyts_core::log!("a file is not read: {why}"),
        }
        match self.calls.page.files.over(number, taken) {
            Over::Read(id) => self.again_call(&id),
            Over::Unwanted(id) => {
                self.calls.page.deletes(&id);
                self.delete_call(&id);
            }
            Over::Nothing => {}
        }
        self.read_next();
        self.show_calls();
        self.quit_when_written();
    }
}

/// As `general::pick`.
fn ask_for_files(ui: &AppWindow, done: impl FnOnce(Vec<PathBuf>) + 'static) {
    let dialog = rfd::AsyncFileDialog::new();
    let window = ui.window();
    let Some(dialog) = window.with_winit_window(|w| dialog.set_parent(w)) else {
        return done(vec![]);
    };
    let opened = slint::spawn_local(async move {
        let files = dialog.pick_files().await.unwrap_or_default();
        done(files.iter().map(|file| file.path().to_owned()).collect());
    });
    // Only without a loop, and then Tyts ends.
    drop(opened);
}
