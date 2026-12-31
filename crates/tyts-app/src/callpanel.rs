//! The panel of a call: what it says, where it stands, and what the person asks for in it.
//! The window lives while there is something to show.

use std::rc::Rc;
use std::time::Duration;

use slint::platform::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalPosition, ModelRc, PlatformError, VecModel,
};
use tyts_calls::{Kind, NoSource, Note, Panel, PanelStage};
use tyts_core::{Lang, Settings};
use tyts_platform::{Permission, Rect, float_over, front_window, screens};

use crate::badge;
use crate::call::Shown;
use crate::card::{bounds, put};
use crate::window::{self, fill, say};
use crate::{CallButton, CallWindow, CallWish};

/// In points, as in ui/callpanel.slint.
const WIDTH: f64 = 360.0;
const LEAST: f64 = 44.0;
/// As long nobody has been heard when the panel asks, in minutes: see `tyts_calls::quiet`.
const QUIET: &str = "10";

/// What happened in the window. Whoever carries it out does so after the window's own call has
/// ended: it may drop the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked {
    Wish(CallWish),
    /// The mouse came over it: a click may take the keyboard from the program in front.
    Near,
    /// It wants to be of another height.
    Outgrown,
}

pub struct Frame {
    ui: CallWindow,
    /// On the screen, in its place.
    stands: bool,
    /// Those on the window: a button put there anew would lose the click that is on it.
    buttons: Vec<CallButton>,
    links: Vec<CallButton>,
}

/// What stands on the panel.
#[derive(Default)]
struct Face {
    running: Option<Running>,
    title: String,
    about: String,
    note: String,
    over: bool,
    buttons: Vec<CallButton>,
    links: Vec<CallButton>,
}

#[derive(Default)]
struct Running {
    voice_note: bool,
    time: String,
    live: bool,
    beat: bool,
    paused: bool,
    can_pause: bool,
    can_stop: bool,
    can_hide: bool,
}

impl Frame {
    /// Not on the screen yet: see `stand`.
    pub fn new(ask: impl Fn(Asked) + 'static) -> Result<Frame, PlatformError> {
        let ui = badge::without_the_keyboard(CallWindow::new)?;
        window::speak(&ui);
        let ask = Rc::new(ask);
        let asks = ask.clone();
        ui.on_asked(move |wish| asks(Asked::Wish(wish)));
        let asks = ask.clone();
        ui.on_outgrown(move || asks(Asked::Outgrown));
        let asks = ask.clone();
        ui.window().on_close_requested(move || {
            asks(Asked::Wish(CallWish::Hide));
            CloseRequestResponse::KeepWindowShown
        });
        ui.window().on_winit_window_event(move |_, event| {
            if matches!(event, winit::event::WindowEvent::CursorEntered { .. }) {
                ask(Asked::Near);
            }
            EventResult::Propagate
        });
        Ok(Frame {
            ui,
            stands: false,
            buttons: vec![],
            links: vec![],
        })
    }

    /// `copied`: the phrase for the chat is on the clipboard, or could not be put there.
    pub fn show(&mut self, shown: &Shown, settings: &Settings, copied: Option<bool>) {
        window::set_look(&self.ui, settings);
        let face = face(shown, settings.ui_language, copied);
        let ui = &self.ui;
        ui.set_running(face.running.is_some());
        let running = face.running.unwrap_or_default();
        ui.set_voice_note(running.voice_note);
        ui.set_time(running.time.into());
        ui.set_live(running.live);
        ui.set_beat(running.beat);
        ui.set_paused(running.paused);
        ui.set_can_pause(running.can_pause);
        ui.set_can_stop(running.can_stop);
        ui.set_can_hide(running.can_hide);
        ui.set_over(face.over);
        ui.set_panel_title(face.title.into());
        ui.set_about(face.about.into());
        ui.set_note(face.note.into());
        let model = |of: &[CallButton]| ModelRc::new(VecModel::from(of.to_vec()));
        if face.buttons != self.buttons {
            ui.set_buttons(model(&face.buttons));
            self.buttons = face.buttons;
        }
        if face.links != self.links {
            ui.set_links(model(&face.links));
            self.links = face.links;
        }
    }

    /// Whether the person sees it.
    pub fn stands(&self) -> bool {
        self.stands
    }

    /// Puts it on the screen the person is on. False: the system has not made the window yet, and
    /// it is to be tried again. `appeared` is called when it came there just now. After an error
    /// this window will not be seen.
    pub fn stand(&mut self, appeared: impl FnOnce()) -> Result<bool, PlatformError> {
        if self.stands {
            return Ok(true);
        }
        self.measure();
        let height = self.height();
        let window = self.ui.window();
        let put = window.with_winit_window(|w| {
            stand_at(w, front_window(), height);
            // In this order, as the badge's.
            w.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
            float_over(w);
        });
        if put.is_none() {
            return Ok(false);
        }
        self.ui.show()?;
        self.stands = true;
        appeared();
        Ok(true)
    }

    /// As high as what it shows. It grows upwards: the badge is under it.
    pub fn fit(&self) {
        if !self.stands {
            return;
        }
        let height = self.height();
        self.ui.window().with_winit_window(|w| {
            if let Some(now) = bounds(w) {
                stand_at(w, Some(now), height);
            }
        });
    }

    fn height(&self) -> f64 {
        f64::from(self.ui.get_wanted()).max(LEAST)
    }

    /// See the card's.
    fn measure(&self) {
        let position = LogicalPosition::new(-1.0, -1.0);
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::PointerMoved { position });
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // A window on the screen keeps itself alive.
        let _ = self.ui.hide();
    }
}

/// On the screen that shows most of `on`.
fn stand_at(w: &winit::window::Window, on: Option<Rect>, height: f64) {
    let size = (WIDTH, height);
    if let Some(place) = badge::place(on, &screens(), size, badge::ABOVE) {
        let units = |points: f64| (points * place.scale).round() as i32;
        let at = Rect {
            x: place.x,
            y: place.y,
            width: units(WIDTH),
            height: units(height),
        };
        put(w, at, place.scale);
    }
}

/// Whose settings of the system help. None: they do not.
pub fn permission(shown: &Shown) -> Option<Permission> {
    let Shown::Call { panel, .. } = shown else {
        return None;
    };
    match panel.note {
        Note::NoMicrophone(NoSource::NotAllowed)
        | Note::NoSources([NoSource::NotAllowed, _])
        // One question at a time: the other one is told once this is allowed.
        => Some(Permission::Microphone),
        Note::NoComputer(NoSource::NotAllowed) | Note::NoSources([_, NoSource::NotAllowed]) => {
            Some(Permission::ScreenRecording)
        }
        // A Mac gives silence, and no error, when it is not allowed.
        Note::Silent if cfg!(target_os = "macos") => Some(Permission::ScreenRecording),
        _ => None,
    }
}

fn face(shown: &Shown, lang: Lang, copied: Option<bool>) -> Face {
    let say = |key| say(key, lang);
    let button = |key, wish, primary| CallButton {
        text: say(key).into(),
        wish,
        primary,
    };
    let Shown::Call { panel, hides } = shown else {
        return Face {
            title: say("call.quitAsk"),
            buttons: vec![
                button("common.cancel", CallWish::Stay, false),
                button("call.quitStop", CallWish::Quit, true),
            ],
            ..Face::default()
        };
    };
    let phrase = match copied {
        None => "call.copyPhrase",
        Some(true) => "common.copied",
        Some(false) => "dictate.notCopied",
    };
    let phrase = button(phrase, CallWish::CopyPhrase, false);
    let settings =
        permission(shown).map(|_| button("access.openSettings", CallWish::Settings, false));
    match panel.stage {
        PanelStage::Consent => Face {
            title: say("call.consentAsk"),
            about: say("call.consentDetail"),
            links: vec![phrase],
            buttons: vec![
                button("common.cancel", CallWish::Later, false),
                button("call.consentRecord", CallWish::Record, true),
            ],
            ..Face::default()
        },
        PanelStage::Asks { app, consent } => {
            let mut about = fill(&say("call.askNote"), app);
            if consent {
                about = format!(
                    "{about}\n{}. {}",
                    say("call.consentAsk"),
                    say("call.consentDetail")
                );
            }
            Face {
                title: say("call.askTitle"),
                about,
                links: consent.then_some(phrase).into_iter().collect(),
                buttons: vec![
                    button("call.askLater", CallWish::Later, false),
                    button("call.askRecord", CallWish::Record, true),
                ],
                ..Face::default()
            }
        }
        PanelStage::Over => Face {
            over: true,
            title: note(panel.note, panel.kind, lang),
            links: settings.into_iter().collect(),
            ..Face::default()
        },
        PanelStage::Starting | PanelStage::Recording | PanelStage::Paused | PanelStage::Saving => {
            let link = match panel.note {
                Note::StillThere { .. } => Some(button("call.stillGoOn", CallWish::GoOn, false)),
                Note::StartedItself => Some(button("call.dontRecord", CallWish::Discard, false)),
                _ => settings,
            };
            Face {
                running: Some(running(panel, *hides, lang)),
                note: note(panel.note, panel.kind, lang),
                links: link.into_iter().collect(),
                ..Face::default()
            }
        }
    }
}

fn running(panel: &Panel, can_hide: bool, lang: Lang) -> Running {
    let stage = panel.stage;
    let time = clock(Duration::from_secs(panel.seconds));
    let can_pause = matches!(stage, PanelStage::Recording | PanelStage::Paused);
    Running {
        voice_note: panel.kind == Kind::Note,
        time: match stage {
            PanelStage::Starting => say("call.starting", lang),
            PanelStage::Saving => say("call.saving", lang),
            _ => time,
        },
        live: panel.live,
        beat: panel.seconds % 2 == 1,
        paused: stage == PanelStage::Paused,
        can_pause,
        can_stop: stage != PanelStage::Saving,
        can_hide,
    }
}

fn note(note: Note, kind: Kind, lang: Lang) -> String {
    let say = |key| say(key, lang);
    match note {
        Note::Nothing => String::new(),
        Note::StillThere { left } => say("call.stillAsk")
            .replace("{minutes}", QUIET)
            .replace("{time}", &clock(Duration::from_secs(left.into()))),
        Note::NoComputer(NoSource::NotAllowed) => {
            format!("{}. {}", say("call.screenAsk"), say("call.screenDetail"))
        }
        Note::NoComputer(NoSource::NeedsNewer) => say("call.needsNewer"),
        Note::NoComputer(NoSource::Failed) => say("call.noSystem"),
        Note::Silent => say("call.silent"),
        Note::NoMicrophone(_) => say("call.noMic"),
        Note::StartedItself => say("call.autoStarted"),
        Note::NoSources(_) if kind == Kind::Note => say("note.noMic"),
        Note::NoSources(_) => say("call.noSources"),
        Note::NoSpace => fill(&say("call.noSpace"), &say("call.spaceWanted")),
        Note::SpaceOver => say("call.spaceOver"),
        Note::SourcesLost if kind == Kind::Note => say("note.micLost"),
        Note::SourcesLost => say("call.sourcesLost"),
        Note::Disk => say("call.diskFailed"),
    }
}

/// "0:42", and "1:02:05" from an hour on.
fn clock(past: Duration) -> String {
    let past = past.as_secs();
    let (hours, minutes, seconds) = (past / 3600, past / 60 % 60, past % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::PointerEventButton;
    use std::cell::RefCell;
    use tyts_core::Theme;
    use tyts_platform::Screen;

    const HEIGHT: u32 = 400;

    struct Desk {
        frame: Frame,
        asked: Rc<RefCell<Vec<Asked>>>,
    }

    impl Desk {
        fn new() -> Desk {
            window::draw_to_memory();
            let asked = Rc::<RefCell<Vec<Asked>>>::default();
            let asks = asked.clone();
            let frame = Frame::new(move |what| asks.borrow_mut().push(what)).unwrap();
            window::size_in_memory(frame.ui.window(), WIDTH as u32, HEIGHT);
            frame.ui.show().unwrap();
            Desk { frame, asked }
        }

        fn show(&mut self, shown: &Shown) {
            self.frame.show(shown, &Settings::default(), None);
            self.frame.measure();
        }

        /// What a click can ask for, all over the panel, each once.
        fn clicks_ask(&self) -> Vec<CallWish> {
            self.asked.take();
            let mut all = vec![];
            let window = self.frame.ui.window();
            let button = PointerEventButton::Left;
            for y in (4..HEIGHT).step_by(8) {
                for x in (4..WIDTH as u32).step_by(8) {
                    let position = LogicalPosition::new(x as f32, y as f32);
                    window.dispatch_event(WindowEvent::PointerMoved { position });
                    window.dispatch_event(WindowEvent::PointerPressed { position, button });
                    window.dispatch_event(WindowEvent::PointerReleased { position, button });
                    for asked in self.asked.take() {
                        if let Asked::Wish(wish) = asked
                            && !all.contains(&wish)
                        {
                            all.push(wish);
                        }
                    }
                }
            }
            all
        }
    }

    fn panel(stage: PanelStage, note: Note) -> Shown {
        let live = stage == PanelStage::Recording;
        let panel = Panel {
            kind: Kind::Call,
            stage,
            seconds: 3725,
            live,
            note,
        };
        Shown::Call { panel, hides: true }
    }

    fn of_a_note(shown: Shown) -> Shown {
        let Shown::Call { mut panel, hides } = shown else {
            return shown;
        };
        panel.kind = Kind::Note;
        Shown::Call { panel, hides }
    }

    /// Everything the panel may say, with a name for its picture.
    fn all() -> Vec<(String, Shown)> {
        use NoSource::{Failed, NeedsNewer, NotAllowed};
        let asks = |consent| PanelStage::Asks {
            app: "Microsoft Teams",
            consent,
        };
        let mut all = vec![("quit".into(), Shown::MayQuit)];
        for stage in [
            PanelStage::Consent,
            asks(false),
            asks(true),
            PanelStage::Starting,
            PanelStage::Recording,
            PanelStage::Paused,
            PanelStage::Saving,
        ] {
            all.push((format!("{stage:?}"), panel(stage, Note::Nothing)));
        }
        for note in [
            Note::StillThere { left: 59 },
            Note::NoComputer(NotAllowed),
            Note::NoComputer(NeedsNewer),
            Note::NoComputer(Failed),
            Note::Silent,
            Note::NoMicrophone(NotAllowed),
            Note::NoMicrophone(Failed),
            Note::StartedItself,
        ] {
            all.push((format!("{note:?}"), panel(PanelStage::Recording, note)));
        }
        for note in [
            Note::NoSources([NotAllowed, Failed]),
            Note::NoSources([Failed, Failed]),
            Note::NoSpace,
            Note::SpaceOver,
            Note::SourcesLost,
            Note::Disk,
        ] {
            all.push((format!("Over {note:?}"), panel(PanelStage::Over, note)));
        }
        for (name, stage, note) in [
            ("line", PanelStage::Recording, Note::Nothing),
            (
                "quiet",
                PanelStage::Recording,
                Note::StillThere { left: 59 },
            ),
            (
                "denied",
                PanelStage::Over,
                Note::NoSources([NotAllowed, NotAllowed]),
            ),
            ("lost", PanelStage::Over, Note::SourcesLost),
        ] {
            all.push((format!("Note {name}"), of_a_note(panel(stage, note))));
        }
        all
    }

    fn every_look(mut see: impl FnMut(&Desk, String)) {
        let mut d = Desk::new();
        let mut settings = Settings::default();
        for theme in [Theme::Light, Theme::Dark] {
            settings.theme = theme;
            for lang in Lang::ALL {
                settings.ui_language = lang;
                for (name, shown) in all() {
                    d.frame.show(&shown, &settings, None);
                    d.frame.measure();
                    see(&d, format!("{name}-{}-{theme:?}", lang.code()));
                }
            }
        }
    }

    #[test]
    fn nothing_it_says_is_cut() {
        let mut looks = 0;
        every_look(|d, name| {
            assert!(d.frame.ui.get_fits(), "{name}");
            let height = d.frame.height();
            assert!(
                (LEAST..f64::from(HEIGHT)).contains(&height),
                "{name}: {height}"
            );
            looks += 1;
        });
        assert_eq!(looks, all().len() * 3 * 2);
    }

    #[test]
    fn every_phrase_has_words_and_no_empty_place() {
        for lang in Lang::ALL {
            for (name, shown) in all() {
                let face = face(&shown, lang, None);
                let texts = [&face.title, &face.about, &face.note];
                assert!(texts.iter().all(|t| !t.contains('{')), "{name}");
                // `say` gives the key when there is no phrase.
                assert!(texts.iter().all(|t| !t.starts_with("call.")), "{name}");
                assert!(face.running.is_some() != !face.title.is_empty(), "{name}");
            }
        }
    }

    #[test]
    fn a_click_works_everything_and_nothing_more() {
        use CallWish as W;
        let mac = cfg!(target_os = "macos");
        let recording = |note| panel(PanelStage::Recording, note);
        let over = |note| panel(PanelStage::Over, note);
        let asks = |consent| {
            let app = "Zoom";
            panel(PanelStage::Asks { app, consent }, Note::Nothing)
        };
        let denied = NoSource::NotAllowed;
        let silent = if mac {
            vec![W::Pause, W::Stop, W::Hide, W::Settings]
        } else {
            vec![W::Pause, W::Stop, W::Hide]
        };
        let mut d = Desk::new();
        for (shown, wishes) in [
            (Shown::MayQuit, vec![W::Stay, W::Quit]),
            (
                panel(PanelStage::Consent, Note::Nothing),
                vec![W::CopyPhrase, W::Later, W::Record],
            ),
            (asks(false), vec![W::Later, W::Record]),
            (asks(true), vec![W::CopyPhrase, W::Later, W::Record]),
            (
                panel(PanelStage::Starting, Note::Nothing),
                vec![W::Stop, W::Hide],
            ),
            (recording(Note::Nothing), vec![W::Pause, W::Stop, W::Hide]),
            (
                panel(PanelStage::Paused, Note::Nothing),
                vec![W::Resume, W::Stop, W::Hide],
            ),
            (panel(PanelStage::Saving, Note::Nothing), vec![W::Hide]),
            (
                recording(Note::StillThere { left: 5 }),
                vec![W::Pause, W::Stop, W::Hide, W::GoOn],
            ),
            (
                recording(Note::StartedItself),
                vec![W::Pause, W::Stop, W::Hide, W::Discard],
            ),
            (
                recording(Note::NoComputer(denied)),
                vec![W::Pause, W::Stop, W::Hide, W::Settings],
            ),
            (recording(Note::Silent), silent),
            (over(Note::NoSpace), vec![W::Hide]),
            (
                over(Note::NoSources([denied, NoSource::Failed])),
                vec![W::Hide, W::Settings],
            ),
        ] {
            d.show(&shown);
            assert_eq!(d.clicks_ask(), wishes, "{shown:?}");
        }
    }

    #[test]
    fn of_a_note_nothing_is_said_of_a_call() {
        let title = |note, lang| {
            let shown = of_a_note(panel(PanelStage::Over, note));
            face(&shown, lang, None).title
        };
        let failed = [NoSource::Failed; 2];
        for lang in [Lang::En, Lang::Uk, Lang::Ru] {
            for note in [Note::NoSources(failed), Note::SourcesLost] {
                let call = face(&panel(PanelStage::Over, note), lang, None).title;
                assert_ne!(title(note, lang), call);
            }
        }
        let mut d = Desk::new();
        let line = of_a_note(panel(PanelStage::Recording, Note::Nothing));
        d.show(&line);
        assert!(d.frame.ui.get_voice_note());
        d.show(&panel(PanelStage::Recording, Note::Nothing));
        assert!(!d.frame.ui.get_voice_note());
    }

    #[test]
    fn a_line_with_nothing_to_hide_has_no_button_for_it() {
        let mut d = Desk::new();
        let Shown::Call { panel, .. } = panel(PanelStage::Recording, Note::Nothing) else {
            panic!("no panel");
        };
        let hides = false;
        d.show(&Shown::Call { panel, hides });
        assert_eq!(d.clicks_ask(), [CallWish::Pause, CallWish::Stop]);
    }

    #[test]
    fn a_window_the_system_has_not_made_does_not_stand() {
        // Nor does it here: there is no window of the system's in memory.
        let mut d = Desk::new();
        d.show(&Shown::MayQuit);
        let stands = d.frame.stand(|| panic!("it did not appear"));
        assert!(!stands.unwrap() && !d.frame.stands());
    }

    #[test]
    fn a_second_that_passes_does_not_take_the_button_from_under_a_click() {
        let mut d = Desk::new();
        let still = |left| panel(PanelStage::Recording, Note::StillThere { left });
        d.show(&still(50));
        // Where the click on "Keep recording" is.
        let place = (0..HEIGHT)
            .step_by(4)
            .map(|y| LogicalPosition::new(60.0, y as f32));
        let button = PointerEventButton::Left;
        let mut kept = false;
        for position in place {
            d.asked.take();
            let press = WindowEvent::PointerPressed { position, button };
            d.frame.ui.window().dispatch_event(press);
            d.show(&still(49));
            let release = WindowEvent::PointerReleased { position, button };
            d.frame.ui.window().dispatch_event(release);
            kept |= d.asked.take().contains(&Asked::Wish(CallWish::GoOn));
            d.show(&still(50));
        }
        assert!(kept);
    }

    #[test]
    fn the_settings_of_the_system_are_those_that_help() {
        use NoSource::{Failed, NotAllowed};
        let of = |note| permission(&panel(PanelStage::Over, note));
        let both = Note::NoSources([NotAllowed, NotAllowed]);
        assert_eq!(of(both), Some(Permission::Microphone));
        let other = Note::NoSources([Failed, NotAllowed]);
        assert_eq!(of(other), Some(Permission::ScreenRecording));
        assert_eq!(of(Note::NoMicrophone(Failed)), None);
        assert_eq!(of(Note::NoSpace), None);
        assert_eq!(permission(&Shown::MayQuit), None);
    }

    #[test]
    fn it_stands_over_the_badge_and_not_on_it() {
        let whole = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        for scale in [1.0, 1.5] {
            let screens = [Screen {
                bounds: whole,
                work: whole,
                scale,
            }];
            let badge = badge::place(None, &screens, badge::SIZE, badge::GAP).unwrap();
            for height in [48.0, 200.0] {
                let panel = badge::place(None, &screens, (WIDTH, height), badge::ABOVE).unwrap();
                let ends = panel.y + (height * scale).round() as i32;
                let gap = (badge::GAP * scale).round() as i32;
                assert!((badge.y - ends - gap).abs() <= 1, "{height}: {ends}");
                assert_eq!(panel.x, badge.x);
            }
        }
    }

    #[test]
    fn the_copied_phrase_is_told_on_its_button() {
        let link = |copied| {
            let shown = panel(PanelStage::Consent, Note::Nothing);
            face(&shown, Lang::En, copied).links[0].text.to_string()
        };
        assert_eq!(link(None), "Copy a phrase for the chat");
        assert_eq!(link(Some(true)), "Copied");
        assert_ne!(link(Some(false)), link(None));
    }

    #[test]
    fn the_line_of_a_recording_tells_the_time_or_what_is_done() {
        let time = |stage| {
            let face = face(&panel(stage, Note::Nothing), Lang::Ru, None);
            face.running.unwrap().time
        };
        assert_eq!(time(PanelStage::Recording), "1:02:05");
        assert_eq!(time(PanelStage::Paused), "1:02:05");
        assert_eq!(time(PanelStage::Starting), "Начинаю…");
        assert_eq!(time(PanelStage::Saving), "Сохраняю…");
    }

    #[test]
    fn the_time_has_hours_when_there_are_any() {
        let clock = |s| clock(Duration::from_secs(s));
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(754), "12:34");
        assert_eq!(clock(3599), "59:59");
        assert_eq!(clock(3725), "1:02:05");
    }

    #[test]
    #[ignore = "draws the panel for a person to look at"]
    fn pictures() {
        let folder = std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>");
        every_look(|d, name| {
            window::size_in_memory(d.frame.ui.window(), WIDTH as u32, d.frame.height() as u32);
            let picture = d.frame.ui.window().take_snapshot().unwrap();
            let name: String = name
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '-')
                .collect();
            let file = std::path::Path::new(&folder).join(format!("call-{name}.png"));
            window::save_picture(&picture, &file);
        });
    }
}
