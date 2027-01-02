//! The settings window: what it shows, and what the person asks for in it.
//! It lives while it is open: closed, it is dropped with everything it holds.

use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use jiff::{Timestamp, tz::TimeZone};
use slint::platform::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    CloseRequestResponse, ComponentHandle, Global, Model, ModelRc, PlatformError, SharedString,
    VecModel,
};
use tyts_core::{Found, Hotkey, Lang, Mod, Settings, Theme, Translated, phrase, phrases};
use tyts_layout::{Learned, LearnedList};
use tyts_platform::{Access, SystemKeyboard};

use crate::Copying;
use crate::calls::{self, CallsPage, Wish};
use crate::card::{download_trouble, megabytes, progress};
use crate::general::{self, General};
use crate::jobs::Going;
use crate::keys::{Action, Hearing};
use crate::layout::hook::Fixing;
use crate::layout::{Layouts, own_keys};
use crate::phrases::{Phrases, when_said};
use crate::state::{Problem, State, own_words};
use crate::translate::{Hands, Want};
use crate::{
    AppWindow, CallsView, Fields, FixLine, FixStep, GeneralWish, KeyLine, LayoutLine, LayoutWish,
    LearnedLine, NoticeLine, PairLine, PhraseLine, T, ThemeChoice, TranslateView, TranslateWish,
    TranslationLine, TranslatorLine, WordLine,
};
use tyts_translate::ModelState;

/// The person's wish. Whoever carries it out does so after the window's own call has ended:
/// the wish may be to drop the window.
#[derive(Clone, PartialEq)]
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
    /// Of the page of the layouts, with what it is about.
    Layout(LayoutWish, String),
    /// Of the page of translation, with what it is about.
    Translate(TranslateWish, String),
    /// Of the page "General", with what is written for the report.
    General(GeneralWish, String),
    Calls(Wish),
    /// Files dropped on the window.
    Files(Vec<PathBuf>),
    /// A field wants the clipboard. The number is for the answer.
    Clipboard(Clip, i32),
}

// What the person writes is never printed.
impl fmt::Debug for Asked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |text: &str| text.chars().count();
        match self {
            Asked::Language(lang) => write!(f, "Language({lang:?})"),
            Asked::Theme(theme) => write!(f, "Theme({theme:?})"),
            Asked::Native(code) => write!(f, "Native({code})"),
            Asked::Record(action) => write!(f, "Record({action:?})"),
            Asked::StopRecording => write!(f, "StopRecording"),
            Asked::Clear(action) => write!(f, "Clear({action:?})"),
            Asked::OpenAccess => write!(f, "OpenAccess"),
            Asked::Closed => write!(f, "Closed"),
            Asked::Badge => write!(f, "Badge"),
            Asked::Microphone => write!(f, "Microphone"),
            Asked::AddWord { word, heard } => {
                write!(f, "AddWord({}, {} characters)", count(word), count(heard))
            }
            Asked::RemoveWord(word) => write!(f, "RemoveWord({} characters)", count(word)),
            Asked::ClearWords => write!(f, "ClearWords"),
            Asked::RemovePair(heard) => write!(f, "RemovePair({} characters)", count(heard)),
            Asked::ClearPairs => write!(f, "ClearPairs"),
            Asked::Copy(at) => write!(f, "Copy({at})"),
            Asked::StartFix(at) => write!(f, "StartFix({at})"),
            Asked::Fix(at, text) => write!(f, "Fix({at}, {} characters)", count(text)),
            Asked::Write(at, text) => write!(f, "Write({at}, {} characters)", count(text)),
            Asked::StopFix(at) => write!(f, "StopFix({at})"),
            Asked::Remember => write!(f, "Remember"),
            Asked::RemovePhrase(at) => write!(f, "RemovePhrase({at})"),
            Asked::ClearPhrases => write!(f, "ClearPhrases"),
            Asked::Layout(wish, about) => {
                write!(f, "Layout({wish:?}, {} characters)", count(about))
            }
            Asked::Translate(wish, about) => {
                write!(f, "Translate({wish:?}, {} characters)", count(about))
            }
            Asked::General(wish, about) => {
                write!(f, "General({wish:?}, {} characters)", count(about))
            }
            Asked::Calls(wish) => write!(f, "Calls({wish:?})"),
            Asked::Files(files) => write!(f, "Files({})", files.len()),
            Asked::Clipboard(what, number) => write!(f, "Clipboard({what:?}, {number})"),
        }
    }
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
    /// The last word did not fit in the list.
    pub words_full: bool,
    pub layouts: &'a Layouts,
    pub translation: &'a Hands,
    /// The newest first.
    pub translations: &'a [Translated],
    pub translations_not_saved: bool,
    /// Whether Tyts may see the screen.
    pub screen: Access,
    /// What was copied last, and whether it is on the clipboard.
    pub copied: Option<(Copying, bool)>,
    /// A call is not recorded: neither an icon nor a panel would tell of it.
    pub call_untold: bool,
    pub general: &'a General,
    /// The work with the disk that goes on.
    pub going: Option<Going>,
    pub calls: &'a CallsPage,
    /// Tyts was asked to quit, and not everything is saved.
    pub quit_loses: bool,
}

/// Gives a window the phrases.
pub fn speak<'a, U: ComponentHandle>(ui: &'a U)
where
    T<'a>: Global<'a, U>,
{
    ui.global::<T>()
        .on_t(|key, lang| say(&key, lang_at(lang)).into());
    ui.global::<T>()
        .on_fill(|key, lang, text| fill(&say(&key, lang_at(lang)), &text).into());
}

/// The language and the theme of a window, as the person has them.
pub fn set_look<'a, U: ComponentHandle>(ui: &'a U, settings: &Settings)
where
    T<'a>: Global<'a, U>,
    crate::Theme<'a>: Global<'a, U>,
{
    let lang = settings.ui_language;
    let index = Lang::ALL.iter().position(|l| *l == lang);
    ui.global::<T>().set_lang(index.unwrap_or_default() as i32);
    ui.global::<crate::Theme>()
        .set_choice(theme_choice(settings.theme));
}

/// What the fields of a window want of the clipboard; `use_clipboard` answers.
pub fn ask_for_clipboard<'a, U: ComponentHandle>(ui: &'a U, ask: impl Fn(Clip, i32) + 'static)
where
    Fields<'a>: Global<'a, U>,
{
    ui.global::<Fields>().on_clipboard(move |what, number| {
        let what = match what.as_str() {
            "c" => Clip::Copy,
            "x" => Clip::Cut,
            _ => Clip::Paste,
        };
        ask(what, number);
    });
}

pub fn create(ask: impl Fn(Asked) + 'static) -> Result<AppWindow, PlatformError> {
    let ui = AppWindow::new()?;
    speak(&ui);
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
    ui.on_record(asks(|i| Action::at(i).map(Asked::Record)));
    ui.on_clear(asks(|i| Action::at(i).map(Asked::Clear)));
    let on = |asked: Asked| {
        let ask = ask.clone();
        move || ask(asked.clone())
    };
    ui.on_cancel(on(Asked::StopRecording));
    ui.on_open_access(on(Asked::OpenAccess));
    ui.on_badge_toggled(on(Asked::Badge));
    ui.on_microphone_asked(on(Asked::Microphone));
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
    ask_for_clipboard(&ui, move |what, number| {
        asks(Asked::Clipboard(what, number))
    });
    let asks = ask.clone();
    ui.global::<TranslateView>()
        .on_asked(move |wish, about| asks(Asked::Translate(wish, about.into())));
    let asks = ask.clone();
    ui.global::<crate::LayoutView>()
        .on_asked(move |wish, about| asks(Asked::Layout(wish, about.into())));
    let asks = ask.clone();
    general::listen(&ui, move |asked| asks(asked));
    let asks = ask.clone();
    calls::listen(&ui, move |asked| asks(asked));
    let closed = on(Asked::Closed);
    ui.window().on_close_requested(move || {
        closed();
        CloseRequestResponse::HideWindow
    });
    // The hook must not keep keys meant for another program.
    let left = on(Asked::StopRecording);
    let over = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        use winit::event::WindowEvent;
        match event {
            WindowEvent::Focused(false) => left(),
            WindowEvent::HoveredFile(_) => drags(&over, true),
            WindowEvent::HoveredFileCancelled => drags(&over, false),
            // One at a time, however many were dropped.
            WindowEvent::DroppedFile(file) => {
                drags(&over, false);
                ask(Asked::Files(vec![file.clone()]));
            }
            _ => {}
        }
        EventResult::Propagate
    });
    Ok(ui)
}

/// Files are held over the window.
fn drags(ui: &slint::Weak<AppWindow>, over: bool) {
    if let Some(ui) = ui.upgrade() {
        ui.set_drags(over);
    }
}

/// Opens the window or brings it to the front.
pub fn bring_forward(ui: &AppWindow, theme: Theme) {
    ui.window().set_minimized(false);
    if let Err(e) = ui.show() {
        tyts_core::log!("the window did not open: {e}");
    }
    dress(ui, theme);
    come_forward(ui);
}

/// A window of Tyts's, on the screen and with the keyboard.
pub fn come_forward(ui: &impl ComponentHandle) {
    if let Err(e) = ui.show() {
        tyts_core::log!("the window did not open: {e}");
    }
    // winit does this only for a window already on the screen, and a new one is not there yet.
    // The newer `activate` only asks the program in front to give way.
    #[cfg(target_os = "macos")]
    if let Some(main) = objc2::MainThreadMarker::new() {
        #[allow(deprecated)]
        objc2_app_kit::NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
    }
    take_keyboard(ui);
}

// In a test no window has the keyboard, unless it says so.
#[cfg(test)]
thread_local! {
    pub static KEYBOARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn has_keyboard(ui: &impl ComponentHandle) -> bool {
    #[cfg(test)]
    if KEYBOARD.get() {
        return true;
    }
    ui.window().with_winit_window(|w| w.has_focus()) == Some(true)
}

pub fn take_keyboard(ui: &impl ComponentHandle) {
    ui.window().with_winit_window(|w| w.focus_window());
}

/// Types into the field the person is in. False: they are in none.
pub fn type_here<'a, U: ComponentHandle>(ui: &'a U, text: &str) -> bool
where
    Fields<'a>: Global<'a, U>,
{
    let fields = ui.global::<Fields>();
    fields.set_written(false);
    press(ui, text);
    fields.get_written()
}

/// A field of Tyts's own, for as long as the person does not leave it.
pub struct Field<U: ComponentHandle> {
    ui: slint::Weak<U>,
    entered: i32,
}

impl<U: ComponentHandle + 'static> Field<U>
where
    for<'a> Fields<'a>: Global<'a, U>,
{
    pub fn now(ui: &U) -> Field<U> {
        Field {
            ui: ui.as_weak(),
            entered: ui.global::<Fields>().get_entered(),
        }
    }

    /// False: the person is not there any more.
    pub fn type_here(&self, text: &str) -> bool {
        let there =
            |ui: &U| has_keyboard(ui) && ui.global::<Fields>().get_entered() == self.entered;
        self.ui
            .upgrade()
            .filter(there)
            .is_some_and(|ui| type_here(&ui, text))
    }
}

/// The clipboard is free: the field that wanted it does so, if the person is still in it and
/// nothing there has changed.
pub fn use_clipboard<'a, U: ComponentHandle>(ui: &'a U, what: Clip, number: i32)
where
    Fields<'a>: Global<'a, U>,
{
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

pub fn press(ui: &impl ComponentHandle, text: &str) {
    let text = SharedString::from(text);
    let window = ui.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

/// What the person writes in the fields for a new word: it, and what it is heard as; and the one
/// to be kept as typed.
#[derive(Default)]
pub struct NewWord(SharedString, SharedString, SharedString);

pub fn new_word(ui: &AppWindow) -> NewWord {
    let kept = ui.global::<crate::LayoutView>().get_word();
    NewWord(ui.get_word(), ui.get_heard(), kept)
}

pub fn write_word(ui: &AppWindow, NewWord(word, heard, kept): NewWord) {
    ui.set_word(word);
    ui.set_heard(heard);
    ui.global::<crate::LayoutView>().set_word(kept);
}

/// The word is in the list: the fields are for the next one.
pub fn word_taken(ui: &AppWindow) {
    ui.set_word(SharedString::new());
    ui.set_heard(SharedString::new());
}

/// As `word_taken`, of the word to be kept as typed.
pub fn kept_taken(ui: &AppWindow) {
    ui.global::<crate::LayoutView>()
        .set_word(SharedString::new());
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
    set_look(ui, settings);
    ui.set_native_names(model(
        native_codes().map(|code| SharedString::from(say(&format!("{NATIVE}{code}"), lang))),
    ));
    let native = native_codes().position(|code| code == settings.native);
    ui.set_native_index(native.map_or(-1, |i| i as i32));
    ui.set_window_key(key_line(view, Action::OpenWindow));
    ui.set_pause_key(key_line(view, Action::Pause));
    ui.set_call_key(key_line(view, Action::Call));
    let calls = ui.global::<CallsView>();
    calls.set_key(key_line(view, Action::Call));
    let number = Action::ALWAYS.iter().position(|a| *a == Action::Call);
    calls.set_key_number(number.map_or(-1, |i| i as i32));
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
    show_layouts(ui, view);
    show_translate(ui, view);
    general::show(ui, view);
    calls::show(ui, view.calls, settings);
}

fn show_translate(ui: &AppWindow, view: &View) {
    let page = ui.global::<TranslateView>();
    let lang = view.state.settings.ui_language;
    let key = |want| key_line(view, Action::Translate(want));
    page.set_translate_key(key(Want::Translate));
    page.set_in_place_key(key(Want::InPlace));
    page.set_screen_key(key(Want::Screen));
    page.set_type_key(key(Want::Type));
    let denied = match view.screen {
        Access::Allowed => String::new(),
        Access::Denied | Access::NotAsked => say("card.screenDenied", lang),
    };
    page.set_screen_denied(denied.into());
    page.set_pieces_kept(cfg!(windows));
    page.set_not_saved(view.translations_not_saved);
    let one = |a: &TranslatorLine, b: &TranslatorLine| a.code == b.code;
    renew(&page.get_translators(), translators(view), one, |m| {
        page.set_translators(m);
    });

    let (now, zone) = (Timestamp::now(), TimeZone::system());
    let recent = view.translations.iter().map(|t| {
        let copied = view.copied.filter(|c| c.0 == Copying::Translation(t.at));
        TranslationLine {
            name: t.at.to_string().into(),
            when: format!(
                "{} · {} – {}",
                when_said(t.at, now, &zone, lang),
                language(&t.from, lang),
                language(&t.to, lang)
            )
            .into(),
            text: t.text.as_str().into(),
            translation: t.translation.as_str().into(),
            copied: copied.is_some_and(|c| c.1),
            not_copied: copied.is_some_and(|c| !c.1),
        }
    });
    let one = |a: &TranslationLine, b: &TranslationLine| a.name == b.name;
    renew(&page.get_recent(), recent.collect(), one, |m| {
        page.set_recent(m);
    });
}

/// The person's languages, and those with a translator here.
fn translators(view: &View) -> Vec<TranslatorLine> {
    let settings = &view.state.settings;
    let lang = settings.ui_language;
    let hands = view.translation;
    let translating = &hands.translating;
    let mut codes: Vec<&str> = Vec::new();
    let own = [&settings.native].into_iter().chain(&settings.languages);
    let there = hands.models.languages().into_iter().filter(|code| {
        hands.models.state(code) == ModelState::Ready || translating.progress(code).is_some()
    });
    for code in own.map(String::as_str).chain(there) {
        if code != "en" && !codes.contains(&code) {
            codes.push(code);
        }
    }
    let line = |code: &str| {
        let size = hands.models.size(code).unwrap_or(0);
        let sized = |key: &str| fill(&say(key, lang), &megabytes(size));
        let mut trouble = String::new();
        let state = hands.models.state(code);
        let (note, wish, button) = match (translating.progress(code), state) {
            // In a moment it is gone.
            _ if hands.removing.iter().any(|l| l == code) => {
                (String::new(), TranslateWish::None, String::new())
            }
            (Some(got), _) => (
                progress(got, size, lang),
                TranslateWish::Stop,
                say("common.cancel", lang),
            ),
            (None, ModelState::Ready) => {
                if hands.not_removed.as_deref() == Some(code) {
                    trouble = say("translate.removeFailed", lang);
                }
                (
                    say("translate.readyNote", lang),
                    TranslateWish::Remove,
                    sized("translate.remove"),
                )
            }
            (None, ModelState::Absent) => {
                if let Some(why) = translating.failed.get(code) {
                    trouble = download_trouble(*why, size, lang);
                }
                (
                    say("translate.absentNote", lang),
                    TranslateWish::Download,
                    sized("download.start"),
                )
            }
            (None, ModelState::Unsupported) => (
                say("translate.unsupportedNote", lang),
                TranslateWish::None,
                String::new(),
            ),
        };
        TranslatorLine {
            code: code.into(),
            name: language(code, lang).into(),
            note: note.into(),
            trouble: trouble.into(),
            wish,
            button: button.into(),
        }
    };
    codes.into_iter().map(line).collect()
}

fn show_layouts(ui: &AppWindow, view: &View) {
    let page = ui.global::<crate::LayoutView>();
    let (state, layouts) = (view.state, view.layouts);
    let settings = &state.settings;
    let lang = settings.ui_language;
    page.set_auto_fix(settings.auto_fix);
    page.set_two_caps(settings.fix_two_caps);
    page.set_caps_lock(settings.fix_caps_lock);
    page.set_keep_caps(settings.keep_caps);
    page.set_on_pause(settings.fix_on_pause);
    page.set_full_screen(settings.quiet_full_screen);
    page.set_learn(settings.learn);
    let (typed, fixed) = match lang {
        Lang::En => ("руддщ", "hello"),
        Lang::Ru => ("ghbdtn", "привет"),
        Lang::Uk => ("ghbdsn", "привіт"),
    };
    let note = say("layout.autoFixNote", lang)
        .replace("{typed}", typed)
        .replace("{fixed}", fixed);
    page.set_auto_fix_note(note.into());

    page.set_switch_key(key_line(view, Action::Switch));
    page.set_fix_key(key_line(view, Action::Fix));
    let one = |a: &LayoutLine, b: &LayoutLine| a.id == b.id;
    let line = |k: &SystemKeyboard| LayoutLine {
        id: k.id.as_str().into(),
        name: k.name.as_str().into(),
        ..LayoutLine::default()
    };
    let keys = layouts.keyboards.iter().zip(own_keys(state.layouts.len()));
    let all = keys.map(|(k, (number, action))| LayoutLine {
        number: number as i32,
        key: key_line(view, action),
        ..line(k)
    });
    renew(&page.get_all(), all.collect(), one, |m| page.set_all(m));
    let cycle = layouts.cycle(settings);
    let order = cycle.iter().map(|k| line(k));
    renew(&page.get_order(), order.collect(), one, |m| {
        page.set_order(m);
    });
    let others = layouts.keyboards.iter().filter(|k| !cycle.contains(k));
    let names: Vec<SharedString> = others.clone().map(|k| k.name.as_str().into()).collect();
    renew(&page.get_others(), others.map(line).collect(), one, |m| {
        page.set_others(m);
    });
    renew(&page.get_other_names(), names, PartialEq::eq, |m| {
        page.set_other_names(m);
    });
    page.set_own_order(layouts.is_own_order(settings));

    let left_out = texts(&settings.left_out);
    renew(&page.get_left_out(), left_out, PartialEq::eq, |m| {
        page.set_left_out(m);
    });
    let programs = texts(layouts.to_leave_out(settings));
    renew(&page.get_programs(), programs, PartialEq::eq, |m| {
        page.set_programs(m);
    });
    // The newest first, as what is learned.
    let kept = texts(settings.keep_words.iter().rev());
    renew(&page.get_kept(), kept, PartialEq::eq, |m| page.set_kept(m));
    page.set_kept_there(layouts.kept_there);

    let fixed = layouts.learning.list(LearnedList::AlwaysFix).iter();
    let fixed = fixed.map(|l| {
        let into = fill(&say("layout.fixedInto", lang), &language(&l.lang, lang));
        learned_line(l, format!("{} {into}", l.word))
    });
    let one = |a: &LearnedLine, b: &LearnedLine| a.word == b.word;
    renew(&page.get_fixed(), fixed.collect(), one, |m| {
        page.set_fixed(m);
    });
    let words = layouts.learning.list(LearnedList::MyWords);
    let mut langs: Vec<String> = words.iter().map(|l| language(&l.lang, lang)).collect();
    langs.sort_unstable();
    langs.dedup();
    page.set_words_note(fill(&say("layout.myWordNote", lang), &langs.join(", ")).into());
    let words = words.iter().map(|l| learned_line(l, l.word.clone()));
    renew(&page.get_words(), words.collect(), one, |m| {
        page.set_words(m);
    });

    let notices = layout_notices(view).into_iter().map(SharedString::from);
    page.set_notices(model(notices));
}

fn texts<'a>(texts: impl IntoIterator<Item = &'a String>) -> Vec<SharedString> {
    texts.into_iter().map(SharedString::from).collect()
}

fn learned_line(learned: &Learned, text: String) -> LearnedLine {
    LearnedLine {
        word: learned.word.as_str().into(),
        text: text.into(),
    }
}

/// The name of a language; its code, when Tyts has no name for it.
pub fn language(code: &str, lang: Lang) -> String {
    phrase(&format!("{NATIVE}{code}"), lang)
        .unwrap_or(code)
        .to_owned()
}

fn layout_notices(view: &View) -> Vec<String> {
    let lang = view.state.settings.ui_language;
    let layouts = view.layouts;
    let mut lines = Vec::new();
    match layouts.fixing {
        Fixing::Works => {}
        Fixing::Waits => lines.push(say("layout.fixingPaused", lang)),
        Fixing::Broken => lines.push(say("layout.fixingStopped", lang)),
    }
    if layouts.keys_lost {
        lines.push(say("layout.keysLost", lang));
    }
    match &layouts.problem {
        None => {}
        Some(Problem::Broken { kept }) => {
            let kept = kept.display().to_string();
            lines.push(fill(&say("layout.learningBroken", lang), &kept));
        }
        Some(Problem::Unreadable) => lines.push(say("layout.learningUnreadable", lang)),
    }
    if layouts.save_failed {
        lines.push(say("layout.learningNotSaved", lang));
    }
    lines
}

fn show_dictation(ui: &AppWindow, view: &View) {
    let settings = &view.state.settings;
    let lang = settings.ui_language;
    ui.set_dictate_key(key_line(view, Action::Dictate));
    ui.set_again_key(key_line(view, Action::Again));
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
        let copied = view.copied.filter(|c| c.0 == Copying::Phrase(line.at));
        let copied = copied.map(|c| c.1);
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
    ui.set_phrases_not_saved(view.phrases.is_unsaved());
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

/// As `renew`, of texts.
pub fn renew_texts(
    now: &ModelRc<SharedString>,
    new: Vec<SharedString>,
    set: impl FnOnce(ModelRc<SharedString>),
) {
    renew(now, new, PartialEq::eq, set);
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
pub fn fill(phrase: &str, text: &str) -> String {
    match (phrase.find('{'), phrase.find('}')) {
        (Some(from), Some(to)) => [&phrase[..from], text, &phrase[to + 1..]].concat(),
        _ => phrase.to_owned(),
    }
}

fn key_line(view: &View, action: Action) -> KeyLine {
    let state = view.state;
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
                    Action::Switch => say("keys.useSwitch", lang),
                    Action::Fix => say("keys.useFix", lang),
                    Action::Translate(Want::Translate) => say("keys.useTranslate", lang),
                    Action::Translate(Want::InPlace) => say("keys.useInPlace", lang),
                    Action::Translate(Want::Screen) => say("keys.useText", lang),
                    Action::Translate(Want::Type) => say("keys.useType", lang),
                    Action::Call => say("keys.useCall", lang),
                    Action::Layout(i) => fill(&say("keys.useLayout", lang), view.layouts.name(i)),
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
    if view.quit_loses {
        lines.push(line(say("app.quitLoses", lang)));
    }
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
    if view.call_untold {
        lines.push(line(say("call.untold", lang)));
    }
    lines
}

#[cfg(test)]
pub use tests::{draw_as, draw_to_memory, save as save_picture, size_in_memory};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CallsPlace;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{LogicalPosition, LogicalSize, PhysicalSize, Rgba8Pixel, SharedPixelBuffer};

    use tyts_core::{Correction, DownloadError, PhraseLog, TranslationLog};

    use crate::{Page, layout};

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
        draw_as(RepaintBufferType::NewBuffer);
    }

    /// The same, for measuring: `ReusedBuffer` draws only what changed, as on the screen.
    pub fn draw_as(what: RepaintBufferType) -> Rc<MinimalSoftwareWindow> {
        let window = MinimalSoftwareWindow::new(what);
        slint::platform::set_platform(Box::new(NoScreen(window.clone()))).unwrap();
        window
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
        words_full: bool,
        layouts: Layouts,
        translation: Hands,
        translations: Option<TranslationLog>,
        translations_not_saved: bool,
        screen: Access,
        copied: Option<(Copying, bool)>,
        call_untold: bool,
        general: General,
        calls: CallsPage,
        quit_loses: bool,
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
                phrases: Phrases::new(None),
                microphone: Access::Allowed,
                words_full: false,
                layouts: Layouts::load(None),
                translation: Hands::with("no models here".into()),
                translations: None,
                translations_not_saved: false,
                screen: Access::Allowed,
                copied: None,
                call_untold: false,
                general: General::default(),
                calls: CallsPage::new(calls::play::no_player),
                quit_loses: false,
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
                words_full: self.words_full,
                layouts: &self.layouts,
                translation: &self.translation,
                translations: self.translations.as_ref().map_or(&[], |log| log.list()),
                translations_not_saved: self.translations_not_saved,
                screen: self.screen,
                copied: self.copied,
                call_untold: self.call_untold,
                general: &self.general,
                going: None,
                calls: &self.calls,
                quit_loses: self.quit_loses,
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
            self.phrases.log = log;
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
            for point in points(self.height()) {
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

        fn height(&self) -> u32 {
            self.ui.window().size().height / 2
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
            points(self.height()).find(opens).expect("the list")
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
    fn points(height: u32) -> impl Iterator<Item = (u32, u32)> {
        (5..height)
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
        let files = fs::read_dir(folder).unwrap().map(|f| f.unwrap().path());
        for file in files.filter(|f| f.is_file()) {
            let text = fs::read_to_string(file).unwrap();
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
        // The six pages, then the interface's language.
        for _ in 0..7 {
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

        d.press(Key::Tab);
        d.press(Key::Space);
        assert_eq!(
            d.asked(),
            [Asked::General(GeneralWish::AutoUpdates, String::new())]
        );
        d.press(Key::Tab);
        d.press(Key::Return);
        assert_eq!(
            d.asked(),
            [Asked::General(GeneralWish::CheckUpdates, String::new())]
        );
        // The rest of the page has five more: see general.rs.
        for _ in 0..5 + 6 {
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
        d.click((60, 249));
        assert_eq!(d.ui.get_page(), Page::Keys);
        d.click((60, 213));
        assert_eq!(d.ui.get_page(), Page::Calls);
        d.click((60, 177));
        assert_eq!(d.ui.get_page(), Page::Translate);
        d.click((60, 141));
        assert_eq!(d.ui.get_page(), Page::Layout);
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
        let mut d = Desk::new(860, 760);
        d.state.settings.window_key = "F9".into();
        d.state.settings.pause_key = "F10".into();
        d.state.settings.call_key = "F11".into();
        d.show();
        let buttons = [
            Asked::Record(Action::OpenWindow),
            Asked::Clear(Action::OpenWindow),
            Asked::Record(Action::Pause),
            Asked::Clear(Action::Pause),
            Asked::Record(Action::Dictate),
            Asked::Record(Action::Again),
            Asked::Record(Action::Switch),
            Asked::Record(Action::Fix),
            Asked::Record(Action::Translate(Want::Translate)),
            Asked::Record(Action::Translate(Want::InPlace)),
            Asked::Record(Action::Translate(Want::Screen)),
            Asked::Record(Action::Translate(Want::Type)),
            Asked::Record(Action::Call),
            Asked::Clear(Action::Call),
        ];
        let mut asked = d.clicks_ask(Page::Keys);
        // The menu leads to the calls too, which ask for what they show.
        let calls = |a: &Asked| matches!(a, Asked::Calls(_));
        asked.retain(|a| *a != Asked::StopRecording && !calls(a));
        assert_eq!(asked, buttons);

        // The one being recorded has Cancel alone.
        d.state.record(Action::OpenWindow);
        d.show();
        let mut asked = d.clicks_ask(Page::Keys);
        asked.retain(|a| !calls(a));
        assert!(asked.contains(&Asked::StopRecording));
        assert_eq!(asked[asked.len() - 12..], buttons[2..]);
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
        for _ in 0..7 {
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
        d.call_untold = true;
        assert_eq!(told(&d), 4);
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
        let log = &mut d.phrases.log;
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
        d.copied = Some((Copying::Phrase(d.at(1)), true));
        let made = d.picture();
        assert_ne!(usual.as_bytes(), made.as_bytes());
        d.copied = Some((Copying::Phrase(d.at(1)), false));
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
        let log = &mut d.phrases.log;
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
        write_word(&d.ui, NewWord("half".into(), "hal".into(), "kept".into()));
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
        let log = &mut d.phrases.log;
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

    /// The page of the layouts, high enough to be seen whole, with something in every list.
    fn layout_page(words: &[&str]) -> Desk {
        let mut d = Desk::new(860, 2200);
        d.state.settings.left_out = vec!["game".into()];
        d.state.settings.switch_key = "F8".into();
        d.state.settings.fix_key = "F9".into();
        d.layouts = layout::tests::full(&mut d.state, words);
        d.state.set_key(Action::Layout(1), "F7".into());
        d.ui.set_page(Page::Layout);
        d.show();
        d
    }

    /// Everything on it but the lists that open.
    fn layout_buttons() -> Vec<Asked> {
        let wish = |wish, about: &str| Asked::Layout(wish, about.into());
        let mut all: Vec<Asked> = [
            LayoutWish::AutoFix,
            LayoutWish::TwoCaps,
            LayoutWish::CapsLock,
            LayoutWish::KeepCaps,
            LayoutWish::OnPause,
            LayoutWish::FullScreen,
            LayoutWish::Learn,
            LayoutWish::ForgetAll,
        ]
        .map(|w| wish(w, ""))
        .into();
        all.extend([
            wish(LayoutWish::Later, "us"),
            wish(LayoutWish::LeaveOut, "us"),
            wish(LayoutWish::Earlier, "russian"),
            wish(LayoutWish::LeaveOut, "russian"),
            wish(LayoutWish::TakeProgram, "game"),
            wish(LayoutWish::Unkeep, "kept1"),
            wish(LayoutWish::ForgetFix, "ghbdtn"),
            wish(LayoutWish::ForgetWord, "myghbdtn"),
        ]);
        let keys = [Action::Switch, Action::Fix];
        all.extend(
            keys.into_iter()
                .chain((0..3).map(Action::Layout))
                .map(Asked::Record),
        );
        all.extend([keys[0], keys[1], Action::Layout(1)].map(Asked::Clear));
        all
    }

    #[test]
    fn a_click_works_everything_on_the_page_of_the_layouts() {
        let d = layout_page(&["ghbdtn"]);
        let mut asked = Vec::new();
        for y in (5..2200).step_by(12) {
            for x in (250..860).step_by(20) {
                d.click((x, y));
                asked.extend(d.asked());
            }
        }
        for wanted in layout_buttons() {
            assert!(asked.contains(&wanted), "{wanted:?}");
        }
        // They are not there: the first goes no earlier, a layout without a key has none to clear.
        for (wish, id) in [(LayoutWish::Earlier, "us"), (LayoutWish::Later, "russian")] {
            assert!(!asked.contains(&Asked::Layout(wish, id.into())));
        }
        assert!(!asked.contains(&Asked::Clear(Action::Layout(0))));
    }

    #[test]
    fn the_keyboard_works_everything_on_the_page_of_the_layouts() {
        let d = layout_page(&["ghbdtn"]);
        let mut asked = Vec::new();
        for _ in 0..45 {
            d.press(Key::Tab);
            d.press(Key::Return);
            let mut now = d.asked();
            if now.is_empty() {
                // A list is open.
                d.press(Key::Return);
                now = d.asked();
            }
            asked.extend(now);
            d.ui.set_page(Page::Layout);
        }
        let lists = [
            Asked::Layout(LayoutWish::Add, "german".into()),
            Asked::Layout(LayoutWish::LeaveProgram, "notes".into()),
        ];
        for wanted in layout_buttons().into_iter().chain(lists) {
            assert!(asked.contains(&wanted), "{wanted:?}");
        }
    }

    #[test]
    fn a_word_to_be_kept_as_typed_is_written_and_added() {
        let mut d = layout_page(&[]);
        let page = |d: &Desk| d.ui.global::<crate::LayoutView>().get_word();
        for _ in 0..45 {
            d.press(Key::Tab);
            d.press("w");
            if page(&d) == "w" {
                break;
            }
        }
        d.press("g");
        d.asked();
        d.press(Key::Return);
        assert_eq!(d.asked(), [Asked::Layout(LayoutWish::Keep, "wg".into())]);
        // What is written outlives the page and the window.
        d.ui.set_page(Page::General);
        d.ui.set_page(Page::Layout);
        d.show();
        assert_eq!(page(&d), "wg");
        let word = new_word(&d.ui);
        kept_taken(&d.ui);
        assert_eq!(page(&d), "");
        write_word(&d.ui, word);
        assert_eq!(page(&d), "wg");

        assert!(!d.tells_too_late());
        d.layouts.kept_there = true;
        assert!(d.tells_too_late(), "in red that it is there");
    }

    #[test]
    fn what_is_wrong_with_the_layouts_is_told() {
        let mut d = layout_page(&[]);
        d.layouts.problem = None;
        let told = |d: &Desk| layout_notices(&d.view());
        assert_eq!(told(&d), [""; 0]);
        d.layouts.fixing = Fixing::Waits;
        d.layouts.save_failed = true;
        d.layouts.problem = Some(Problem::Broken {
            kept: "kept.here".into(),
        });
        assert_eq!(told(&d).len(), 3);
        assert!(told(&d)[1].ends_with("kept.here"));
        let one = told(&d)[0].clone();
        d.layouts.fixing = Fixing::Broken;
        assert_ne!(told(&d)[0], one);
        d.layouts.keys_lost = true;
        assert_eq!(told(&d).len(), 4);
    }

    #[test]
    fn a_busy_key_names_the_layout_that_has_it() {
        let mut d = layout_page(&[]);
        d.state.record(Action::OpenWindow);
        d.state.recorded("F7".parse_key());
        d.show();
        let note = d.ui.get_window_key().note;
        assert!(note.contains("going to german by name"), "{note}");
    }

    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn layout_pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let long = "слово".repeat(20);
        let mut d = layout_page(&["ghbdtn", "vbh", &long]);
        d.old_tyts = true;
        d.state.settings.auto_fix = true;
        size_in_memory(d.ui.window(), 720, 2300);
        for lang in Lang::ALL {
            d.state.settings.ui_language = lang;
            for (theme, name) in SHOT_THEMES {
                d.state.settings.theme = theme;
                save(
                    &d.picture(),
                    &folder.join(format!("layout-{name}-{}.png", lang.code())),
                );
            }
        }
        d.state.settings = tyts_core::Settings::default();
        d.layouts = Layouts::load(None);
        d.layouts.fixing = Fixing::Broken;
        save(&d.picture(), &folder.join("layout-empty.png"));
    }

    /// cargo test --release -p tyts-app a_full_page_of_the_layouts -- --ignored --nocapture
    #[test]
    #[ignore = "measures"]
    fn a_full_page_of_the_layouts_is_quick() {
        let words: Vec<String> = (0..200).map(|i| format!("word{i}")).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let mut d = layout_page(&words);
        size_in_memory(d.ui.window(), 860, 560);
        for what in ["first picture", "the same again"] {
            let began = std::time::Instant::now();
            d.picture();
            println!("{what}: {:?}", began.elapsed());
        }
        d.state.settings.learn = !d.state.settings.learn;
        let began = std::time::Instant::now();
        d.picture();
        println!("a switch: {:?}", began.elapsed());
    }

    /// Files as large as a language's models, with nothing in them.
    fn put_models(folder: &Path, code: &str) {
        let list = include_str!("../../../assets/mt-manifest.json");
        let list: serde_json::Value = serde_json::from_str(list).unwrap();
        let folder = folder.join(code);
        fs::create_dir_all(&folder).unwrap();
        let ways = list["languages"][code].as_object().unwrap().values();
        for file in ways.flat_map(|files| files.as_array().unwrap()) {
            let (hash, name) = (file["sha256"].as_str(), file["name"].as_str());
            let name = format!("{}-{}", &hash.unwrap()[..12], name.unwrap());
            let made = fs::File::create(folder.join(name)).unwrap();
            made.set_len(file["size"].as_u64().unwrap()).unwrap();
        }
    }

    /// The page of translation, high enough to be seen whole: a language that is here, two that are not
    /// and one that is being downloaded.
    fn translate_page(texts: &[(&str, &str)]) -> (tempfile::TempDir, Desk) {
        let mut d = Desk::new(860, 1700);
        let dir = tempfile::tempdir().unwrap();
        put_models(dir.path(), "ru");
        d.translation = Hands::with(dir.path().into());
        d.translation.translating.download("de");
        d.translation.translating.downloading("de", 7_000_000);
        d.state.settings.native = "uk".into();
        d.state.settings.languages = vec!["ru".into(), "pl".into()];
        d.state.settings.translate_key = "Control+C*2".into();
        d.state.settings.type_key = "F9".into();
        let mut log = TranslationLog::load(&dir.path().join("translations.json"));
        for (text, translation) in texts {
            log.add("en", "uk", text, translation).unwrap();
        }
        d.translations = Some(log);
        d.ui.set_page(Page::Translate);
        d.show();
        (dir, d)
    }

    /// Everything the page has to press, and no more.
    fn translate_buttons(d: &Desk) -> Vec<Asked> {
        let mut all: Vec<Asked> = [Want::Translate, Want::InPlace, Want::Screen, Want::Type]
            .map(|want| Asked::Record(Action::Translate(want)))
            .into();
        all.extend([Want::Translate, Want::Type].map(|w| Asked::Clear(Action::Translate(w))));
        let wish = |wish, about: &str| Asked::Translate(wish, about.into());
        all.extend([
            wish(TranslateWish::Download, "uk"),
            wish(TranslateWish::Download, "pl"),
            wish(TranslateWish::Remove, "ru"),
            wish(TranslateWish::Stop, "de"),
            wish(TranslateWish::ForgetAll, ""),
        ]);
        for one in d.translations.iter().flat_map(TranslationLog::list) {
            let at = one.at.to_string();
            all.extend([TranslateWish::Copy, TranslateWish::Forget].map(|w| wish(w, &at)));
        }
        all
    }

    fn each_is_there(asked: &[Asked], wanted: &[Asked]) {
        for one in wanted {
            assert!(asked.contains(one), "{one:?}");
        }
        for one in asked {
            assert!(wanted.contains(one), "{one:?} is more than asked for");
        }
    }

    #[test]
    fn a_click_works_everything_on_the_page_of_translation() {
        let (_dir, d) = translate_page(&[("Good morning", "Доброго ранку"), ("Rain", "Дощ")]);
        let mut asked = Vec::new();
        for y in (5..1700).step_by(12) {
            // The buttons are on the right.
            for x in (500..860).step_by(16) {
                d.click((x, y));
                asked.extend(d.asked());
            }
        }
        each_is_there(&asked, &translate_buttons(&d));
    }

    #[test]
    fn the_keyboard_works_everything_on_the_page_of_translation() {
        let (_dir, d) = translate_page(&[("Good morning", "Доброго ранку")]);
        let mut asked = Vec::new();
        for _ in 0..24 {
            d.press(Key::Tab);
            d.press(Key::Return);
            asked.extend(d.asked());
            d.ui.set_page(Page::Translate);
        }
        // The menu leads to the calls too.
        asked.retain(|a| *a != Asked::StopRecording && !matches!(a, Asked::Calls(_)));
        each_is_there(&asked, &translate_buttons(&d));
    }

    #[test]
    fn each_translator_says_how_it_is() {
        let (_dir, mut d) = translate_page(&[]);
        d.state.settings.languages.push("tlh".into());
        let line = |d: &Desk, code: &str| {
            let all = translators(&d.view());
            all.into_iter().find(|l| l.code == code).unwrap()
        };
        let codes: Vec<_> = translators(&d.view()).into_iter().map(|l| l.code).collect();
        assert_eq!(codes, ["uk", "ru", "pl", "tlh", "de"]);
        assert_eq!(line(&d, "uk").wish, TranslateWish::Download);
        assert!(line(&d, "uk").button.ends_with(" MB"));
        assert_eq!(line(&d, "ru").wish, TranslateWish::Remove);
        assert!(line(&d, "de").note.starts_with("7 of "));
        assert_eq!(line(&d, "tlh").button, "");

        let gone = Err(DownloadError::Offline);
        d.translation.translating.downloaded("de", gone);
        // It is not among the person's languages, and not here.
        assert!(translators(&d.view()).iter().all(|l| l.code != "de"));
        d.translation.translating.download("pl");
        d.translation.translating.downloaded("pl", gone);
        assert_eq!(line(&d, "pl").wish, TranslateWish::Download);
        assert_ne!(line(&d, "pl").trouble, "");
        assert_eq!(line(&d, "ru").trouble, "");
        d.translation.not_removed = Some("ru".into());
        assert_ne!(line(&d, "ru").trouble, "");
        // Being deleted: there is nothing to press.
        d.translation.removing.push("ru".into());
        assert_eq!(line(&d, "ru").button, "");
    }

    #[test]
    fn what_is_wrong_with_translation_is_told() {
        let (_dir, mut d) = translate_page(&[]);
        let red = |d: &Desk| {
            let page = d.ui.global::<TranslateView>();
            (page.get_screen_denied() != "", page.get_not_saved())
        };
        assert_eq!(red(&d), (false, false));
        let usual = d.picture();
        d.screen = Access::Denied;
        assert!(usual.as_bytes() != d.picture().as_bytes());
        assert_eq!(red(&d), (true, false));
        let asked = d.clicks_ask(Page::Translate);
        let allow = Asked::Translate(TranslateWish::AllowScreen, String::new());
        assert!(asked.contains(&allow));
        d.translations_not_saved = true;
        d.show();
        assert_eq!(red(&d), (true, true));
    }

    /// TYTS_SHOTS=<folder> cargo test -p tyts-app translate_pictures -- --ignored
    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn translate_pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let word = "слово".repeat(20);
        let (_dir, mut d) = translate_page(&[
            (
                "The heron stands in the reeds and waits.\nIt is not in a hurry.",
                "Чапля стоїть в очереті й чекає.\nВона не поспішає.",
            ),
            (&word, &word),
            ("Rain", "Дощ"),
        ]);
        size_in_memory(d.ui.window(), 720, 1700);
        let failed = Err(DownloadError::Offline);
        d.translation.translating.download("pl");
        d.translation.translating.downloaded("pl", failed);
        d.translation.translating.downloading("de", 7_000_000);
        d.screen = Access::Denied;
        for lang in Lang::ALL {
            d.state.settings.ui_language = lang;
            for (theme, name) in SHOT_THEMES {
                d.state.settings.theme = theme;
                let file = format!("translate-{name}-{}.png", lang.code());
                save(&d.picture(), &folder.join(file));
            }
        }
    }

    /// cargo test --release -p tyts-app a_full_page_of_translation -- --ignored --nocapture
    #[test]
    #[ignore = "measures"]
    fn a_full_page_of_translation_is_quick() {
        let texts: Vec<String> = (0..200)
            .map(|i| format!("{i} heron. ").repeat(60))
            .collect();
        let texts: Vec<_> = texts.iter().map(|t| (t.as_str(), t.as_str())).collect();
        let (_dir, mut d) = translate_page(&texts);
        size_in_memory(d.ui.window(), 860, 560);
        for what in ["first picture", "the same again"] {
            let began = std::time::Instant::now();
            d.picture();
            println!("{what}: {:?}", began.elapsed());
        }
        let last = d.translations.as_ref().unwrap().list()[0].at;
        d.translations.as_mut().unwrap().remove(last).unwrap();
        let began = std::time::Instant::now();
        d.picture();
        println!("one less: {:?}", began.elapsed());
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

    #[test]
    fn it_is_told_that_quitting_loses_something() {
        let mut d = Desk::new(860, 560);
        assert!(notices(&d.view()).is_empty());
        d.quit_loses = true;
        let told = notices(&d.view());
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].text, say("app.quitLoses", Lang::En));
    }

    /// The disk that does not answer has not read the calls either.
    #[test]
    fn a_notice_over_calls_not_read_yet_is_as_low_as_ever() {
        let mut d = Desk::new(860, 560);
        d.ui.set_page(Page::Calls);
        d.quit_loses = true;
        d.show();
        for place in [CallsPlace::List, CallsPlace::Call] {
            d.ui.global::<CallsView>().set_place(place);
            let picture = d.ui.window().take_snapshot().unwrap();
            let at =
                |x: u32, y: u32| picture.as_slice()[(y * 2 * picture.width() + x * 2) as usize];
            let page = at(215, 500);
            assert_ne!(at(700, 40), page, "the notice");
            assert_eq!(at(700, 400), page, "{place:?}");
        }
    }

    /// TYTS_SHOTS=<folder> cargo test -p tyts-app quit_pictures -- --ignored
    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn quit_pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let mut d = Desk::new(860, 560);
        d.quit_loses = true;
        for (page, title) in [(Page::General, "general"), (Page::Calls, "calls")] {
            d.ui.set_page(page);
            for (theme, name) in SHOT_THEMES {
                for lang in Lang::ALL {
                    d.state.settings.theme = theme;
                    d.state.settings.ui_language = lang;
                    let file = format!("quit-{title}-{name}-{}.png", lang.code());
                    save(&d.picture(), &folder.join(file));
                }
            }
        }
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
        for _ in 0..8 {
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
            (d.old_tyts, d.microphone) = (true, Access::Denied);
            let _ = d.phrases.take_pair();
            let file = |step: &str| folder.join(format!("{step}-{name}-{}.png", lang.code()));
            save(&d.picture(), &file("dictation"));
            (d.old_tyts, d.microphone) = (false, Access::Allowed);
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
            d.phrases = Phrases::new(None);
            let _dir = d.say(&said.each_ref().map(String::as_str));
            let at = d.at(0);
            let was = d.phrases.text(at).unwrap().to_owned();
            let first = was.split(' ').nth(1).unwrap().to_owned();
            d.phrases.fix(at, &was.replacen(&first, "Slint", 1));
            d.copied = Some((Copying::Phrase(d.at(1)), false));
            d.words_full = true;
            save(&d.picture(), &file("remember"));
            d.words_full = false;
            d.phrases = Phrases::new(None);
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

    #[test]
    fn what_is_printed_of_it_has_no_texts() {
        let (secret, at) = (|| "secret".to_string(), Timestamp::UNIX_EPOCH);
        let all = [
            Asked::AddWord {
                word: secret(),
                heard: secret(),
            },
            Asked::RemoveWord(secret()),
            Asked::RemovePair(secret()),
            Asked::Fix(at, secret()),
            Asked::Write(at, secret()),
            Asked::Layout(LayoutWish::default(), secret()),
            Asked::General(GeneralWish::Agree, secret()),
        ];
        let printed = format!("{all:?}");
        assert!(!printed.contains("secret"), "{printed}");
    }
}
