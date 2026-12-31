use std::time::{Duration, Instant};

use tyts_core::DownloadError;
use tyts_translate::{Done, Line, Outcome, TranslateError};

use super::*;
use crate::worker::{Moved, Target};

const MS: Duration = Duration::from_millis(1);

struct Bench {
    t: Translating,
    now: Instant,
}

/// What it does, in short; the texts are the tests' own.
fn short(does: &Does) -> String {
    match does {
        Does::Ask(place, _, ask) => format!("ask {place:?} {} {}-{}", ask.text, ask.from, ask.to),
        Does::Forget(place) => format!("forget {place:?}"),
        Does::Select(_) => "select".into(),
        Does::Replace { text, .. } => format!("replace {text}"),
        Does::Snip(_) => "snip".into(),
        Does::StopSnip => "stop snip".into(),
        Does::Download(language) => format!("download {language}"),
        Does::StopDownload => "stop download".into(),
        Does::Keep {
            text, translation, ..
        } => format!("keep {text} {translation}"),
        Does::Fill(text) => format!("fill {text}"),
        Does::Show => "show".into(),
        Does::Hide(None) => "hide".into(),
        Does::Hide(Some(_)) => "hide for its place".into(),
        Does::Say(why) => format!("say {why:?}"),
    }
}

fn done(text: &str) -> Told {
    Told::Done(Done {
        lines: vec![Line {
            prefix: String::new(),
            pairs: vec![(text.to_lowercase(), text.into())],
        }],
        rest: String::new(),
    })
}

fn missing(language: &str) -> Told {
    Told::Missing {
        languages: vec![language.into()],
        bytes: 40,
    }
}

impl Bench {
    fn new() -> Bench {
        let guess = |_: &str| ("en".to_string(), "uk".to_string());
        let languages = ["uk", "ru", "de"].map(String::from).into();
        Bench {
            t: Translating::new(Card::new(languages, guess), guess),
            now: Instant::now(),
        }
    }

    fn press(&mut self, want: Want) -> Vec<String> {
        shorts(&self.t.pressed(want, true, self.now))
    }

    /// The program in front gives this as selected.
    fn selected(&mut self, text: Option<&str>) -> Vec<String> {
        let turn = self.t.turn;
        shorts(
            &self
                .t
                .selected(turn, text.map(String::from), true, self.now),
        )
    }

    fn replaced(&mut self, put: Put) -> Vec<String> {
        let turn = self.t.turn;
        shorts(&self.t.replaced(turn, put, self.now))
    }

    /// The card with a text that was selected, and its translation.
    fn card(&mut self) {
        self.press(Want::Translate);
        let turn = self.t.turn;
        let does = self.t.selected(turn, Some("a".into()), true, self.now);
        let number = number(&does);
        self.t.told(Place::Card, number, done("A"), self.now);
    }
}

fn shorts(does: &[Does]) -> Vec<String> {
    does.iter().map(short).collect()
}

fn number(does: &[Does]) -> u64 {
    let number = does.iter().find_map(|d| match d {
        Does::Ask(_, number, _) => Some(*number),
        _ => None,
    });
    number.expect("a question")
}

const NONE: [String; 0] = [];

#[test]
fn a_selection_opens_the_card_and_enter_pastes_over_it() {
    let mut b = Bench::new();
    assert_eq!(b.press(Want::Translate), ["select"]);
    let turn = b.t.turn;
    let does = b.t.selected(turn, Some("a".into()), true, b.now);
    assert_eq!(shorts(&does), ["ask Card a en-uk", "show", "fill a"]);
    let does = b.t.told(Place::Card, number(&does), done("A"), b.now);
    assert_eq!(shorts(&does), NONE);
    assert_eq!(b.t.card.outcome(), Outcome::Ready);
    let does = b.t.with_card(Card::paste);
    // Kept before it is pasted: whatever comes of that, the translation is not lost.
    assert_eq!(
        shorts(&does),
        ["keep a A", "hide for its place", "replace A"]
    );
    assert_eq!(b.replaced(Put::There), NONE);
    assert_eq!(b.t.card.stage(), Stage::Closed);
}

#[test]
fn a_paste_that_failed_brings_the_card_back_and_says_why() {
    let mut b = Bench::new();
    b.card();
    b.t.with_card(Card::paste);
    assert_eq!(b.replaced(Put::Moved), ["show"]);
    assert_eq!(b.t.card.stage(), Stage::Text);
    assert_eq!(b.t.refused, Some(Put::Moved));
    // Said until something is done.
    b.t.with_card(Card::swap);
    assert_eq!(b.t.refused, None);
}

#[test]
fn enter_before_the_translation_pastes_once_when_it_comes() {
    let mut b = Bench::new();
    b.press(Want::Translate);
    let turn = b.t.turn;
    let does = b.t.selected(turn, Some("a".into()), true, b.now);
    let number = number(&does);
    assert_eq!(shorts(&b.t.with_card(Card::paste)), NONE);
    assert_eq!(shorts(&b.t.with_card(Card::paste)), NONE);
    let does = b.t.told(Place::Card, number, done("A"), b.now);
    assert_eq!(
        shorts(&does),
        ["keep a A", "hide for its place", "replace A"]
    );
    assert_eq!(
        shorts(&b.t.told(Place::Card, number, done("A"), b.now)),
        NONE
    );
    assert_eq!(shorts(&b.t.with_card(Card::paste)), NONE);
}

#[test]
fn an_answer_to_the_old_text_is_not_shown_under_the_new_one() {
    let mut b = Bench::new();
    b.press(Want::Type);
    let now = b.now;
    b.t.with_card(|c| c.edit("a".into(), now));
    b.now += 700 * MS;
    let first = b.t.tick(b.now);
    let later = b.now + MS;
    let does = b.t.with_card(|c| c.edit("ab".into(), later));
    assert_eq!(shorts(&does), ["forget Card"]);
    b.t.told(Place::Card, number(&first), done("A"), b.now);
    assert_eq!(b.t.card.outcome(), Outcome::Translating);
    assert!(b.t.card.shown().is_none());
}

#[test]
fn nothing_selected_is_said_and_no_card_opens() {
    for want in [Want::Translate, Want::InPlace] {
        let mut b = Bench::new();
        b.press(want);
        assert_eq!(b.selected(None), ["say NothingSelected"]);
        b.press(want);
        assert_eq!(b.selected(Some(" \n")), ["say NothingSelected"]);
        assert_eq!(b.t.card.stage(), Stage::Closed);
    }
}

#[test]
fn in_place_the_translation_takes_the_place_of_the_text_without_a_card() {
    let mut b = Bench::new();
    assert_eq!(b.press(Want::InPlace), ["select"]);
    assert_eq!(b.selected(Some("a")), ["ask InPlace a en-uk"]);
    let turn = b.t.turn;
    let does = b.t.told(Place::InPlace, turn, done("A"), b.now);
    assert_eq!(shorts(&does), ["replace A"]);
    assert_eq!(b.replaced(Put::There), ["keep a A"]);
    assert_eq!(b.t.card.stage(), Stage::Closed);
}

#[test]
fn in_place_the_end_of_a_long_text_stays_as_it_was() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a rest"));
    let Told::Done(mut long) = done("A") else {
        unreachable!()
    };
    long.rest = " rest".into();
    let turn = b.t.turn;
    let does = b.t.told(Place::InPlace, turn, Told::Done(long), b.now);
    assert_eq!(shorts(&does), ["replace A rest"]);
}

#[test]
fn in_place_without_a_model_or_an_engine_the_card_opens_with_the_text() {
    let failed = Told::Failed(TranslateError::Engine);
    for told in [missing("uk"), failed] {
        let mut b = Bench::new();
        b.press(Want::InPlace);
        b.selected(Some("a"));
        let turn = b.t.turn;
        let does = b.t.told(Place::InPlace, turn, told.clone(), b.now);
        assert_eq!(shorts(&does), ["ask Card a en-uk", "show", "fill a"]);
        assert!(b.t.card.can_paste());
        let does = b.t.told(Place::Card, number(&does), told, b.now);
        assert_eq!(shorts(&does), NONE, "and nothing is downloaded by itself");
    }
}

#[test]
fn in_place_into_another_window_the_card_opens_and_says_so() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    b.t.told(Place::InPlace, turn, done("A"), b.now);
    assert_eq!(b.replaced(Put::Moved), ["show", "fill a"]);
    assert_eq!(b.t.refused, Some(Put::Moved));
    // Its place is known, and the person may try again.
    assert!(b.t.card.can_paste());
}

#[test]
fn a_second_press_takes_the_place_of_the_first() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    let first = b.t.turn;
    assert_eq!(b.press(Want::InPlace), ["select"]);
    let late = b.t.selected(first, Some("old".into()), true, b.now);
    assert_eq!(shorts(&late), NONE);
    b.selected(Some("a"));
    let first = b.t.turn;
    assert_eq!(b.press(Want::Translate), ["forget InPlace", "select"]);
    let late = b.t.told(Place::InPlace, first, done("OLD"), b.now);
    assert_eq!(shorts(&late), NONE);
    assert_eq!(b.selected(Some("b"))[0], "ask Card b en-uk");
}

#[test]
fn while_a_text_is_replaced_the_keys_wait_for_nothing() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    b.t.told(Place::InPlace, turn, done("A"), b.now);
    for want in [Want::InPlace, Want::Translate, Want::Screen, Want::Type] {
        assert_eq!(b.press(want), NONE);
    }
    assert_eq!(b.replaced(Put::There), ["keep a A"]);
    b.card();
    b.t.with_card(Card::paste);
    assert_eq!(b.press(Want::Type), NONE);
    assert_eq!(b.replaced(Put::There), NONE);
    assert_eq!(b.press(Want::Type), ["show", "fill "]);
}

#[test]
fn a_piece_of_the_screen_is_read_into_the_card() {
    let mut b = Bench::new();
    assert_eq!(b.press(Want::Screen), ["snip"]);
    let turn = b.t.turn;
    assert_eq!(b.press(Want::Screen), NONE, "the selection is on already");
    assert_eq!(b.t.card.stage(), Stage::Closed, "it would be in the way");
    assert_eq!(shorts(&b.t.snipped(turn, b.now)), ["show"]);
    assert_eq!(b.t.card.stage(), Stage::Reading);
    let does = b.t.read(turn, Ok("a".into()), b.now);
    assert_eq!(shorts(&does), ["fill a", "ask Card a en-uk"]);
    assert!(!b.t.card.can_paste());
}

#[test]
fn a_piece_given_up_or_not_allowed() {
    let mut b = Bench::new();
    b.press(Want::Screen);
    let turn = b.t.turn;
    b.t.not_snipped(turn);
    assert_eq!(b.t.card.stage(), Stage::Closed);
    assert_eq!(b.press(Want::Screen), ["snip"]);
    let turn = b.t.turn;
    let does = b.t.read(turn, Err(NotRead::Denied), b.now);
    assert_eq!(shorts(&does), ["show"]);
    assert_eq!(b.t.card.stage(), Stage::NotRead(NotRead::Denied));
}

#[test]
fn another_key_ends_the_selection_of_a_piece() {
    let mut b = Bench::new();
    b.press(Want::Screen);
    let turn = b.t.turn;
    assert_eq!(b.press(Want::Translate), ["stop snip", "select"]);
    assert_eq!(shorts(&b.t.snipped(turn, b.now)), NONE);
    assert_eq!(shorts(&b.t.read(turn, Ok("late".into()), b.now)), NONE);
    assert_eq!(b.t.card.stage(), Stage::Closed);
}

#[test]
fn a_card_closed_while_the_screen_is_read_stays_closed() {
    let mut b = Bench::new();
    b.press(Want::Screen);
    let turn = b.t.turn;
    b.t.snipped(turn, b.now);
    // Esc and the button: the reading ends too, and not in a minute.
    assert_eq!(shorts(&b.t.with_card(Card::close)), ["hide", "stop snip"]);
    assert!(b.t.is_idle());
    assert_eq!(shorts(&b.t.read(turn, Ok("a".into()), b.now)), NONE);
    assert_eq!(b.t.card.stage(), Stage::Closed);
    // The next one begins at once, and what is late of the first does not get into it.
    assert_eq!(b.press(Want::Screen), ["snip"]);
    let next = b.t.turn;
    assert_eq!(shorts(&b.t.snipped(next, b.now)), ["show"]);
    assert_eq!(shorts(&b.t.read(turn, Ok("a".into()), b.now)), NONE);
    assert_eq!(b.t.card.stage(), Stage::Reading);
    assert_eq!(b.t.read(next, Ok("b".into()), b.now).len(), 2);
    assert_eq!(b.t.card.text(), "b");
}

#[test]
fn any_key_and_any_way_out_end_the_reading() {
    let reading = || {
        let mut b = Bench::new();
        b.press(Want::Screen);
        let turn = b.t.turn;
        b.t.snipped(turn, b.now);
        b
    };
    // The card would be in the way of the next piece, and would say for ever that it reads.
    for (want, first) in [
        (Want::Screen, "snip"),
        (Want::InPlace, "select"),
        (Want::Translate, "select"),
    ] {
        let mut b = reading();
        assert_eq!(b.press(want), ["stop snip", "hide", first]);
        assert_eq!(b.t.card.stage(), Stage::Closed);
    }
    let mut b = reading();
    assert_eq!(shorts(&b.t.stop()), ["stop snip", "hide"]);
    let mut b = reading();
    b.now += 5000 * MS;
    assert_eq!(shorts(&b.t.left(b.now)), ["hide", "stop snip"]);
    assert!(b.t.is_idle());
}

#[test]
fn a_card_closed_during_the_translation_keeps_and_shows_nothing() {
    let mut b = Bench::new();
    b.press(Want::Translate);
    let turn = b.t.turn;
    let does = b.t.selected(turn, Some("a".into()), true, b.now);
    let closing = b.t.with_card(Card::close);
    assert_eq!(shorts(&closing), ["forget Card", "hide"]);
    let late = b.t.told(Place::Card, number(&does), done("A"), b.now);
    assert_eq!(shorts(&late), NONE);
}

#[test]
fn a_language_is_downloaded_once_whoever_asks() {
    let mut b = Bench::new();
    b.press(Want::Translate);
    let turn = b.t.turn;
    let does = b.t.selected(turn, Some("a".into()), true, b.now);
    let does = b.t.told(Place::Card, number(&does), missing("uk"), b.now);
    assert_eq!(shorts(&does), NONE, "never by itself");
    assert_eq!(shorts(&b.t.download("uk")), ["download uk"]);
    assert_eq!(shorts(&b.t.download("uk")), NONE);
    assert_eq!(shorts(&b.t.with_card(Card::download)), NONE);
    // One after another.
    assert_eq!(shorts(&b.t.download("ru")), NONE);
    b.t.downloading("uk", 7);
    assert_eq!(b.t.progress("uk"), Some(7));
    assert_eq!(b.t.progress("ru"), Some(0));
    assert_eq!(b.t.progress("de"), None);
    let total = 40;
    assert_eq!(
        b.t.card.outcome(),
        Outcome::Downloading { got: 7, total },
        "the page asked, and the card shows it"
    );
    let does = b.t.downloaded("uk", Ok(()));
    assert_eq!(shorts(&does), ["ask Card a en-uk", "download ru"]);
    assert_eq!(shorts(&b.t.downloaded("ru", Ok(()))), NONE);
    assert_eq!(b.t.progress("ru"), None);
}

#[test]
fn a_card_closed_during_the_download_lets_it_go_on() {
    let mut b = Bench::new();
    b.press(Want::Translate);
    let turn = b.t.turn;
    let does = b.t.selected(turn, Some("a".into()), true, b.now);
    b.t.told(Place::Card, number(&does), missing("uk"), b.now);
    let does = b.t.with_card(Card::download);
    assert_eq!(shorts(&does), ["download uk"]);
    assert_eq!(shorts(&b.t.with_card(Card::close)), ["hide"]);
    b.t.downloading("uk", 9);
    assert_eq!(shorts(&b.t.downloaded("uk", Ok(()))), NONE);
    assert_eq!(b.t.card.stage(), Stage::Closed);
}

#[test]
fn a_failed_download_is_told_on_the_page_until_it_is_tried_again() {
    let mut b = Bench::new();
    b.t.download("uk");
    b.t.downloaded("uk", Err(DownloadError::Offline));
    assert_eq!(b.t.failed.get("uk"), Some(&DownloadError::Offline));
    b.t.download("uk");
    assert_eq!(b.t.failed.get("uk"), None);
    assert_eq!(shorts(&b.t.stop_download("uk")), ["stop download"]);
    assert_eq!(b.t.progress("uk"), Some(0), "until the thread has heard");
    b.t.downloaded("uk", Err(DownloadError::Cancelled));
    assert_eq!(b.t.failed.get("uk"), None, "the person knows");
}

#[test]
fn one_that_waits_its_turn_is_given_up_at_once() {
    let mut b = Bench::new();
    b.t.download("uk");
    b.t.download("ru");
    assert_eq!(shorts(&b.t.stop_download("ru")), NONE);
    assert_eq!(b.t.progress("ru"), None);
    assert_eq!(shorts(&b.t.downloaded("uk", Ok(()))), NONE);
}

#[test]
fn a_pause_closes_the_card_and_what_was_asked_changes_nothing() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    assert_eq!(shorts(&b.t.stop()), ["forget InPlace"]);
    let late = b.t.told(Place::InPlace, turn, done("A"), b.now);
    assert_eq!(shorts(&late), NONE);

    b.press(Want::Screen);
    assert_eq!(shorts(&b.t.stop()), ["stop snip"]);
    b.press(Want::Translate);
    let turn = b.t.turn;
    b.t.stop();
    let late = b.t.selected(turn, Some("a".into()), true, b.now);
    assert_eq!(shorts(&late), NONE);
    b.card();
    assert_eq!(shorts(&b.t.stop()), ["keep a A", "hide"]);
}

#[test]
fn a_pause_while_a_text_is_replaced_waits_for_the_end_of_it() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    b.t.told(Place::InPlace, turn, done("A"), b.now);
    assert_eq!(shorts(&b.t.stop()), NONE);
    assert_eq!(
        b.replaced(Put::There),
        ["keep a A"],
        "it is in the text already"
    );
}

#[test]
fn a_pause_and_then_a_failed_paste_open_no_card() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    b.t.told(Place::InPlace, turn, done("A"), b.now);
    b.t.stop();
    assert_eq!(b.replaced(Put::Moved), NONE);
    assert_eq!(b.t.card.stage(), Stage::Closed);
}

#[test]
fn what_is_printed_of_it_has_no_texts() {
    let secret = || "secret".to_string();
    let all = [
        Does::Ask(
            Place::Card,
            1,
            Ask {
                text: secret(),
                from: "en".into(),
                to: "uk".into(),
            },
        ),
        Does::Replace {
            turn: 1,
            to: Some(1),
            text: secret(),
        },
        Does::Fill(secret()),
        Does::Keep {
            from: "en".into(),
            to: "uk".into(),
            text: secret(),
            translation: secret(),
        },
    ];
    let printed = format!("{all:?}");
    assert!(!printed.contains("secret"), "{printed}");
}

/// Where the text goes that is replaced now.
fn place(does: &[Does]) -> Option<u64> {
    let place = does.iter().find_map(|d| match d {
        Does::Replace { to, .. } => Some(*to),
        _ => None,
    });
    place.expect("a text to put")
}

#[test]
fn a_text_the_program_did_not_take_opens_the_card_with_its_translation() {
    let mut b = Bench::new();
    b.press(Want::InPlace);
    b.selected(Some("a"));
    let turn = b.t.turn;
    b.t.told(Place::InPlace, turn, done("A"), b.now);
    // Nothing is asked again, and nothing is pasted by itself.
    assert_eq!(b.replaced(Put::NotTaken), ["show", "fill a"]);
    assert_eq!(b.t.refused, Some(Put::NotTaken));
    assert_eq!(b.t.card.outcome(), Outcome::Ready);
    let (shown, ready) = b.t.card.shown().unwrap();
    assert!(shown.text() == "A" && ready);
    let does = b.t.with_card(Card::paste);
    assert_eq!(
        shorts(&does),
        ["keep a A", "hide for its place", "replace A"]
    );
    assert_eq!(place(&does), Some(turn));
}

#[test]
fn what_was_written_in_a_long_text_stays_when_the_program_did_not_take_it() {
    for paused in [false, true] {
        let mut b = Bench::new();
        b.card();
        let now = b.now;
        b.t.with_card(|c| c.edit("a and my own end".into(), now));
        b.now += 700 * MS;
        let does = b.t.tick(b.now);
        let Told::Done(mut long) = done("A") else {
            unreachable!()
        };
        long.rest = " and my own end".into();
        b.t.told(Place::Card, number(&does), Told::Done(long), b.now);
        let does = b.t.with_card(Card::paste);
        // The log has only what was translated.
        assert_eq!(shorts(&does)[0], "keep a A");
        if paused {
            b.t.stop();
        }
        assert_eq!(b.replaced(Put::NotTaken), ["show"]);
        assert_eq!(b.t.refused, Some(Put::NotTaken));
        // The person clicks into the program to look.
        b.now += 5000 * MS;
        assert_eq!(shorts(&b.t.left(b.now)), NONE);
        assert_eq!(b.t.card.text(), "a and my own end");
        assert!(b.t.refused.is_some() && b.t.card.can_paste());
    }
}

#[test]
fn an_empty_card_pastes_where_its_key_was_pressed_if_that_is_known() {
    for known in [true, false] {
        let mut b = Bench::new();
        b.t.pressed(Want::Type, known, b.now);
        let turn = b.t.turn;
        assert_eq!(b.t.card.can_paste(), known);
        let now = b.now;
        b.t.with_card(|c| c.edit("a".into(), now));
        b.now += 700 * MS;
        let does = b.t.tick(b.now);
        b.t.told(Place::Card, number(&does), done("A"), b.now);
        let does = b.t.with_card(Card::paste);
        if known {
            assert_eq!(place(&does), Some(turn));
        } else {
            assert_eq!(shorts(&does), NONE);
        }
    }
}

/// The hands without the system: what is selected is said by the test.
struct Places {
    hands: Hands,
    now: Instant,
}

impl Places {
    fn new() -> Places {
        let hands = Hands::with("no models here".into());
        let now = Instant::now();
        Places { hands, now }
    }

    fn select(&mut self, want: Want, text: &'static str) -> Vec<Does> {
        self.hands.pressed(want, None, self.now);
        let turn = self.hands.translating.turn;
        let target = Some(Target::Made(text));
        self.hands.selected(turn, Ok(target), self.now)
    }

    fn told(&mut self, place: Place, does: &[Does]) -> Vec<Does> {
        let told = done("A");
        let number = number(does);
        self.hands.translating.told(place, number, told, self.now)
    }

    /// What was selected there.
    fn goes_over(&self, does: &[Does]) -> &str {
        self.hands.target(place(does)).expect("its place").text()
    }
}

#[test]
fn a_second_selection_does_not_take_the_place_of_the_first() {
    let mut p = Places::new();
    let does = p.select(Want::Translate, "the first");
    p.told(Place::Card, &does);
    // The card is pinned and stays; another text is translated in its place, elsewhere.
    let does = p.select(Want::InPlace, "the second");
    let does = p.told(Place::InPlace, &does);
    assert_eq!(p.goes_over(&does), "the second");
    let turn = p.hands.translating.turn;
    p.hands.translating.replaced(turn, Put::There, p.now);
    let does = p.hands.translating.with_card(Card::paste);
    assert_eq!(p.goes_over(&does), "the first");
    // The way the keyboard goes back is the same.
    let hides = does.iter().find_map(|d| match d {
        Does::Hide(to) => *to,
        _ => None,
    });
    assert_eq!(hides, place(&does));
}

#[test]
fn a_new_selection_is_the_place_of_the_new_card_alone() {
    let mut p = Places::new();
    let does = p.select(Want::Translate, "the first");
    p.told(Place::Card, &does);
    // Asked for, and nothing was selected: the card is as it was.
    p.hands.pressed(Want::Translate, None, p.now);
    let turn = p.hands.translating.turn;
    p.hands.selected(turn, Ok(None), p.now);
    assert!(p.hands.translating.card.can_paste());
    let does = p.select(Want::Translate, "the second");
    p.told(Place::Card, &does);
    let does = p.hands.translating.with_card(Card::paste);
    assert_eq!(p.goes_over(&does), "the second");
}

#[test]
fn the_window_of_the_key_waits_with_it_and_goes_when_the_person_has_left() {
    for want in [Want::Translate, Want::InPlace] {
        let mut p = Places::new();
        let does = p.hands.pressed(want, Some(Target::Made("a")), p.now);
        let turn = p.hands.translating.turn;
        assert_eq!(shorts(&does), ["select"]);
        let window = p.hands.target(Some(turn)).map(Target::text);
        assert_eq!(window, Some("a"));
        let does = p.hands.selected(turn, Err(Moved), p.now);
        assert_eq!(shorts(&does), ["say Moved"]);
        assert!(p.hands.target(Some(turn)).is_none() && p.hands.translating.is_idle());
        // Of a key before the last one: not told.
        p.hands.pressed(want, None, p.now);
        assert_eq!(shorts(&p.hands.selected(turn, Err(Moved), p.now)), NONE);
    }
}

#[test]
fn a_text_of_a_window_without_a_name_is_translated_in_the_card_to_be_copied() {
    for want in [Want::Translate, Want::InPlace] {
        let mut p = Places::new();
        p.hands.pressed(want, Some(Target::Made("a")), p.now);
        let turn = p.hands.translating.turn;
        let target = Target::Unnamed("a".into());
        let does = p.hands.selected(turn, Ok(Some(target)), p.now);
        let told = p.told(Place::Card, &does);
        assert_eq!(shorts(&told), NONE);
        let translating = &mut p.hands.translating;
        assert_eq!(translating.card.outcome(), Outcome::Ready);
        assert!(!translating.card.can_paste() && translating.refused.is_none());
        assert_eq!(shorts(&translating.with_card(Card::paste)), NONE);
    }
}

#[test]
fn a_card_knows_whether_it_pastes_over_a_selection() {
    let mut b = Bench::new();
    b.press(Want::Type);
    assert!(b.t.at_cursor);
    let now = b.now;
    b.t.with_card(|c| c.edit("a".into(), now));
    assert!(b.t.at_cursor);
    b.card();
    assert!(!b.t.at_cursor);
}

#[test]
fn a_place_is_remembered_no_longer_than_it_is_needed() {
    let mut p = Places::new();
    let does = p.select(Want::Translate, "the first");
    p.told(Place::Card, &does);
    let first = p.hands.translating.turn;
    p.hands.translating.with_card(Card::close);
    p.select(Want::InPlace, "the second");
    assert!(p.hands.target(Some(first)).is_none());
}

/// The whole way of a text with the engine and the models there are: TYTS_MT_MODELS=<folder> with `ru` in
/// it, which is only read. cargo test -p tyts-app a_real_text -- --ignored --nocapture
#[test]
#[ignore = "needs the engine and the models"]
fn a_real_text_goes_all_the_way() {
    use std::sync::{Arc, mpsc};
    use tyts_translate::{Models, Translator};

    let folder = std::env::var_os("TYTS_MT_MODELS").expect("TYTS_MT_MODELS=<folder>");
    let cache = tempfile::tempdir().unwrap();
    let (tell, told) = mpsc::channel();
    let engine = crate::models::engine_file().expect("the engine");
    let models = Arc::new(Models::new(folder.into()));
    let translator = Translator::start(engine, cache.path().join("mt"), models, move |p, n, t| {
        tell.send((p, n, t)).unwrap();
    });
    let guess = |_: &str| ("en".to_string(), "ru".to_string());
    let mut t = Translating::new(Card::new(vec!["ru".into()], guess), guess);
    let now = Instant::now();
    let long = "The heron stands in the reeds and waits. ".repeat(160);
    for (want, text) in [
        (Want::Translate, "Good morning. How are you?"),
        (Want::InPlace, "Good morning. How are you?"),
        (Want::Translate, &long),
    ] {
        t.pressed(want, false, now);
        let began = Instant::now();
        let does = t.selected(t.turn(), Some(text.into()), true, now);
        for what in does {
            if let Does::Ask(place, number, ask) = what {
                translator.ask(place, number, ask);
            }
        }
        let (place, number, answer) = told.recv_timeout(Duration::from_secs(60)).unwrap();
        let mut does = t.told(place, number, answer, now);
        println!("{want:?}, {} letters: {:?}", text.len(), began.elapsed());
        if want == Want::Translate {
            assert_eq!(t.card.outcome(), Outcome::Ready);
            t.card.mark(Side::Text, 0);
            assert!(t.card.marked().is_some());
            does = t.with_card(Card::paste);
        }
        let put = does.iter().find_map(|d| match d {
            Does::Replace { text, .. } => Some(text.clone()),
            _ => None,
        });
        let put = put.expect("a paste");
        assert!(put.contains(|c| ('а'..='я').contains(&c)));
        t.replaced(t.turn(), Put::There, now);
        assert_eq!(t.card.stage(), Stage::Closed);
    }
}
