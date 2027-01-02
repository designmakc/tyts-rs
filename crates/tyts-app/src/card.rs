//! The window of the card: what it shows, where it stands, and what the person asks for in it.
//! It lives while it is on the screen.

use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use slint::platform::{PointerEventButton, WindowEvent};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{CloseRequestResponse, ComponentHandle, LogicalPosition, PlatformError, SharedString};
use tyts_core::{DownloadError, Lang, Settings};
use tyts_platform::{Rect, Screen, float_over, front_window, pointer, screens};
use tyts_translate::{LANGUAGES, NotRead, Outcome, Side, Stage, Why};

use crate::place::{Place, opens, resized, screen_of};
use crate::translate::{Put, Translating};
use crate::window::{self, Clip, fill, language, say};
use crate::{CardOutcome, CardStage, CardView, CardWindow, CardWish};

/// The least height, in points, as in ui/card.slint: what is there before it is measured.
const LEAST: f64 = 90.0;

/// What happened in the window. Whoever carries it out does so after the window's own call has
/// ended: it may drop the window.
#[derive(Clone, PartialEq)]
pub enum Asked {
    Wish(CardWish),
    /// The field holds this now.
    Written(String),
    /// By the place in `offered`.
    From(usize),
    Into(usize),
    /// The person put the cursor at this byte of a half.
    Pointed(Side, usize),
    /// Another window has the keyboard.
    Left,
    /// It is of another size, or wants to be.
    Resized,
    /// The mouse has let the window go.
    Dragged,
    Clipboard(Clip, i32),
}

// What the person writes is never printed.
impl fmt::Debug for Asked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Asked::Wish(wish) => write!(f, "Wish({wish:?})"),
            Asked::Written(text) => write!(f, "Written({} characters)", text.chars().count()),
            Asked::From(i) => write!(f, "From({i})"),
            Asked::Into(i) => write!(f, "Into({i})"),
            Asked::Pointed(side, byte) => write!(f, "Pointed({side:?}, {byte})"),
            Asked::Left => write!(f, "Left"),
            Asked::Resized => write!(f, "Resized"),
            Asked::Dragged => write!(f, "Dragged"),
            Asked::Clipboard(what, number) => write!(f, "Clipboard({what:?}, {number})"),
        }
    }
}

/// Everything the window shows.
pub struct View<'a> {
    pub translating: &'a Translating,
    pub settings: &'a Settings,
    /// See `offered`.
    pub languages: &'a [String],
    /// Of the translators of both languages, in bytes.
    pub size: u64,
    /// The half copied last, and whether it is on the clipboard.
    pub copied: Option<(Side, bool)>,
}

pub struct Frame {
    ui: CardWindow,
    /// On the screen, in its place.
    stands: bool,
    /// The width it was given, in points.
    width: u32,
    /// It fills the screen; where it was before.
    before: Option<Rect>,
}

/// The codes of the languages to choose from: the person's own first.
pub fn offered(models: &[&str], settings: &Settings) -> Vec<String> {
    let known = |code: &str| code == "en" || models.contains(&code);
    let own = [&settings.native].into_iter().chain(&settings.languages);
    let all = LANGUAGES.iter().map(|l| l.code);
    let mut codes: Vec<String> = Vec::new();
    for code in own.map(String::as_str).chain(all) {
        if known(code) && !codes.iter().any(|c| c == code) {
            codes.push(code.to_owned());
        }
    }
    codes
}

/// As the person reads it.
pub fn megabytes(bytes: u64) -> String {
    bytes.div_ceil(1_000_000).to_string()
}

pub fn progress(got: u64, total: u64, lang: Lang) -> String {
    say("download.progress", lang)
        .replace("{got}", &(got / 1_000_000).to_string())
        .replace("{size}", &megabytes(total))
}

/// Why a download failed. `size`: of all of it, in bytes.
pub fn download_trouble(why: DownloadError, size: u64, lang: Lang) -> String {
    match why {
        DownloadError::Offline => say("download.offline", lang),
        DownloadError::Refused(status) => fill(&say("download.refused", lang), &status.to_string()),
        DownloadError::NotWhole => say("download.notWhole", lang),
        DownloadError::NoSpace => fill(&say("download.noSpace", lang), &megabytes(size)),
        DownloadError::Disk(_) => say("download.disk", lang),
        DownloadError::Cancelled => String::new(),
    }
}

impl Frame {
    /// Not on the screen yet: see `stand`.
    pub fn new(text: &str, ask: impl Fn(Asked) + 'static) -> Result<Frame, PlatformError> {
        let ui = crate::badge::without_a_button(CardWindow::new)?;
        window::speak(&ui);
        let ask = Rc::new(ask);
        let view = ui.global::<CardView>();
        view.set_text(text.into());
        let asks = ask.clone();
        view.on_asked(move |wish| asks(Asked::Wish(wish)));
        let asks = ask.clone();
        view.on_written(move |text| asks(Asked::Written(text.into())));
        let with = |what: fn(usize) -> Asked| {
            let ask = ask.clone();
            move |i: i32| {
                if let Ok(i) = usize::try_from(i) {
                    ask(what(i));
                }
            }
        };
        view.on_from_chosen(with(Asked::From));
        view.on_into_chosen(with(Asked::Into));
        view.on_text_pointed(with(|at| Asked::Pointed(Side::Text, at)));
        view.on_translation_pointed(with(|at| Asked::Pointed(Side::Translation, at)));
        let asks = ask.clone();
        view.on_outgrown(move || asks(Asked::Resized));
        let asks = ask.clone();
        let weak = ui.as_weak();
        view.on_drag(move || {
            // Now: the system moves the window by the press that is being told of.
            if let Some(ui) = weak.upgrade() {
                ui.window().with_winit_window(|w| w.drag_window());
                asks(Asked::Dragged);
            }
        });
        let asks = ask.clone();
        window::ask_for_clipboard(&ui, move |what, number| {
            asks(Asked::Clipboard(what, number));
        });
        let asks = ask.clone();
        ui.window().on_close_requested(move || {
            asks(Asked::Wish(CardWish::Close));
            CloseRequestResponse::KeepWindowShown
        });
        ui.window().on_winit_window_event(move |window, event| {
            use winit::event::{ElementState, WindowEvent as Event};
            match event {
                Event::Focused(false) => ask(Asked::Left),
                Event::Resized(_) => ask(Asked::Resized),
                // On Windows such a window is not brought forward by a click.
                Event::MouseInput {
                    state: ElementState::Pressed,
                    ..
                } => {
                    window.with_winit_window(|w| {
                        if !w.has_focus() {
                            w.focus_window();
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
        Ok(Frame {
            ui,
            stands: false,
            width: 0,
            before: None,
        })
    }

    /// Slint makes what a changed state shows only when it goes over the window, to draw it or to
    /// find what is under the mouse. Until then `wanted` is of the old state.
    fn measure(&self) {
        let position = LogicalPosition::new(-1.0, -1.0);
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::PointerMoved { position });
    }

    /// Puts it on the screen, `width` points wide, or forward if it is there. False: the system has
    /// not made the window yet, and it is to be tried again.
    pub fn stand(&mut self, width: u32) -> bool {
        if !self.stands {
            self.measure();
            let wanted = f64::from(self.ui.get_wanted()).max(LEAST);
            let window = self.ui.window();
            let put = window.with_winit_window(|w| {
                let size = |screen: &Screen| {
                    let units = |points: f64| (points * screen.scale).ceil() as i32;
                    (units(f64::from(width)), units(wanted))
                };
                if let Some((at, scale)) = opens(size, pointer(), front_window, &screens()) {
                    put(w, at, scale);
                    self.width = (f64::from(at.width) / scale).round() as u32;
                }
                // In this order, as the badge's.
                w.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                float_over(w);
            });
            if put.is_none() {
                return false;
            }
            self.stands = true;
        }
        window::come_forward(&self.ui);
        true
    }

    /// As high as what it shows, or as the screen.
    pub fn fit(&mut self, expanded: bool) {
        if !self.stands {
            return;
        }
        let wanted = f64::from(self.ui.get_wanted());
        let before = &mut self.before;
        self.ui.window().with_winit_window(|w| {
            let Some(now) = bounds(w) else {
                return;
            };
            let screens = screens();
            let Some(screen) = screen_of(Some(now), &screens) else {
                return;
            };
            let height = (wanted * screen.scale).ceil() as i32;
            let new = match (expanded, *before) {
                (true, Some(_)) => return,
                (true, None) => {
                    *before = Some(now);
                    screen.work
                }
                (false, Some(was)) => {
                    *before = None;
                    resized(was, height, screen.work)
                }
                (false, None) => resized(now, height, screen.work),
            };
            // A pixel lost in rounding would move it for ever.
            if (new.height - now.height).abs() > 1 || new.width != now.width || new.x != now.x {
                put(w, new, screen.scale);
            }
        });
    }

    /// The width the person gave it with the mouse, in points.
    pub fn new_width(&self) -> Option<u32> {
        if !self.stands || self.before.is_some() {
            return None;
        }
        let window = self.ui.window();
        let width = window.size().to_logical(window.scale_factor()).width;
        let width = width.round() as u32;
        (width.abs_diff(self.width) > 1).then_some(width)
    }

    pub fn has_keyboard(&self) -> bool {
        window::has_keyboard(&self.ui)
    }

    pub fn type_here(&self, text: &str) -> bool {
        window::type_here(&self.ui, text)
    }

    pub fn field(&self) -> window::Field<CardWindow> {
        window::Field::now(&self.ui)
    }

    pub fn use_clipboard(&self, what: Clip, number: i32) {
        window::use_clipboard(&self.ui, what, number);
    }

    /// The system kept the end of the press to itself.
    pub fn dragged(&self) {
        let position = LogicalPosition::new(1.0, 1.0);
        let button = PointerEventButton::Left;
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
    }

    /// Another text in the field, with the keyboard there.
    pub fn fill(&self, text: &str) {
        let view = self.ui.global::<CardView>();
        view.set_text(text.into());
        view.set_new_text(view.get_new_text() + 1);
    }

    /// Marks a place in a half; none: nothing is marked there any more.
    pub fn mark(&self, side: Side, place: Option<Range<usize>>) {
        let view = self.ui.global::<CardView>();
        let place = place.unwrap_or(0..0);
        let (begins, ends) = (place.start as i32, place.end as i32);
        match side {
            Side::Text => {
                view.set_text_begins(begins);
                view.set_text_ends(ends);
                view.set_text_turn(view.get_text_turn() + 1);
            }
            Side::Translation => {
                view.set_translation_begins(begins);
                view.set_translation_ends(ends);
                view.set_translation_turn(view.get_translation_turn() + 1);
            }
        }
    }

    pub fn show(&self, view: &View) {
        let ui = self.ui.global::<CardView>();
        let (card, settings) = (&view.translating.card, view.settings);
        let lang = settings.ui_language;
        window::set_look(&self.ui, settings);
        ui.set_pinned(card.pinned());
        ui.set_expanded(card.expanded());
        ui.set_can_paste(card.can_paste());
        ui.set_at_cursor(view.translating.at_cursor);
        let refused = match view.translating.refused {
            None | Some(Put::There) => String::new(),
            Some(Put::Moved) => say("card.notReplaced", lang),
            Some(Put::NotTaken) => say("card.notTaken", lang),
        };
        ui.set_refused(refused.into());
        let copied = |side, well| view.copied == Some((side, well));
        ui.set_text_copied(copied(Side::Text, true));
        ui.set_translation_copied(copied(Side::Translation, true));
        ui.set_not_copied(matches!(view.copied, Some((_, false))));

        let names = view
            .languages
            .iter()
            .map(|code| language(code, lang).into());
        window::renew_texts(&ui.get_languages(), names.collect(), |m| {
            ui.set_languages(m)
        });
        let place = |code: &str| view.languages.iter().position(|l| l == code);
        let place = |code| place(code).map_or(-1, |i| i as i32);
        ui.set_from(place(card.from()));
        ui.set_into(place(card.to()));

        let (stage, trouble, about) = match card.stage() {
            Stage::Reading => (CardStage::Reading, String::new(), String::new()),
            Stage::NotRead(why) => {
                let (trouble, about) = not_read(why, &settings.native, lang);
                (CardStage::NotRead, trouble, about)
            }
            Stage::Text | Stage::Pasting | Stage::Closed => {
                (CardStage::Text, String::new(), String::new())
            }
        };
        ui.set_stage(stage);
        ui.set_slow(view.translating.slow);
        ui.set_has_settings(card.stage() == Stage::NotRead(NotRead::Denied));
        ui.set_about(about.into());
        let mut trouble = trouble;

        let shown = card.shown();
        let outcome = card.outcome();
        let translation: SharedString = match (&outcome, shown) {
            (Outcome::Ready | Outcome::Translating, Some((done, _))) => done.text().into(),
            _ => SharedString::new(),
        };
        if translation != ui.get_translation() {
            self.mark(Side::Translation, None);
            ui.set_translation(translation);
        }
        ui.set_faded(shown.is_some_and(|(_, now)| !now));
        ui.set_cut(shown.is_some_and(|(done, _)| done.is_cut()));
        let translator = |languages: &[String]| {
            let pair = match languages {
                [one] => format!("{} – {}", language("en", lang), language(one, lang)),
                _ => format!(
                    "{} – {}",
                    language(card.from(), lang),
                    language(card.to(), lang)
                ),
            };
            ui.set_translator(fill(&say("card.translatorPair", lang), &pair).into());
        };
        ui.set_outcome(match &outcome {
            Outcome::None => CardOutcome::None,
            Outcome::Translating => CardOutcome::Translating,
            Outcome::Ready => CardOutcome::Ready,
            Outcome::Missing { languages, bytes } => {
                translator(languages);
                let size = fill(&say("download.start", lang), &megabytes(*bytes));
                ui.set_size(size.into());
                CardOutcome::Missing
            }
            Outcome::Downloading { got, total } => {
                translator(&[]);
                ui.set_progress(progress(*got, *total, lang).into());
                ui.set_part(*got as f32 / (*total).max(1) as f32);
                CardOutcome::Downloading
            }
            Outcome::Failed(why) => {
                trouble = match why {
                    // It will not start until Tyts does.
                    Why::Translate(tyts_translate::TranslateError::Engine) => {
                        say("card.engineFailed", lang)
                    }
                    Why::Translate(_) => String::new(),
                    Why::Download(why) => download_trouble(*why, view.size, lang),
                };
                CardOutcome::Failed
            }
        });
        ui.set_trouble(trouble.into());
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // A window on the screen keeps itself alive.
        let _ = self.ui.hide();
    }
}

/// What is wrong, and more about it.
fn not_read(why: NotRead, native: &str, lang: Lang) -> (String, String) {
    match why {
        NotRead::NoText => (say("card.noText", lang), say("card.noTextNote", lang)),
        NotRead::NoEngine => {
            let note = fill(&say("card.noOcrNote", lang), &language(native, lang));
            (say("card.noOcr", lang), note)
        }
        NotRead::Denied => (String::new(), say("card.screenDenied", lang)),
        NotRead::Failed => (String::new(), say("card.ocrFailed", lang)),
    }
}

/// Where a window is, in the system's units.
pub fn bounds(w: &winit::window::Window) -> Option<Rect> {
    let at = w.outer_position().ok()?;
    let size = w.inner_size();
    if cfg!(target_os = "macos") {
        let scale = w.scale_factor();
        let at = at.to_logical::<i32>(scale);
        let size = size.to_logical::<i32>(scale);
        return Some(rect((at.x, at.y), (size.width, size.height)));
    }
    Some(rect((at.x, at.y), (size.width as i32, size.height as i32)))
}

fn rect((x, y): (i32, i32), (width, height): (i32, i32)) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

pub fn put(w: &winit::window::Window, at: Rect, scale: f64) {
    use winit::dpi::{LogicalSize, PhysicalSize, Size};
    let size: Size = if cfg!(target_os = "macos") {
        LogicalSize::new(at.width, at.height).into()
    } else {
        PhysicalSize::new(at.width, at.height).into()
    };
    let _ = w.request_inner_size(size);
    let (x, y) = (at.x, at.y);
    // After the size: a Mac counts from the bottom, and the top would move.
    w.set_outer_position(Place { x, y, scale }.for_winit());
}

#[cfg(test)]
mod tests;
