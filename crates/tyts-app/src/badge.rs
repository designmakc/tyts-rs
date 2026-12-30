//! The recording badge: what it says and when, where it stands, and its window.
//! The window lives as long as a phrase does, or a trouble is told.

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use slint::winit_030::{WinitWindowAccessor, winit};
use slint::{ComponentHandle, ModelRc, PlatformError, VecModel};
use tyts_core::Settings;
use tyts_platform::{Rect, Screen, float_over, screens};

use crate::dictation::{Phase, Trouble};
use crate::window::{self, say};
use crate::{BadgeFace, BadgeWindow};

/// Nothing is shown of a shorter phrase: Right Alt with a letter begins one too.
const QUIET: Duration = Duration::from_millis(250);
const TROUBLE: Duration = Duration::from_millis(3500);
/// How often the badge is looked at while it is needed.
pub const TICK: Duration = Duration::from_millis(50);
/// The last 3 seconds.
const WAVE: usize = 60;
/// In points, as in ui/badge.slint.
const SIZE: (f64, f64) = (360.0, 44.0);
/// Above the bottom of the screen's free part.
const GAP: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Face {
    Opening,
    Recording { since: Instant },
    Typing,
    Trouble(Trouble),
}

/// What is to be seen now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub face: Option<Face>,
    /// The icon by the clock says so too, whether the badge is wanted or not.
    pub recording: bool,
}

/// What the badge has to say, without its window.
#[derive(Default)]
pub struct Badge {
    /// When the phrase began.
    began: Option<Instant>,
    /// Told one after another.
    troubles: VecDeque<Trouble>,
    /// When the first of them was first seen.
    since: Option<Instant>,
    wave: VecDeque<f32>,
}

impl Badge {
    pub fn tell(&mut self, why: Trouble) {
        self.troubles.push_back(why);
    }

    /// `wanted`: the person has the badge on. A trouble is told either way.
    pub fn look(&mut self, phase: Phase, wanted: bool, now: Instant) -> Seen {
        if phase == Phase::Idle {
            self.began = None;
            return Seen {
                face: self.trouble(now).map(Face::Trouble),
                recording: false,
            };
        }
        self.troubles.clear();
        self.since = None;
        let began = *self.began.get_or_insert(now);
        if now.saturating_duration_since(began) < QUIET {
            return Seen::default();
        }
        let face = match phase {
            Phase::Idle => None,
            Phase::Opening => Some(Face::Opening),
            Phase::Recording { since } => Some(Face::Recording { since }),
            Phase::Working => Some(Face::Typing),
        };
        Seen {
            face: face.filter(|_| wanted),
            recording: matches!(phase, Phase::Recording { .. }),
        }
    }

    fn trouble(&mut self, now: Instant) -> Option<Trouble> {
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) >= TROUBLE {
            self.troubles.pop_front();
            self.since = Some(now);
        }
        if self.troubles.is_empty() {
            self.since = None;
        }
        self.troubles.front().copied()
    }

    /// Whether it has to be looked at again.
    pub fn busy(&self, phase: Phase) -> bool {
        phase != Phase::Idle || !self.troubles.is_empty()
    }

    /// The loudness now, once in a `TICK`.
    pub fn hear(&mut self, phase: Phase, level: f32) {
        self.wave.resize(WAVE, 0.0);
        if matches!(phase, Phase::Recording { .. }) {
            self.wave.pop_front();
            self.wave.push_back(level);
        } else {
            self.wave.iter_mut().for_each(|l| *l = 0.0);
        }
    }
}

/// The window. Gone from the screen when it is dropped.
pub struct Strip {
    ui: BadgeWindow,
    stands: Stands,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stands {
    NotYet,
    Shown,
    /// It would have caught the clicks meant for the program under it.
    Refused,
}

thread_local! {
    /// The window being made is this one: the settings window must take the keyboard, this must not.
    static MAKING: Cell<bool> = const { Cell::new(false) };
}

/// For each window of Tyts's before it is made.
pub fn attributes(window: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    if !MAKING.get() {
        return window;
    }
    #[cfg(windows)]
    let window = {
        use winit::platform::windows::WindowAttributesExtWindows;
        window.with_skip_taskbar(true)
    };
    window.with_active(false)
}

impl Strip {
    /// Not on the screen yet: the system gives a window its place only a moment later.
    pub fn new() -> Result<Strip, PlatformError> {
        MAKING.set(true);
        let ui = BadgeWindow::new();
        MAKING.set(false);
        Ok(Strip {
            ui: ui?,
            stands: Stands::NotYet,
        })
    }

    /// The window for what is to be seen now. `wanted`: the person has the badge on.
    pub fn ready(strip: &mut Option<Strip>, face: Option<Face>, wanted: bool) {
        // The trouble of the phrase before: the next one may be typed on another screen.
        if face.is_none() && strip.as_ref().is_some_and(|s| s.stands == Stands::Shown) {
            *strip = None;
        }
        // Made while the phrase is too short to be seen, to be ready when it is not.
        if strip.is_none() && (wanted || face.is_some()) {
            *strip = Strip::new()
                .inspect_err(|e| eprintln!("tyts: the badge did not open: {e}"))
                .ok();
        }
    }

    pub fn say(&self, badge: &Badge, face: Face, settings: &Settings, now: Instant) {
        let ui = &self.ui;
        ui.global::<crate::Theme>()
            .set_choice(window::theme_choice(settings.theme));
        let lang = settings.ui_language;
        ui.set_face(match face {
            Face::Recording { .. } => BadgeFace::Recording,
            Face::Trouble(_) => BadgeFace::Trouble,
            Face::Opening | Face::Typing => BadgeFace::Words,
        });
        match face {
            Face::Recording { since } => {
                ui.set_time(clock(now.saturating_duration_since(since)).into());
                ui.set_wave(ModelRc::new(VecModel::from_iter(
                    badge.wave.iter().copied(),
                )));
            }
            Face::Opening => ui.set_text(say("badge.opening", lang).into()),
            Face::Typing => ui.set_text(say("badge.typing", lang).into()),
            Face::Trouble(why) => ui.set_text(say(phrase_of(why), lang).into()),
        }
    }

    /// Puts it on the screen `front` is on. True: it came there just now.
    pub fn show(&mut self, front: impl FnOnce() -> Option<Rect>) -> bool {
        let window = self.ui.window();
        if self.stands != Stands::NotYet {
            return false;
        }
        let through = window.with_winit_window(|w| w.set_cursor_hittest(false));
        let Some(through) = through else {
            return false;
        };
        if !self.lets_clicks_through(through) {
            return false;
        }
        let window = self.ui.window();
        window.with_winit_window(|w| {
            if let Some(place) = place(front(), &screens(), SIZE) {
                w.set_outer_position(place.for_winit());
            }
            // In this order: on a Mac `float_over` puts it higher still. Slint's `always-on-top`
            // would come after both and lower it.
            w.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
            float_over(w);
        });
        if let Err(e) = self.ui.show() {
            eprintln!("tyts: the badge did not open: {e}");
        }
        self.stands = Stands::Shown;
        true
    }

    /// `set`: whether the system lets clicks go to what is under it.
    fn lets_clicks_through(&mut self, set: Result<(), impl std::fmt::Display>) -> bool {
        if let Err(e) = set {
            eprintln!("tyts: no badge, it would take clicks: {e}");
            self.stands = Stands::Refused;
            return false;
        }
        true
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        // A window on the screen keeps itself alive.
        let _ = self.ui.hide();
    }
}

fn phrase_of(why: Trouble) -> &'static str {
    match why {
        Trouble::NoMicrophone => "trouble.noMicrophone",
        Trouble::MicrophoneDenied => "trouble.microphoneDenied",
        Trouble::MicrophoneSilent => "trouble.microphoneSilent",
        Trouble::NothingHeard => "trouble.nothingHeard",
        Trouble::NotTyped => "trouble.notTyped",
        Trouble::NotKept => "trouble.notKept",
        Trouble::NoModel => "trouble.noModel",
    }
}

/// The top left corner, in pixels, and the scale of the screen it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: i32,
    y: i32,
    scale: f64,
}

impl Place {
    /// On a Mac winit divides pixels by the scale of the screen the window is on now, not of this one.
    fn for_winit(self) -> winit::dpi::Position {
        use winit::dpi::{LogicalPosition, PhysicalPosition};
        if cfg!(target_os = "macos") {
            let points = |pixels: i32| f64::from(pixels) / self.scale;
            LogicalPosition::new(points(self.x), points(self.y)).into()
        } else {
            PhysicalPosition::new(self.x, self.y).into()
        }
    }
}

/// At the bottom centre of the screen that shows most of `front`, else of the first, the main one.
/// `size` in points. None: there is no screen.
fn place(front: Option<Rect>, screens: &[Screen], size: (f64, f64)) -> Option<Place> {
    let shown = |s: &Screen| front.map_or(0, |f| shared(f, s.bounds));
    let mut on = screens.first()?;
    for screen in screens {
        if shown(screen) > shown(on) {
            on = screen;
        }
    }
    let pixels = |points: f64| (points * on.scale).round() as i32;
    let (width, height, gap) = (pixels(size.0), pixels(size.1), pixels(GAP));
    let work = on.work;
    Some(Place {
        x: work.x + ((work.width - width) / 2).max(0),
        y: work.y + (work.height - gap - height).max(0),
        scale: on.scale,
    })
}

fn shared(a: Rect, b: Rect) -> i64 {
    let along = |from: i32, size: i32, other: i32, other_size: i32| {
        let end = (i64::from(from) + i64::from(size)).min(i64::from(other) + i64::from(other_size));
        (end - i64::from(from.max(other))).max(0)
    };
    along(a.x, a.width, b.x, b.width) * along(a.y, a.height, b.y, b.height)
}

fn clock(past: Duration) -> String {
    let past = past.as_secs();
    format!("{}:{:02}", past / 60, past % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tyts_core::{Lang, Theme};

    const fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const fn screen(bounds: Rect, work: Rect, scale: f64) -> Screen {
        Screen {
            bounds,
            work,
            scale,
        }
    }

    /// The main one with a taskbar, and one to the left of it.
    const TWO: [Screen; 2] = [
        screen(rect(0, 0, 1920, 1080), rect(0, 0, 1920, 1040), 1.0),
        screen(rect(-1280, 0, 1280, 1024), rect(-1280, 0, 1280, 1000), 1.0),
    ];
    const MAIN: (i32, i32) = (780, 964);
    const LEFT: (i32, i32) = (-820, 924);

    fn at(front: Option<Rect>, screens: &[Screen], size: (f64, f64)) -> (i32, i32) {
        let place = place(front, screens, size).unwrap();
        (place.x, place.y)
    }

    #[test]
    fn it_stands_at_the_bottom_centre_of_the_screen_typed_in() {
        let size = (360.0, 64.0);
        let place = |front| at(front, &TWO, size);
        assert_eq!(place(Some(rect(100, 100, 800, 600))), MAIN);
        assert_eq!(place(Some(rect(-1000, 100, 800, 600))), LEFT);
        // On both: where more of it is.
        assert_eq!(place(Some(rect(-500, 100, 800, 600))), LEFT);
        assert_eq!(place(Some(rect(-300, 100, 800, 600))), MAIN);
        // Nowhere to be seen, or none.
        assert_eq!(place(Some(rect(5000, 5000, 800, 600))), MAIN);
        assert_eq!(place(None), MAIN);
    }

    #[test]
    fn its_size_and_gap_grow_with_the_screen_s_scale() {
        let retina = [screen(rect(0, 0, 2880, 1800), rect(0, 50, 2880, 1650), 2.0)];
        let found = place(None, &retina, (360.0, 44.0));
        let (x, y) = ((2880 - 720) / 2, 1700 - 24 - 88);
        assert_eq!(found, Some(Place { x, y, scale: 2.0 }));
    }

    #[test]
    fn it_never_begins_outside_a_screen_too_small_for_it() {
        let small = [screen(rect(50, 60, 300, 40), rect(50, 60, 300, 40), 1.0)];
        assert_eq!(at(None, &small, (360.0, 44.0)), (50, 60));
        assert_eq!(place(None, &[], (360.0, 44.0)), None);
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_phrase_is_shown_after_a_moment_and_goes_with_its_end() {
        let start = Instant::now();
        let mut b = Badge::default();
        let recording = Phase::Recording { since: start };
        assert_eq!(b.look(Phase::Idle, true, start), Seen::default());
        assert_eq!(b.look(Phase::Opening, true, start), Seen::default());
        assert_eq!(b.look(recording, true, start + 249 * MS), Seen::default());
        let seen = |face, recording| Seen {
            face: Some(face),
            recording,
        };
        let late = start + 250 * MS;
        assert_eq!(
            b.look(Phase::Opening, true, late),
            seen(Face::Opening, false)
        );
        assert_eq!(
            b.look(recording, true, late),
            seen(Face::Recording { since: start }, true)
        );
        assert_eq!(
            b.look(Phase::Working, true, late),
            seen(Face::Typing, false)
        );
        assert_eq!(b.look(Phase::Idle, true, late), Seen::default());
        // The next one has a moment of its own.
        assert_eq!(b.look(recording, true, late + MS), Seen::default());
    }

    #[test]
    fn troubles_are_told_at_once_one_after_another() {
        let start = Instant::now();
        let mut b = Badge::default();
        b.tell(Trouble::NotTyped);
        b.tell(Trouble::NotKept);
        assert!(b.busy(Phase::Idle));
        let mut face = |ms: u32| b.look(Phase::Idle, true, start + ms * MS).face;
        assert_eq!(face(0), Some(Face::Trouble(Trouble::NotTyped)));
        assert_eq!(face(3499), Some(Face::Trouble(Trouble::NotTyped)));
        assert_eq!(face(3500), Some(Face::Trouble(Trouble::NotKept)));
        assert_eq!(face(6999), Some(Face::Trouble(Trouble::NotKept)));
        assert_eq!(face(7000), None);
        assert!(!b.busy(Phase::Idle));
    }

    #[test]
    fn a_new_phrase_takes_the_old_trouble_away() {
        let start = Instant::now();
        let mut b = Badge::default();
        b.tell(Trouble::NothingHeard);
        assert!(b.look(Phase::Idle, true, start).face.is_some());
        assert_eq!(b.look(Phase::Opening, true, start + MS).face, None);
        assert_eq!(b.look(Phase::Idle, true, start + 2 * MS).face, None);
    }

    #[test]
    fn a_shown_trouble_leaves_the_screen_when_a_phrase_begins() {
        window::draw_to_memory();
        let shown = || {
            let mut strip = Strip::new().unwrap();
            strip.stands = Stands::Shown;
            Some(strip)
        };
        let stands = |face, wanted| {
            let mut strip = shown();
            Strip::ready(&mut strip, face, wanted);
            strip.as_ref().map(|s| s.stands)
        };
        // Turned off, there is nothing more to show.
        assert_eq!(stands(None, false), None);
        // Turned on, a new one waits, for the screen the person is on now.
        assert_eq!(stands(None, true), Some(Stands::NotYet));
        assert_eq!(stands(Some(Face::Typing), true), Some(Stands::Shown));
        let trouble = Some(Face::Trouble(Trouble::NotTyped));
        assert_eq!(stands(trouble, false), Some(Stands::Shown));
    }

    #[test]
    fn one_that_would_catch_clicks_is_not_shown() {
        window::draw_to_memory();
        let mut strip = Strip::new().unwrap();
        assert!(!strip.lets_clicks_through(Err("refused")));
        assert_eq!(strip.stands, Stands::Refused, "nor is it tried again");
        let mut strip = Strip::new().unwrap();
        assert!(strip.lets_clicks_through(Ok::<(), &str>(())));
        assert_eq!(strip.stands, Stands::NotYet);
    }

    #[test]
    fn turned_off_it_still_tells_troubles_and_the_icon_still_records() {
        let start = Instant::now();
        let mut b = Badge::default();
        let recording = Phase::Recording { since: start };
        b.look(recording, false, start);
        let seen = b.look(recording, false, start + 300 * MS);
        assert_eq!(
            seen,
            Seen {
                face: None,
                recording: true
            }
        );
        b.tell(Trouble::NoModel);
        let face = b.look(Phase::Idle, false, start + 301 * MS).face;
        assert_eq!(face, Some(Face::Trouble(Trouble::NoModel)));
    }

    #[test]
    fn the_wave_holds_the_last_seconds_of_this_phrase() {
        let recording = Phase::Recording {
            since: Instant::now(),
        };
        let mut b = Badge::default();
        b.hear(Phase::Opening, 0.9);
        assert_eq!(b.wave.len(), WAVE);
        assert!(b.wave.iter().all(|l| *l == 0.0));
        for i in 0..70 {
            b.hear(recording, i as f32 / 100.0);
        }
        assert_eq!(b.wave.len(), WAVE);
        assert_eq!(b.wave.front(), Some(&0.1));
        assert_eq!(b.wave.back(), Some(&0.69));
        b.hear(Phase::Working, 0.5);
        assert!(b.wave.iter().all(|l| *l == 0.0));
    }

    #[test]
    fn the_time_is_read_as_on_a_clock() {
        let clock = |s| clock(Duration::from_secs(s));
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(69), "1:09");
        assert_eq!(clock(600), "10:00");
    }

    const TROUBLES: [Trouble; 7] = [
        Trouble::NoMicrophone,
        Trouble::MicrophoneDenied,
        Trouble::MicrophoneSilent,
        Trouble::NothingHeard,
        Trouble::NotTyped,
        Trouble::NotKept,
        Trouble::NoModel,
    ];

    /// Every face in every language and theme, with a name for its picture.
    fn every_look(mut see: impl FnMut(&Strip, String)) {
        window::draw_to_memory();
        let strip = Strip::new().unwrap();
        let (width, height) = (SIZE.0 as u32, SIZE.1 as u32);
        window::size_in_memory(strip.ui.window(), width, height);
        strip.ui.show().unwrap();
        let now = Instant::now();
        let since = now - Duration::from_secs(754);
        let recording = Phase::Recording { since };
        let mut badge = Badge::default();
        for i in 0..WAVE {
            let loud = (i as f32 / 4.0).sin().abs() * (i as f32 / 13.0).cos().abs();
            badge.hear(recording, loud);
        }
        let mut settings = Settings::default();
        for theme in [Theme::Light, Theme::Dark] {
            settings.theme = theme;
            for lang in Lang::ALL {
                settings.ui_language = lang;
                let faces = [Face::Recording { since }, Face::Opening, Face::Typing];
                for face in faces.into_iter().chain(TROUBLES.map(Face::Trouble)) {
                    strip.say(&badge, face, &settings, now);
                    let face = match face {
                        Face::Recording { .. } => "Recording".into(),
                        Face::Trouble(why) => format!("{why:?}"),
                        face => format!("{face:?}"),
                    };
                    see(&strip, format!("{face}-{}-{theme:?}", lang.code()));
                }
            }
        }
    }

    #[test]
    fn nothing_it_says_is_cut() {
        let mut looks = 0;
        every_look(|strip, name| {
            assert!(strip.ui.get_fits(), "{name}");
            looks += 1;
        });
        assert_eq!(looks, 10 * 3 * 2);
    }

    #[test]
    #[ignore = "draws the badge for a person to look at"]
    fn pictures() {
        let folder = std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>");
        every_look(|strip, name| {
            let picture = strip.ui.window().take_snapshot().unwrap();
            let file = std::path::Path::new(&folder).join(format!("badge-{name}.png"));
            window::save_picture(&picture, &file);
        });
    }
}
