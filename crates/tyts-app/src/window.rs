//! The settings window: what it shows, and what the person asks for in it.
//! It lives while it is open: closed, it is dropped with everything it holds.

use std::rc::Rc;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    CloseRequestResponse, ComponentHandle, ModelRc, PlatformError, SharedString, VecModel,
};
use tyts_core::{Hotkey, Lang, Mod, Theme, phrase, phrases};

use crate::keys::{Action, Hearing};
use crate::state::{Problem, State};
use crate::{AppWindow, KeyLine, NoticeLine, T, ThemeChoice};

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
}

/// Everything the window shows.
pub struct View<'a> {
    pub state: &'a State,
    pub hearing: Hearing,
    pub old_tyts: bool,
}

pub fn create(ask: impl Fn(Asked) + 'static) -> Result<AppWindow, PlatformError> {
    let ui = AppWindow::new()?;
    ui.global::<T>()
        .on_t(|key, lang| say(&key, lang_at(lang)).into());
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

    use crate::Page;

    /// Draws to memory: no screen and no permission needed.
    struct NoScreen(Rc<MinimalSoftwareWindow>);

    impl Platform for NoScreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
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
                asked,
            };
            desk.show();
            desk
        }

        fn show(&self) {
            show(
                &self.ui,
                &View {
                    state: &self.state,
                    hearing: self.hearing,
                    old_tyts: self.old_tyts,
                },
            );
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
        let named = [keys_in("ui", "T.t(\""), keys_in("src", "say(\"")].concat();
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
        // The two pages, then the interface's language.
        for _ in 0..3 {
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
        d.press(Key::Tab);
        d.press(Key::Return);
        assert_eq!(d.ui.get_page(), Page::Keys);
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
        d.click((60, 105));
        assert_eq!(d.ui.get_page(), Page::Keys);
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
        ];
        let mut asked = d.clicks_ask(Page::Keys);
        asked.retain(|a| *a != Asked::StopRecording);
        assert_eq!(asked, buttons);

        // The one being recorded has Cancel alone.
        d.state.record(Action::OpenWindow);
        d.show();
        let asked = d.clicks_ask(Page::Keys);
        assert!(asked.contains(&Asked::StopRecording));
        assert_eq!(asked[asked.len() - 2..], buttons[2..]);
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
        let told = |d: &Desk| {
            let view = View {
                state: &d.state,
                hearing: d.hearing,
                old_tyts: d.old_tyts,
            };
            notices(&view).len()
        };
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
                for (page, title) in [(Page::General, "general"), (Page::Keys, "keys")] {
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
            for (page, title) in [(Page::General, "general"), (Page::Keys, "keys")] {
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
