#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod badge;
mod dictation;
mod keys;
mod models;
mod old;
mod phrases;
mod single;
mod state;
mod tray;
mod window;
mod worker;

use std::cell::RefCell;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use slint::winit_030::winit::event_loop::{ActiveEventLoop, DeviceEvents};
use slint::winit_030::{CustomApplicationHandler, EventResult};
use slint::{Timer, TimerMode};
use tyts_core::{OldWords, PhraseLog, add_correction, hints, old_words, take_over, word_entries};
use tyts_platform::{
    Access, Permission, access, ask_for_microphone, front_window, open_access_settings,
};

use badge::{Badge, Seen, Strip};
use dictation::{Do, Phase, Trouble, keep, keep_and_type};
use keys::{Action, Heard, Hearing, Keys};
use phrases::Phrases;
use single::Start;
use state::{Added, RECORDING, State};
use tray::{Look, Pick, Tray};
use window::{Asked, Clip, View, say};
use worker::{Told, Wanted, Worker};

slint::include_modules!();

/// How often the permission is looked at: it can be given and taken back at any time.
const CHECK: Duration = Duration::from_secs(2);
/// A little over tyts-core's time for a double tap, and for the second Ctrl+C.
const SECOND_TAP: Duration = Duration::from_millis(450);
/// How long the button says that the phrase is copied.
const COPIED: Duration = Duration::from_secs(2);
/// How long Tyts, asked to quit, waits for a phrase already said to reach the log or the program.
const LEAVING: Duration = Duration::from_secs(10);
/// By then a Tyts asked to quit is gone: the hook takes a moment too.
const GONE: Duration = LEAVING
    .saturating_add(worker::GIVING_BACK)
    .saturating_add(Duration::from_secs(4));

/// Tyts was asked to quit. For another one starting now: this one's window would not stay.
static LEAVES: AtomicBool = AtomicBool::new(false);

struct App {
    state: State,
    phrases: Phrases,
    worker: Worker,
    keys: Keys,
    /// None: the system gave no place for the icon.
    tray: Option<Tray>,
    window: Option<AppWindow>,
    badge: Badge,
    strip: Option<Strip>,
    seen: Seen,
    old_tyts: bool,
    /// What old Tyts has that is not here, while the window is open.
    old_words: Option<OldWords>,
    taken_old: Option<usize>,
    words_full: bool,
    microphone: Access,
    /// What the fields wait for the clipboard with.
    clips: Vec<(Clip, i32)>,
    /// What stands in the fields for a new word, while the window is closed.
    word: window::NewWord,
    /// The number of the last copying, and its phrase.
    copying: (u64, Option<jiff::Timestamp>),
    copied: Timer,
    recording: Timer,
    second_tap: Timer,
    second_copy: Timer,
    leaving: Timer,
    /// Runs while the badge has something to say.
    looks: Timer,
    _check: Timer,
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

    select_backend()?;
    let state = State::load(file.as_deref());
    let log = dir.map(|d| PhraseLog::load(&d.join("dictation.json")));
    slint::invoke_from_event_loop(move || {
        let app = App::start(state, log);
        APP.set(Some(app));
        later(App::begin);
    })?;
    let ran = slint::run_event_loop_until_quit();
    // The hook is taken off before the process ends.
    drop(APP.take());
    ran?;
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
    fn start(state: State, log: Option<PhraseLog>) -> App {
        let (heard, hears) = channel();
        let words = heard.clone();
        // Waking the main thread takes a lock, and the hook must take none.
        std::thread::spawn(move || {
            for heard in hears {
                later(|app| app.heard(heard));
            }
        });
        let tray = Tray::new(|pick| later(move |app| app.picked(pick)))
            .inspect_err(|e| eprintln!("tyts: no tray icon: {e}"))
            .ok();
        let check = Timer::default();
        check.start(TimerMode::Repeated, CHECK, || later(App::check));
        App {
            state,
            phrases: Phrases::new(log),
            worker: Worker::start(move |phrase, told| {
                // The window's thread ends only with the program.
                let _ = words.send(Heard::Told(phrase, told));
            }),
            keys: Keys::new(heard),
            tray,
            window: None,
            badge: Badge::default(),
            strip: None,
            seen: Seen::default(),
            old_tyts: false,
            old_words: None,
            taken_old: None,
            words_full: false,
            microphone: Access::Allowed,
            clips: vec![],
            word: window::NewWord::default(),
            copying: (0, None),
            copied: Timer::default(),
            recording: Timer::default(),
            second_tap: Timer::default(),
            second_copy: Timer::default(),
            leaving: Timer::default(),
            looks: Timer::default(),
            _check: check,
        }
    }

    /// Tyts stays by the clock without a word, unless the person has something to see.
    fn begin(&mut self) {
        self.keys.check();
        self.update();
        if self.state.first_run
            || self.state.problem.is_some()
            || self.keys.hearing() != Hearing::Works
            || self.tray.is_none()
        {
            self.open_window();
        }
    }

    fn open_window(&mut self) {
        if self.state.dictation.leaving() {
            return;
        }
        if self.window.is_none() {
            self.old_tyts = old::running();
            self.old_words = old_words();
            self.microphone = access(Permission::Microphone);
            let made = window::create(|asked| later(|app| app.asked(asked)));
            self.window = made
                .inspect_err(|e| eprintln!("tyts: the window did not open: {e}"))
                .ok();
            if let Some(ui) = &self.window {
                window::write_word(ui, std::mem::take(&mut self.word));
            }
            self.show();
        }
        if let Some(ui) = &self.window {
            window::bring_forward(ui, self.state.settings.theme);
        }
    }

    /// The keys, the tray and the window after any change.
    fn update(&mut self) {
        self.keys.order(self.state.order());
        self.look();
        self.show_tray();
        self.show();
    }

    fn show_tray(&self) {
        let look = match (self.seen.recording, self.state.paused) {
            (true, _) => Look::Recording,
            (false, true) => Look::Paused,
            (false, false) => Look::Usual,
        };
        if let Some(tray) = &self.tray {
            tray.show(look, self.state.settings.ui_language);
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
        let settings = self.window.as_ref().filter(|ui| window::has_keyboard(ui));
        if strip.show(front_window) {
            // A Mac gives the keyboard to a window that is shown, if Tyts is in front.
            settings.inspect(|ui| window::take_keyboard(ui));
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
                old_words: self.count_old_words(),
                taken_old: self.taken_old,
                words_full: self.words_full,
            };
            window::show(ui, &view);
        }
    }

    /// Those already here are not offered.
    fn count_old_words(&self) -> usize {
        let old = self.old_words.clone();
        old.map_or(0, |old| take_over(&mut self.state.settings.clone(), old))
    }

    fn check(&mut self) {
        let mut changed = self.keys.check();
        if changed && self.keys.hearing() != Hearing::Works {
            self.state.give_up_recording();
            // No key can end the phrase any more.
            let does = self.state.dictation.finish();
            self.perform(does);
        }
        if self.window.is_some() {
            let old_tyts = old::running();
            changed |= old_tyts != self.old_tyts;
            self.old_tyts = old_tyts;
            let microphone = access(Permission::Microphone);
            changed |= microphone != self.microphone;
            self.microphone = microphone;
        }
        if changed {
            self.update();
        }
    }

    fn heard(&mut self, heard: Heard) {
        if self.state.dictation.leaving() && !matches!(heard, Heard::Told(..)) {
            return;
        }
        match heard {
            Heard::Pressed(Action::OpenWindow, _) => return self.open_window(),
            Heard::Pressed(Action::Pause, _) => self.pause(),
            Heard::Pressed(Action::Again, _) => {
                let last = self.phrases.list().first();
                let does = self.state.dictation.again(last.map(|p| p.text.as_str()));
                self.perform(does);
            }
            Heard::Pressed(Action::Dictate, _) if !self.may_record() => return,
            Heard::Told(number, Told::Copied(done)) => return self.copied(number, done),
            Heard::Told(number, Told::GivenBack) => {
                self.worker.given_back(number);
                return self.use_clipboard();
            }
            Heard::Told(phrase, _) if !self.worker.is_current(phrase) => return,
            Heard::Released(..)
            | Heard::Cancelled(_)
            | Heard::Pressed(Action::Dictate, _)
            | Heard::Escape
            | Heard::Missed
            | Heard::Told(..) => {
                let does = self.state.dictate(heard);
                self.perform(does);
            }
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

    fn pause(&mut self) {
        self.state.paused = !self.state.paused;
        if self.state.paused {
            let does = self.state.dictation.give_up();
            self.perform(does);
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

    fn copy(&mut self, at: jiff::Timestamp) {
        let Some(text) = self.phrases.text(at).map(str::to_owned) else {
            return;
        };
        self.phrases.copied = None;
        self.copying = (self.copying.0 + 1, Some(at));
        self.worker.copy(self.copying.0, text);
    }

    fn copied(&mut self, number: u64, done: bool) {
        let (last, Some(at)) = self.copying else {
            return;
        };
        if number != last {
            return;
        }
        self.phrases.copied = Some((at, done));
        self.copied.stop();
        if done {
            self.copied.start(TimerMode::SingleShot, COPIED, || {
                later(|app| {
                    app.phrases.copied = None;
                    app.show();
                });
            });
        }
        self.show();
    }

    /// The fields do what they wait for, as soon as no other thread is at the clipboard.
    fn use_clipboard(&mut self) {
        if self.clips.is_empty() {
            return;
        }
        if !self.worker.clipboard_is_free() {
            return self.worker.free_clipboard();
        }
        for (what, number) in std::mem::take(&mut self.clips) {
            if let Some(ui) = &self.window {
                window::use_clipboard(ui, what, number);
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
            match what {
                Do::Open => self.worker.open(),
                Do::Finish => {
                    let words = word_entries(&self.state.settings);
                    self.worker.finish(Wanted {
                        among: self.state.languages(),
                        hints: hints(&words).into_iter().map(str::to_owned).collect(),
                    });
                }
                Do::Drop => self.worker.give_up(),
                Do::Type { text, heard } => {
                    let (worker, ui) = (&self.worker, &self.window);
                    let paste = |text: String| type_out(worker, ui.as_ref(), text);
                    if !keep_and_type(self.phrases.log.as_mut(), text, heard, paste) {
                        self.state.dictation.not_kept();
                    }
                }
                // The space is for the next word, as after a phrase.
                Do::Paste(text) => {
                    type_out(&self.worker, self.window.as_ref(), text + " ");
                }
                Do::Keep { text, heard } => {
                    if !keep(self.phrases.log.as_mut(), text, heard) {
                        eprintln!("tyts: {:?}", Trouble::NotKept);
                    }
                }
                Do::Say(trouble) => {
                    eprintln!("tyts: {trouble:?}");
                    self.badge.tell(trouble);
                }
                Do::Quit => {
                    let _ = slint::quit_event_loop();
                }
            }
        }
    }

    /// Out of sight at once, though a phrase already said may still be on its way.
    fn leave(&mut self) {
        LEAVES.store(true, Ordering::SeqCst);
        self.tray = None;
        self.window = None;
        self.leaving.start(TimerMode::SingleShot, LEAVING, || {
            later(|app| {
                let does = app.state.dictation.waited();
                app.perform(does);
            });
        });
        let does = self.state.leave();
        self.perform(does);
        self.update();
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
            Pick::Quit => self.leave(),
        }
    }

    fn asked(&mut self, asked: Asked) {
        if self.state.dictation.leaving() {
            return;
        }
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
            Asked::TakeOld => {
                if let Some(old) = self.old_words.take() {
                    self.state
                        .change(|s| self.taken_old = Some(take_over(s, old)));
                }
            }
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
            Asked::Clipboard(what, number) => {
                self.clips.push((what, number));
                // Otherwise it is asked for already.
                if self.clips.len() == 1 {
                    self.use_clipboard();
                }
                return;
            }
            Asked::OpenAccess => return open_access_settings(Permission::Accessibility),
            Asked::Closed => {
                if let Some(ui) = self.window.take() {
                    self.word = window::new_word(&ui);
                }
                window::give_front_back();
                self.old_words = None;
                self.taken_old = None;
                self.words_full = false;
                self.clips.clear();
                self.phrases.outcome = None;
                self.state.give_up_recording();
            }
        }
        self.update();
    }
}

/// Types where the person is. A field of Tyts itself gets the text without the clipboard, which
/// on a Mac the main thread may not read while the worker has it.
fn type_out(worker: &Worker, ui: Option<&AppWindow>, text: String) {
    let Some(ui) = ui.filter(|ui| window::has_keyboard(ui)) else {
        return worker.paste(text);
    };
    let number = worker.typed_here();
    let landed = window::type_here(ui, &text);
    later(move |app| app.heard(Heard::Told(number, Told::Typed(landed))));
}
