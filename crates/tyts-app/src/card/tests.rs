use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use slint::platform::{Key, WindowEvent};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tyts_core::Theme;
use tyts_translate::{Card, Done, Line, Place, Told, TranslateError};

use super::*;
use crate::translate::{Does, Want};
use crate::window::{draw_to_memory, save_picture, size_in_memory};

struct Desk {
    frame: Frame,
    translating: Translating,
    settings: Settings,
    languages: Vec<String>,
    copied: Option<(Side, bool)>,
    asked: Rc<RefCell<Vec<Asked>>>,
}

/// Each sentence of a line with its translation.
fn done(lines: &[&[(&str, &str)]], rest: &str) -> Told {
    let line = |pairs: &&[(&str, &str)]| Line {
        prefix: String::new(),
        pairs: pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    };
    Told::Done(Done {
        lines: lines.iter().map(line).collect(),
        rest: rest.into(),
    })
}

fn missing() -> Told {
    Told::Missing {
        languages: vec!["uk".into()],
        bytes: 41_300_000,
    }
}

impl Desk {
    fn new() -> Desk {
        draw_to_memory();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let asks = asked.clone();
        let frame = Frame::new("", move |a| asks.borrow_mut().push(a)).unwrap();
        size_in_memory(frame.ui.window(), 440, 600);
        frame
            .ui
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        frame.ui.show().unwrap();
        let guess = |_: &str| ("en".to_string(), "uk".to_string());
        let settings = Settings::default();
        let languages = offered(&["ru", "uk", "de"], &settings);
        let card = Card::new(languages.clone(), guess);
        let desk = Desk {
            frame,
            translating: Translating::new(card, guess),
            settings,
            languages,
            copied: None,
            asked,
        };
        desk.show();
        desk
    }

    /// The card of a text that was selected.
    fn open(&mut self, text: &str) -> u64 {
        let does = self
            .translating
            .with_card(|card| card.open(text.into(), true, Instant::now()));
        self.frame.fill(text);
        self.show();
        let number = does.iter().find_map(|d| match d {
            Does::Ask(_, number, _) => Some(*number),
            _ => None,
        });
        number.expect("a question")
    }

    fn with(text: &str, told: Told) -> Desk {
        let mut d = Desk::new();
        let number = d.open(text);
        d.told(number, told);
        d
    }

    fn told(&mut self, number: u64, told: Told) {
        self.translating
            .told(Place::Card, number, told, Instant::now());
        self.show();
    }

    fn show(&self) {
        self.frame.show(&View {
            translating: &self.translating,
            settings: &self.settings,
            languages: &self.languages,
            size: 41_300_000,
            copied: self.copied,
        });
        slint::platform::update_timers_and_animations();
    }

    /// As high as it wants to be, as on the screen.
    fn picture(&self, width: u32) -> SharedPixelBuffer<Rgba8Pixel> {
        self.show();
        let window = self.frame.ui.window();
        size_in_memory(window, width, 600);
        for _ in 0..3 {
            // Drawn as it is, then it is told to be measured again: see `measure` and Resized.
            window.take_snapshot().unwrap();
            slint::platform::update_timers_and_animations();
            let wanted = self.frame.ui.get_wanted().ceil() as u32;
            size_in_memory(window, width, wanted);
        }
        window.take_snapshot().unwrap()
    }

    fn press(&self, key: impl Into<SharedString>) {
        let text = key.into();
        let window = self.frame.ui.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn held(&self, held: Key, key: impl Into<SharedString>) {
        let window = self.frame.ui.window();
        let text = SharedString::from(held);
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.press(key);
        window.dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn click(&self, x: f32, y: f32) {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        let window = self.frame.ui.window();
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        slint::platform::update_timers_and_animations();
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.take()
    }

    /// What the field was said to hold last.
    fn written(&self) -> Option<String> {
        let text = |asked| match asked {
            Asked::Written(text) => Some(text),
            _ => None,
        };
        self.asked().into_iter().filter_map(text).next_back()
    }

    fn wishes(&self) -> Vec<CardWish> {
        let wish = |asked| match asked {
            Asked::Wish(wish) => Some(wish),
            _ => None,
        };
        self.asked().into_iter().filter_map(wish).collect()
    }

    /// What the mouse can ask for, all over the card.
    fn clicks_ask(&self) -> Vec<CardWish> {
        self.picture(440);
        self.asked();
        let height = self.frame.ui.get_wanted();
        let mut all = Vec::new();
        let mut y = 5.0;
        while y < height {
            for x in (6..440).step_by(12) {
                self.click(x as f32, y);
                all.extend(self.wishes());
                // The list of languages, when that opened it.
                self.press(Key::Tab);
            }
            y += 10.0;
        }
        all
    }

    /// The same with Tab and Enter.
    fn keys_ask(&self) -> Vec<CardWish> {
        let mut all = Vec::new();
        for _ in 0..16 {
            self.press(Key::Tab);
            self.press(Key::Return);
            let wishes = self.wishes();
            if wishes.is_empty() {
                // A list is open: it closes with what it had.
                self.press(Key::Return);
            }
            all.extend(wishes);
        }
        all
    }
}

const TEXT: &str = "Good morning. How are you?";

fn morning() -> Told {
    let pairs = [
        ("Good morning.", "Доброго ранку."),
        ("How are you?", "Як справи?"),
    ];
    done(&[&pairs], "")
}

/// By the mouse and by the keyboard: what every card has, `own`, and nothing else.
fn works(told: Told, own: &[CardWish]) {
    use CardWish as W;
    let always = [W::Close, W::Pin, W::Expand, W::Swap, W::CopyText];
    let d = Desk::with(TEXT, told);
    for asked in [d.clicks_ask(), d.keys_ask()] {
        for wanted in always.iter().chain(own) {
            assert!(asked.contains(wanted), "{wanted:?} of {asked:?}");
        }
        // Enter in the field asks for Paste as well; the card knows when there is none.
        for wish in [W::CopyTranslation, W::Download, W::Retry] {
            assert_eq!(asked.contains(&wish), own.contains(&wish), "{wish:?}");
        }
    }
}

#[test]
fn everything_works_with_a_translation() {
    works(morning(), &[CardWish::CopyTranslation, CardWish::Paste]);
}

#[test]
fn everything_works_without_the_models() {
    works(missing(), &[CardWish::Download]);
}

#[test]
fn everything_works_after_a_failure() {
    works(Told::Failed(TranslateError::Engine), &[CardWish::Retry]);
}

#[test]
fn a_language_is_chosen_from_the_lists() {
    let d = Desk::with(TEXT, morning());
    d.asked();
    assert_eq!(d.languages, ["uk", "en", "ru", "de"]);
    let mut chosen = Vec::new();
    for _ in 0..16 {
        d.press(Key::Tab);
        d.press(Key::Space);
        d.press(Key::End);
        d.press(Key::Return);
        let asked = d.asked().into_iter();
        chosen.extend(asked.filter(|a| matches!(a, Asked::From(_) | Asked::Into(_))));
    }
    assert_eq!(chosen, [Asked::From(3), Asked::Into(3)]);
}

#[test]
fn the_text_is_written_where_it_opens() {
    let mut d = Desk::new();
    d.open("a");
    d.press("b");
    assert_eq!(d.written(), Some("ab".into()));
    d.held(Key::Shift, Key::Return);
    d.press("c");
    assert_eq!(d.written(), Some("ab\nc".into()));
    d.press(Key::Return);
    assert_eq!(d.wishes(), [CardWish::Paste]);
    d.press(Key::Escape);
    assert_eq!(d.wishes(), [CardWish::Close]);
    // Dictated here.
    assert!(d.frame.type_here(" more"));
    assert_eq!(d.written(), Some("ab\nc more".into()));
}

#[test]
fn a_held_enter_pastes_once() {
    let d = Desk::with(TEXT, morning());
    d.asked();
    let window = d.frame.ui.window();
    let text = SharedString::from(Key::Return);
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    for _ in 0..3 {
        window.dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() });
    }
    window.dispatch_event(WindowEvent::KeyReleased { text });
    assert_eq!(d.wishes(), [CardWish::Paste]);
}

#[test]
fn escape_closes_it_wherever_the_keyboard_is() {
    let mut d = Desk::with(TEXT, morning());
    d.asked();
    for _ in 0..12 {
        d.press(Key::Tab);
        d.press(Key::Escape);
        assert_eq!(d.wishes(), [CardWish::Close]);
    }
    d.translating
        .with_card(|card| card.open_screen(Instant::now()).1);
    d.show();
    d.press(Key::Escape);
    assert_eq!(d.wishes(), [CardWish::Close], "while the screen is read");
}

/// Of the light theme. Nothing else in the card has it.
const SELECTION: (u8, u8, u8) = (0xff, 0xd3, 0xc7);

fn marked(picture: &SharedPixelBuffer<Rgba8Pixel>) -> bool {
    let is = |p: &Rgba8Pixel| (p.r, p.g, p.b) == SELECTION;
    picture.as_slice().iter().filter(|p| is(p)).count() > 500
}

#[test]
fn a_click_on_a_sentence_marks_its_other_side() {
    let mut d = Desk::with(TEXT, morning());
    let usual = d.picture(440);
    d.asked();
    let mut pointed = Vec::new();
    let height = d.frame.ui.get_wanted();
    let mut y = 60.0;
    while y < height {
        for x in [40.0, 150.0] {
            d.click(x, y);
            for asked in d.asked() {
                if let Asked::Pointed(side, byte) = asked {
                    d.translating.card.mark(side, byte);
                    let (other, place) = d.translating.other_side(side);
                    d.frame.mark(other, place.clone());
                    slint::platform::update_timers_and_animations();
                    if place.is_some() {
                        assert!(!marked(&usual) && marked(&d.picture(440)));
                        pointed.push(side);
                    }
                }
            }
        }
        y += 8.0;
    }
    assert!(pointed.contains(&Side::Text) && pointed.contains(&Side::Translation));
    // The mark went from one half to the other and did not come back as a click of its own.
    assert_eq!(d.asked(), []);
}

#[test]
fn a_new_translation_has_no_old_mark() {
    let mut d = Desk::with(TEXT, morning());
    d.translating.card.mark(Side::Text, 15);
    let (other, place) = d.translating.other_side(Side::Text);
    d.frame.mark(other, place);
    d.show();
    let number = d.open(TEXT);
    d.told(number, morning());
    let view = d.frame.ui.global::<CardView>();
    let marked = view.get_translation_begins()..view.get_translation_ends();
    assert_eq!(marked, 0..0);
}

#[test]
fn it_is_as_high_as_what_it_shows_and_a_long_text_scrolls() {
    let mut d = Desk::with(TEXT, morning());
    d.picture(440);
    let short = d.frame.ui.get_wanted();
    assert!((250.0..460.0).contains(&short), "{short}");

    let sentence = "The heron stands in the reeds and waits. ";
    let long: String = sentence.chars().cycle().take(6000).collect();
    let told = done(&[&[(&long, &long)]], "");
    let number = d.open(&long);
    d.told(number, told);
    // The end of it is where the cursor is.
    let end = d.picture(440);
    let high = d.frame.ui.get_wanted();
    assert!((600.0..800.0).contains(&high), "{high}");
    // To the beginning, on Windows and on a Mac.
    d.held(Key::Control, Key::Home);
    d.held(Key::Control, Key::UpArrow);
    assert!(end.as_bytes() != d.picture(440).as_bytes());
}

#[test]
fn before_it_is_shown_it_is_measured_and_every_change_is_told() {
    let mut d = Desk::new();
    let number = d.open(TEXT);
    d.told(number, morning());
    d.frame.measure();
    let ready = d.frame.ui.get_wanted();
    d.picture(440);
    assert_eq!(ready, d.frame.ui.get_wanted());
    d.asked();
    // Now that it is on the screen.
    d.translating
        .with_card(|card| card.open_screen(Instant::now()).1);
    d.show();
    d.frame.ui.window().take_snapshot().unwrap();
    slint::platform::update_timers_and_animations();
    assert_eq!(d.asked(), [Asked::Resized]);
    assert!(d.frame.ui.get_wanted() < ready / 2.0);
}

#[test]
fn what_was_copied_is_told_at_its_half() {
    let mut d = Desk::with(TEXT, morning());
    let usual = d.picture(440);
    let mut seen = vec![usual];
    for copied in [
        (Side::Text, true),
        (Side::Translation, true),
        (Side::Text, false),
    ] {
        d.copied = Some(copied);
        let picture = d.picture(440);
        assert!(seen.iter().all(|s| s.as_bytes() != picture.as_bytes()));
        seen.push(picture);
    }
}

#[test]
fn sizes_are_told_whole() {
    assert_eq!(megabytes(1), "1");
    assert_eq!(megabytes(41_300_000), "42");
    assert_eq!(progress(9_999_999, 41_300_000, Lang::En), "9 of 42 MB");
}

#[test]
fn every_failed_download_has_words() {
    use std::io::ErrorKind;
    for lang in Lang::ALL {
        for why in [
            DownloadError::Offline,
            DownloadError::Refused(503),
            DownloadError::NotWhole,
            DownloadError::NoSpace,
            DownloadError::Disk(ErrorKind::PermissionDenied),
        ] {
            let told = download_trouble(why, 41_300_000, lang);
            assert!(!told.is_empty() && !told.contains('{'), "{told}");
        }
    }
}

/// A text of 100 letters without a space among others.
fn long_word() -> (String, String) {
    let word: String = "abcdefghij".repeat(10);
    (
        format!("The address is {word} and nothing else."),
        format!("Адреса — {word}, і більше нічого."),
    )
}

/// TYTS_SHOTS=<folder> cargo test -p tyts-app card_pictures -- --ignored
#[test]
#[ignore = "draws the card for a person to look at"]
fn card_pictures() {
    let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
    let mut d = Desk::new();
    for theme in [Theme::Light, Theme::Dark] {
        for lang in Lang::ALL {
            d.settings.theme = theme;
            d.settings.ui_language = lang;
            let save = |d: &Desk, what: &str, width: u32| {
                let name = format!("card-{what}-{theme:?}-{}.png", lang.code());
                save_picture(&d.picture(width), &folder.join(name.to_lowercase()));
            };
            let number = d.open(TEXT);
            save(&d, "translating", 440);
            d.told(number, missing());
            save(&d, "missing", 440);
            d.translating.with_card(Card::download);
            d.translating.downloading("uk", 17_000_000);
            save(&d, "downloading", 440);
            d.translating.downloaded("uk", Err(DownloadError::NoSpace));
            save(&d, "failed", 440);
            let number = d.open(TEXT);
            d.told(number, morning());
            d.picture(440);
            d.translating.card.mark(Side::Text, 15);
            let (other, place) = d.translating.other_side(Side::Text);
            d.frame.mark(other, place);
            save(&d, "ready", 440);
            save(&d, "narrow", 320);
            d.translating.at_cursor = true;
            save(&d, "cursor", 440);
            d.translating.at_cursor = false;
            let (word, its) = long_word();
            let long = "The heron stands in the reeds. ".repeat(40) + &word;
            let its = "Чапля стоїть в очереті. ".repeat(40) + &its;
            let number = d.open(&long);
            d.told(number, done(&[&[(&long, &its)]], " and the rest"));
            d.translating.refused = Some(Put::NotTaken);
            save(&d, "long", 440);
            let now = Instant::now();
            for (what, words) in [
                ("notext", NotRead::NoText),
                ("noengine", NotRead::NoEngine),
                ("denied", NotRead::Denied),
                ("ocrfailed", NotRead::Failed),
            ] {
                d.translating.pressed(Want::Screen, false, now);
                let turn = d.translating.turn();
                d.translating.snipped(turn, now);
                if what == "notext" {
                    save(&d, "reading", 440);
                    d.translating.is_slow(turn);
                    save(&d, "slow", 440);
                    save(&d, "slow-narrow", 320);
                }
                d.translating.read(turn, Err(words), now);
                save(&d, what, 440);
            }
        }
    }
}

#[test]
fn what_is_printed_of_it_has_no_texts() {
    let printed = format!("{:?}", Asked::Written("secret".into()));
    assert_eq!(printed, "Written(6 characters)");
}

#[test]
fn a_long_reading_says_why_and_can_be_cancelled() {
    let mut d = Desk::new();
    let now = Instant::now();
    d.translating.pressed(Want::Screen, false, now);
    let turn = d.translating.turn();
    d.translating.is_slow(turn);
    assert!(!d.translating.slow, "it has not begun");
    d.translating.snipped(turn, now);
    let short = d.picture(440).height();
    d.translating.is_slow(turn - 1);
    assert_eq!(d.picture(440).height(), short, "of another piece");
    d.translating.is_slow(turn);
    let long = d.picture(440).height();
    assert!(long > short, "{short} {long}");
    d.asked();
    // Down the left side, where the cross is not.
    let mut y = 40.0;
    while y < d.frame.ui.get_wanted() {
        d.click(40.0, y);
        y += 10.0;
    }
    let wishes = d.wishes();
    assert!(!wishes.is_empty(), "no button");
    assert!(wishes.iter().all(|w| *w == CardWish::Close));
    d.press(Key::Escape);
    assert_eq!(d.wishes(), [CardWish::Close]);
    // The next one begins anew.
    d.translating.pressed(Want::Screen, false, now);
    let turn = d.translating.turn();
    d.translating.snipped(turn, now);
    assert!(!d.translating.slow);
}

#[test]
fn the_card_says_where_it_pastes() {
    let mut d = Desk::with(TEXT, morning());
    let mut said = vec![];
    for at_cursor in [false, true] {
        d.translating.at_cursor = at_cursor;
        d.show();
        assert_eq!(d.frame.ui.global::<CardView>().get_at_cursor(), at_cursor);
        said.push(d.picture(440).as_bytes().to_vec());
    }
    assert!(said[0] != said[1]);
}

#[test]
fn the_card_says_why_a_text_is_not_in_its_program() {
    let mut d = Desk::with(TEXT, morning());
    let mut said = vec![];
    for refused in [None, Some(Put::Moved), Some(Put::NotTaken)] {
        d.translating.refused = refused;
        d.show();
        said.push(d.frame.ui.global::<CardView>().get_refused());
    }
    assert_eq!(said[0], "");
    assert!(!said[1].is_empty() && !said[2].is_empty() && said[1] != said[2]);
}
