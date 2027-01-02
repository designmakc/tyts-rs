#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod badge;
mod call;
mod callpanel;
mod calls;
mod card;
mod dictation;
mod disk;
mod general;
mod jobs;
mod keys;
mod layout;
mod login;
mod models;
mod old;
mod phrases;
mod place;
mod screen;
mod single;
mod state;
mod translate;
mod tray;
mod updates;
mod window;
mod worker;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use slint::winit_030::winit::event_loop::{ActiveEventLoop, DeviceEvents};
use slint::winit_030::{CustomApplicationHandler, EventResult};
use slint::{Timer, TimerMode};
use tyts_calls::Calls;
use tyts_core::{add_correction, flush_log, hints, start_log, word_entries};
use tyts_platform::{
    Access, InFront, Permission, access, ask_for_microphone, front_window, open_access_settings,
    started_at_login,
};

use tyts_translate::Side;

use badge::{Badge, Seen, Strip};
use calls::CallsDesk;
use calls::play::{self, Player};
use dictation::{Do, Phase, Trouble};
use disk::{Disk, Now};
use general::General;
use jobs::{Job, Jobs, Quits};
use keys::{Action, Heard, Hearing, Keys, Order};
use layout::Layouts;
use layout::hook::Task;
use login::Login;
use phrases::Phrases;
use single::Start;
use state::{Added, RECORDING, State};
use translate::Hands;
use tray::{Look, Pick, Tray};
use window::{Asked, Clip, View, say};
use worker::{Converted, Moved, Target, Told, Wanted, Worker};

slint::include_modules!();

/// How many models a package holds: speech, its language, and where it is.
const MODELS: u32 = 3;
/// How often the permission is looked at: it can be given and taken back at any time.
const CHECK: Duration = Duration::from_secs(2);
/// A little over tyts-core's time for a double tap, and for the second Ctrl+C.
const SECOND_TAP: Duration = Duration::from_millis(450);
/// How long the button says that the phrase is copied.
const COPIED: Duration = Duration::from_secs(2);
/// What is learned with every few words typed waits this long to be saved.
const LEARNED: Duration = Duration::from_secs(5);
/// How long Tyts, asked to quit, waits for a phrase already said to reach the log or the program.
const LEAVING: Duration = Duration::from_secs(10);
/// By then a Tyts asked to quit is gone: the hook takes a moment too.
const GONE: Duration = LEAVING
    .saturating_add(worker::GIVING_BACK)
    .saturating_add(disk::WRITING)
    .saturating_add(Duration::from_secs(4));

/// Tyts was asked to quit. For another one starting now: this one's window would not stay.
static LEAVES: AtomicBool = AtomicBool::new(false);

struct App {
    state: State,
    phrases: Phrases,
    worker: Worker,
    keys: Keys,
    /// After the keys: it ends with what the hook gives back.
    layouts: Layouts,
    translation: Hands,
    general: General,
    calls: CallsDesk,
    calling: call::hands::Hands,
    /// Before the disk: a work that is dropped with it gives back what it was lent.
    jobs: Jobs,
    /// The log of the translations. After the keys: it may wait for the disk, and the hook is off
    /// by then.
    disk: Disk,
    /// What the disk has done, a word for each work: see `disk_told`.
    told: Receiver<Option<Now>>,
    /// None: the system gave no place for the icon.
    tray: Option<Tray>,
    window: Option<AppWindow>,
    badge: Badge,
    strip: Option<Strip>,
    seen: Seen,
    old_tyts: bool,
    words_full: bool,
    microphone: Access,
    screen: Access,
    /// What the fields wait for the clipboard with.
    clips: Vec<(Field, Clip, i32)>,
    /// What stands in the fields for a new word, while the window is closed.
    word: window::NewWord,
    /// The number of the last copying, and what is copied.
    copying: (u64, Option<Copying>),
    /// What was copied last, for as long as it is told, and whether it is on the clipboard.
    copied_now: Option<(Copying, bool)>,
    copied: Timer,
    recording: Timer,
    second_tap: Timer,
    second_copy: Timer,
    learned: Timer,
    leaving: Timer,
    /// Runs while the badge has something to say.
    looks: Timer,
    checks: Timer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Copying {
    Phrase(Timestamp),
    Translation(Timestamp),
    /// A half of the card.
    Card(Side),
    /// What is said in the chat of a call that is recorded.
    CallPhrase,
}

/// Where a field is that wants the clipboard.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Settings,
    Card,
}

thread_local! {
    /// The main thread's. Reached only through `later`, never from inside a call of its own.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `work` on the main thread after what it does now.
fn later(work: impl FnOnce(&mut App) + Send + 'static) {
    // An error means the loop has ended, and Tyts with it.
    let _ = slint::invoke_from_event_loop(move || {
        APP.with_borrow_mut(|app| {
            if let Some(app) = app {
                work(app);
            }
        });
    });
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    if tyts_platform::read_picture_if_asked() {
        return Ok(ExitCode::SUCCESS);
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--check-models")
    {
        // Why not is told by the loading.
        if !worker::models_load() {
            return Ok(ExitCode::FAILURE);
        }
        println!("{MODELS}");
        return Ok(ExitCode::SUCCESS);
    }
    let dir = tyts_core::data_dir();
    let file = dir.as_ref().map(|d| d.join("settings.json"));
    let _first = match single::start(dir.as_deref(), GONE, || {
        let stays = !LEAVES.load(Ordering::SeqCst);
        if stays {
            later(App::open_window);
        }
        stays
    }) {
        Start::First(first) => first,
        Start::Second { asked } => {
            if let Err(e) = asked {
                let lang = State::load(file.as_deref()).settings.ui_language;
                eprintln!("{} ({e})", say("app.running", lang));
            }
            return Ok(ExitCode::SUCCESS);
        }
        Start::Refused(e) => {
            eprintln!(
                "tyts: cannot tell whether Tyts is already running, so it does not start: {e}"
            );
            return Ok(ExitCode::FAILURE);
        }
    };

    if let Some(dir) = &dir {
        start_log(dir);
    }
    select_backend()?;
    // ⌘Q and the menu's "Quit" ask as the icon does.
    if !tyts_platform::on_quit(|| later(App::ask_quit)) {
        tyts_core::log!("the system's own way to quit is not heard");
    }
    slint::invoke_from_event_loop(move || {
        APP.set(Some(App::start(dir)));
        later(App::begin);
    })?;
    let ran = slint::run_event_loop_until_quit();
    // The hook is taken off before the process ends.
    let update = APP.take().and_then(|mut app| app.pending_update());
    if let Err(e) = &ran {
        tyts_core::log!("the windows ended: {e}");
    }
    flush_log();
    ran?;
    if let Some((package, lang)) = update {
        updates::apply(package, lang);
    }
    Ok(ExitCode::SUCCESS)
}

/// On Windows winit listens to the keyboard itself, for events nobody here uses, and while its
/// window is in front Windows may then keep the keys from our hook. On a Mac this does nothing.
struct KeysAreForTheHook;

impl CustomApplicationHandler for KeysAreForTheHook {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) -> EventResult {
        event_loop.listen_device_events(DeviceEvents::Never);
        EventResult::Propagate
    }
}

fn select_backend() -> Result<(), slint::PlatformError> {
    let backend = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_custom_application_handler(KeysAreForTheHook)
        .with_winit_window_attributes_hook(badge::attributes);
    #[cfg(target_os = "macos")]
    let backend = {
        use slint::winit_030::winit::platform::macos::{
            ActivationPolicy, EventLoopBuilderExtMacOS,
        };
        let mut events = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
        // By the clock only: no icon in the Dock.
        events.with_activation_policy(ActivationPolicy::Accessory);
        // A start without a window must not take the keyboard from the program in front.
        events.with_activate_ignoring_other_apps(false);
        backend.with_winit_event_loop_builder(events)
    };
    backend.select()
}

impl App {
    fn start(dir: Option<PathBuf>) -> App {
        let (heard, hears) = channel();
        let words = heard.clone();
        // Waking the main thread takes a lock, and the hook must take none.
        std::thread::spawn(move || {
            for heard in hears {
                later(|app| app.heard(heard));
            }
        });
        let tray = Tray::new(|pick| later(move |app| app.picked(pick)))
            .inspect_err(|e| tyts_core::log!("no tray icon: {e}"))
            .ok();
        let worker = Worker::start(move |phrase, told| {
            // The window's thread ends only with the program.
            let _ = words.send(Heard::Told(phrase, told));
        });
        let calls = tyts_core::calls_dir();
        let keys = Keys::new(heard);
        let mut app = App::new(dir, calls, worker, keys, tray, play::aloud, jobs::run);
        app.general.login = Login::start(login::ask);
        app.checks
            .start(TimerMode::Repeated, CHECK, || later(App::check));
        app
    }

    /// Reads what the person has. Nothing of the system is touched yet.
    fn new(
        dir: Option<PathBuf>,
        calls: Option<PathBuf>,
        worker: Worker,
        keys: Keys,
        tray: Option<Tray>,
        player: Player,
        run: impl Fn(Job) + 'static,
    ) -> App {
        let file = |name| dir.as_ref().map(|d| d.join(name));
        let state = State::load(file("settings.json").as_deref());
        // A system that names no folder for programs names one for what may be lost.
        let nowhere = || std::env::temp_dir().join("Tyts RS").join("calls");
        let folder = calls.unwrap_or_else(nowhere);
        let calls = Arc::new(Calls::new(folder.clone()));
        let consent = state.settings.call_consent_seen;
        let calling = call::hands::Hands::new(calls.clone(), folder, consent);
        // No system opens such a file: without a folder they last until Tyts quits.
        let translations = file("translations.json").unwrap_or("\0".into());
        let (tell, told) = channel();
        App {
            state,
            phrases: Phrases::new(file("dictation.json").as_deref()),
            worker,
            keys,
            layouts: Layouts::load(dir.as_deref()),
            translation: Hands::new(),
            general: General::new(dir),
            calls: CallsDesk::new(calls, player),
            calling,
            jobs: Jobs::new(run),
            disk: Disk::start(translations, move |now| {
                // It is read for as long as there is an `App`.
                let _ = tell.send(now);
                later(App::disk_told);
            }),
            told,
            tray,
            window: None,
            badge: Badge::default(),
            strip: None,
            seen: Seen::default(),
            old_tyts: false,
            words_full: false,
            microphone: Access::Allowed,
            screen: Access::Allowed,
            clips: vec![],
            word: window::NewWord::default(),
            copying: (0, None),
            copied_now: None,
            copied: Timer::default(),
            recording: Timer::default(),
            second_tap: Timer::default(),
            second_copy: Timer::default(),
            learned: Timer::default(),
            leaving: Timer::default(),
            looks: Timer::default(),
            checks: Timer::default(),
        }
    }

    /// Tyts stays by the clock without a word, unless the person has something to see.
    fn begin(&mut self) {
        self.layouts.look(&mut self.state);
        self.keys.check();
        self.begin_calls();
        self.schedule_updates();
        self.update();
        if self.opens_window(started_at_login(), self.tray.is_some()) {
            self.open_window();
        }
    }

    /// `by_system`: it was the system that started Tyts, at login. Then no window comes up by
    /// itself, unless it is the only way to Tyts.
    fn opens_window(&self, by_system: bool, has_icon: bool) -> bool {
        !has_icon
            || !by_system
                && (self.state.first_run
                    || self.state.problem.is_some()
                    || self.layouts.problem.is_some()
                    || self.keys.hearing() != Hearing::Works)
    }

    fn open_window(&mut self) {
        if self.state.dictation.leaving() {
            return;
        }
        self.general.login.look();
        if self.window.is_none() {
            self.old_tyts = old::running();
            self.layouts.look(&mut self.state);
            self.microphone = access(Permission::Microphone);
            self.screen = access(Permission::ScreenRecording);
            self.disk.read();
            let made = window::create(|asked| later(|app| app.asked(asked)));
            self.window = made
                .inspect_err(|e| tyts_core::log!("the window did not open: {e}"))
                .ok();
            if let Some(ui) = &self.window {
                window::write_word(ui, std::mem::take(&mut self.word));
                self.general.open(ui);
            }
            self.show();
        }
        if let Some(ui) = &self.window {
            window::bring_forward(ui, self.state.settings.theme);
        }
        // Hidden, it is found again so.
        self.show_call_panel();
    }

    /// The keys, the tray and the window after any change.
    fn update(&mut self) {
        self.keys.order(self.state.order());
        let paused = self.state.paused || self.quits_now();
        self.layouts.tune(&self.state, &self.keys, paused);
        self.look();
        self.show_tray();
        self.show();
        self.tune_calls();
    }

    fn show_tray(&self) {
        let calling = self.calling.told;
        let look = match (self.seen.recording || calling.is_some(), self.state.paused) {
            (true, _) => Look::Recording,
            (false, true) => Look::Paused,
            (false, false) => Look::Usual,
        };
        if let Some(tray) = &self.tray {
            let paused = self.state.paused;
            tray.show(look, paused, calling, self.state.settings.ui_language);
        }
    }

    fn look_again(&mut self) {
        let phase = self.state.dictation.phase();
        self.badge.hear(phase, self.worker.level());
        let recorded = self.seen.recording;
        self.look();
        if self.seen.recording != recorded {
            self.show_tray();
        }
    }

    /// The badge, as it should be now.
    fn look(&mut self) {
        let phase = self.state.dictation.phase();
        let now = Instant::now();
        let wanted = self.state.settings.dictation_badge;
        self.seen = self.badge.look(phase, wanted, now);
        if self.state.dictation.leaving() || !self.badge.busy(phase) {
            self.strip = None;
            return self.looks.stop();
        }
        if !self.looks.running() {
            self.looks
                .start(TimerMode::Repeated, badge::TICK, || later(App::look_again));
        }
        Strip::ready(&mut self.strip, self.seen.face, wanted);
        let (Some(strip), Some(face)) = (&mut self.strip, self.seen.face) else {
            return;
        };
        strip.say(&self.badge, face, &self.state.settings, now);
        let settings = self.window.as_ref().filter(|ui| window::has_keyboard(*ui));
        if strip.show(front_window) {
            // A Mac gives the keyboard to a window that is shown, if Tyts is in front.
            settings.inspect(|ui| window::take_keyboard(*ui));
        }
    }

    fn show(&self) {
        if let Some(ui) = &self.window {
            let view = View {
                state: &self.state,
                hearing: self.keys.hearing(),
                old_tyts: self.old_tyts,
                phrases: &self.phrases,
                microphone: self.microphone,
                words_full: self.words_full,
                layouts: &self.layouts,
                translation: &self.translation,
                translations: &self.disk.now.list,
                translations_not_saved: self.disk.now.not_saved,
                screen: self.screen,
                copied: self.copied_now,
                call_untold: self.calling.caller.untold,
                general: &self.general,
                going: self.jobs.going,
                calls: &self.calls.page,
                quit_loses: self.jobs.quits == Quits::Told && self.unsaved() > 0,
            };
            window::show(ui, &view);
        }
    }

    fn check(&mut self) {
        let mut changed = self.keys.check();
        if changed && self.keys.hearing() != Hearing::Works {
            self.state.give_up_recording();
            // No key can end the phrase any more.
            let does = self.state.dictation.finish();
            self.perform(does);
        }
        if !self.window.as_ref().is_some_and(window::has_keyboard) {
            changed |= self.layouts.see_program() && self.window.is_some();
        }
        if self.window.is_some() {
            // No one tells while the layouts are not switched.
            changed |= self.layouts.look(&mut self.state);
            let old_tyts = old::running();
            changed |= old_tyts != self.old_tyts;
            self.old_tyts = old_tyts;
            let microphone = access(Permission::Microphone);
            changed |= microphone != self.microphone;
            self.microphone = microphone;
            let screen = access(Permission::ScreenRecording);
            changed |= screen != self.screen;
            self.screen = screen;
            self.general.login.look_if_blocked();
        }
        if changed {
            self.update();
        }
    }

    fn heard(&mut self, heard: Heard) {
        if self.state.dictation.leaving() && !matches!(heard, Heard::Told(..)) {
            return;
        }
        let of_recording = matches!(
            heard,
            Heard::Recorded(_)
                | Heard::Pressing
                | Heard::LetGo
                | Heard::TapOver
                | Heard::Copied(_)
                | Heard::CopyOver(_)
                | Heard::GaveUp
        );
        if of_recording && self.jobs.holds() {
            return self.when_free(move |app| app.heard(heard));
        }
        if let Heard::Pressed(Action::Dictate | Action::Again | Action::Translate(_), _) = heard {
            self.stay();
        }
        match heard {
            Heard::Pressed(Action::OpenWindow, _) => return self.open_window(),
            Heard::Pressed(Action::Pause, _) => self.pause(),
            // By the time it is typed the person may be in another program.
            Heard::Pressed(Action::Again | Action::Translate(_), _) if self.quits_now() => return,
            Heard::Pressed(Action::Again, _) => {
                let last = self.phrases.list().first();
                let does = self.state.dictation.again(last.map(|p| p.text.as_str()));
                self.perform(does);
            }
            // The settings it would go by are being replaced, or Tyts is about to end.
            Heard::Pressed(Action::Dictate, _)
                if (self.jobs.holds() || self.quits_now())
                    && self.state.dictation.phase() == Phase::Idle =>
            {
                return;
            }
            Heard::Pressed(Action::Dictate, _) if !self.may_record() => return,
            Heard::Pressed(Action::Translate(want), _) => return self.want(want),
            Heard::Pressed(Action::Call, _) => return self.call_key(),
            // Done already, on the hook's thread.
            Heard::Pressed(Action::Switch | Action::Fix | Action::Layout(_), _) => return,
            Heard::Told(number, Told::Copied(done)) => return self.copied(number, done),
            Heard::Told(number, Told::GivenBack) => {
                self.worker.given_back(number);
                return self.use_clipboard();
            }
            Heard::Told(life, Told::Converted(how)) => {
                return self.converted(life, how);
            }
            Heard::Told(turn, Told::Selected(target)) => {
                let does = self.translation.selected(turn, target, Instant::now());
                return self.translate(does);
            }
            Heard::Told(turn, Told::Replaced(put)) => {
                self.tell_typist(Task::Forget);
                let now = Instant::now();
                let does = self.translation.translating.replaced(turn, put, now);
                return self.translate(does);
            }
            Heard::Told(_, Told::Progress(share)) => return self.call_progress(share),
            Heard::Told(_, Told::Transcribed(ended)) => return self.call_transcribed(ended),
            Heard::Told(phrase, _) if !self.worker.is_current(phrase) => return,
            Heard::Released(..)
            | Heard::Cancelled(_)
            | Heard::Pressed(Action::Dictate, _)
            | Heard::Escape
            | Heard::Missed
            | Heard::Told(..) => {
                if matches!(heard, Heard::Told(_, Told::Typed(_))) {
                    self.tell_typist(Task::Forget);
                }
                let recognized = self.state.dictation.recognizes();
                let does = self.state.dictate(heard);
                self.perform(does);
                if recognized && !self.state.dictation.recognizes() {
                    self.quit_when_written();
                }
            }
            Heard::Fixing(fixing) => self.layouts.hear_fixing(fixing),
            Heard::Recorded(hotkey) => {
                if !self.state.recorded(hotkey) {
                    let over = self.keys.tell(Heard::TapOver);
                    self.second_tap
                        .start(TimerMode::SingleShot, SECOND_TAP, over);
                    return self.show();
                }
            }
            Heard::Pressing => return self.state.pressing(),
            Heard::LetGo if !self.state.let_go() => return,
            Heard::TapOver if !self.state.tap_over() => return,
            Heard::LetGo | Heard::TapOver => {}
            Heard::Copied(at_ms) => {
                self.state.copied(at_ms);
                if let Some(at_ms) = at_ms {
                    let over = self.keys.tell(Heard::CopyOver(at_ms));
                    self.second_copy
                        .start(TimerMode::SingleShot, SECOND_TAP, over);
                }
                return self.show();
            }
            Heard::CopyOver(at_ms) => {
                self.state.copy_over(at_ms);
                return self.show();
            }
            Heard::GaveUp => self.state.give_up_recording(),
        }
        self.update();
    }

    fn tell_typist(&self, task: Task) {
        self.keys.order(self.layouts.order(task));
    }

    /// The system has other layouts.
    fn see_keyboards(&mut self) {
        if self.layouts.look(&mut self.state) {
            self.update();
        }
    }

    /// `life`: of the typist that wants it.
    fn convert(&mut self, life: u32, cycle: Vec<u16>, now: Option<u16>) {
        // On a Mac a field of Tyts itself cannot be asked for its selection from here.
        let settings = self.window.as_ref().is_some_and(window::has_keyboard);
        if settings || self.translation.has_keyboard() || self.quits_now() {
            return self.converted(life.into(), Ok((None, false)));
        }
        let window = InFront::now().map(Target::Window);
        let convert = self.layouts.converter(cycle, now);
        self.worker.convert(life.into(), convert, window);
    }

    fn converted(&mut self, life: u64, how: Converted) {
        if how == Err(Moved) {
            self.perform(vec![Do::Say(Trouble::Moved)]);
            self.look();
        }
        let (to, selected) = how.unwrap_or_default();
        if let Ok(life) = u32::try_from(life) {
            let task = Task::Converted(to, selected);
            self.keys.order(Order::Layout(life, task));
        }
    }

    fn keys_lost(&mut self) {
        self.layouts.keys_lost = true;
        self.show();
    }

    fn learn(&mut self, told: &tyts_layout::Told) {
        if self.layouts.hear(told, &mut self.state) {
            self.layouts.save();
            return self.update();
        }
        if !self.learned.running() {
            self.learned.start(TimerMode::SingleShot, LEARNED, || {
                later(|app| app.when_free(App::save_learned));
            });
        }
    }

    fn save_learned(&mut self) {
        if self.layouts.save() {
            self.show();
        }
    }

    fn pause(&mut self) {
        self.state.paused = !self.state.paused;
        if self.state.paused {
            let does = self.state.dictation.give_up();
            self.perform(does);
            self.stop_translating();
        }
    }

    /// Never asked, the person is asked now, and the next press records.
    fn may_record(&self) -> bool {
        let ask = self.state.dictation.phase() == Phase::Idle
            && access(Permission::Microphone) == Access::NotAsked;
        if ask {
            ask_for_microphone(|allowed| {
                if !allowed {
                    later(|app| {
                        app.perform(vec![Do::Say(Trouble::MicrophoneDenied)]);
                        app.update();
                    });
                }
            });
        }
        !ask
    }

    fn copy(&mut self, at: Timestamp) {
        if let Some(text) = self.phrases.text(at).map(str::to_owned) {
            self.copy_text(Copying::Phrase(at), text);
        }
    }

    fn copy_text(&mut self, what: Copying, text: String) {
        self.copied_now = None;
        self.calls.page.forget_copy();
        self.copying = (self.copying.0 + 1, Some(what));
        self.worker.copy(self.copying.0, text);
    }

    fn copied(&mut self, number: u64, done: bool) {
        if self.calls_copied(number, done) {
            return;
        }
        let (last, Some(what)) = self.copying else {
            return;
        };
        if number != last {
            return;
        }
        self.copied_now = Some((what, done));
        self.copied.stop();
        if done {
            self.copied.start(TimerMode::SingleShot, COPIED, || {
                later(|app| {
                    app.copied_now = None;
                    app.show();
                    app.show_card();
                    app.show_call();
                });
            });
        }
        self.show();
        self.show_card();
        self.show_call();
    }

    fn want_clipboard(&mut self, field: Field, what: Clip, number: i32) {
        if !matches!(what, Clip::Paste) {
            self.calls.page.forget_copy();
        }
        self.clips.push((field, what, number));
        // Otherwise it is asked for already.
        if self.clips.len() == 1 {
            self.use_clipboard();
        }
    }

    /// The fields do what they wait for, as soon as no other thread is at the clipboard.
    fn use_clipboard(&mut self) {
        if self.clips.is_empty() {
            return;
        }
        if !self.worker.clipboard_is_free() {
            return self.worker.free_clipboard();
        }
        for (field, what, number) in std::mem::take(&mut self.clips) {
            match (field, &self.window, &self.translation.frame) {
                (Field::Settings, Some(ui), _) => window::use_clipboard(ui, what, number),
                (Field::Card, _, Some(card)) => card.use_clipboard(what, number),
                _ => {}
            }
        }
    }

    fn add_word(&mut self, word: &str, heard: &str) {
        let added = self.state.add_word(word, heard);
        self.words_full = added == Added::Full;
        if let Some(ui) = self.window.as_ref().filter(|_| added == Added::Yes) {
            window::word_taken(ui);
        }
    }

    fn perform(&mut self, does: Vec<Do>) {
        for what in does {
            if matches!(what, Do::Type { .. } | Do::Paste(_)) {
                // What was typed before is no longer at the cursor.
                self.tell_typist(Task::Forget);
            }
            match what {
                Do::Open => self.worker.open(),
                Do::Finish => {
                    let words = word_entries(&self.state.settings);
                    self.worker.finish(Wanted {
                        among: self.state.languages(),
                        hints: hints(&words).into_iter().map(str::to_owned).collect(),
                    });
                    // After that: a Mac may take its time to say.
                    self.jobs.said_in = SaidIn::now(&self.window, &self.translation);
                }
                Do::Drop => self.worker.give_up(),
                Do::Type { text, heard } => {
                    self.keep_phrase(text, heard, true);
                }
                // The space is for the next word, as after a phrase.
                Do::Paste(text) => {
                    let place = own_field(&self.window, &self.translation);
                    type_out(&self.worker, place, text + " ");
                }
                Do::Keep { text, heard } => {
                    self.keep_phrase(text, heard, false);
                }
                Do::Say(trouble) => {
                    tyts_core::log!("{trouble:?}");
                    self.badge.tell(trouble);
                }
                Do::Quit => self.quit(),
            }
        }
        // Whatever has changed in the dictation comes here.
        self.translation.dictates(self.state.dictation.hears());
        self.shrink_calls();
    }

    /// Out of sight at once, though a phrase may still be on its way to the program.
    fn leave(&mut self) {
        LEAVES.store(true, Ordering::SeqCst);
        // By the time it is made the person may have copied something else.
        self.calls.page.forget_copy();
        self.tray = None;
        self.window = None;
        self.calling.leave();
        self.stop_translating();
        // What is being typed has had its time since the person agreed to quit.
        let had = self.jobs.agreed.map_or(Duration::ZERO, |at| at.elapsed());
        let left = LEAVING.saturating_sub(had);
        self.leaving.start(TimerMode::SingleShot, left, || {
            later(App::waited);
        });
        let does = self.state.leave();
        self.perform(does);
        let still = self.state.dictation.phase() == Phase::Working;
        if self.state.dictation.recognizes() || (still && left.is_zero()) {
            // It was waited for already, and the person knows.
            self.waited();
        }
        self.update();
    }

    /// As long as Tyts may.
    fn waited(&mut self) {
        if !self.state.dictation.leaving() {
            return self.disk_waited();
        }
        let does = self.state.dictation.waited();
        self.perform(does);
    }

    fn picked(&mut self, pick: Pick) {
        if self.state.dictation.leaving() {
            return;
        }
        match pick {
            Pick::Open => self.open_window(),
            Pick::Pause => {
                self.pause();
                self.update();
            }
            Pick::Call => self.call_key(),
            Pick::Quit => self.ask_quit(),
        }
    }

    fn asked(&mut self, asked: Asked) {
        if self.state.dictation.leaving() {
            return;
        }
        let writes = !matches!(
            asked,
            Asked::Closed
                | Asked::General(..)
                | Asked::Calls(_)
                | Asked::Files(_)
                | Asked::Clipboard(..)
                | Asked::StartFix(_)
                | Asked::Write(..)
                | Asked::StopFix(_)
                | Asked::Copy(_)
                | Asked::StopRecording
                | Asked::Microphone
                | Asked::OpenAccess
                // What it writes, the disk does in its turn.
                | Asked::Translate(..)
        );
        if writes {
            self.when_free(move |app| app.carry_out(asked));
        } else {
            self.carry_out(asked);
        }
    }

    fn carry_out(&mut self, asked: Asked) {
        match asked {
            Asked::Language(lang) => self.state.change(|s| s.ui_language = lang),
            Asked::Theme(theme) => {
                self.state.change(|s| s.theme = theme);
                if let Some(ui) = &self.window {
                    window::dress(ui, theme);
                }
            }
            Asked::Native(code) => self.state.set_native(code),
            Asked::Record(action) => {
                // The keys go to the settings now: none could end the phrase.
                let does = self.state.dictation.finish();
                self.perform(does);
                self.state.record(action);
                self.recording.start(TimerMode::SingleShot, RECORDING, || {
                    later(|app| {
                        app.state.stop_recording();
                        app.update();
                    });
                });
            }
            Asked::StopRecording if self.state.recording.is_none() => return,
            Asked::StopRecording => self.state.give_up_recording(),
            Asked::Clear(action) => self.state.clear_key(action),
            Asked::Badge => self
                .state
                .change(|s| s.dictation_badge = !s.dictation_badge),
            Asked::Microphone if self.microphone == Access::NotAsked => {
                return ask_for_microphone(|_| later(App::check));
            }
            Asked::Microphone => return open_access_settings(Permission::Microphone),
            Asked::AddWord { word, heard } => self.add_word(&word, &heard),
            Asked::RemoveWord(word) => {
                self.words_full = false;
                self.state.remove_word(&word);
            }
            Asked::ClearWords => {
                self.words_full = false;
                self.state.change(|s| s.vocabulary.clear());
            }
            Asked::RemovePair(heard) => self
                .state
                .change(|s| s.corrections.retain(|c| c.heard != heard)),
            Asked::ClearPairs => self.state.change(|s| s.corrections.clear()),
            Asked::Copy(at) => self.copy(at),
            Asked::StartFix(at) => self.phrases.start_fix(at),
            Asked::Fix(at, text) => self.phrases.fix(at, &text),
            Asked::Write(at, text) => {
                self.phrases.write(at, text);
                return self.show();
            }
            Asked::StopFix(at) => self.phrases.stop_fix(at),
            Asked::Remember => {
                if let Some(pair) = self.phrases.take_pair() {
                    self.state
                        .change(|s| add_correction(&mut s.corrections, pair));
                }
            }
            Asked::RemovePhrase(at) => self.phrases.remove(at),
            Asked::ClearPhrases => self.phrases.clear(),
            Asked::Layout(wish, about) => {
                let kept = self.layouts.carry_out(wish, &about, &mut self.state);
                if let Some(ui) = self.window.as_ref().filter(|_| kept) {
                    window::kept_taken(ui);
                }
            }
            Asked::Translate(wish, about) => self.translate_wish(wish, &about),
            Asked::General(wish, message) => return self.general_asked(wish, message),
            Asked::Calls(wish) => return self.calls_asked(wish),
            Asked::Files(files) => return self.take_files(files),
            Asked::Clipboard(what, number) => {
                return self.want_clipboard(Field::Settings, what, number);
            }
            Asked::OpenAccess => return open_access_settings(Permission::Accessibility),
            Asked::Closed => {
                if let Some(ui) = self.window.take() {
                    self.word = window::new_word(&ui);
                    self.general.close(&ui);
                }
                self.close_calls();
                window::give_front_back();
                self.layouts.kept_there = false;
                self.layouts.keys_lost = false;
                self.words_full = false;
                self.clips.retain(|c| c.0 != Field::Settings);
                self.phrases.outcome = None;
                self.state.give_up_recording();
            }
        }
        self.update();
    }
}

/// A window of Tyts's own the person types in.
enum Own<'a> {
    Settings(&'a AppWindow),
    Card(&'a card::Frame),
}

fn own_field<'a>(settings: &'a Option<AppWindow>, card: &'a Hands) -> Option<Own<'a>> {
    let settings = settings.as_ref().filter(|ui| window::has_keyboard(*ui));
    let card = card.frame.as_ref().filter(|card| card.has_keyboard());
    settings.map(Own::Settings).or(card.map(Own::Card))
}

/// Where the person was when they had said a phrase. It may have to wait, and they go elsewhere.
enum SaidIn {
    Program(Target),
    Settings(window::Field<AppWindow>),
    Card(window::Field<CardWindow>),
}

impl SaidIn {
    /// None: it is not known.
    fn now(settings: &Option<AppWindow>, card: &Hands) -> Option<SaidIn> {
        match own_field(settings, card) {
            Some(Own::Settings(ui)) => Some(SaidIn::Settings(window::Field::now(ui))),
            Some(Own::Card(card)) => Some(SaidIn::Card(card.field())),
            None => InFront::now().map(|window| SaidIn::Program(Target::Window(window))),
        }
    }

    /// As `type_out`, but only there.
    fn type_out(self, worker: &Worker, text: &str) {
        let landed = match self {
            SaidIn::Program(window) => return worker.paste_into(text.into(), window),
            SaidIn::Settings(field) => field.type_here(text),
            SaidIn::Card(field) => field.type_here(text),
        };
        tell_typed(worker, landed);
    }
}

fn tell_typed(worker: &Worker, landed: bool) {
    let number = worker.typed_here();
    later(move |app| app.heard(Heard::Told(number, Told::Typed(landed))));
}

/// Types where the person is. A field of Tyts itself gets the text without the clipboard, which
/// on a Mac the main thread may not read while the worker has it.
fn type_out(worker: &Worker, own: Option<Own>, text: String) {
    let Some(own) = own else {
        return worker.paste(text);
    };
    let landed = match own {
        Own::Settings(ui) => window::type_here(ui, &text),
        Own::Card(card) => card.type_here(&text),
    };
    tell_typed(worker, landed);
}
