//! The settings window: what it shows, and what the person asks for in it.
//! It lives while it is open: closed, it is dropped with everything it holds.

use std::rc::Rc;

use jiff::{Timestamp, tz::TimeZone};
use slint::platform::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, PlatformError, SharedString, VecModel,
};
use tyts_core::{Found, Hotkey, Lang, Mod, Theme, phrase, phrases};
use tyts_platform::Access;

use crate::keys::{Action, Hearing};
use crate::phrases::{Phrases, when_said};
use crate::state::{Problem, State, own_words};
use crate::{
    AppWindow, Fields, FixLine, FixStep, KeyLine, NoticeLine, PairLine, PhraseLine, T, ThemeChoice,
    WordLine,
};

/// The person's wish. Whoever carries it out does so after the window's own call has ended:
/// the wish may be to drop the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    Language(Lang),
    Theme(Theme),
    Native(&'static str),
    Record(Action),
    StopRecording,
    Clear(Action),
    OpenAccess,
    Closed,
    /// The badge while dictating: shown or not.
    Badge,
    Microphone,
    TakeOld,
    AddWord {
        word: String,
        heard: String,
    },
    RemoveWord(String),
    ClearWords,
    /// By what it is heard as.
    RemovePair(String),
    ClearPairs,
    Copy(Timestamp),
    StartFix(Timestamp),
    Fix(Timestamp, String),
    /// What is written of it so far.
    Write(Timestamp, String),
    StopFix(Timestamp),
    Remember,
    RemovePhrase(Timestamp),
    ClearPhrases,
    /// A field wants the clipboard. The number is for the answer.
    Clipboard(Clip, i32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clip {
    Copy,
    Cut,
    Paste,
}

/// Everything the window shows.
pub struct View<'a> {
    pub state: &'a State,
    pub hearing: Hearing,
    pub old_tyts: bool,
    pub phrases: &'a Phrases,
    pub microphone: Access,
    /// How many words and corrections old Tyts has that are not here.
    pub old_words: usize,
    /// How many were taken over since the window opened.
    pub taken_old: Option<usize>,
    /// The last word did not fit in the list.
    pub words_full: bool,
}

pub fn create(ask: impl Fn(Asked) + 'static) -> Result<AppWindow, PlatformError> {
    let ui = AppWindow::new()?;
    ui.global::<T>()
        .on_t(|key, lang| say(&key, lang_at(lang)).into());
    ui.global::<T>()
        .on_fill(|key, lang, text| fill(&say(&key, lang_at(lang)), &text).into());
    let ask = Rc::new(ask);
    let asks = |wish: fn(usize) -> Option<Asked>| {
        let ask = ask.clone();
        move |i: i32| {
            if let Some(asked) = usize::try_from(i).ok().and_then(wish) {
                ask(asked);
            }
        }
    };
    ui.on_language_chosen(asks(|i| Lang::ALL.get(i).copied().map(Asked::Language)));
    ui.on_theme_chosen(asks(|i| THEMES.get(i).map(|t| Asked::Theme(t.0))));
    ui.on_native_chosen(asks(|i| native_codes().nth(i).map(Asked::Native)));
    ui.on_record(asks(|i| Action::ALL.get(i).copied().map(Asked::Record)));
    ui.on_clear(asks(|i| Action::ALL.get(i).copied().map(Asked::Clear)));
    let on = |asked: Asked| {
        let ask = ask.clone();
        move || ask(asked.clone())
    };
    ui.on_cancel(on(Asked::StopRecording));
    ui.on_open_access(on(Asked::OpenAccess));
    ui.on_badge_toggled(on(Asked::Badge));
    ui.on_microphone_asked(on(Asked::Microphone));
    ui.on_old_taken(on(Asked::TakeOld));
    ui.on_words_cleared(on(Asked::ClearWords));
    ui.on_pairs_cleared(on(Asked::ClearPairs));
    ui.on_pair_remembered(on(Asked::Remember));
    ui.on_phrases_cleared(on(Asked::ClearPhrases));
    let with = |wish: fn(String) -> Asked| {
        let ask = ask.clone();
        move |text: SharedString| ask(wish(text.into()))
    };
    ui.on_word_removed(with(Asked::RemoveWord));
    ui.on_pair_removed(with(Asked::RemovePair));
    let asks = ask.clone();
    ui.on_word_added(move |word, heard| {
        asks(Asked::AddWord {
            word: word.into(),
            heard: heard.into(),
        });
    });
    let of = |wish: fn(Timestamp) -> Asked| {
        let ask = ask.clone();
        move |name: SharedString| {
            if let Ok(at) = name.parse() {
                ask(wish(at));
            }
        }
    };
    ui.on_phrase_copied(of(Asked::Copy));
    ui.on_phrase_fixing(of(Asked::StartFix));
    ui.on_phrase_removed(of(Asked::RemovePhrase));
    ui.on_fix_stopped(of(Asked::StopFix));
    let asks = ask.clone();
    ui.on_phrase_fixed(move |name, text| {
        if let Ok(at) = name.parse() {
            asks(Asked::Fix(at, text.into()));
        }
    });
    let asks = ask.clone();
    ui.on_phrase_written(move |name, text| {
        if let Ok(at) = name.parse() {
            asks(Asked::Write(at, text.into()));
        }
    });
    let asks = ask.clone();
    ui.global::<Fields>().on_clipboard(move |what, number| {
        let what = match what.as_str() {
            "c" => Clip::Copy,
            "x" => Clip::Cut,
            _ => Clip::Paste,
        };
        asks(Asked::Clipboard(what, number));
    });
    let closed = on(Asked::Closed);
    ui.window().on_close_requested(move || {
        closed();
        CloseRequestResponse::HideWindow
    });
    // The hook must not keep keys meant for another program.
    let left = on(Asked::StopRecording);
    ui.window().on_winit_window_event(move |_, event| {
        if let winit::event::WindowEvent::Focused(false) = event {
            left();
        }
        EventResult::Propagate
    });
    Ok(ui)
}

/// Opens the window or brings it to the front.
pub fn bring_forward(ui: &AppWindow, theme: Theme) {
    ui.window().set_minimized(false);
    if let Err(e) = ui.show() {
        eprintln!("tyts: the window did not open: {e}");
    }
    dress(ui, theme);
    // winit does this only for a window already on the screen, and a new one is not there yet.
    // The newer `activate` only asks the program in front to give way.
    #[cfg(target_os = "macos")]
    if let Some(main) = objc2::MainThreadMarker::new() {
        #[allow(deprecated)]
        objc2_app_kit::NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
    }
    take_keyboard(ui);
}

pub fn has_keyboard(ui: &AppWindow) -> bool {
    ui.window().with_winit_window(|w| w.has_focus()) == Some(true)
}

pub fn take_keyboard(ui: &AppWindow) {
    ui.window().with_winit_window(|w| w.focus_window());
}

/// Types into the field the person is in. False: they are in none.
pub fn type_here(ui: &AppWindow, text: &str) -> bool {
    let fields = ui.global::<Fields>();
    fields.set_written(false);
    press(ui, text);
    fields.get_written()
}

/// The clipboard is free: the field that wanted it does so, if the person is still in it and
/// nothing there has changed.
pub fn use_clipboard(ui: &AppWindow, what: Clip, number: i32) {
    ui.global::<Fields>().set_answer(number);
    // In widgets.slint, TextField. No keyboard has these letters.
    press(
        ui,
        match what {
            Clip::Copy => "\u{e043}",
            Clip::Cut => "\u{e058}",
            Clip::Paste => "\u{e056}",
        },
    );
}

fn press(ui: &AppWindow, text: &str) {
    let text = SharedString::from(text);
    let window = ui.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

/// What the person writes in the fields for a new word: it, and what it is heard as.
#[derive(Default)]
pub struct NewWord(SharedString, SharedString);

pub fn new_word(ui: &AppWindow) -> NewWord {
    NewWord(ui.get_word(), ui.get_heard())
}

pub fn write_word(ui: &AppWindow, NewWord(word, heard): NewWord) {
    ui.set_word(word);
    ui.set_heard(heard);
}

/// The word is in the list: the fields are for the next one.
pub fn word_taken(ui: &AppWindow) {
    write_word(ui, NewWord::default());
}

/// The program that was in front before the window gets the keyboard again. Windows does it itself.
pub fn give_front_back() {
    #[cfg(target_os = "macos")]
    if let Some(main) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(main).hide(None);
    }
}

/// The title bar in Tyts's theme: the system draws it.
pub fn dress(ui: &AppWindow, theme: Theme) {
    ui.window().with_winit_window(|w| {
        w.set_theme(match theme {
            Theme::System => None,
            Theme::Light => Some(winit::window::Theme::Light),
            Theme::Dark => Some(winit::window::Theme::Dark),
        });
    });
}

pub fn show(ui: &AppWindow, view: &View) {
    let settings = &view.state.settings;
    let lang = settings.ui_language;
    let index = Lang::ALL
        .iter()
        .position(|l| *l == lang)
        .unwrap_or_default();
    ui.global::<T>().set_lang(index as i32);
    ui.global::<crate::Theme>()
        .set_choice(theme_choice(settings.theme));
    ui.set_native_names(model(
        native_codes().map(|code| SharedString::from(say(&format!("{NATIVE}{code}"), lang))),
    ));
    let native = native_codes().position(|code| code == settings.native);
    ui.set_native_index(native.map_or(-1, |i| i as i32));
    ui.set_window_key(key_line(view.state, Action::OpenWindow));
    ui.set_pause_key(key_line(view.state, Action::Pause));
    ui.set_can_record(view.hearing == Hearing::Works);
    ui.set_old_tyts(view.old_tyts);
    let hint = match view.state.recording {
        None => String::new(),
        Some(_) if cfg!(target_os = "macos") => say("keys.hintMac", lang),
        Some(_) => say("keys.hintWin", lang),
    };
    ui.set_hint(hint.into());
    ui.set_notices(model(notices(view).into_iter()));
    show_dictation(ui, view);
}

fn show_dictation(ui: &AppWindow, view: &View) {
    let settings = &view.state.settings;
    let lang = settings.ui_language;
    ui.set_dictate_key(key_line(view.state, Action::Dictate));
    ui.set_again_key(key_line(view.state, Action::Again));
    ui.set_badge(settings.dictation_badge);
    let (microphone, button) = match view.microphone {
        Access::Allowed => (String::new(), String::new()),
        Access::NotAsked => (say("access.askMicrophone", lang), say("access.allow", lang)),
        Access::Denied => (
            say("access.microphone", lang),
            say("access.openSettings", lang),
        ),
    };
    ui.set_microphone(microphone.into());
    ui.set_microphone_button(button.into());
    let counted = |key: &str, count: usize| fill(&say(key, lang), &count.to_string());
    let take = (view.old_words > 0).then(|| counted("dictate.takeOld", view.old_words));
    ui.set_take_old(take.unwrap_or_default().into());
    let taken = view.taken_old.map(|n| counted("dictate.takenOld", n));
    ui.set_taken_old(taken.unwrap_or_default().into());
    let full = view
        .words_full
        .then(|| counted("vocab.full", settings.vocabulary.len()));
    ui.set_words_full(full.unwrap_or_default().into());

    let words = own_words(settings).map(|(word, heard)| WordLine {
        word: word.into(),
        heard: heard.into(),
    });
    renew(&ui.get_words(), words.collect(), PartialEq::eq, |m| {
        ui.set_words(m)
    });
    // The newest first, as the phrases are.
    let learned = settings.corrections.iter().rev().map(|c| PairLine {
        heard: c.heard.as_str().into(),
        right: c.right.as_str().into(),
    });
    renew(&ui.get_learned(), learned.collect(), PartialEq::eq, |m| {
        ui.set_learned(m)
    });

    let (now, zone) = (Timestamp::now(), TimeZone::system());
    let lines = view.phrases.lines().into_iter().map(|line| {
        let copied = view.phrases.copied.filter(|c| c.0 == line.at).map(|c| c.1);
        let phrase = line.phrase;
        let said = phrase.and_then(|p| p.heard.as_deref());
        PhraseLine {
            name: line.at.to_string().into(),
            when: when_said(line.at, now, &zone, lang).into(),
            text: phrase.map(|p| p.text.as_str()).unwrap_or_default().into(),
            said: said.unwrap_or_default().into(),
            copied: copied == Some(true),
            not_copied: copied == Some(false),
            fixing: line.draft.is_some(),
            draft: line.draft.unwrap_or_default().into(),
            begun: view.phrases.begun == Some(line.at),
            gone: phrase.is_none(),
        }
    });
    let one = |a: &PhraseLine, b: &PhraseLine| a.name == b.name;
    renew(&ui.get_phrases(), lines.collect(), one, |m| {
        ui.set_phrases(m);
    });
    ui.set_phrase_count(view.phrases.list().len() as i32);
    ui.set_phrases_not_saved(view.phrases.save_failed);
    ui.set_fixing(fix_line(view.phrases, lang));
}

fn fix_line(phrases: &Phrases, lang: Lang) -> FixLine {
    let Some((at, found)) = &phrases.outcome else {
        return FixLine::default();
    };
    let (step, text) = match found {
        Found::Pair(pair) => {
            let ask = say("dictate.rememberPair", lang);
            // One at a time: a word of the person's may look like the other's place.
            let text = ask
                .split("{heard}")
                .map(|part| part.replace("{right}", &pair.right))
                .collect::<Vec<_>>()
                .join(&pair.heard);
            (FixStep::Ask, text)
        }
        Found::Nothing => (FixStep::Told, say("dictate.fixSaved", lang)),
        Found::TooBig => (FixStep::Told, say("dictate.fixBig", lang)),
        Found::TooShort => (FixStep::Told, say("dictate.fixShort", lang)),
    };
    FixLine {
        step,
        name: at.to_string().into(),
        text: text.into(),
    }
}

/// Puts `new` in the model, touching only the lines that changed: a line made anew loses the
/// keyboard. `one`: they are the same line, whatever changed in it.
fn renew<A: Clone + PartialEq + 'static>(
    now: &ModelRc<A>,
    new: Vec<A>,
    one: impl Fn(&A, &A) -> bool,
    set: impl FnOnce(ModelRc<A>),
) {
    let Some(lines) = now.as_any().downcast_ref::<VecModel<A>>() else {
        return set(ModelRc::new(VecModel::from(new)));
    };
    for i in (0..lines.row_count()).rev() {
        let gone = |old: A| !new.iter().any(|n| one(n, &old));
        if lines.row_data(i).is_some_and(gone) {
            lines.remove(i);
        }
    }
    let count = new.len();
    for (i, line) in new.into_iter().enumerate() {
        match lines.row_data(i) {
            Some(old) if old == line => {}
            Some(old) if one(&old, &line) => lines.set_row_data(i, line),
            _ => lines.insert(i, line),
        }
    }
    while lines.row_count() > count {
        lines.remove(count);
    }
}

const THEMES: [(Theme, ThemeChoice); 3] = [
    (Theme::System, ThemeChoice::System),
    (Theme::Light, ThemeChoice::Light),
    (Theme::Dark, ThemeChoice::Dark),
];

pub fn theme_choice(theme: Theme) -> ThemeChoice {
    let choice = THEMES.iter().find(|t| t.0 == theme);
    choice.map_or(ThemeChoice::System, |t| t.1)
}

const NATIVE: &str = "lang.";

fn native_codes() -> impl Iterator<Item = &'static str> {
    phrases::keys().filter_map(|key| key.strip_prefix(NATIVE))
}

fn model<A: Clone + 'static>(items: impl Iterator<Item = A>) -> ModelRc<A> {
    ModelRc::new(VecModel::from_iter(items))
}

fn lang_at(index: i32) -> Lang {
    let index = usize::try_from(index).unwrap_or_default();
    Lang::ALL.get(index).copied().unwrap_or(Lang::En)
}

/// A phrase; its key when there is none, which the tests do not let happen.
pub fn say(key: &str, lang: Lang) -> String {
    phrase(key, lang).unwrap_or(key).to_owned()
}

/// The phrase with its one {place} taken by `text`.
fn fill(phrase: &str, text: &str) -> String {
    match (phrase.find('{'), phrase.find('}')) {
        (Some(from), Some(to)) => [&phrase[..from], text, &phrase[to + 1..]].concat(),
        _ => phrase.to_owned(),
    }
}

fn key_line(state: &State, action: Action) -> KeyLine {
    let lang = state.settings.ui_language;
    let label = |key: Hotkey| key.label(cfg!(target_os = "macos"), lang);
    let taken = state.taken.as_ref().filter(|t| t.action == action);
    let recording = state.recording.as_ref().filter(|r| r.action == action);
    KeyLine {
        key: state.hotkey(action).map(label).unwrap_or_default().into(),
        recording: recording.is_some(),
        so_far: recording
            .and_then(|r| r.copied)
            .map(|_| copied_once(cfg!(target_os = "macos"), lang))
            .unwrap_or_default()
            .into(),
        note: taken
            .map(|t| {
                let by = match t.by {
                    Action::OpenWindow => say("keys.useWindow", lang),
                    Action::Pause => say("keys.usePause", lang),
                    Action::Dictate => say("keys.useDictate", lang),
                    Action::Again => say("keys.useAgain", lang),
                };
                say("keys.taken", lang)
                    .replace("{key}", &label(t.hotkey.clone()))
                    .replace("{use}", &by)
            })
            .unwrap_or_default()
            .into(),
    }
}

/// Ctrl+C pressed once: more is to come.
fn copied_once(mac: bool, lang: Lang) -> String {
    let copy = Hotkey::Key {
        mods: vec![Mod::Control],
        vk: 0x43,
    };
    format!("{} …", copy.label(mac, lang))
}

fn notices(view: &View) -> Vec<NoticeLine> {
    let lang = view.state.settings.ui_language;
    let line = |text: String| NoticeLine {
        text: text.into(),
        button: SharedString::new(),
    };
    let mut lines = Vec::new();
    match view.hearing {
        Hearing::Works => {}
        Hearing::NotAllowed => lines.push(NoticeLine {
            button: say("access.openSettings", lang).into(),
            ..line(say("access.keys", lang))
        }),
        Hearing::Failed => lines.push(line(say("keys.hookFailed", lang))),
    }
    match &view.state.problem {
        None => {}
        Some(Problem::Broken { kept }) => {
            let kept = kept.display().to_string();
            lines.push(line(say("settings.broken", lang).replace("{file}", &kept)));
        }
        Some(Problem::Unreadable) => lines.push(line(say("settings.unreadable", lang))),
    }
    if view.state.save_failed {
        lines.push(line(say("settings.saveFailed", lang)));
    }
    lines
}

#[cfg(test)]
pub use tests::{draw_to_memory, save as save_picture, size_in_memory};

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{LogicalPosition, LogicalSize, PhysicalSize, Rgba8Pixel, SharedPixelBuffer};

    use tyts_core::{Correction, PhraseLog};

    use crate::Page;

    /// Draws to memory: no screen and no permission needed.
    struct NoScreen(Rc<MinimalSoftwareWindow>);

    impl Platform for NoScreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }

        fn clipboard_text(&self, _: slint::platform::Clipboard) -> Option<String> {
            BOARD.with(|b| {
                let text = b.take();
                b.set(text.clone());
                text
            })
        }

        fn set_clipboard_text(&self, text: &str, _: slint::platform::Clipboard) {
            BOARD.set(Some(text.into()));
        }
    }

    thread_local! {
        static BOARD: std::cell::Cell<Option<String>> = const { std::cell::Cell::new(None) };
    }

    /// For the one window of a test.
    pub fn draw_to_memory() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(NoScreen(window))).unwrap();
    }

    pub fn size_in_memory(window: &slint::Window, width: u32, height: u32) {
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        window.set_size(PhysicalSize::new(width * 2, height * 2));
        let size = LogicalSize::new(width as f32, height as f32);
        window.dispatch_event(WindowEvent::Resized { size });
    }

    struct Desk {
        ui: AppWindow,
        state: State,
        hearing: Hearing,
        old_tyts: bool,
        phrases: Phrases,
        microphone: Access,
        old_words: usize,
        taken_old: Option<usize>,
        words_full: bool,
        asked: Rc<RefCell<Vec<Asked>>>,
    }

    impl Desk {
        fn new(width: u32, height: u32) -> Desk {
            draw_to_memory();
            let asked = Rc::new(RefCell::new(Vec::new()));
            let asks = asked.clone();
            let ui = create(move |a| asks.borrow_mut().push(a)).unwrap();
            size_in_memory(ui.window(), width, height);
            ui.window()
                .dispatch_event(WindowEvent::WindowActiveChanged(true));
            ui.show().unwrap();
            let desk = Desk {
                ui,
                state: State::load(None),
                hearing: Hearing::Works,
                old_tyts: false,
                phrases: Phrases::default(),
                microphone: Access::Allowed,
                old_words: 0,
                taken_old: None,
                words_full: false,
                asked,
            };
            desk.show();
            desk
        }

        fn view(&self) -> View<'_> {
            View {
                state: &self.state,
                hearing: self.hearing,
                old_tyts: self.old_tyts,
                phrases: &self.phrases,
                microphone: self.microphone,
                old_words: self.old_words,
                taken_old: self.taken_old,
                words_full: self.words_full,
            }
        }

        fn show(&self) {
            show(&self.ui, &self.view());
        }

        /// The page of dictation, high enough to be seen whole, with a word, a correction and
        /// the phrases said.
        fn dictation(said: &[&str]) -> (tempfile::TempDir, Desk) {
            let mut d = Desk::new(860, 1500);
            let dir = d.say(said);
            d.state.settings.dictate_key = "F9".into();
            d.state.settings.again_key = "F10".into();
            d.state.settings.vocabulary = vec!["Tyts (tits, teets)".into()];
            d.state.settings.corrections = vec![pair("sloan", "Slint")];
            d.ui.set_page(Page::Dictation);
            d.show();
            (dir, d)
        }

        /// The last of them is the newest.
        fn say(&mut self, said: &[&str]) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            let mut log = PhraseLog::load(&dir.path().join("dictation.json"));
            for text in said {
                log.add((*text).into(), None).unwrap();
            }
            self.phrases.log = Some(log);
            dir
        }

        fn at(&self, i: usize) -> Timestamp {
            self.phrases.list()[i].at
        }

        /// Everything the page asks for, by the mouse alone.
        fn page_asks(&self) -> Vec<Asked> {
            let mut all = Vec::new();
            for y in (5..1500).step_by(12) {
                for x in (210..860).step_by(24) {
                    self.click((x, y));
                    for asked in self.asked() {
                        if !all.contains(&asked) {
                            all.push(asked);
                        }
                    }
                }
            }
            all
        }

        /// The same with Tab and Enter.
        fn keyboard_asks(&self, tabs: usize) -> Vec<Asked> {
            let mut all = Vec::new();
            for _ in 0..tabs {
                self.press(Key::Tab);
                self.press(Key::Return);
                all.extend(self.asked());
                // A press on "General" or "Keys" leaves the page.
                self.ui.set_page(Page::Dictation);
            }
            all
        }

        fn type_text(&self, text: &str) {
            for letter in text.chars() {
                self.press(letter);
            }
        }

        /// The keyboard goes to the field for a word: it is the only one with `label`.
        fn click_field(&self, field: Field) {
            let empty = |d: &Desk| (d.ui.get_word(), d.ui.get_heard());
            let was = empty(self);
            for y in (5..1500).step_by(9) {
                for x in [230, 500] {
                    self.click((x, y));
                    self.press("~");
                    self.asked();
                    let now = empty(self);
                    let hit = match field {
                        Field::Word => now.0 != was.0,
                        Field::Heard => now.1 != was.1,
                    };
                    self.ui.set_word(was.0.clone());
                    self.ui.set_heard(was.1.clone());
                    slint::platform::update_timers_and_animations();
                    if hit {
                        return;
                    }
                }
            }
            panic!("no field");
        }

        fn picture(&self) -> SharedPixelBuffer<Rgba8Pixel> {
            self.show();
            slint::platform::update_timers_and_animations();
            self.ui.window().take_snapshot().unwrap()
        }

        fn press(&self, key: impl Into<SharedString>) {
            let text = key.into();
            let window = self.ui.window();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }

        fn shortcut(&self, key: &str) {
            let window = self.ui.window();
            let text = SharedString::from(Key::Control);
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            self.press(key);
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }

        fn click(&self, (x, y): (u32, u32)) {
            let position = LogicalPosition::new(x as f32, y as f32);
            let button = PointerEventButton::Left;
            let window = self.ui.window();
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
        }

        /// What clicks all over `page` ask for, each thing once, in the order of reading.
        fn clicks_ask(&self, page: Page) -> Vec<Asked> {
            let mut all = Vec::new();
            for point in points() {
                self.ui.set_page(page);
                self.click(point);
                for asked in self.asked() {
                    if !all.contains(&asked) {
                        all.push(asked);
                    }
                }
                // The list, when that opened it.
                self.press(Key::Escape);
            }
            all
        }

        /// Where the list of languages opens: only there the keys after the click choose.
        fn list(&self) -> (u32, u32) {
            let opens = |point: &(u32, u32)| {
                self.ui.set_page(Page::General);
                self.click(*point);
                self.press(Key::DownArrow);
                self.press(Key::Return);
                self.asked().iter().any(|a| matches!(a, Asked::Native(_)))
            };
            points().find(opens).expect("the list")
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.take()
        }

        /// What the fields wanted of the clipboard.
        fn clips(&self) -> Vec<(Clip, i32)> {
            let clip = |asked| match asked {
                Asked::Clipboard(what, number) => Some((what, number)),
                _ => None,
            };
            self.asked().into_iter().filter_map(clip).collect()
        }

        /// The clipboard is free.
        fn answer(&self) {
            slint::platform::update_timers_and_animations();
            for (what, number) in self.clips() {
                use_clipboard(&self.ui, what, number);
            }
            slint::platform::update_timers_and_animations();
        }

        /// What was written goes where the program keeps it.
        fn write(&mut self) {
            for asked in self.asked() {
                if let Asked::Write(at, text) = asked {
                    self.phrases.write(at, text);
                }
            }
        }

        /// Letters in the theme's red: nothing else on the page has them.
        fn tells_too_late(&self) -> bool {
            let red = |p: &Rgba8Pixel| (p.r, p.g, p.b) == (0xc4, 0x2b, 0x1c);
            self.picture().as_slice().iter().any(red)
        }
    }

    const PAGES: [(Page, &str); 2] = [(Page::General, "general"), (Page::Keys, "keys")];

    const SHOT_THEMES: [(Theme, &str); 2] = [(Theme::Light, "light"), (Theme::Dark, "dark")];

    enum Field {
        Word,
        Heard,
    }

    fn pair(heard: &str, right: &str) -> Correction {
        Correction {
            heard: heard.into(),
            right: right.into(),
        }
    }

    /// Close enough together to hit the smallest thing there is to click.
    fn points() -> impl Iterator<Item = (u32, u32)> {
        (5..560)
            .step_by(12)
            .flat_map(|y| (5..860).step_by(20).map(move |x| (x, y)))
    }

    pub fn save(picture: &SharedPixelBuffer<Rgba8Pixel>, file: &Path) {
        let out = fs::File::create(file).unwrap();
        let mut png = png::Encoder::new(out, picture.width(), picture.height());
        png.set_color(png::ColorType::Rgba);
        png.write_header()
            .unwrap()
            .write_image_data(picture.as_bytes())
            .unwrap();
    }

    /// Every `"key"` after `before` in the files of `folder`.
    fn keys_in(folder: &str, before: &str) -> Vec<String> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
        let mut keys = Vec::new();
        for file in fs::read_dir(folder).unwrap() {
            let text = fs::read_to_string(file.unwrap().path()).unwrap();
            for line in text.lines().filter(|l| !l.trim().starts_with("//")) {
                for rest in line.split(before).skip(1) {
                    keys.push(rest.split('"').next().unwrap().to_owned());
                }
            }
        }
        keys
    }

    #[test]
    fn every_phrase_named_is_in_the_table() {
        let named = [
            keys_in("ui", "T.t(\""),
            keys_in("ui", "T.fill(\""),
            keys_in("src", "say(\""),
            keys_in("src", "counted(\""),
        ]
        .concat();
        assert!(named.len() > 25, "{}", named.len());
        for key in named {
            assert!(phrases::keys().any(|k| k == key), "{key}");
        }
    }

    #[test]
    fn no_phrase_is_written_in_the_windows_themselves() {
        for before in [
            " text: \"",
            " label: \"",
            " title: \"",
            "accessible-label: \"",
        ] {
            assert_eq!(keys_in("ui", before), [""; 0]);
        }
    }

    #[test]
    fn tab_reaches_everything_and_the_keyboard_works_it() {
        let d = Desk::new(860, 560);
        // The three pages, then the interface's language.
        for _ in 0..4 {
            d.press(Key::Tab);
        }
        d.press(Key::RightArrow);
        assert_eq!(d.asked(), [Asked::Language(Lang::ALL[1])]);
        d.press(Key::Tab);
        d.press(Key::RightArrow);
        assert_eq!(d.asked(), [Asked::Theme(Theme::Light)]);
        d.press(Key::Tab);
        // The list opens on the choice, Ukrainian; the next line is Russian.
        d.press(Key::Return);
        d.press(Key::DownArrow);
        d.press(Key::Return);
        assert_eq!(d.asked(), [Asked::Native("ru")]);

        for _ in 0..3 {
            d.press(Key::Tab);
        }
        d.press(Key::Return);
        assert_eq!(d.ui.get_page(), Page::Keys);
        // Leaving a page gives up a recording.
        assert_eq!(d.asked(), [Asked::StopRecording]);
        d.press(Key::Tab);
        d.press(Key::Space);
        assert_eq!(d.asked(), [Asked::Record(Action::OpenWindow)]);
        d.press(Key::Tab);
        d.press(Key::Return);
        assert_eq!(d.asked(), [Asked::Record(Action::Pause)]);
    }

    #[test]
    fn a_click_chooses_from_the_list() {
        let mut d = Desk::new(860, 560);
        let codes: Vec<_> = native_codes().collect();
        // The first is chosen, so the list opens on its top.
        d.state.settings.native = codes[0].into();
        d.show();
        let (x, y) = d.list();
        let mut chosen = Vec::new();
        // From the list's box down past its end: a click there closes the list.
        for below in (30..360).step_by(8) {
            d.click((x, y + below));
            assert_eq!(d.asked(), [], "the list is closed");
            d.click((x, y));
            d.click((x, y + below));
            chosen.extend(d.asked());
        }
        chosen.dedup();
        let shown = codes.iter().take(8).map(|code| Asked::Native(code));
        assert_eq!(chosen, shown.collect::<Vec<_>>());
    }

    #[test]
    fn a_click_works_everything_on_the_general_page() {
        let d = Desk::new(860, 560);
        d.click((60, 141));
        assert_eq!(d.ui.get_page(), Page::Keys);
        d.click((60, 105));
        assert_eq!(d.ui.get_page(), Page::Dictation);
        d.click((60, 70));
        assert_eq!(d.ui.get_page(), Page::General);
        d.asked();
        let asked = d.clicks_ask(Page::General);
        // The choice there is already is not asked for again.
        let now = &d.state.settings;
        for lang in Lang::ALL {
            let changes = lang != now.ui_language;
            assert_eq!(asked.contains(&Asked::Language(lang)), changes);
        }
        for (theme, _) in THEMES {
            let changes = theme != now.theme;
            assert_eq!(asked.contains(&Asked::Theme(theme)), changes);
        }
    }

    #[test]
    fn a_click_works_everything_on_the_keys_page() {
        let mut d = Desk::new(860, 560);
        d.state.settings.window_key = "F9".into();
        d.state.settings.pause_key = "F10".into();
        d.show();
        let buttons = [
            Asked::Record(Action::OpenWindow),
            Asked::Clear(Action::OpenWindow),
            Asked::Record(Action::Pause),
            Asked::Clear(Action::Pause),
            Asked::Record(Action::Dictate),
            Asked::Record(Action::Again),
        ];
        let mut asked = d.clicks_ask(Page::Keys);
        asked.retain(|a| *a != Asked::StopRecording);
        assert_eq!(asked, buttons);

        // The one being recorded has Cancel alone.
        d.state.record(Action::OpenWindow);
        d.show();
        let asked = d.clicks_ask(Page::Keys);
        assert!(asked.contains(&Asked::StopRecording));
        assert_eq!(asked[asked.len() - 4..], buttons[2..]);
        assert!(!asked.contains(&buttons[0]) && !asked.contains(&buttons[1]));

        d.state.give_up_recording();
        d.hearing = Hearing::NotAllowed;
        d.show();
        let asked = d.clicks_ask(Page::Keys);
        assert!(asked.contains(&Asked::OpenAccess));
        assert!(!asked.iter().any(|a| matches!(a, Asked::Record(_))));
    }

    #[test]
    fn while_recording_the_page_tells_which_keys_will_do() {
        let mut d = Desk::new(860, 560);
        d.state.settings.window_key = "F9".into();
        d.show();
        assert_eq!(d.ui.get_hint(), "");
        d.state.record(Action::Pause);
        d.show();
        assert!(d.ui.get_hint().contains("F1–F24"));
        d.state.give_up_recording();
        d.show();
        assert_eq!(d.ui.get_hint(), "");
    }

    #[test]
    fn the_first_copy_stands_where_the_keys_are_asked_for() {
        assert_eq!(copied_once(true, Lang::Uk), "⌘+C …");
        assert_eq!(copied_once(false, Lang::Uk), "Ctrl+C …");

        let mut d = Desk::new(860, 560);
        d.ui.set_page(Page::Keys);
        d.state.record(Action::Pause);
        let asks = d.picture();
        d.state.copied(Some(1000));
        let copied = d.picture();
        assert_ne!(asks.as_bytes(), copied.as_bytes());
        let here = copied_once(cfg!(target_os = "macos"), Lang::En);
        assert_eq!(d.ui.get_pause_key().so_far, here);
        assert_eq!(d.ui.get_window_key().so_far, "");
        d.state.copy_over(1000);
        assert_eq!(asks.as_bytes(), d.picture().as_bytes());
    }

    #[test]
    fn without_the_permission_nothing_is_recorded_and_the_way_to_it_is_shown() {
        let mut d = Desk::new(860, 560);
        d.hearing = Hearing::NotAllowed;
        d.ui.set_page(Page::Keys);
        d.show();
        for _ in 0..4 {
            d.press(Key::Tab);
            d.press(Key::Space);
        }
        let asked = d.asked();
        assert!(asked.contains(&Asked::OpenAccess), "{asked:?}");
        assert!(!asked.iter().any(|a| matches!(a, Asked::Record(_))));
    }

    #[test]
    fn what_is_wrong_is_told() {
        let mut d = Desk::new(860, 560);
        let told = |d: &Desk| notices(&d.view()).len();
        assert_eq!(told(&d), 0);
        d.hearing = Hearing::Failed;
        d.state.save_failed = true;
        d.state.problem = Some(Problem::Broken {
            kept: PathBuf::from("settings.json.broken"),
        });
        assert_eq!(told(&d), 3);
    }

    #[test]
    fn language_and_theme_change_the_open_window() {
        let mut d = Desk::new(860, 560);
        let first = d.picture();
        assert_eq!(first.as_bytes(), d.picture().as_bytes());
        d.state.settings.ui_language = Lang::Uk;
        let second = d.picture();
        assert_ne!(first.as_bytes(), second.as_bytes());
        d.state.settings.theme = Theme::Dark;
        assert_ne!(second.as_bytes(), d.picture().as_bytes());
    }

    #[test]
    fn a_click_works_everything_on_the_dictation_page() {
        let (_dir, d) = Desk::dictation(&["first phrase", "second phrase"]);
        let asked = d.page_asks();
        let word = |word: &str, heard: &str| Asked::AddWord {
            word: word.into(),
            heard: heard.into(),
        };
        let wanted = [
            Asked::Record(Action::Dictate),
            Asked::Clear(Action::Dictate),
            Asked::Record(Action::Again),
            Asked::Clear(Action::Again),
            Asked::Badge,
            Asked::ClearWords,
            word("", ""),
            Asked::RemoveWord("Tyts".into()),
            Asked::ClearPairs,
            Asked::RemovePair("sloan".into()),
            Asked::ClearPhrases,
            Asked::Copy(d.at(0)),
            Asked::StartFix(d.at(0)),
            Asked::RemovePhrase(d.at(0)),
            Asked::Copy(d.at(1)),
            Asked::StartFix(d.at(1)),
            Asked::RemovePhrase(d.at(1)),
        ];
        assert_eq!(asked, wanted);
        // The press on the word itself put it in the fields.
        assert_eq!(d.ui.get_word(), "Tyts");
        assert_eq!(d.ui.get_heard(), "tits, teets");
    }

    #[test]
    fn the_keyboard_works_everything_on_the_dictation_page() {
        let (_dir, mut d) = Desk::dictation(&["a phrase"]);
        // A press on the word leads to the fields; from there Tab comes to its cross.
        d.click_field(Field::Heard);
        d.press(Key::Tab);
        d.press(Key::Tab);
        d.press(Key::Return);
        assert_eq!(d.ui.get_word(), "Tyts");
        for _ in 0..4 {
            d.press(Key::Tab);
        }
        d.press(Key::Return);
        assert_eq!(d.asked(), [Asked::RemoveWord("Tyts".into())]);

        word_taken(&d.ui);
        d.state.settings.vocabulary = vec![];
        d.show();
        let asked = d.keyboard_asks(22);
        for wanted in [
            Asked::Record(Action::Dictate),
            Asked::Clear(Action::Dictate),
            Asked::Record(Action::Again),
            Asked::Clear(Action::Again),
            Asked::Badge,
            Asked::AddWord {
                word: String::new(),
                heard: String::new(),
            },
            Asked::ClearPairs,
            Asked::RemovePair("sloan".into()),
            Asked::ClearPhrases,
            Asked::Copy(d.at(0)),
            Asked::StartFix(d.at(0)),
            Asked::RemovePhrase(d.at(0)),
        ] {
            assert!(asked.contains(&wanted), "{wanted:?}");
        }
    }

    #[test]
    fn with_empty_lists_there_is_nothing_to_clear() {
        let mut d = Desk::new(860, 1500);
        d.state.settings.dictate_key = String::new();
        d.ui.set_page(Page::Dictation);
        d.show();
        let asked = d.page_asks();
        let add = Asked::AddWord {
            word: String::new(),
            heard: String::new(),
        };
        let wanted = [
            Asked::Record(Action::Dictate),
            Asked::Record(Action::Again),
            Asked::Badge,
            add,
        ];
        assert_eq!(asked, wanted);
    }

    #[test]
    fn a_word_is_written_and_added() {
        let (_dir, d) = Desk::dictation(&[]);
        d.click_field(Field::Word);
        d.type_text("Slint");
        d.press(Key::Tab);
        d.type_text("slim, sleet");
        d.press(Key::Return);
        let added = Asked::AddWord {
            word: "Slint".into(),
            heard: "slim, sleet".into(),
        };
        assert_eq!(d.asked(), [added]);
        // Kept until it is known to be in the list.
        assert_eq!(d.ui.get_word(), "Slint");
        word_taken(&d.ui);
        assert_eq!((d.ui.get_word(), d.ui.get_heard()), ("".into(), "".into()));
        d.type_text("x");
        d.press(Key::Escape);
        assert_eq!(d.ui.get_heard(), "");
    }

    #[test]
    fn a_full_list_is_told_and_the_word_stays() {
        let (_dir, mut d) = Desk::dictation(&[]);
        let usual = d.picture();
        d.words_full = true;
        assert_ne!(usual.as_bytes(), d.picture().as_bytes());
        assert!(d.ui.get_words_full().contains('1'));
    }

    #[test]
    fn a_phrase_is_corrected_where_it_stands() {
        let (_dir, mut d) = Desk::dictation(&["call the tits today", "another"]);
        let at = d.at(1);
        d.phrases.start_fix(at);
        d.show();
        slint::platform::update_timers_and_animations();
        // The keyboard is in the field already.
        d.press(Key::End);
        d.type_text("!");
        // A new phrase comes meanwhile, and the window is drawn anew.
        let log = d.phrases.log.as_mut().unwrap();
        log.add("a new one".into(), None).unwrap();
        d.picture();
        d.type_text("?");
        d.press(Key::Return);
        let fixed = Asked::Fix(at, "call the tits today!?".into());
        assert_eq!(d.asked().last(), Some(&fixed));

        d.phrases.fix(at, "call the Tyts today");
        d.show();
        let asked = d.page_asks();
        assert!(asked.contains(&Asked::Remember) && asked.contains(&Asked::StopFix(at)));
        assert_eq!(d.ui.get_fixing().text, "“tits” → “Tyts”");

        d.phrases.start_fix(at);
        d.phrases.fix(at, "call the Tyts right today");
        d.show();
        let asked = d.page_asks();
        assert!(!asked.contains(&Asked::Remember) && asked.contains(&Asked::StopFix(at)));
    }

    #[test]
    fn escape_leaves_the_phrase_as_it_was() {
        let (_dir, mut d) = Desk::dictation(&["a phrase"]);
        let at = d.at(0);
        d.phrases.start_fix(at);
        d.show();
        d.type_text("b");
        d.press(Key::Escape);
        assert_eq!(d.asked().last(), Some(&Asked::StopFix(at)));
        let asked = d.page_asks();
        let saved = |a: &Asked| matches!(a, Asked::Fix(_, text) if text.contains("phrase"));
        assert!(asked.iter().any(saved) && asked.contains(&Asked::StopFix(at)));
    }

    #[test]
    fn a_copy_is_told_when_it_is_made() {
        let (_dir, mut d) = Desk::dictation(&["one", "two"]);
        let usual = d.picture();
        d.phrases.copied = Some((d.at(1), true));
        let made = d.picture();
        assert_ne!(usual.as_bytes(), made.as_bytes());
        d.phrases.copied = Some((d.at(1), false));
        assert_ne!(made.as_bytes(), d.picture().as_bytes());
        assert!(d.ui.get_phrases().row_data(1).unwrap().not_copied);
        assert!(!d.ui.get_phrases().row_data(0).unwrap().not_copied);
    }

    #[test]
    fn a_field_leaves_the_clipboard_to_the_program() {
        let (_dir, d) = Desk::dictation(&[]);
        d.click_field(Field::Word);
        // In a Cyrillic layout the same keys give other letters.
        for keys in ["cxv", "счм"] {
            for key in keys.chars() {
                d.shortcut(&key.to_string());
            }
            let clips = d.clips().into_iter().map(|c| c.0).collect::<Vec<_>>();
            assert_eq!(clips, [Clip::Copy, Clip::Cut, Clip::Paste]);
        }
        assert_eq!(d.ui.get_word(), "");
        BOARD.set(Some("from elsewhere".into()));
        d.shortcut("v");
        d.answer();
        assert_eq!(d.ui.get_word(), "from elsewhere");
    }

    #[test]
    fn a_late_answer_of_the_clipboard_leaves_another_field_alone() {
        let (_dir, d) = Desk::dictation(&[]);
        for key in ["c", "x", "v"] {
            word_taken(&d.ui);
            d.click_field(Field::Word);
            d.type_text("first");
            d.shortcut("a");
            d.shortcut(key);
            d.press(Key::Tab);
            d.type_text("second");
            d.shortcut("a");
            BOARD.set(Some("theirs".into()));
            d.answer();
            assert_eq!(d.ui.get_word(), "first");
            assert_eq!(d.ui.get_heard(), "second");
            assert_eq!(BOARD.take().as_deref(), Some("theirs"), "{key}");
            assert!(d.tells_too_late());
        }
    }

    #[test]
    fn a_late_answer_does_nothing_in_a_field_that_changed() {
        type Change = fn(&Desk);
        let changes: [(&str, Change); 3] = [
            ("the selection", |d| d.press(Key::RightArrow)),
            ("the text", |d| d.type_text("new")),
            ("the text from outside", |d| d.ui.set_word("else".into())),
        ];
        let (_dir, d) = Desk::dictation(&[]);
        d.click_field(Field::Word);
        assert!(!d.tells_too_late());
        for (what, change) in changes {
            for key in ["c", "x", "v"] {
                word_taken(&d.ui);
                d.type_text("first");
                d.shortcut("a");
                d.shortcut(key);
                change(&d);
                let now = d.ui.get_word();
                BOARD.set(Some("theirs".into()));
                d.answer();
                assert_eq!(d.ui.get_word(), now, "{what}, {key}");
                assert_eq!(BOARD.take().as_deref(), Some("theirs"), "{what}, {key}");
                assert!(d.tells_too_late(), "{what}, {key}");
                // Asked again, it is done, and nothing is told any more.
                BOARD.set(Some("theirs".into()));
                d.shortcut("a");
                d.shortcut("v");
                d.answer();
                assert_eq!(d.ui.get_word(), "theirs");
                assert!(!d.tells_too_late());
            }
        }
    }

    #[test]
    fn what_a_field_wants_in_a_row_is_done_in_a_row() {
        let (_dir, d) = Desk::dictation(&[]);
        d.click_field(Field::Word);
        d.type_text("first");
        d.shortcut("a");
        d.shortcut("x");
        d.shortcut("v");
        d.shortcut("v");
        d.answer();
        assert_eq!(d.ui.get_word(), "firstfirst");
        assert!(!d.tells_too_late());
        // The first of two came too late, and the second is for what is there now.
        d.shortcut("x");
        d.shortcut("a");
        d.shortcut("x");
        d.answer();
        assert_eq!(d.ui.get_word(), "");
        assert_eq!(BOARD.take().as_deref(), Some("firstfirst"));
    }

    #[test]
    fn a_field_left_with_its_page_gets_nothing() {
        let (_dir, mut d) = Desk::dictation(&["a phrase"]);
        let at = d.at(0);
        d.phrases.start_fix(at);
        d.show();
        d.shortcut("a");
        d.shortcut("x");
        d.ui.set_page(Page::General);
        d.picture();
        d.ui.set_page(Page::Dictation);
        d.picture();
        BOARD.set(Some("theirs".into()));
        d.answer();
        assert_eq!(BOARD.take().as_deref(), Some("theirs"));
        assert_eq!(d.asked(), []);
    }

    #[test]
    fn a_phrase_pushed_out_of_a_full_log_does_not_disturb_a_fix() {
        let (_dir, mut d) = Desk::dictation(&["a phrase"; 200]);
        let at = d.at(198);
        d.phrases.start_fix(at);
        d.show();
        slint::platform::update_timers_and_animations();
        d.type_text("!");
        let log = d.phrases.log.as_mut().unwrap();
        log.add("a new one".into(), None).unwrap();
        assert_eq!(log.list().len(), 200);
        d.picture();
        d.type_text("?");
        d.press(Key::Return);
        let fixed = Asked::Fix(at, "a phrase!?".into());
        assert_eq!(d.asked().last(), Some(&fixed));
    }

    #[test]
    fn two_drafts_at_once_outlive_their_phrases_the_page_and_the_window() {
        let (_dir, mut d) = Desk::dictation(&["one", "two", "three"]);
        let (one, two) = (d.at(2), d.at(1));
        for (at, more) in [(one, " apple"), (two, " pears")] {
            d.phrases.start_fix(at);
            d.show();
            slint::platform::update_timers_and_animations();
            // Dictated into the field, as well as written.
            assert!(type_here(&d.ui, more));
            d.write();
        }
        let shown = |d: &Desk| {
            d.show();
            let lines = d.ui.get_phrases();
            let of = |l: PhraseLine| (l.draft.to_string(), l.gone);
            lines
                .iter()
                .filter(|l| l.fixing)
                .map(of)
                .collect::<Vec<_>>()
        };
        let drafts = |gone| {
            [
                ("two pears".to_owned(), gone),
                ("one apple".to_owned(), gone),
            ]
        };
        assert_eq!(shown(&d), drafts(false));

        d.ui.set_page(Page::General);
        d.picture();
        d.ui.set_page(Page::Dictation);
        d.picture();
        let saves = |d: &Desk| {
            let mut asked = d.page_asks();
            asked.retain(|a| matches!(a, Asked::Fix(..)));
            asked
        };
        let both = [
            Asked::Fix(two, "two pears".into()),
            Asked::Fix(one, "one apple".into()),
        ];
        assert_eq!(saves(&d), both);

        d.phrases.remove(two);
        assert!(!shown(&d)[0].1 || !shown(&d)[1].1);
        d.phrases.clear();
        assert_eq!(shown(&d), drafts(true));
        let asked = d.page_asks();
        assert!(!asked.iter().any(|a| matches!(a, Asked::Fix(..))));
        assert!(!asked.contains(&Asked::ClearPhrases), "nothing to clear");
        for at in [one, two] {
            assert!(asked.contains(&Asked::Copy(at)) && asked.contains(&Asked::StopFix(at)));
        }

        // Another window.
        write_word(&d.ui, NewWord("half".into(), "hal".into()));
        let word = new_word(&d.ui);
        let ui = create(|_| {}).unwrap();
        write_word(&ui, word);
        show(&ui, &d.view());
        assert_eq!(
            (ui.get_word(), ui.get_heard()),
            ("half".into(), "hal".into())
        );
        let lines = ui.get_phrases();
        let texts: Vec<_> = lines.iter().map(|l| l.draft.to_string()).collect();
        assert_eq!(texts, ["two pears", "one apple"]);
    }

    #[test]
    fn a_page_come_back_to_does_not_take_the_keyboard() {
        let (_dir, mut d) = Desk::dictation(&["one"]);
        d.phrases.start_fix(d.at(0));
        d.show();
        d.type_text("!");
        d.write();
        d.show();
        d.ui.set_page(Page::General);
        d.picture();
        d.ui.set_page(Page::Dictation);
        d.picture();
        assert!(!type_here(&d.ui, "nowhere"));
    }

    #[test]
    fn a_draft_whose_phrase_is_pushed_out_keeps_the_keyboard() {
        let (_dir, mut d) = Desk::dictation(&["a phrase"; 200]);
        let at = d.at(199);
        d.phrases.start_fix(at);
        d.show();
        slint::platform::update_timers_and_animations();
        d.type_text("!");
        d.write();
        let log = d.phrases.log.as_mut().unwrap();
        log.add("a new one".into(), None).unwrap();
        assert!(!log.list().iter().any(|p| p.at == at));
        d.picture();
        d.type_text("?");
        // Neither of them may throw it away: there is nothing to save it to.
        d.press(Key::Return);
        d.press(Key::Escape);
        assert_eq!(d.asked(), [Asked::Write(at, "a phrase!?".into())]);
        assert_eq!(d.ui.get_phrases().row_count(), 201);
    }

    #[test]
    fn a_phrase_is_typed_into_the_field_the_person_is_in() {
        let (_dir, d) = Desk::dictation(&[]);
        assert!(!type_here(&d.ui, "nowhere "));
        d.click_field(Field::Heard);
        assert!(type_here(&d.ui, "дві фрази "));
        assert_eq!(d.ui.get_heard(), "дві фрази ");
    }

    #[test]
    fn the_microphone_has_its_own_button() {
        let (_dir, mut d) = Desk::dictation(&[]);
        assert!(!d.page_asks().contains(&Asked::Microphone));
        let mut texts = vec![];
        for microphone in [Access::NotAsked, Access::Denied] {
            d.microphone = microphone;
            d.show();
            let asked = d.page_asks();
            assert!(asked.contains(&Asked::Microphone));
            assert!(!asked.contains(&Asked::OpenAccess));
            texts.push(d.ui.get_microphone_button());
        }
        assert_eq!(texts, ["Allow", "Open settings"]);
    }

    #[test]
    fn the_words_of_old_tyts_are_offered_with_their_number() {
        let (_dir, mut d) = Desk::dictation(&[]);
        assert!(!d.page_asks().contains(&Asked::TakeOld));
        d.old_words = 12;
        d.show();
        assert!(d.ui.get_take_old().ends_with("12"));
        assert!(d.page_asks().contains(&Asked::TakeOld));
        (d.old_words, d.taken_old) = (0, Some(12));
        d.show();
        assert_eq!(d.ui.get_taken_old(), "Added: 12");
        assert!(!d.page_asks().contains(&Asked::TakeOld));
    }

    #[test]
    fn tab_brings_into_sight_what_it_reaches() {
        let mut d = Desk::new(860, 560);
        let _dir = d.say(&["a phrase"; 8]);
        d.ui.set_page(Page::Dictation);
        d.show();
        let top = d.picture();
        for _ in 0..26 {
            d.press(Key::Tab);
            slint::platform::update_timers_and_animations();
        }
        let (above, below) = (top.as_slice(), d.picture());
        // The page's title is not where it was.
        let row = 860 * 2;
        let title = 40 * row..90 * row;
        assert_ne!(above[title.clone()], below.as_slice()[title]);
    }

    #[test]
    fn a_model_keeps_the_lines_that_did_not_change() {
        for (old, new) in [
            ("abc", "abc"),
            ("abc", "xabc"),
            ("abc", "ac"),
            ("abc", "aXc"),
            ("abc", "xyabC"),
            ("abc", ""),
            ("", "abc"),
            ("aab", "ab"),
            ("ab", "ba"),
        ] {
            let lines = |s: &str| s.chars().collect::<Vec<_>>();
            let model: ModelRc<char> = ModelRc::new(VecModel::from(lines(old)));
            renew(&model, lines(new), char::eq_ignore_ascii_case, |_| {
                panic!("another model")
            });
            assert_eq!(model.iter().collect::<String>(), new, "{old}");
        }
    }

    #[test]
    fn a_closed_window_is_gone() {
        let d = Desk::new(860, 560);
        d.picture();
        let weak = d.ui.as_weak();
        d.ui.window().dispatch_event(WindowEvent::CloseRequested);
        assert_eq!(d.asked(), [Asked::Closed]);
        drop(d);
        assert!(weak.upgrade().is_none());
    }

    /// TYTS_SHOTS=<folder> cargo test -p tyts-app pictures -- --ignored
    #[test]
    #[ignore = "draws the pages for a person to look at"]
    fn pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let mut d = Desk::new(860, 560);
        d.state.settings.window_key = "Control+Alt+T".into();
        for (theme, name) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
            for lang in Lang::ALL {
                d.state.settings.theme = theme;
                d.state.settings.ui_language = lang;
                for (page, title) in PAGES {
                    d.ui.set_page(page);
                    let file = format!("{title}-{name}-{}.png", lang.code());
                    save(&d.picture(), &folder.join(file));
                }
            }
        }
        d.ui.set_page(Page::General);
        d.picture();
        for _ in 0..5 {
            d.press(Key::Tab);
        }
        d.press(Key::Return);
        for _ in 0..9 {
            d.press(Key::DownArrow);
        }
        save(&d.picture(), &folder.join("general-list.png"));
        d.press(Key::Escape);
        d.ui.set_page(Page::Keys);
        d.hearing = Hearing::NotAllowed;
        d.old_tyts = true;
        d.state.record(Action::OpenWindow);
        d.state.recorded("F9".parse_key());
        d.state.record(Action::Pause);
        d.state.recorded("F9".parse_key());
        save(&d.picture(), &folder.join("keys-notices.png"));
        d.state.record(Action::Pause);
        save(&d.picture(), &folder.join("keys-recording.png"));
    }

    /// Invented phrases: one of 500 letters, one with a word of 100, a short one.
    fn invented(lang: Lang) -> [String; 3] {
        let sentence = match lang {
            Lang::En => "The heron stands in the reeds and waits for the morning fog to lift. ",
            Lang::Ru => "Цапля стоит в камышах и ждёт, пока над озером поднимется туман. ",
            Lang::Uk => "Чапля стоїть в очереті й чекає, доки над озером здійметься туман. ",
        };
        let long = sentence.chars().cycle().take(500).collect();
        let word = "https".chars().chain("/abcdefgh".chars().cycle()).take(100);
        let word = format!("Link {}", word.collect::<String>());
        [
            long,
            word,
            sentence.split(' ').take(4).collect::<Vec<_>>().join(" "),
        ]
    }

    /// TYTS_SHOTS=<folder> cargo test -p tyts-app dictation_pictures -- --ignored
    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn dictation_pictures_en() {
        dictation_pictures(Lang::En);
    }

    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn dictation_pictures_ru() {
        dictation_pictures(Lang::Ru);
    }

    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn dictation_pictures_uk() {
        dictation_pictures(Lang::Uk);
    }

    fn dictation_pictures(lang: Lang) {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let mut d = Desk::new(720, 1500);
        d.ui.set_page(Page::Dictation);
        d.state.settings.ui_language = lang;
        for (theme, name) in SHOT_THEMES {
            d.state.settings.theme = theme;
            d.state.settings.dictate_key = "RightAlt".into();
            d.state.settings.vocabulary = vec![
                "Tyts (tits, teets)".into(),
                "Slint".into(),
                "Камиш (комиш)".into(),
                format!("Long {}", "word".repeat(25)),
            ];
            d.state.settings.corrections = vec![pair("sloan", "Slint"), pair("heroin", "heron")];
            let said = invented(lang);
            let _dir = d.say(&said.each_ref().map(String::as_str));
            (d.old_tyts, d.old_words, d.microphone) = (true, 12, Access::Denied);
            let _ = d.phrases.take_pair();
            let file = |step: &str| folder.join(format!("{step}-{name}-{}.png", lang.code()));
            save(&d.picture(), &file("dictation"));
            (d.old_tyts, d.old_words, d.microphone) = (false, 0, Access::Allowed);
            let at = d.at(0);
            d.phrases.start_fix(at);
            save(&d.picture(), &file("fix"));
            d.phrases.write(at, "Slint heron".into());
            d.phrases.start_fix(d.at(2));
            d.phrases.remove(at);
            d.show();
            d.press("x");
            d.shortcut("a");
            d.shortcut("x");
            d.press(Key::RightArrow);
            d.answer();
            save(&d.picture(), &file("gone"));
            d.phrases = Phrases::default();
            let _dir = d.say(&said.each_ref().map(String::as_str));
            let at = d.at(0);
            let was = d.phrases.text(at).unwrap().to_owned();
            let first = was.split(' ').nth(1).unwrap().to_owned();
            d.phrases.fix(at, &was.replacen(&first, "Slint", 1));
            d.phrases.copied = Some((d.at(1), false));
            d.words_full = true;
            save(&d.picture(), &file("remember"));
            d.words_full = false;
            d.phrases = Phrases::default();
            d.state.settings.vocabulary.clear();
            d.state.settings.corrections.clear();
            save(&d.picture(), &file("empty"));
        }
    }

    /// cargo test --release -p tyts-app a_full_page -- --ignored --nocapture
    #[test]
    #[ignore = "measures"]
    fn a_full_page_is_quick() {
        let mut d = Desk::new(860, 560);
        let text = &invented(Lang::Uk)[0][..200];
        let _dir = d.say(&[text; 200]);
        d.state.settings.vocabulary = (0..200).map(|i| format!("Word{i} (wort{i})")).collect();
        d.show();
        let took = |what: &str, work: &dyn Fn()| {
            let began = std::time::Instant::now();
            work();
            println!("{what}: {:?}", began.elapsed());
        };
        took("the general page", &|| drop(d.picture()));
        d.ui.set_page(Page::Dictation);
        took("first picture", &|| drop(d.picture()));
        took("the same again", &|| drop(d.picture()));
        took("a letter", &|| {
            d.press("a");
            drop(d.picture());
        });
        d.phrases.remove(d.at(100));
        took("one phrase less", &|| drop(d.picture()));
    }

    trait ParseKey {
        fn parse_key(&self) -> tyts_core::Hotkey;
    }
    impl ParseKey for str {
        fn parse_key(&self) -> tyts_core::Hotkey {
            tyts_core::Hotkey::parse(self).unwrap()
        }
    }

    /// The narrowest window with the longest phrases, for the same look.
    #[test]
    #[ignore = "draws the pages for a person to look at"]
    fn narrow_pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let mut d = Desk::new(720, 440);
        d.old_tyts = true;
        d.state.settings.window_key = "RightControl*2".into();
        d.state.settings.pause_key = "Control+Alt+Shift+Super+F12".into();
        for lang in Lang::ALL {
            d.state.settings.ui_language = lang;
            for (page, title) in PAGES {
                d.ui.set_page(page);
                let file = format!("narrow-{title}-{}.png", lang.code());
                save(&d.picture(), &folder.join(file));
            }
            d.state.record(Action::Pause);
            d.show();
            // The hint of each system, on any of them.
            for (key, os) in [("keys.hintMac", "mac"), ("keys.hintWin", "win")] {
                d.ui.set_hint(say(key, lang).into());
                let picture = d.ui.window().take_snapshot().unwrap();
                let file = format!("narrow-recording-{os}-{}.png", lang.code());
                save(&picture, &folder.join(file));
                let mut line = d.ui.get_pause_key();
                line.so_far = copied_once(os == "mac", lang).into();
                d.ui.set_pause_key(line);
                let picture = d.ui.window().take_snapshot().unwrap();
                let file = format!("narrow-copied-{os}-{}.png", lang.code());
                save(&picture, &folder.join(file));
                d.show();
            }
            d.state.give_up_recording();
        }
    }
}
