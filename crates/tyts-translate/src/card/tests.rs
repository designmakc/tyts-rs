use super::*;
use crate::text::translate_text;

const UK_BYTES: u64 = 30;

/// Latin is English for a Russian speaker; an empty text too.
fn guess(text: &str) -> (String, String) {
    let russian = text.chars().any(|c| ('а'..='я').contains(&c));
    let (from, to) = if russian { ("ru", "en") } else { ("en", "ru") };
    (from.into(), to.into())
}

struct Bench {
    card: Card,
    now: Instant,
}

fn bench() -> Bench {
    let languages = ["ru", "uk", "de"].map(String::from).to_vec();
    Bench {
        card: Card::new(languages, guess),
        now: Instant::now(),
    }
}

/// The translation of `ask` as `<text>`, sentence by sentence.
fn done(ask: &Ask) -> Told {
    let run = |sentences: &[String], _: &str, _: &str| {
        Ok(sentences.iter().map(|s| format!("<{s}>")).collect())
    };
    // One step: the languages do not matter here.
    let lines = translate_text(&ask.text, "ru", "en", run).unwrap();
    Told::Done(Done {
        lines,
        rest: String::new(),
    })
}

fn asked(todo: &[Do]) -> (u64, Ask) {
    match todo.last() {
        Some(Do::Ask { number, ask }) => (*number, ask.clone()),
        _ => panic!("no question in {todo:?}"),
    }
}

fn direction(ask: &Ask) -> (&str, &str, &str) {
    (&ask.text, &ask.from, &ask.to)
}

fn pastes(todo: &[Do]) -> Vec<&str> {
    fn one(d: &Do) -> Option<&str> {
        match d {
            Do::Paste { text, .. } => Some(text),
            _ => None,
        }
    }
    todo.iter().filter_map(one).collect()
}

/// The number of the paste that is asked for.
fn paste_number(todo: &[Do]) -> u64 {
    match todo.last() {
        Some(Do::Paste { number, .. }) => *number,
        _ => panic!("no paste in {todo:?}"),
    }
}

/// From, to, the text and the translation.
fn remembered(todo: &[Do]) -> Vec<[&str; 4]> {
    fn one(d: &Do) -> Option<[&str; 4]> {
        match d {
            Do::Remember {
                from,
                to,
                text,
                translation,
            } => Some([from, to, text, translation]),
            _ => None,
        }
    }
    todo.iter().filter_map(one).collect()
}

fn missing(languages: &[&str], bytes: u64) -> Told {
    Told::Missing {
        languages: languages.iter().map(|l| l.to_string()).collect(),
        bytes,
    }
}

impl Bench {
    /// Opens over a selection.
    fn open(&mut self, text: &str) -> (u64, Ask) {
        asked(&self.card.open(text.into(), true, self.now))
    }

    fn ready(&mut self, text: &str) {
        let (number, ask) = self.open(text);
        assert_eq!(self.card.told(number, done(&ask)), []);
        assert_eq!(self.card.outcome(), Outcome::Ready);
    }

    fn edit(&mut self, text: &str) -> Vec<Do> {
        self.card.edit(text.into(), self.now)
    }

    fn pass(&mut self, ms: u64) -> Vec<Do> {
        self.now += Duration::from_millis(ms);
        self.card.tick(self.now)
    }
}

#[test]
fn a_text_is_translated_as_the_card_opens() {
    let mut b = bench();
    assert_eq!(b.card.stage(), Stage::Closed);
    let (number, ask) = b.open("Один. Два.");
    assert_eq!(direction(&ask), ("Один. Два.", "ru", "en"));
    assert_eq!((b.card.from(), b.card.to()), ("ru", "en"));
    assert_eq!(b.card.outcome(), Outcome::Translating);
    assert!(b.card.shown().is_none() && b.card.can_paste());
    assert_eq!(b.card.told(number, done(&ask)), []);
    let (shown, fresh) = b.card.shown().unwrap();
    assert_eq!((shown.text().as_str(), fresh), ("<Один.> <Два.>", true));
    // The same answer again changes nothing.
    assert_eq!(
        b.card.told(number, Told::Failed(TranslateError::Stopped)),
        []
    );
    assert_eq!(b.card.outcome(), Outcome::Ready);
}

#[test]
fn an_edited_text_is_translated_once_the_typing_pauses() {
    let mut b = bench();
    b.ready("Один.");
    assert_eq!(b.edit("Один и"), []);
    let start = b.now;
    // The old translation is under another text now.
    assert!(!b.card.shown().unwrap().1);
    assert_eq!(b.card.outcome(), Outcome::Translating);
    assert!(b.card.pairs().is_empty());
    assert_eq!(b.pass(500), []);
    assert_eq!(b.edit("Один и два."), []);
    assert_eq!(b.card.wake(), Some(start + Duration::from_millis(1200)));
    assert_eq!(b.pass(699), []);
    let (number, ask) = asked(&b.pass(1));
    assert_eq!(direction(&ask), ("Один и два.", "ru", "en"));
    assert_eq!((b.card.wake(), b.pass(5000)), (None, vec![]));
    b.card.told(number, done(&ask));
    assert_eq!(b.card.shown().unwrap().0.text(), "<Один и два.>");
    // The field says again what the card knows.
    assert_eq!(b.edit("Один и два."), []);
    assert_eq!(b.card.outcome(), Outcome::Ready);
}

#[test]
fn an_answer_to_the_text_before_is_not_shown_under_the_new_one() {
    let mut b = bench();
    let (first, ask) = b.open("Один.");
    assert_eq!(b.edit("Два."), [Do::Forget]);
    b.card.told(first, done(&ask));
    assert!(b.card.shown().is_none());
    let (second, new) = asked(&b.pass(700));
    b.card.told(first, done(&ask));
    assert!(b.card.shown().is_none());
    b.card.told(second, done(&new));
    assert_eq!(b.card.shown().unwrap().0.text(), "<Два.>");
}

#[test]
fn an_emptied_field_has_nothing_to_translate() {
    let mut b = bench();
    b.ready("Один.");
    assert_eq!(b.edit(" \n"), []);
    assert_eq!((b.card.outcome(), b.card.wake()), (Outcome::None, None));
    assert!(b.card.shown().is_none());
    assert_eq!((b.card.paste(), b.pass(1000)), (vec![], vec![]));
    assert_eq!((b.card.swap(), b.card.from()), (vec![], "en"));
}

#[test]
fn an_empty_card_guesses_the_language_until_one_is_picked() {
    let mut b = bench();
    assert_eq!(b.card.open(String::new(), false, b.now), []);
    assert_eq!((b.card.outcome(), b.card.from()), (Outcome::None, "en"));
    b.edit("Привет");
    assert_eq!(direction(&asked(&b.pass(700)).1), ("Привет", "ru", "en"));
    b.edit("Hello");
    assert_eq!(direction(&asked(&b.pass(700)).1), ("Hello", "en", "ru"));
    b.card.pick_from("de");
    b.edit("Привет");
    assert_eq!(direction(&asked(&b.pass(700)).1), ("Привет", "de", "ru"));

    // Opened with a text, the languages stay as they were guessed at first.
    b.open("Один");
    b.edit("One");
    assert_eq!(direction(&asked(&b.pass(700)).1), ("One", "ru", "en"));
}

#[test]
fn a_language_that_is_not_offered_becomes_english() {
    let mut card = Card::new(vec!["ru".into()], |_| ("xx".into(), "ru".into()));
    let todo = card.open("abc".into(), false, Instant::now());
    assert_eq!(direction(&asked(&todo).1), ("abc", "en", "ru"));
    assert_eq!((card.pick_from("xx"), card.from()), (vec![], "en"));
}

#[test]
fn a_picked_language_translates_at_once_and_one_the_other_side_has_swaps() {
    let mut b = bench();
    b.ready("Один.");
    assert_eq!(b.card.pick_to("en"), []);
    let todo = b.card.pick_to("uk");
    assert_eq!(direction(&asked(&todo).1), ("Один.", "ru", "uk"));
    let todo = b.card.pick_from("uk");
    assert_eq!(direction(&asked(&todo).1), ("Один.", "uk", "ru"));
    let todo = b.card.pick_to("uk");
    assert_eq!(direction(&asked(&todo).1), ("Один.", "ru", "uk"));
    // An edit on its way goes with it.
    b.edit("Два.");
    let todo = b.card.pick_to("de");
    assert_eq!(direction(&asked(&todo).1), ("Два.", "ru", "de"));
    assert_eq!(b.pass(1000), []);
}

#[test]
fn a_ready_translation_swapped_becomes_the_text() {
    let mut b = bench();
    let (number, _) = b.open("Один. Конец");
    let lines = translate_text("Один.", "ru", "ru", |_, _, _| unreachable!()).unwrap();
    let rest = " Конец".to_string();
    b.card.told(number, Told::Done(Done { lines, rest }));
    let todo = b.card.swap();
    assert_eq!(todo[0], Do::Fill("Один. Конец".into()));
    assert_eq!(direction(&asked(&todo).1), ("Один. Конец", "en", "ru"));
    assert_eq!(todo.len(), 2);
    assert!(!b.card.shown().unwrap().1);
}

#[test]
fn a_swap_before_the_translation_keeps_what_was_typed() {
    let mut b = bench();
    b.open("Один.");
    assert_eq!(direction(&asked(&b.card.swap()).1), ("Один.", "en", "ru"));
    b.ready("Один.");
    b.edit("Два.");
    let todo = b.card.swap();
    assert_eq!((todo.len(), b.card.text()), (1, "Два."));
    assert_eq!(direction(&asked(&todo).1), ("Два.", "en", "ru"));
    assert_eq!(b.pass(1000), []);
}

#[test]
fn enter_pastes_a_ready_translation_once() {
    let mut b = bench();
    b.ready("Один.");
    let todo = b.card.paste();
    assert_eq!(pastes(&todo), ["<Один.>"]);
    assert_eq!(remembered(&todo), [["ru", "en", "Один.", "<Один.>"]]);
    assert_eq!((b.card.stage(), b.card.paste()), (Stage::Pasting, vec![]));
    b.now += Duration::from_secs(1);
    assert_eq!(b.card.focus_lost(b.now), []);
    let number = paste_number(&todo);
    assert_eq!(b.card.pasted(number, true), [Do::Hide]);
    assert_eq!(
        (b.card.stage(), b.card.pasted(number, true)),
        (Stage::Closed, vec![])
    );
}

#[test]
fn enter_before_the_translation_pastes_it_once_when_it_comes() {
    let mut b = bench();
    let (number, ask) = b.open("Один.");
    // Held down, it repeats.
    assert_eq!((b.card.paste(), b.card.paste()), (vec![], vec![]));
    assert_eq!(pastes(&b.card.told(number, done(&ask))), ["<Один.>"]);
    assert_eq!(b.card.told(number, done(&ask)), []);
    assert_eq!(b.card.paste(), []);
}

#[test]
fn enter_after_an_edit_does_not_wait_for_the_pause() {
    let mut b = bench();
    b.ready("Один.");
    b.edit("Два.");
    let (number, ask) = asked(&b.card.paste());
    assert_eq!((ask.text.as_str(), b.pass(1000)), ("Два.", vec![]));
    assert_eq!(pastes(&b.card.told(number, done(&ask))), ["<Два.>"]);
}

#[test]
fn enter_is_forgotten_when_the_text_changes() {
    let mut b = bench();
    let (first, ask) = b.open("Один.");
    b.card.paste();
    b.edit("Два.");
    assert_eq!(b.card.told(first, done(&ask)), []);
    let (number, ask) = asked(&b.pass(700));
    assert_eq!(b.card.told(number, done(&ask)), []);
    assert_eq!(b.card.outcome(), Outcome::Ready);

    // Another text in the card.
    let (first, ask) = b.open("Три.");
    b.card.paste();
    let (second, new) = b.open("Четыре.");
    assert_eq!(b.card.told(first, done(&ask)), []);
    assert_eq!(b.card.told(second, done(&new)), []);
}

#[test]
fn enter_is_forgotten_when_the_card_closes() {
    let mut b = bench();
    let (number, ask) = b.open("Один.");
    b.card.paste();
    assert_eq!(b.card.close(), [Do::Forget, Do::Hide]);
    assert_eq!(b.card.told(number, done(&ask)), []);
    assert_eq!((b.card.stage(), b.card.text()), (Stage::Closed, ""));
    assert_eq!(b.card.close(), []);
    // Nor does it reach the next card.
    let (number, ask) = b.open("Два.");
    assert_eq!(b.card.told(number, done(&ask)), []);
}

#[test]
fn enter_is_forgotten_after_a_failure() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.paste();
    let failed = Told::Failed(TranslateError::Engine);
    assert_eq!(b.card.told(number, failed), []);
    let why = Why::Translate(TranslateError::Engine);
    assert_eq!(b.card.outcome(), Outcome::Failed(why));
    assert_eq!(b.card.paste(), []);
    let (number, ask) = asked(&b.card.retry());
    assert_eq!(b.card.retry(), []);
    assert_eq!(b.card.told(number, done(&ask)), []);
    assert_eq!(b.card.outcome(), Outcome::Ready);
}

#[test]
fn without_a_selection_there_is_no_paste() {
    let mut b = bench();
    let (number, ask) = asked(&b.card.open("Один.".into(), false, b.now));
    assert!(!b.card.can_paste());
    assert_eq!(b.card.paste(), []);
    assert_eq!(b.card.told(number, done(&ask)), []);
    assert_eq!(b.card.paste(), []);
}

#[test]
fn a_paste_that_failed_brings_the_card_back() {
    let mut b = bench();
    b.ready("Один.");
    b.card.pin();
    let number = paste_number(&b.card.paste());
    assert_eq!(b.card.pasted(number, false), []);
    assert_eq!((b.card.stage(), b.card.pinned()), (Stage::Text, true));
    assert!(b.card.shown().unwrap().1);
    // It is among the recent ones already.
    let todo = b.card.paste();
    assert_eq!((pastes(&todo).len(), remembered(&todo).len()), (1, 0));
    b.card.pasted(paste_number(&todo), false);
    assert_eq!(b.card.close(), [Do::Hide]);
}

#[test]
fn a_late_answer_about_a_paste_does_nothing_to_another_card() {
    for well in [true, false] {
        let mut b = bench();
        b.ready("Один.");
        let old = paste_number(&b.card.paste());
        // Another text takes its place before the answer.
        b.ready("Два.");
        assert_eq!(b.card.pasted(old, well), []);
        assert_eq!((b.card.stage(), b.card.text()), (Stage::Text, "Два."));
        let new = paste_number(&b.card.paste());
        assert_eq!(b.card.pasted(old, well), []);
        assert_eq!(b.card.stage(), Stage::Pasting);
        assert_eq!(b.card.pasted(new, true), [Do::Hide]);
    }
}

#[test]
fn a_late_answer_about_a_paste_does_nothing_to_the_next_try() {
    for well in [true, false] {
        let mut b = bench();
        b.ready("Один.");
        let first = paste_number(&b.card.paste());
        b.card.pasted(first, false);
        let second = paste_number(&b.card.paste());
        assert_eq!(b.card.pasted(first, well), []);
        assert_eq!(b.card.stage(), Stage::Pasting);
        assert_eq!(b.card.pasted(second, false), []);
        assert_eq!(b.card.stage(), Stage::Text);
    }
}

#[test]
fn only_a_ready_translation_of_the_text_as_it_stands_is_remembered() {
    let mut b = bench();
    b.ready("Один.");
    let kept = b.card.close();
    assert_eq!(remembered(&kept), [["ru", "en", "Один.", "<Один.>"]]);
    b.ready("Один.");
    b.edit("Два.");
    assert_eq!(b.card.close(), [Do::Hide]);
    // Another text in an open card.
    b.ready("Один.");
    let todo = b.card.open("Два.".into(), true, b.now);
    assert_eq!(remembered(&todo).len(), 1);
    let (_, todo) = b.card.open_screen(b.now);
    assert_eq!(todo, [Do::Forget]);
}

#[test]
fn of_a_long_text_only_what_was_translated_is_remembered() {
    let mut b = bench();
    let (number, _) = b.open("Один. Конец");
    let Told::Done(mut long) = done(&Ask {
        text: "Один.".into(),
        from: "ru".into(),
        to: "en".into(),
    }) else {
        unreachable!()
    };
    long.rest = " Конец".into();
    b.card.told(number, Told::Done(long));
    let todo = b.card.paste();
    assert_eq!(remembered(&todo), [["ru", "en", "Один.", "<Один.>"]]);
    assert_eq!(pastes(&todo), ["<Один.> Конец"]);
}

#[test]
fn a_download_begins_only_when_asked_for() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.paste();
    assert_eq!(b.card.told(number, missing(&["ru"], UK_BYTES)), []);
    let outcome = Outcome::Missing {
        languages: vec!["ru".into()],
        bytes: UK_BYTES,
    };
    assert_eq!(b.card.outcome(), outcome);
    assert_eq!(b.card.paste(), []);
    assert_eq!(b.card.download(), [Do::Download(vec!["ru".into()])]);
    assert_eq!(b.card.download(), []);
    b.card.downloading("ru", 10);
    let total = UK_BYTES;
    assert_eq!(b.card.outcome(), Outcome::Downloading { got: 10, total });
    // This Enter waits for the download.
    assert_eq!(b.card.paste(), []);
    let (number, ask) = asked(&b.card.downloaded("ru", Ok(())));
    assert_eq!(pastes(&b.card.told(number, done(&ask))), ["<Один.>"]);
}

#[test]
fn an_enter_before_the_models_were_missed_does_not_paste_after_the_download() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.paste();
    b.card.told(number, missing(&["ru"], UK_BYTES));
    b.card.download();
    let (number, ask) = asked(&b.card.downloaded("ru", Ok(())));
    assert_eq!(b.card.told(number, done(&ask)), []);
}

#[test]
fn two_languages_are_one_download() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.told(number, missing(&["ru", "uk"], 50));
    let both = vec!["ru".to_string(), "uk".to_string()];
    assert_eq!(b.card.download(), [Do::Download(both)]);
    b.card.downloading("ru", 20);
    assert_eq!(b.card.downloaded("ru", Ok(())), []);
    b.card.downloading("uk", 5);
    let total = 50;
    assert_eq!(b.card.outcome(), Outcome::Downloading { got: 25, total });
    // The text changes meanwhile; the download goes on under it.
    b.edit("Два.");
    let (number, _) = asked(&b.pass(700));
    b.card.told(number, missing(&["uk"], 30));
    let total = 30;
    assert_eq!(b.card.outcome(), Outcome::Downloading { got: 5, total });
    let (_, ask) = asked(&b.card.downloaded("uk", Ok(())));
    assert_eq!(ask.text, "Два.");
}

#[test]
fn a_download_that_failed_or_was_cancelled_says_so() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.told(number, missing(&["ru"], UK_BYTES));
    b.card.download();
    b.card.paste();
    let cancelled = Err(DownloadError::Cancelled);
    assert_eq!(b.card.downloaded("ru", cancelled), []);
    assert!(matches!(b.card.outcome(), Outcome::Missing { .. }));
    b.card.download();
    assert_eq!(b.card.downloaded("ru", Err(DownloadError::Offline)), []);
    let why = Why::Download(DownloadError::Offline);
    assert_eq!(b.card.outcome(), Outcome::Failed(why));
    let (number, ask) = asked(&b.card.retry());
    assert_eq!(b.card.told(number, done(&ask)), []);
}

#[test]
fn a_download_from_elsewhere_counts_and_one_of_another_language_does_not() {
    let mut b = bench();
    let (number, _) = b.open("Один.");
    b.card.told(number, missing(&["ru"], UK_BYTES));
    b.card.downloading("de", 3);
    assert_eq!(b.card.downloaded("de", Ok(())), []);
    assert!(matches!(b.card.outcome(), Outcome::Missing { .. }));
    b.card.downloading("ru", 4);
    assert!(matches!(b.card.outcome(), Outcome::Downloading { .. }));
    assert_eq!(b.card.download(), []);
    // Closed: nothing is asked when it ends.
    b.card.close();
    assert_eq!(b.card.downloaded("ru", Ok(())), []);
}

#[test]
fn the_screen_is_read_and_then_translated() {
    let mut b = bench();
    let (number, todo) = b.card.open_screen(b.now);
    assert_eq!((b.card.stage(), todo), (Stage::Reading, vec![]));
    assert_eq!((b.edit("x"), b.card.swap()), (vec![], vec![]));
    let todo = b.card.read(number, Ok("Один.".into()));
    assert_eq!(direction(&asked(&todo).1), ("Один.", "ru", "en"));
    assert!(!b.card.can_paste());
    assert_eq!(b.card.read(number, Ok("Два.".into())), []);
    assert_eq!(b.card.text(), "Один.");
}

#[test]
fn a_screen_without_words_says_why_and_a_late_reading_is_nothing() {
    let mut b = bench();
    for (words, why) in [
        (Ok(" \n".to_string()), NotRead::NoText),
        (Err(NotRead::Denied), NotRead::Denied),
    ] {
        let (number, _) = b.card.open_screen(b.now);
        assert_eq!(b.card.read(number, words), []);
        assert_eq!(b.card.stage(), Stage::NotRead(why));
    }
    let (first, _) = b.card.open_screen(b.now);
    let (second, _) = b.card.open_screen(b.now);
    assert_eq!(b.card.read(first, Ok("Один.".into())), []);
    assert_eq!(b.card.stage(), Stage::Reading);
    b.card.close();
    assert_eq!(b.card.read(second, Ok("Один.".into())), []);
    assert_eq!(b.card.stage(), Stage::Closed);
}

#[test]
fn a_click_elsewhere_closes_unless_pinned_or_just_opened() {
    let mut b = bench();
    b.open("Один.");
    b.now += Duration::from_millis(400);
    assert_eq!(b.card.focus_lost(b.now), []);
    b.now += Duration::from_millis(1);
    b.card.pin();
    assert_eq!(b.card.focus_lost(b.now), []);
    // A new text in the pinned card leaves it pinned.
    b.open("Два.");
    assert!(b.card.pinned());
    b.card.pin();
    assert_eq!(b.card.focus_lost(b.now), [Do::Forget, Do::Hide]);
    b.open("Три.");
    assert!(!b.card.pinned());
}

#[test]
fn an_expanded_card_is_pinned_until_it_goes_back() {
    let mut b = bench();
    for before in [false, true] {
        b.open("Один.");
        if before {
            b.card.pin();
        }
        b.card.expand();
        assert!(b.card.expanded() && b.card.pinned());
        b.card.expand();
        assert_eq!((b.card.expanded(), b.card.pinned()), (false, before));
        b.card.expand();
        b.card.close();
        assert!(!b.card.expanded() && !b.card.pinned());
    }
}

/// Each sentence as it is found in both halves.
fn halves(b: &Bench) -> Vec<(Option<String>, String)> {
    let translation = b.card.shown().unwrap().0.text();
    let half = |pair: &Pair| {
        let text = pair.text.clone().map(|r| b.card.text()[r].to_string());
        (text, translation[pair.translation.clone()].to_string())
    };
    b.card.pairs().iter().map(half).collect()
}

#[test]
fn sentences_are_found_in_both_halves() {
    let mut b = bench();
    b.ready("Да. Нет.\r\n\r\n- Да.\n  1. Ещё раз");
    let some = |s: &str| Some(s.to_string());
    assert_eq!(
        halves(&b),
        [
            (some("Да."), "<Да.>".into()),
            (some("Нет."), "<Нет.>".into()),
            (some("Да."), "<Да.>".into()),
            (some("Ещё раз"), "<Ещё раз>".into()),
        ]
    );
    let [_, second, third, _] = b.card.pairs() else {
        panic!("not four");
    };
    // The same words later are the later sentence.
    let (second, third) = (second.clone(), third.clone());
    assert!(third.text.as_ref().unwrap().start > second.text.as_ref().unwrap().end);

    b.card.mark(Side::Text, third.text.as_ref().unwrap().start);
    assert_eq!(b.card.marked(), Some(&third));
    b.card.mark(Side::Translation, second.translation.end - 1);
    assert_eq!(b.card.marked(), Some(&second));
    b.card.mark(Side::Translation, second.translation.end);
    assert_eq!(b.card.marked(), None);
    b.card.mark(Side::Text, second.text.as_ref().unwrap().start);
    b.edit("Да.");
    assert_eq!(b.card.marked(), None);
}

#[test]
fn a_sentence_broken_over_lines_is_found_whole() {
    let mut b = bench();
    let text = "Это длинное предло-\nжение идёт дальше, и ещё одна стро-\nка в нём\nесть. Второе.";
    b.ready(text);
    let found = halves(&b);
    let first = found[0].0.as_deref().unwrap();
    assert!(first.starts_with("Это") && first.ends_with("есть."));
    assert_eq!(found[1].0.as_deref(), Some("Второе."));
}

#[test]
fn a_sentence_that_is_not_in_the_text_leaves_the_others() {
    let line = |pairs: &[(&str, &str)]| Line {
        prefix: "- ".into(),
        pairs: pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    };
    let lines = [line(&[("a", "1"), ("zz", "2"), ("", ""), ("b", "3")])];
    let texts: Vec<_> = pairs("a b", &lines).into_iter().map(|p| p.text).collect();
    assert_eq!(texts, [Some(0..1), None, None, Some(2..3)]);
}

#[test]
fn nothing_printed_holds_the_text() {
    let mut b = bench();
    let (number, ask) = b.open("секрет");
    let told = done(&ask);
    let todo = [
        vec![Do::Ask { number, ask }, Do::Fill("секрет".into())],
        {
            b.card.told(number, told.clone());
            b.card.paste()
        },
    ];
    let printed = format!(
        "{todo:?} {told:?} {:?} {:?}",
        b.card.outcome(),
        b.card.pairs()
    );
    assert!(!printed.contains("секрет"), "{printed}");
}
