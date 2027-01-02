//! The long work with the disk: on a thread of its own, one at a time.
//!
//! While the person's files are replaced, or read for the first time, nobody else writes them: what
//! would waits in a line, and is done after, in its order. Tyts ends only when the work has.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::thread;
use std::time::{Duration, Instant};

use slint::TimerMode;
use tyts_core::TranslationLog;

use crate::dictation::{Phase, Trouble, keep, keep_and_type};
use crate::disk::LAST_TRY;
use crate::window::Asked;
use crate::{App, LEAVING, Page, SaidIn, later, own_field, type_out};

/// What is done with what came of a job, on the main thread.
pub type Answer = Box<dyn FnOnce(&mut App) + Send>;
pub type Job = Box<dyn FnOnce() -> Answer + Send>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Going {
    Backup,
    Restore,
    Reset,
    Report,
    /// What could not be written is tried again.
    Again,
}

enum Waits {
    /// `typed`: into the program too. Otherwise only the log wants it: Tyts was asked to quit.
    Phrase {
        text: String,
        heard: String,
        typed: bool,
        said_in: Option<SaidIn>,
    },
    Change(Box<dyn FnOnce(&mut App)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Quits {
    No,
    /// As soon as nothing is being written.
    Waits,
    /// The same, but it takes too long: the person knows what is lost if they ask once more.
    Told,
    /// They have asked once more: when the last try is over, whatever comes of it.
    Last,
    Now,
}

pub struct Jobs {
    run: Box<dyn Fn(Job)>,
    pub going: Option<Going>,
    /// The person's files are the job's alone.
    holds: bool,
    line: VecDeque<Waits>,
    pub quits: Quits,
    /// When the person agreed to quit: nothing is typed since, and nobody waits twice for what was.
    pub agreed: Option<Instant>,
    /// What could not be written is to be tried once more before the person is told, or Tyts ends.
    tries: bool,
    /// Where the phrase was said that is being recognized.
    pub said_in: Option<SaidIn>,
}

/// On a thread of its own.
pub fn run(job: Job) {
    thread::spawn(move || later(job()));
}

impl Jobs {
    pub fn new(run: impl Fn(Job) + 'static) -> Jobs {
        Jobs {
            run: Box::new(run),
            going: None,
            holds: false,
            line: VecDeque::new(),
            quits: Quits::No,
            agreed: None,
            tries: false,
            said_in: None,
        }
    }

    pub fn holds(&self) -> bool {
        self.holds
    }

    /// What is left of the time Tyts, asked to quit, waits: once for everything. A last try has a moment.
    pub fn time_left(&self) -> Duration {
        let had = self.agreed.map_or(Duration::ZERO, |at| at.elapsed());
        LEAVING.saturating_sub(had).max(LAST_TRY)
    }
}

impl App {
    /// `done` gets what `work` gave; None when it broke. `holds`: see `when_free`.
    pub fn start_job<T: Send + 'static>(
        &mut self,
        going: Going,
        holds: bool,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut App, Option<T>) + Send + 'static,
    ) {
        self.jobs.going = Some(going);
        self.jobs.holds = holds;
        let job: Job = Box::new(move || {
            let came = catch_unwind(AssertUnwindSafe(work))
                .inspect_err(|_| tyts_core::log!("the work with the disk broke: {going:?}"))
                .ok();
            Box::new(move |app| {
                app.jobs.going = None;
                app.jobs.holds = false;
                done(app, came);
                app.job_over();
            })
        });
        (self.jobs.run)(job);
    }

    /// Work that holds nothing of the person's files and may go on beside any other.
    pub fn aside(&self, job: Job) {
        (self.jobs.run)(job);
    }

    /// Does what writes the settings, the phrases or what was learned: now, or when these files are
    /// free again. The translations have a line of their own: see `Disk`.
    pub fn when_free(&mut self, change: impl FnOnce(&mut App) + 'static) {
        if self.jobs.holds {
            self.jobs.line.push_back(Waits::Change(Box::new(change)));
        } else {
            change(self);
        }
    }

    /// The log first, then the program in front.
    pub fn keep_phrase(&mut self, text: String, heard: String, typed: bool) {
        let said_in = self.jobs.said_in.take();
        if self.jobs.holds {
            return self.jobs.line.push_back(Waits::Phrase {
                text,
                heard,
                typed,
                said_in,
            });
        }
        if !typed {
            return self.only_keep(text, heard);
        }
        let worker = &self.worker;
        let place = own_field(&self.window, &self.translation);
        let paste = |text: String| type_out(worker, place, text);
        if !keep_and_type(&mut self.phrases.log, text, heard, paste) {
            self.state.dictation.not_kept();
        }
    }

    fn only_keep(&mut self, text: String, heard: String) {
        if !keep(&mut self.phrases.log, text, heard) {
            tyts_core::log!("{:?}", Trouble::NotKept);
        }
    }

    /// A phrase that had to wait: the person may be in another program by now, and it is not for that one.
    fn keep_waited(&mut self, text: String, heard: String, said_in: Option<SaidIn>) {
        let worker = &self.worker;
        let knows = said_in.is_some();
        let paste = |text: String| {
            if let Some(place) = said_in {
                place.type_out(worker, &text);
            }
        };
        if !keep_and_type(&mut self.phrases.log, text, heard, paste) {
            self.state.dictation.not_kept();
        }
        if !knows {
            let does = self.state.dictation.typed(false);
            self.perform(does);
        }
    }

    fn job_over(&mut self) {
        while !self.jobs.holds
            && let Some(next) = self.jobs.line.pop_front()
        {
            match next {
                Waits::Phrase {
                    text,
                    heard,
                    typed: true,
                    said_in,
                } => self.keep_waited(text, heard, said_in),
                Waits::Phrase { text, heard, .. } => self.only_keep(text, heard),
                Waits::Change(change) => change(self),
            }
        }
        self.update();
        self.quit_when_written();
    }

    /// After every answer of the disk, and when a phrase is over.
    pub fn quit_when_written(&mut self) {
        if self.jobs.quits == Quits::Last {
            if self.jobs.going.is_none() && !self.write_again() {
                self.leave();
            }
            return;
        }
        let asked = matches!(self.jobs.quits, Quits::Waits | Quits::Told);
        // One work may begin another.
        if !asked || self.state.dictation.leaving() || self.is_writing() {
            return;
        }
        if self.write_again() {
            return;
        }
        if self.unsaved() == 0 {
            self.leave();
        } else if self.jobs.quits == Quits::Waits {
            self.tell_quit_loses();
        } else {
            // Nothing is on its way any more: the person may work on.
            self.update();
        }
    }

    /// The person has agreed to quit, and Tyts ends as soon as it can: nothing begins that would be
    /// typed or put into a program. Told what is lost, they may still go on: see `stay`.
    pub fn quits_now(&self) -> bool {
        self.state.dictation.leaving()
            || self.calling.caller.waits_to_quit()
            || match self.jobs.quits {
                // The recording is over, and `ask_quit` is about to be called.
                Quits::No => self.jobs.agreed.is_some(),
                Quits::Told => self.is_writing(),
                Quits::Waits | Quits::Last | Quits::Now => true,
            }
    }

    pub fn quit_no_more(&mut self) {
        self.general.updates.stay();
        self.jobs.quits = Quits::No;
        self.jobs.agreed = None;
        self.update();
    }

    /// A phrase being recognized is to be written too.
    fn is_writing(&self) -> bool {
        // The disk's own line keeps no window open: see `ask_quit`.
        self.disk_works() || self.disk.is_busy() || self.state.dictation.recognizes()
    }

    fn disk_works(&self) -> bool {
        self.jobs.going.is_some() || self.calls.page.is_busy()
    }

    /// The disk has done something of what it was asked for.
    pub fn disk_told(&mut self) {
        while let Ok(now) = self.told.try_recv() {
            self.disk.told(now);
        }
        self.show();
        self.quit_when_written();
    }

    /// The person asks Tyts to quit, by its icon or in another way. A call that is recorded is asked
    /// about first, and this is called again when it is saved. Then Tyts ends when nothing is being
    /// written any more; until then its icon stays, to ask again.
    pub fn ask_quit(&mut self) {
        if self.state.dictation.leaving() || self.call_keeps_open() {
            return;
        }
        match self.jobs.quits {
            Quits::No => self.type_no_more(),
            Quits::Waits | Quits::Last | Quits::Now => return,
            Quits::Told => {
                // It has had its time.
                self.disk.hurry();
                self.jobs.tries = true;
                // The translations are tried once more as Tyts ends.
                tyts_core::log!("not saved yet, as Tyts ends: {}", self.unsaved());
                if !self.write_again() {
                    return self.leave();
                }
                self.jobs.quits = Quits::Last;
                self.wait_to_leave();
                return self.update();
            }
        }
        self.finish_calls();
        // The card closes: its width and what it was last about are written too.
        self.stop_translating();
        self.jobs.tries = true;
        self.write_again();
        let writes = self.is_writing();
        if !writes && self.unsaved() == 0 {
            return self.leave();
        }
        self.jobs.quits = Quits::Waits;
        self.jobs.agreed.get_or_insert_with(Instant::now);
        if self.state.dictation.phase() != Phase::Working {
            let does = self.state.dictation.give_up();
            self.perform(does);
        }
        // An edit of a call may wait for the page to be read again.
        if !writes && self.calls.page.unsaved() == 0 {
            return self.tell_quit_loses();
        }
        self.wait_to_leave();
        let recognizes = self.state.dictation.recognizes();
        if self.window.is_some() && recognizes && !self.disk_works() && self.unsaved() == 1 {
            // Nothing but the phrase is waited for: the icon alone stays.
            return self.asked(Asked::Closed);
        }
        self.update();
    }

    fn wait_to_leave(&self) {
        let left = self.jobs.time_left();
        self.leaving
            .start(TimerMode::SingleShot, left, || later(App::waited));
    }

    /// The phrases said so far go into the log alone, even if the person changes their mind: by the
    /// time the disk answers they may be in another program.
    pub fn type_no_more(&mut self) {
        self.state.dictation.only_keep();
        let mut waited = false;
        for waits in &mut self.jobs.line {
            if let Waits::Phrase { typed, .. } = waits {
                waited |= std::mem::take(typed);
            }
        }
        if waited {
            // It is over for the person: nothing is on its way to them.
            let does = self.state.dictation.typed(true);
            self.perform(does);
        }
    }

    /// Asked to quit and told what is lost, the person goes on with their work instead.
    pub fn stay(&mut self) {
        if self.jobs.quits == Quits::Told && !self.is_writing() {
            self.quit_no_more();
        }
    }

    /// What could not be written may be by now: the disk is not full any more. True: it is being tried, on
    /// a thread of its own, once for each time `tries` is set. After another work, if one goes on.
    fn write_again(&mut self) -> bool {
        if self.jobs.going.is_some() || !std::mem::take(&mut self.jobs.tries) {
            return false;
        }
        if self.disk.now.not_saved {
            self.disk.lend(TranslationLog::write_back);
        }
        if self.files_unsaved() == self.disk.unsaved() {
            return false;
        }
        let mut here = self.kept().here();
        self.start_job(
            Going::Again,
            true,
            move || {
                here.write_again();
                here
            },
            |app, here| {
                if let Some(here) = here {
                    app.kept().put(here);
                }
            },
        );
        true
    }

    /// How many of the person's files are not on the disk as they are here; of the translations, each.
    fn files_unsaved(&self) -> usize {
        let unsaved = [
            // Not to be written at all, it is not waited for.
            self.state.save_failed && self.state.file().is_some(),
            self.layouts.save_failed,
            self.phrases.is_unsaved(),
        ];
        unsaved.into_iter().filter(|unsaved| *unsaved).count() + self.disk.unsaved()
    }

    /// How much would be lost if Tyts ended now.
    pub fn unsaved(&self) -> usize {
        let kept = self.files_unsaved() + self.calls.page.unsaved();
        // Empty while the files are free.
        let line = self.jobs.line.len();
        kept + line + usize::from(self.state.dictation.recognizes())
    }

    /// The disk has not answered for as long as Tyts waits.
    pub fn disk_waited(&mut self) {
        if self.jobs.quits == Quits::Last {
            return self.leave();
        }
        if self.jobs.quits != Quits::Waits {
            return;
        }
        if self.unsaved() == 0 {
            tyts_core::log!("the work with the disk is not over, and Tyts ends");
            self.disk.hurry();
            return self.leave();
        }
        self.tell_quit_loses();
    }

    fn show_page(&self, page: Page) {
        if let Some(ui) = &self.window {
            ui.set_page(page);
        }
    }

    fn tell_quit_loses(&mut self) {
        self.jobs.quits = Quits::Told;
        self.open_window();
        if self.phrases.is_unsaved() || self.state.dictation.recognizes() {
            // They can be copied there.
            self.show_page(Page::Dictation);
        } else if self.calls.page.unsaved() > 0 {
            self.show_page(Page::Calls);
        }
        self.update();
    }

    /// At once: see `ask_quit`.
    pub fn quit(&mut self) {
        self.jobs.quits = Quits::Now;
        let _ = slint::quit_event_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use slint::ComponentHandle;
    use slint::platform::Key;
    use tempfile::TempDir;
    use tyts_core::{PhraseLog, Settings, Theme, TranslationLog};
    use tyts_layout::Told;
    use tyts_platform::AtLogin;

    use crate::calls::play::no_player;
    use crate::dictation::{Do, Phase};
    use crate::disk::WRITING;
    use crate::general::tests::{ask_reset, ask_restore, has_told};
    use crate::keys::{Action, Heard, Hearing, Keys};
    use crate::login::Want;
    use crate::login::tests::{by_hand, says};
    use crate::translate::Does;
    use crate::tray::Pick;
    use crate::window::{KEYBOARD, draw_to_memory, press};
    use crate::{CallWish, GeneralView, GeneralWish, LayoutWish, TranslateWish, callpanel, worker};

    const WAIT: Duration = Duration::from_secs(20);

    #[test]
    fn switching_off_checks_survives_a_restart_and_manual_checks_do_not_overlap() {
        let mut tyts = Tyts::new();
        tyts.app
            .general_asked(GeneralWish::AutoUpdates, String::new());
        let settings = Settings::load(&tyts.dir.path().join("settings.json")).0;
        assert!(!settings.auto_updates);
        tyts.app.check_updates(true);
        assert!(tyts.jobs.borrow().is_empty());
        for _ in 0..2 {
            tyts.app
                .general_asked(GeneralWish::CheckUpdates, String::new());
        }
        assert_eq!(tyts.jobs.borrow().len(), 1);
    }

    #[test]
    fn an_update_must_not_interrupt_a_phrase_or_unsaved_settings() {
        let mut tyts = Tyts::new();
        tyts.settle();
        assert!(tyts.app.can_restart());
        tyts.app.state.save_failed = true;
        assert!(!tyts.app.can_restart());
        crate::updates::tests::ready(&mut tyts.app.general.updates);
        tyts.app.install_update();
        assert_eq!(tyts.app.jobs.quits, Quits::No);
        tyts.app.state.save_failed = false;
        tyts.app.state.dictation.pressed(1);
        assert!(!tyts.app.can_restart());
        tyts.app.install_update();
        assert_eq!(tyts.app.jobs.quits, Quits::No);
        assert!(tyts.app.pending_update().is_none());
    }

    #[test]
    fn only_an_agreed_restart_hands_the_package_to_the_installer() {
        let mut tyts = Tyts::new();
        tyts.settle();
        crate::updates::tests::ready(&mut tyts.app.general.updates);
        tyts.app.install_update();
        tyts.settle();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert!(tyts.app.pending_update().is_some());
        assert!(tyts.app.pending_update().is_none());
    }

    /// A whole Tyts but for the hook, the tray and the microphone; the test does its jobs.
    struct Tyts {
        /// Before the app: one that is not done gives back what it was lent.
        jobs: Rc<RefCell<VecDeque<Job>>>,
        app: App,
        typed: Arc<Mutex<Vec<String>>>,
        dir: TempDir,
    }

    impl Tyts {
        fn new() -> Tyts {
            Tyts::at(tempfile::tempdir().unwrap())
        }

        fn at(dir: TempDir) -> Tyts {
            let folder = dir.path().to_owned();
            Tyts::made(dir, Some(folder))
        }

        /// `folder`: that the system names for the files.
        fn made(dir: TempDir, folder: Option<PathBuf>) -> Tyts {
            let jobs = Rc::<RefCell<VecDeque<Job>>>::default();
            let (line, (worker, typed)) = (jobs.clone(), worker::silent());
            let keys = Keys::new(std::sync::mpsc::channel().0);
            let run = move |job| line.borrow_mut().push_back(job);
            let calls = Some(dir.path().join("calls"));
            let app = App::new(folder, calls, worker, keys, None, no_player, run);
            Tyts {
                app,
                jobs,
                typed,
                dir,
            }
        }

        /// The work with the disk, up to its answer.
        fn work(&self) -> Answer {
            let job = self.jobs.borrow_mut().pop_front().expect("no job");
            job()
        }

        fn finish(&mut self) {
            while !self.jobs.borrow().is_empty() {
                assert_ne!(self.app.jobs.quits, Quits::Now, "Tyts is no more");
                let answer = self.work();
                answer(&mut self.app);
                self.settle();
            }
        }

        /// The disk does what it was asked for, unless it waits for a job.
        fn settle(&mut self) {
            let by = Instant::now() + WAIT;
            while Instant::now() < by {
                self.app.disk_told();
                if !self.app.disk.is_busy() || !self.jobs.borrow().is_empty() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the disk does not answer");
        }

        fn agree(&mut self) {
            self.app.general_asked(GeneralWish::Agree, String::new());
        }

        fn reset(&mut self) {
            ask_reset(&mut self.app.general);
            self.agree();
        }

        fn restore(&mut self) {
            ask_restore(&mut self.app.general);
            self.agree();
        }

        /// As when a phrase was just recognized.
        fn dictate(&mut self, text: &str) {
            let window = worker::Target::Made("fog");
            self.app.jobs.said_in = Some(SaidIn::Program(window));
            let (text, heard) = (text.to_owned(), text.to_owned());
            self.app.perform(vec![Do::Type { text, heard }]);
        }

        /// The same from its beginning.
        fn dictate_in(&mut self, text: &str, place: Option<SaidIn>) {
            let dictation = &mut self.app.state.dictation;
            dictation.pressed(1);
            dictation.opened(Instant::now());
            dictation.finish();
            self.app.jobs.said_in = place;
            let does = (self.app.state.dictation).recognized(text.to_owned(), text.to_owned());
            assert!(matches!(does[..], [Do::Type { .. }]));
            self.app.perform(does);
        }

        /// As when Tyts was ending.
        fn keep(&mut self, text: &str) {
            let (text, heard) = (text.to_owned(), text.to_owned());
            self.app.perform(vec![Do::Keep { text, heard }]);
        }

        fn translate(&mut self, text: &str) {
            // As the card has it done.
            self.app.translate(vec![Does::Keep {
                from: "en".into(),
                to: "uk".into(),
                text: text.into(),
                translation: "чапля".into(),
            }]);
            self.settle();
        }

        fn file(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn phrases(&self) -> Vec<String> {
            let log = PhraseLog::load(&self.file("dictation.json"));
            log.list().iter().map(|p| p.text.clone()).collect()
        }

        fn translations(&self) -> Vec<String> {
            let log = TranslationLog::load(&self.file("translations.json"));
            log.list().iter().map(|t| t.text.clone()).collect()
        }

        fn settings(&self) -> Settings {
            Settings::load(&self.file("settings.json")).0
        }

        /// The worker types on its own thread.
        fn typed(&self, texts: &[&str]) {
            let by = Instant::now() + WAIT;
            while Instant::now() < by {
                if *self.typed.lock().unwrap() == texts {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!(
                "not typed: {} of {}",
                self.typed.lock().unwrap().len(),
                texts.len()
            );
        }
    }

    impl Tyts {
        /// The worker does it all in its order.
        fn typed_nothing(&self) {
            self.app.worker.paste("the end".into());
            self.typed(&["the end"]);
        }
    }

    /// The hook is not there, and nothing is saved yet: a person would be shown the window.
    #[test]
    fn started_at_login_tyts_opens_no_window_but_when_nothing_else_leads_to_it() {
        let mut app = Tyts::new().app;
        assert!(app.state.first_run);
        assert_ne!(app.keys.hearing(), Hearing::Works);
        app.state.problem = Some(crate::state::Problem::Unreadable);
        assert!(app.opens_window(false, true));
        assert!(!app.opens_window(true, true));
        assert!(app.opens_window(false, false));
        assert!(app.opens_window(true, false));
    }

    #[test]
    fn the_login_is_looked_at_with_the_window_and_after_a_press() {
        draw_to_memory();
        let mut tyts = Tyts::new();
        let (login, asked) = by_hand();
        tyts.app.general.login = login;
        tyts.app.open_window();
        assert_eq!(asked.take(), [(1, Want::Look)]);
        tyts.app.login_told(1, says(Some(AtLogin::Off)));
        let page = |tyts: &Tyts| {
            let ui = tyts.app.window.as_ref().unwrap();
            ui.global::<GeneralView>().get_at_login()
        };
        assert!(!page(&tyts));
        let press = Asked::General(GeneralWish::AtLogin, String::new());
        tyts.app.asked(press.clone());
        assert_eq!(asked.take(), [(2, Want::Turn(true))]);
        tyts.app.login_told(2, says(Some(AtLogin::On)));
        assert!(page(&tyts));
        // The person comes back to the window from somewhere else.
        tyts.app.open_window();
        assert_eq!(asked.take(), [(3, Want::Look)]);
        tyts.app.login_told(3, says(Some(AtLogin::Off)));
        assert!(!page(&tyts));
    }

    #[test]
    fn translations_are_kept_when_a_reset_came_first() {
        let mut tyts = Tyts::new();
        tyts.reset();
        tyts.finish();
        tyts.translate("heron");
        assert_eq!(tyts.translations(), ["heron"]);
        let mut again = Tyts::at(tyts.dir);
        again.app.disk.read();
        again.settle();
        assert_eq!(again.app.disk.now.list.len(), 1);
    }

    #[test]
    fn translations_are_kept_when_a_restoring_came_first() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.finish();
        tyts.translate("fog");
        assert_eq!(tyts.translations(), ["fog", "heron"]);
        assert_eq!(tyts.app.disk.now.list.len(), 2);
    }

    #[test]
    fn what_comes_while_the_files_are_replaced_is_done_on_top_of_the_new() {
        let mut tyts = Tyts::new();
        tyts.dictate("before");
        tyts.typed(&["before "]);
        let at = tyts.app.phrases.list()[0].at;
        tyts.restore();
        assert_eq!(tyts.app.jobs.going, Some(Going::Restore));

        tyts.dictate("the reeds bend");
        tyts.translate("fog");
        tyts.app.asked(Asked::Theme(Theme::Dark));
        tyts.app.asked(Asked::Fix(at, "after".into()));
        let kept = Told::Kept("jwt".into());
        tyts.app.when_free(move |app| app.learn(&kept));
        // Nothing is on the disk or in the program, but nor is it lost.
        assert_eq!(tyts.phrases(), ["before"]);
        assert!(!tyts.file("translations.json").exists());
        assert!(!tyts.file("settings.json").exists());
        assert_eq!(tyts.typed.lock().unwrap().len(), 1);
        // The list on the screen is as it was.
        assert_eq!(tyts.app.phrases.list().len(), 1);

        let answer = tyts.work();
        assert_eq!(tyts.settings().dictate_key, "F9");
        assert_eq!(tyts.phrases().len(), 3);
        answer(&mut tyts.app);
        tyts.settle();
        assert_eq!(tyts.app.jobs.going, None);
        tyts.typed(&["before ", "into fog: the reeds bend "]);
        let mut phrases = tyts.phrases();
        assert_eq!(phrases.remove(0), "the reeds bend");
        phrases.sort();
        assert_eq!(phrases, ["after", "the fog lifts", "the heron waits"]);
        assert_eq!(tyts.translations(), ["fog", "heron"]);
        let settings = tyts.settings();
        assert_eq!(settings.dictate_key, "F9");
        assert_eq!(settings.theme, Theme::Dark);
        assert!(settings.keep_words.contains(&"jwt".into()));
        assert_eq!(tyts.app.state.settings, settings);
    }

    #[test]
    fn the_card_the_layouts_and_the_consent_wait_for_the_files() {
        draw_to_memory();
        let mut tyts = Tyts::new();
        tyts.app.state.change(|s| s.auto_fix = true);
        let before = tyts.settings();
        tyts.restore();
        tyts.translate("fog");
        tyts.app.keep_card_width(777);
        let wish = |wish, about: &str| Asked::Layout(wish, about.into());
        tyts.app.asked(wish(LayoutWish::Learn, ""));
        tyts.app.asked(wish(LayoutWish::Keep, "heronry"));
        // The first call, by its key and the panel. There is no queue here, so nothing is recorded.
        let now = Instant::now();
        let caller = &mut tyts.app.calling.caller;
        caller.key(now);
        caller.programs(1, &[], now);
        let yes = callpanel::Asked::Wish(CallWish::Record);
        tyts.app.call_asked(yes);
        // The call itself does not wait.
        assert!(tyts.app.calling.caller.busy());
        assert_eq!(tyts.settings(), before);
        assert!(!tyts.file("translations.json").exists());
        // The translation is in the disk's own line.
        assert_eq!(tyts.app.jobs.line.len(), 4);
        assert_eq!(tyts.app.unsaved(), 5);

        tyts.finish();
        assert_eq!(tyts.translations(), ["fog", "heron"]);
        let settings = tyts.settings();
        assert_eq!(settings, tyts.app.state.settings);
        assert_eq!(settings.dictate_key, "F9", "what was restored stays");
        assert_eq!(settings.card_width, 777);
        assert!(settings.call_consent_seen);
        assert!(settings.keep_words.contains(&"heronry".into()));
        assert_eq!(settings.learn, !Settings::default().learn);
    }

    #[test]
    fn what_was_learned_is_saved_after_the_files_are_replaced() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.app
            .asked(Asked::Layout(LayoutWish::ForgetAll, String::new()));
        assert!(!tyts.file("learning.json").exists());
        assert_eq!(tyts.app.unsaved(), 1);
        tyts.finish();
        assert!(tyts.file("learning.json").exists());
        assert!(!tyts.app.layouts.save_failed);
    }

    #[test]
    fn the_translations_are_deleted_only_when_the_files_are_free() {
        let mut tyts = Tyts::new();
        tyts.translate("fog");
        tyts.restore();
        let all = |wish| Asked::Translate(wish, String::new());
        tyts.app.asked(all(TranslateWish::ForgetAll));
        // This one writes nothing, and does not wait.
        tyts.app.asked(all(TranslateWish::Stop));
        assert_eq!(tyts.app.unsaved(), 1);
        assert_eq!(tyts.translations(), ["fog"]);
        tyts.finish();
        assert!(tyts.translations().is_empty());
    }

    #[test]
    fn the_end_waits_for_a_translation_of_the_card() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.translate("fog");
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        assert!(!tyts.file("translations.json").exists());
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.translations(), ["fog", "heron"]);
    }

    /// With no work but the disk's own.
    #[test]
    fn the_end_waits_for_the_line_of_the_disk_and_no_longer_than_for_the_rest() {
        draw_to_memory();
        let stuck = |tyts: &Tyts| {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            tyts.app.disk.run(move || {
                let _ = wait.recv();
            });
            tyts.app
                .disk
                .lend(|log| log.add("en", "uk", "fog", "туман"));
            go
        };
        let mut tyts = Tyts::new();
        let go = stuck(&tyts);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        go.send(()).unwrap();
        tyts.settle();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.translations(), ["fog"]);

        let mut tyts = Tyts::new();
        let _go = stuck(&tyts);
        tyts.app.picked(Pick::Quit);
        tyts.app.waited();
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        assert_eq!(tyts.app.unsaved(), 1);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        // The ten seconds are over: there are no others.
        let began = Instant::now();
        drop(tyts);
        assert!(began.elapsed() < WRITING);

        // The first try failed at once, and it is the last one that hangs.
        let (wait, file) = FULL[3];
        let mut tyts = full(wait, file);
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        assert!(!tyts.app.disk.is_busy());
        tyts.app.picked(Pick::Quit);
        let _go = stuck(&tyts);
        let began = Instant::now();
        drop(tyts);
        assert!(began.elapsed() < WRITING);
    }

    #[test]
    fn no_dictation_begins_by_the_settings_that_go() {
        let mut tyts = Tyts::new();
        tyts.reset();
        tyts.app.heard(Heard::Pressed(Action::Dictate, 1));
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Idle);
        assert!(tyts.app.jobs.line.is_empty());
    }

    #[test]
    fn a_job_that_breaks_changes_nothing_and_lets_the_rest_go_on() {
        let mut tyts = Tyts::new();
        tyts.app.start_job(
            Going::Restore,
            true,
            || panic!("a broken disk"),
            |_, came: Option<()>| assert!(came.is_none()),
        );
        tyts.dictate("the reeds bend");
        tyts.finish();
        assert_eq!(tyts.phrases(), ["the reeds bend"]);
        tyts.typed(&["into fog: the reeds bend "]);
        assert_eq!(tyts.app.jobs.going, None);
    }

    #[test]
    fn a_closed_window_stops_no_replacing_and_no_second_begins() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.app.asked(Asked::Closed);
        // Nothing else begins, whatever is asked.
        tyts.reset();
        assert_eq!(tyts.jobs.borrow().len(), 1);
        tyts.finish();
        assert_eq!(tyts.settings().dictate_key, "F9");
        assert_eq!(tyts.app.state.settings.dictate_key, "F9");
        assert!(has_told(&tyts.app.general), "for when it is opened again");
    }

    #[test]
    fn a_backup_is_of_that_moment_and_the_rest_waits_only_for_the_reading() {
        let mut tyts = Tyts::new();
        tyts.translate("heron");
        let mut tyts = Tyts::at(tyts.dir);
        tyts.dictate("before");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("copy.json");
        fs::write(out.path().join("copy.json.new"), "theirs").unwrap();
        tyts.app.save_backup(file.clone());
        // Written after the reading, in the disk's own line; the backup was begun before it.
        tyts.translate("fog");
        while tyts.app.disk.is_busy() {
            thread::sleep(Duration::from_millis(10));
            tyts.app.disk_told();
        }
        assert_eq!(tyts.translations(), ["fog", "heron"]);
        assert_eq!(tyts.app.jobs.going, Some(Going::Backup));
        assert!(!tyts.app.jobs.holds());
        tyts.dictate("after");
        assert_eq!(tyts.phrases(), ["after", "before"]);
        assert!(!file.exists());
        tyts.finish();
        let backup = fs::read_to_string(&file).unwrap();
        assert!(backup.contains("before") && !backup.contains("after"));
        assert!(backup.contains("heron") && !backup.contains("fog"));
        let theirs = fs::read(out.path().join("copy.json.new")).unwrap();
        assert_eq!(theirs, b"theirs");
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_end_waits_for_the_disk_and_for_what_waits_for_it() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.app.asked(Asked::Theme(Theme::Dark));
        tyts.app.picked(Pick::Quit);
        tyts.keep("the last");
        assert_ne!(tyts.app.jobs.quits, Quits::Now);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases()[0], "the last");
        assert_eq!(tyts.settings().theme, Theme::Dark);
        assert!(tyts.app.window.is_none());
    }

    #[test]
    fn with_nothing_going_on_the_end_is_at_once() {
        let mut tyts = Tyts::new();
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
    }

    /// The disk has not answered for as long as Tyts waits.
    fn too_long(wait: impl FnOnce(&mut Tyts)) -> Tyts {
        let mut tyts = Tyts::new();
        tyts.restore();
        wait(&mut tyts);
        tyts.app.picked(Pick::Quit);
        tyts.app.waited();
        tyts
    }

    fn everything(tyts: &mut Tyts) {
        tyts.keep("the last");
        tyts.app.asked(Asked::Theme(Theme::Dark));
        tyts.translate("fog");
    }

    #[test]
    fn a_disk_that_does_not_answer_is_told_of_and_nothing_is_typed_or_thrown_away() {
        draw_to_memory();
        let waits: [fn(&mut Tyts); 5] = [
            |tyts| tyts.keep("the last"),
            |tyts| tyts.dictate("the last"),
            |tyts| tyts.app.asked(Asked::Theme(Theme::Dark)),
            |tyts| tyts.translate("fog"),
            everything,
        ];
        for (i, wait) in waits.into_iter().enumerate() {
            let tyts = too_long(wait);
            assert_ne!(tyts.app.jobs.quits, Quits::Now, "{i}");
            assert!(!tyts.app.state.dictation.leaving(), "{i}");
            assert!(tyts.app.window.is_some(), "{i}");
            assert_eq!(tyts.app.unsaved(), if i == 4 { 3 } else { 1 });
            tyts.typed_nothing();
        }
    }

    #[test]
    fn a_disk_that_answers_after_all_ends_tyts_with_everything_saved() {
        draw_to_memory();
        let mut tyts = too_long(everything);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases()[0], "the last");
        assert_eq!(tyts.settings().theme, Theme::Dark);
        assert_eq!(tyts.translations(), ["fog", "heron"]);
        tyts.typed_nothing();
    }

    #[test]
    fn asked_to_quit_once_more_tyts_ends_and_types_nothing() {
        draw_to_memory();
        let mut tyts = too_long(everything);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert!(tyts.phrases().is_empty());
        tyts.typed_nothing();
    }

    /// Long after, another program may be in front.
    #[test]
    fn a_phrase_that_waited_for_the_end_is_kept_and_not_typed() {
        draw_to_memory();
        let mut tyts = too_long(|tyts| tyts.dictate("the reeds bend"));
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases()[0], "the reeds bend");
        tyts.typed_nothing();
    }

    #[test]
    fn asked_again_too_early_tyts_still_waits() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.translate("fog");
        tyts.app.picked(Pick::Quit);
        tyts.app.picked(Pick::Quit);
        assert_ne!(tyts.app.jobs.quits, Quits::Now);
        assert!(!tyts.app.state.dictation.leaving());
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.translations(), ["fog", "heron"]);
    }

    #[test]
    fn with_nothing_to_lose_a_disk_that_does_not_answer_stops_the_end_only_for_so_long() {
        draw_to_memory();
        let tyts = too_long(|_| {});
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert!(tyts.app.window.is_none());
    }

    /// It would come to the line only after Tyts is gone.
    #[test]
    fn a_phrase_not_recognized_yet_is_waited_for_and_told_of() {
        draw_to_memory();
        let say = |tyts: &mut Tyts| {
            tyts.app.state.dictation.pressed(1);
            tyts.app.state.dictation.opened(Instant::now());
            tyts.app.state.dictation.finish();
        };
        let hear = |tyts: &mut Tyts| {
            let text = String::from("the last");
            let does = tyts.app.state.dictation.recognized(text.clone(), text);
            tyts.app.perform(does);
        };
        let mut tyts = too_long(say);
        assert!(tyts.app.window.is_some());
        hear(&mut tyts);
        assert!(tyts.phrases().is_empty());
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases()[0], "the last");
        tyts.typed_nothing();

        let mut tyts = too_long(say);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
    }

    /// Said to the end, and its words are looked for.
    fn said(tyts: &mut Tyts) {
        tyts.app.state.dictation.pressed(1);
        tyts.app.state.dictation.opened(Instant::now());
        tyts.app.state.dictation.finish();
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Working);
    }

    /// The disk is free, and the person quits with the window open.
    fn quit_while_recognized() -> Tyts {
        let mut tyts = Tyts::new();
        tyts.app.open_window();
        tyts.settle();
        said(&mut tyts);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        assert!(tyts.app.window.is_none(), "out of sight at once");
        assert!(!tyts.app.state.dictation.leaving(), "the icon stays");
        tyts
    }

    fn tell(tyts: &mut Tyts, told: worker::Told) {
        tyts.app.heard(Heard::Told(0, told));
        tyts.settle();
    }

    #[test]
    fn a_phrase_being_recognized_is_written_and_then_tyts_ends() {
        draw_to_memory();
        let mut tyts = quit_while_recognized();
        tell(&mut tyts, worker::Told::Heard("the last".into()));
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases(), ["the last"]);
        assert!(tyts.app.window.is_none());
        tyts.typed_nothing();
    }

    #[test]
    fn a_phrase_being_recognized_that_cannot_be_written_is_told_of() {
        draw_to_memory();
        let mut tyts = quit_while_recognized();
        let new = tyts.file("dictation.json.new");
        fs::create_dir_all(new.join("full")).unwrap();
        tell(&mut tyts, worker::Told::Heard("the last".into()));
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        let page = tyts.app.window.as_ref().expect("a window").get_page();
        assert_eq!(page, Page::Dictation);
        // To be copied.
        assert_eq!(tyts.app.phrases.list()[0].text, "the last");
        tyts.app.picked(Pick::Quit);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        tyts.typed_nothing();
    }

    #[test]
    fn with_no_words_in_the_phrase_tyts_ends_too() {
        draw_to_memory();
        for told in [
            worker::Told::Heard(String::new()),
            worker::Told::Failed(Trouble::NoModel),
        ] {
            let mut tyts = quit_while_recognized();
            tell(&mut tyts, told);
            assert_eq!(tyts.app.jobs.quits, Quits::Now);
            assert!(tyts.phrases().is_empty());
        }
    }

    #[test]
    fn a_phrase_recognized_for_too_long_is_told_of() {
        draw_to_memory();
        // It comes after all.
        let mut tyts = quit_while_recognized();
        tyts.app.waited();
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        let page = tyts.app.window.as_ref().expect("a window").get_page();
        assert_eq!(page, Page::Dictation);
        tell(&mut tyts, worker::Told::Heard("the last".into()));
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases(), ["the last"]);
        // It never comes, and the person knows.
        let mut tyts = quit_while_recognized();
        tyts.app.waited();
        tyts.app.picked(Pick::Quit);
        assert!(tyts.app.window.is_none());
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
    }

    #[test]
    fn a_phrase_still_being_said_is_thrown_away_at_once_and_no_other_begins() {
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.app.state.dictation.pressed(1);
        tyts.app.state.dictation.opened(Instant::now());
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Idle);
        tyts.app.heard(Heard::Pressed(Action::Dictate, 2));
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Idle);
        assert_ne!(tyts.app.jobs.quits, Quits::Now);
    }

    /// The disk answers, and is full: `file` cannot be written from then on.
    fn full(wait: Wait, file: &str) -> Tyts {
        let mut tyts = Tyts::new();
        let block = |tyts: &Tyts| fs::create_dir_all(tyts.file(file).join("full")).unwrap();
        // They are written as soon as the log is given back. A reset leaves them alone.
        let translations = file.starts_with("translations");
        if translations {
            tyts.reset();
            block(&tyts);
        } else {
            tyts.restore();
        }
        wait(&mut tyts);
        tyts.app.picked(Pick::Quit);
        let answer = tyts.work();
        if !translations {
            block(&tyts);
        }
        answer(&mut tyts.app);
        tyts.settle();
        // Once more, as it may be another thing that was not written before.
        tyts.finish();
        tyts
    }

    type Wait = fn(&mut Tyts);

    const FULL: [(Wait, &str); 4] = [
        (|tyts| tyts.keep("the last"), "dictation.json.new"),
        (|tyts| tyts.dictate("the last"), "dictation.json.new"),
        (
            |tyts| tyts.app.asked(Asked::Theme(Theme::Dark)),
            "settings.json.new",
        ),
        (|tyts| tyts.translate("fog"), "translations.json.new"),
    ];

    #[test]
    fn what_waited_and_could_not_be_written_is_told_of_before_the_end() {
        draw_to_memory();
        for (i, (wait, file)) in FULL.into_iter().enumerate() {
            let mut tyts = full(wait, file);
            assert_eq!(tyts.app.jobs.quits, Quits::Told, "{i}");
            assert!(tyts.app.window.is_some() && !tyts.app.state.dictation.leaving());
            assert_eq!(tyts.app.unsaved(), 1, "{i}");
            let page = tyts.app.window.as_ref().unwrap().get_page();
            assert_eq!(page == Page::Dictation, i < 2, "where it is copied");
            // It is there to be read and copied.
            match i {
                0 | 1 => assert_eq!(tyts.app.phrases.list()[0].text, "the last"),
                2 => assert_eq!(tyts.app.state.settings.theme, Theme::Dark),
                _ => assert_eq!(tyts.app.disk.now.list[0].text, "fog"),
            }
            tyts.app.picked(Pick::Quit);
            tyts.finish();
            assert_eq!(tyts.app.jobs.quits, Quits::Now, "{i}: the person knows");
            tyts.typed_nothing();
        }
    }

    #[test]
    fn asked_once_more_tyts_tries_to_write_it_again() {
        draw_to_memory();
        for (wait, file) in FULL {
            let mut tyts = full(wait, file);
            fs::remove_dir_all(tyts.file(file)).unwrap();
            tyts.app.picked(Pick::Quit);
            tyts.finish();
            tyts.settle();
            assert_eq!(tyts.app.jobs.quits, Quits::Now);
            let there = match file {
                "dictation.json.new" => tyts.phrases()[0] == "the last",
                "settings.json.new" => tyts.settings().theme == Theme::Dark,
                _ => tyts.translations()[0] == "fog",
            };
            assert!(there, "{file}");
        }
    }

    /// With no work going on too.
    #[test]
    fn what_was_not_written_before_is_written_or_told_of() {
        draw_to_memory();
        let mut tyts = Tyts::new();
        let new = tyts.file("dictation.json.new");
        fs::create_dir_all(new.join("full")).unwrap();
        tyts.dictate("the reeds bend");
        tyts.app.state.dictation.typed(true);
        tyts.app.picked(Pick::Quit);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Told);

        // The person stays: Tyts works as before, and quitting is another wish.
        tyts.app.stay();
        assert_eq!(tyts.app.jobs.quits, Quits::No);
        fs::remove_dir_all(new).unwrap();
        tyts.app.picked(Pick::Quit);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.phrases(), ["the reeds bend"]);
    }

    /// What waits for the disk goes nowhere but to where it was said.
    #[test]
    fn a_phrase_that_waited_of_a_place_not_known_is_kept_and_told_of() {
        draw_to_memory();
        let mut tyts = Tyts::new();
        tyts.restore();
        tyts.dictate_in("the reeds bend", None);
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Working);
        tyts.finish();
        assert_eq!(tyts.phrases()[0], "the reeds bend");
        assert_eq!(tyts.app.state.dictation.phase(), Phase::Idle);
        assert!(tyts.app.badge.tells(Trouble::NotTyped));
        tyts.typed_nothing();
    }

    #[test]
    fn the_place_is_noted_when_the_phrase_is_over() {
        let mut tyts = Tyts::new();
        let old = || Some(SaidIn::Program(worker::Target::Made("old")));
        tyts.app.jobs.said_in = old();
        tyts.app.perform(vec![Do::Finish]);
        let place = tyts.app.jobs.said_in.take();
        assert!(!matches!(
            place,
            Some(SaidIn::Program(worker::Target::Made(_)))
        ));
        // One phrase has nothing of another.
        tyts.app.jobs.said_in = old();
        tyts.dictate("before");
        assert!(tyts.app.jobs.said_in.is_none());
    }

    #[test]
    fn a_field_of_tyts_gets_a_phrase_that_waited_unless_the_person_has_left_it() {
        draw_to_memory();
        for (leaves, looks_away) in [(false, false), (true, false), (false, true)] {
            let mut tyts = Tyts::new();
            tyts.app.open_window();
            tyts.app.show_page(Page::General);
            let ui = tyts.app.window.as_ref().unwrap().clone_strong();
            let tab = |ui: &crate::AppWindow, times| {
                for _ in 0..times {
                    press(ui, &slint::SharedString::from(Key::Tab));
                }
            };
            let message = |ui: &crate::AppWindow| ui.global::<GeneralView>().get_message();
            let fields = |ui: &crate::AppWindow| ui.global::<crate::Fields>().get_entered();
            // To the field of the report.
            let mut tabs = 0;
            while fields(&ui) == 0 {
                tab(&ui, 1);
                tabs += 1;
                assert!(tabs < 60, "no field");
            }
            KEYBOARD.set(true);
            let place = SaidIn::now(&tyts.app.window, &tyts.app.translation);
            assert!(matches!(place, Some(SaidIn::Settings(_))));
            tyts.restore();
            tyts.dictate_in("the reeds bend", place);
            if leaves {
                tab(&ui, 1);
                press(&ui, &slint::SharedString::from(Key::Backtab));
            }
            KEYBOARD.set(!looks_away);
            tyts.finish();
            KEYBOARD.set(false);
            let typed = if leaves || looks_away {
                ""
            } else {
                "the reeds bend "
            };
            assert_eq!(message(&ui), typed, "{leaves} {looks_away}");
            assert_eq!(tyts.phrases()[0], "the reeds bend");
            tyts.typed_nothing();
        }
    }

    /// The system names no folder.
    #[test]
    fn a_phrase_with_no_file_to_keep_it_in_is_told_of_before_the_end() {
        draw_to_memory();
        let mut tyts = Tyts::made(tempfile::tempdir().unwrap(), None);
        said(&mut tyts);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        tell(&mut tyts, worker::Told::Heard("the last".into()));
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        assert_eq!(tyts.app.unsaved(), 1);
        let ui = tyts.app.window.as_ref().unwrap();
        assert_eq!(ui.get_page(), Page::Dictation);
        assert_eq!(tyts.app.phrases.list()[0].text, "the last");
        // They have copied it, and throw it away.
        tyts.app.stay();
        tyts.app.phrases.clear();
        assert_eq!(tyts.app.unsaved(), 0);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
    }

    /// The window answers all the time, and the disk only so long as there is time.
    #[test]
    fn what_was_not_written_is_tried_again_beside_the_window() {
        draw_to_memory();
        let (wait, file) = FULL[2];
        let mut tyts = full(wait, file);
        assert_eq!(tyts.app.jobs.quits, Quits::Told);
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Last);
        assert_eq!(tyts.jobs.borrow().len(), 1);
        assert!(tyts.app.quits_now());
        // Again and again changes nothing.
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Last);
        // The disk does not answer.
        tyts.app.waited();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
    }

    #[test]
    fn a_change_made_while_it_is_tried_again_is_not_lost() {
        draw_to_memory();
        let mut tyts = Tyts::new();
        let new = tyts.file("settings.json.new");
        fs::create_dir_all(new.join("full")).unwrap();
        tyts.app.state.change(|s| s.dictate_key = "F9".into());
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        let answer = tyts.work();
        tyts.app.asked(Asked::Theme(Theme::Dark));
        fs::remove_dir_all(new).unwrap();
        answer(&mut tyts.app);
        tyts.settle();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert_eq!(tyts.settings().theme, Theme::Dark);
        assert_eq!(tyts.settings().dictate_key, "F9");
    }

    #[test]
    fn the_time_to_end_is_one_for_everything() {
        let mut tyts = Tyts::new();
        let left = |tyts: &mut Tyts, secs| {
            tyts.app.jobs.agreed = Some(Instant::now() - Duration::from_secs(secs));
            tyts.app.jobs.time_left()
        };
        assert_eq!(tyts.app.jobs.time_left(), LEAVING);
        assert!(left(&mut tyts, 4) <= Duration::from_secs(6));
        assert!(left(&mut tyts, 4) > LAST_TRY);
        assert_eq!(left(&mut tyts, 60), LAST_TRY, "the last try has a moment");
    }

    /// The translations are read for it first.
    #[test]
    fn the_first_backup_is_whole_before_the_end() {
        let mut tyts = Tyts::new();
        let file = tyts.file("copy.json");
        tyts.app.save_backup(file.clone());
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        assert!(!tyts.app.state.dictation.leaving() && !file.exists());
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert!(file.exists());
    }

    #[test]
    fn a_backup_and_a_report_wait_for_the_end_too() {
        let mut tyts = Tyts::new();
        let file = tyts.file("copy.json");
        tyts.app.save_backup(file.clone());
        tyts.app.picked(Pick::Quit);
        assert_eq!(tyts.app.jobs.quits, Quits::Waits);
        tyts.finish();
        assert_eq!(tyts.app.jobs.quits, Quits::Now);
        assert!(Path::exists(&file));
    }
}
