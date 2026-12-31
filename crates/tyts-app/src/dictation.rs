//! How a phrase goes from the key to the text. What happens comes in, what to do comes out: no system in it.

use std::fmt;
use std::time::Instant;

use tyts_core::{PhraseLog, Settings, apply_corrections, spell, word_entries};

/// Held this long or longer, letting the key go ends the phrase; after a shorter press the next one does.
const HOLD_MS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Idle,
    /// The microphone is on its way: a Bluetooth one takes up to a second.
    Opening,
    Recording {
        since: Instant,
    },
    /// The words are looked for, or typed.
    Working,
}

/// What to tell the person: `trouble.*` in tyts-core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    NoMicrophone,
    MicrophoneDenied,
    MicrophoneSilent,
    NothingHeard,
    NotTyped,
    NotKept,
    NoModel,
    /// There is no text to translate.
    NothingSelected,
    /// Another window came forward before the text was taken from the one where the key was pressed.
    Moved,
}

#[derive(PartialEq)]
pub enum Do {
    Open,
    /// Look for the words in what was recorded.
    Finish,
    /// Throw the phrase away, wherever it is.
    Drop,
    /// Into the log, then into the program in front.
    Type {
        text: String,
        heard: String,
    },
    /// Only into the program in front: the log has it.
    Paste(String),
    /// Only into the log: Tyts is ending.
    Keep {
        text: String,
        heard: String,
    },
    Say(Trouble),
    Quit,
}

// What the person said is never printed.
impl fmt::Debug for Do {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |text: &str| text.chars().count();
        match self {
            Do::Open => write!(f, "Open"),
            Do::Finish => write!(f, "Finish"),
            Do::Drop => write!(f, "Drop"),
            Do::Type { text, .. } => write!(f, "Type({} characters)", count(text)),
            Do::Paste(text) => write!(f, "Paste({} characters)", count(text)),
            Do::Keep { text, .. } => write!(f, "Keep({} characters)", count(text)),
            Do::Say(why) => write!(f, "Say({why:?})"),
            Do::Quit => write!(f, "Quit"),
        }
    }
}

pub struct Dictation {
    phase: Phase,
    /// When the key that began the phrase went down, by the hook's clock, while it is held.
    held: Option<u64>,
    /// The phrase ended before the microphone opened.
    over: bool,
    /// The text is on its way to the program: nothing can be taken back.
    typing: bool,
    not_kept: bool,
    /// It goes into the log alone, whatever comes after: see `only_keep`.
    kept_only: bool,
    /// Tyts ends as soon as the phrase is safe.
    leaving: bool,
}

impl Dictation {
    pub fn new() -> Dictation {
        Dictation {
            phase: Phase::Idle,
            held: None,
            over: false,
            typing: false,
            not_kept: false,
            kept_only: false,
            leaving: false,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// It is said, and its words are not known yet: no one has the text.
    pub fn recognizes(&self) -> bool {
        self.phase == Phase::Working && !self.typing
    }

    /// A phrase is being said or recognized.
    pub fn hears(&self) -> bool {
        self.phase != Phase::Idle && !self.typing
    }

    /// Esc is Tyts's own while there is a phrase to throw away.
    pub fn takes_esc(&self) -> bool {
        self.phase != Phase::Idle && !self.typing && !self.kept_only && !self.leaving
    }

    /// `at_ms`, here and in `released`: the hook's clock, as this thread may hear of both late.
    pub fn pressed(&mut self, at_ms: u64) -> Vec<Do> {
        if self.phase != Phase::Idle {
            return self.finish();
        }
        if self.leaving {
            return vec![];
        }
        self.phase = Phase::Opening;
        self.held = Some(at_ms);
        vec![Do::Open]
    }

    pub fn released(&mut self, at_ms: u64) -> Vec<Do> {
        match self.held.take() {
            Some(since) if at_ms.saturating_sub(since) >= HOLD_MS => self.finish(),
            _ => vec![],
        }
    }

    /// The key was the beginning of a combination.
    pub fn cancelled(&mut self) -> Vec<Do> {
        match self.held {
            Some(_) => self.give_up(),
            None => vec![],
        }
    }

    /// Input was missed, the key's release maybe too.
    pub fn missed(&mut self) -> Vec<Do> {
        match self.held {
            Some(_) => self.finish(),
            None => vec![],
        }
    }

    /// Esc or the pause.
    pub fn give_up(&mut self) -> Vec<Do> {
        if !self.takes_esc() {
            return vec![];
        }
        self.end(vec![Do::Drop])
    }

    /// The phrase is over: what was said so far is typed.
    pub fn finish(&mut self) -> Vec<Do> {
        self.held = None;
        match self.phase {
            Phase::Opening => self.over = true,
            Phase::Recording { .. } => {
                self.phase = Phase::Working;
                return vec![Do::Finish];
            }
            Phase::Idle | Phase::Working => {}
        }
        vec![]
    }

    pub fn opened(&mut self, now: Instant) -> Vec<Do> {
        if self.phase != Phase::Opening {
            return vec![];
        }
        self.phase = Phase::Recording { since: now };
        if self.over { self.finish() } else { vec![] }
    }

    pub fn failed(&mut self, why: Trouble) -> Vec<Do> {
        if self.phase == Phase::Idle || self.typing {
            return vec![];
        }
        self.end(vec![Do::Say(why)])
    }

    /// `text`: what was heard, put right.
    pub fn recognized(&mut self, text: String, heard: String) -> Vec<Do> {
        if self.phase != Phase::Working || self.typing {
            return vec![];
        }
        if text.trim().is_empty() {
            return self.end(vec![Do::Say(Trouble::NothingHeard)]);
        }
        if self.leaving || self.kept_only {
            return self.end(vec![Do::Keep { text, heard }]);
        }
        self.typing = true;
        vec![Do::Type { text, heard }]
    }

    /// The phrase being typed is not on the disk.
    pub fn not_kept(&mut self) {
        self.not_kept = true;
    }

    pub fn typed(&mut self, landed: bool) -> Vec<Do> {
        if !self.typing {
            return vec![];
        }
        let not_typed = (!landed).then_some(Do::Say(Trouble::NotTyped));
        let not_kept = self.not_kept.then_some(Do::Say(Trouble::NotKept));
        self.end(not_typed.into_iter().chain(not_kept).collect())
    }

    /// `last`: the phrase dictated last, if there is one.
    pub fn again(&mut self, last: Option<&str>) -> Vec<Do> {
        let (Phase::Idle, false, Some(last)) = (self.phase, self.leaving, last) else {
            return vec![];
        };
        self.phase = Phase::Working;
        self.typing = true;
        vec![Do::Paste(last.to_owned())]
    }

    /// The person is about to be somewhere else: a phrase already said, but not recognized yet, is
    /// not to be typed there.
    pub fn only_keep(&mut self) {
        self.kept_only = self.recognizes();
    }

    /// Tyts is to end. A phrase already said is waited for; one still being said is thrown away.
    pub fn leave(&mut self) -> Vec<Do> {
        self.leaving = true;
        match self.phase {
            Phase::Idle => vec![Do::Quit],
            Phase::Opening | Phase::Recording { .. } => self.end(vec![Do::Drop]),
            Phase::Working => vec![],
        }
    }

    /// Tyts has waited for the phrase as long as it may.
    pub fn waited(&mut self) -> Vec<Do> {
        self.end(vec![])
    }

    pub fn leaving(&self) -> bool {
        self.leaving
    }

    fn end(&mut self, mut does: Vec<Do>) -> Vec<Do> {
        if self.leaving {
            does.push(Do::Quit);
        }
        *self = Dictation {
            leaving: self.leaving,
            ..Dictation::new()
        };
        does
    }
}

/// What was heard, with the person's words and corrections in it.
pub fn put_right(heard: &str, settings: &Settings) -> String {
    let spelled = spell(heard, &word_entries(settings));
    apply_corrections(&spelled, &settings.corrections)
}

/// The log first: whatever happens to the typing, the phrase is not lost. False: the log could not be written.
/// The space after the text is for the next word.
pub fn keep_and_type(
    log: Option<&mut PhraseLog>,
    text: String,
    heard: String,
    paste: impl FnOnce(String),
) -> bool {
    let kept = keep(log, text.clone(), heard);
    paste(text + " ");
    kept
}

/// False: it is not on the disk.
pub fn keep(log: Option<&mut PhraseLog>, text: String, heard: String) -> bool {
    log.is_some_and(|log| log.add(text, Some(heard)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;
    use tyts_core::Correction;

    fn nothing() -> Vec<Do> {
        vec![]
    }

    /// The key held from 1000 on, the microphone open.
    fn recording() -> Dictation {
        let mut d = Dictation::new();
        assert_eq!(d.pressed(1000), [Do::Open]);
        assert_eq!(d.opened(Instant::now()), nothing());
        assert!(matches!(d.phase(), Phase::Recording { .. }));
        d
    }

    fn working() -> Dictation {
        let mut d = recording();
        assert_eq!(d.released(1300), [Do::Finish]);
        assert_eq!(d.phase(), Phase::Working);
        d
    }

    fn typing() -> Dictation {
        let mut d = working();
        let does = d.recognized("Tyts".into(), "тиц".into());
        let (text, heard) = ("Tyts".into(), "тиц".into());
        assert_eq!(does, [Do::Type { text, heard }]);
        d
    }

    #[test]
    fn a_short_press_records_until_the_next_one() {
        let mut d = recording();
        assert_eq!(d.released(1100), nothing());
        assert!(matches!(d.phase(), Phase::Recording { .. }));
        assert_eq!(d.pressed(5000), [Do::Finish]);
        assert_eq!(d.released(9000), nothing());
        assert_eq!(d.phase(), Phase::Working);
    }

    #[test]
    fn a_key_held_records_until_it_is_let_go() {
        let mut d = recording();
        assert_eq!(d.released(1299), nothing());
        let mut d2 = recording();
        assert_eq!(d2.released(1300), [Do::Finish]);
        assert!(matches!(d.phase(), Phase::Recording { .. }));
    }

    #[test]
    fn a_phrase_over_before_the_microphone_opened_is_not_lost() {
        let ends: [fn(&mut Dictation) -> Vec<Do>; 4] = [
            |d| d.released(1400),
            |d| {
                [d.released(1100), d.pressed(1500)]
                    .into_iter()
                    .flatten()
                    .collect()
            },
            Dictation::missed,
            Dictation::finish,
        ];
        for end in ends {
            let mut d = Dictation::new();
            d.pressed(1000);
            assert_eq!(end(&mut d), nothing());
            assert_eq!(d.phase(), Phase::Opening);
            assert_eq!(d.opened(Instant::now()), [Do::Finish]);
            assert_eq!(d.phase(), Phase::Working);
            // The next phrase does not end as this one did.
            d.recognized(String::new(), String::new());
            d.pressed(9000);
            assert_eq!(d.opened(Instant::now()), nothing());
        }
    }

    #[test]
    fn a_phrase_given_up_goes_without_a_word() {
        let mut opening = Dictation::new();
        opening.pressed(1000);
        for mut d in [opening, recording(), working()] {
            assert!(d.takes_esc());
            assert_eq!(d.give_up(), [Do::Drop]);
            assert_eq!(d.phase(), Phase::Idle);
            assert!(!d.takes_esc());
            assert_eq!(d.released(5000), nothing());
            // What the worker had already sent.
            assert_eq!(d.opened(Instant::now()), nothing());
            assert_eq!(d.recognized("a".into(), "a".into()), nothing());
            assert_eq!(d.failed(Trouble::NoModel), nothing());
            assert_eq!(d.phase(), Phase::Idle);
        }
        assert_eq!(Dictation::new().give_up(), nothing());
    }

    #[test]
    fn the_key_of_a_combination_drops_only_the_phrase_it_began() {
        let mut d = recording();
        assert_eq!(d.cancelled(), [Do::Drop]);
        assert_eq!(d.phase(), Phase::Idle);
        // The second press ends the phrase, and only then a letter follows.
        let mut d = recording();
        d.released(1100);
        assert_eq!(d.pressed(5000), [Do::Finish]);
        assert_eq!(d.cancelled(), nothing());
        assert_eq!(d.phase(), Phase::Working);
    }

    #[test]
    fn a_release_that_may_have_been_missed_ends_the_phrase() {
        assert_eq!(recording().missed(), [Do::Finish]);
        // Nothing is held: the phrase goes on.
        let mut d = recording();
        d.released(1100);
        assert_eq!(d.missed(), nothing());
        assert!(matches!(d.phase(), Phase::Recording { .. }));
        // It never came, and nothing said so.
        assert_eq!(recording().pressed(60_000), [Do::Finish]);
        // The limit, or a microphone gone.
        assert_eq!(recording().finish(), [Do::Finish]);
    }

    #[test]
    fn no_words_are_told_and_nothing_is_typed() {
        for heard in ["", " "] {
            let mut d = working();
            let said = d.recognized(heard.into(), heard.into());
            assert_eq!(said, [Do::Say(Trouble::NothingHeard)]);
            assert_eq!(d.phase(), Phase::Idle);
        }
    }

    #[test]
    fn a_failure_ends_the_phrase_and_is_told() {
        for mut d in [recording(), working()] {
            assert_eq!(d.failed(Trouble::NoModel), [Do::Say(Trouble::NoModel)]);
            assert_eq!(d.phase(), Phase::Idle);
            assert_eq!(d.pressed(9000), [Do::Open]);
        }
    }

    #[test]
    fn a_press_while_working_begins_nothing() {
        for mut d in [working(), typing()] {
            assert_eq!(d.pressed(9000), nothing());
            assert_eq!(d.released(9900), nothing());
            assert_eq!(d.again(Some("a")), nothing());
            assert_eq!(d.finish(), nothing());
            assert_eq!(d.phase(), Phase::Working);
        }
    }

    #[test]
    fn what_is_being_typed_is_not_given_up() {
        let mut d = typing();
        assert!(!d.takes_esc());
        assert_eq!(d.give_up(), nothing());
        assert_eq!(d.phase(), Phase::Working);
        assert_eq!(d.typed(true), nothing());
        assert_eq!(d.phase(), Phase::Idle);
        assert_eq!(d.typed(false), nothing(), "told twice");
    }

    #[test]
    fn a_text_not_typed_or_not_kept_is_told_after_the_typing() {
        assert_eq!(typing().typed(false), [Do::Say(Trouble::NotTyped)]);
        let mut d = typing();
        d.not_kept();
        assert_eq!(d.typed(true), [Do::Say(Trouble::NotKept)]);
        // The next phrase is kept.
        d.again(Some("a"));
        assert_eq!(d.typed(true), nothing());
        let mut d = typing();
        d.not_kept();
        let both = [Do::Say(Trouble::NotTyped), Do::Say(Trouble::NotKept)];
        assert_eq!(d.typed(false), both);
    }

    #[test]
    fn the_last_phrase_is_typed_again_and_not_kept_twice() {
        let mut d = Dictation::new();
        assert_eq!(d.again(None), nothing());
        assert_eq!(d.phase(), Phase::Idle);
        assert_eq!(d.again(Some("Tyts")), [Do::Paste("Tyts".into())]);
        assert!(!d.takes_esc());
        assert_eq!(d.phase(), Phase::Working);
        d.typed(true);
        assert_eq!(recording().again(Some("a")), nothing());
    }

    #[test]
    fn leaving_drops_a_recording_and_waits_for_a_phrase() {
        assert_eq!(Dictation::new().leave(), [Do::Quit]);
        assert_eq!(recording().leave(), [Do::Drop, Do::Quit]);

        let mut d = working();
        assert_eq!(d.leave(), nothing());
        let (text, heard) = (String::from("Tyts"), String::from("тиц"));
        assert_eq!(
            d.recognized(text.clone(), heard.clone()),
            [Do::Keep { text, heard }, Do::Quit]
        );
        assert_eq!(d.phase(), Phase::Idle);

        let mut d = typing();
        assert_eq!(d.leave(), nothing());
        assert_eq!(d.typed(true), [Do::Quit]);

        let ends: [fn(&mut Dictation) -> Vec<Do>; 2] = [
            |d| d.recognized(String::new(), String::new()),
            |d| d.failed(Trouble::NoModel),
        ];
        for end in ends {
            let mut d = working();
            d.leave();
            assert_eq!(end(&mut d).last(), Some(&Do::Quit));
        }
    }

    #[test]
    fn while_leaving_no_key_throws_the_phrase_away() {
        let mut d = working();
        d.leave();
        assert!(!d.takes_esc());
        assert_eq!(d.give_up(), nothing());
        assert_eq!(d.cancelled(), nothing());
        assert_eq!(d.pressed(9000), nothing());
        let does = d.recognized("a".into(), "a".into());
        let (text, heard) = ("a".into(), "a".into());
        assert_eq!(does, [Do::Keep { text, heard }, Do::Quit]);
    }

    #[test]
    fn a_phrase_only_to_be_kept_is_not_typed_and_the_next_one_is() {
        let mut d = working();
        d.only_keep();
        assert!(!d.takes_esc());
        let (text, heard) = ("a".to_owned(), "a".to_owned());
        let does = d.recognized(text.clone(), heard.clone());
        assert_eq!(does, [Do::Keep { text, heard }]);
        assert_eq!(d.phase(), Phase::Idle);
        // With no phrase there is nothing to remember.
        d.only_keep();
        d.pressed(1);
        d.opened(Instant::now());
        d.finish();
        let does = d.recognized("b".into(), "b".into());
        assert!(matches!(does[..], [Do::Type { .. }]));
    }

    #[test]
    fn leaving_has_a_limit() {
        for mut d in [working(), typing()] {
            d.leave();
            assert_eq!(d.waited(), [Do::Quit]);
            assert_eq!(d.recognized("a".into(), "a".into()), nothing(), "too late");
            assert_eq!(d.typed(true), nothing());
            assert_eq!(d.pressed(9000), nothing(), "nothing begins any more");
        }
    }

    fn person() -> Settings {
        let mut s = Settings::default();
        s.vocabulary = vec!["Tyts (тиц)".into()];
        s.corrections = vec![Correction {
            heard: "Tyts работай".into(),
            right: "Tyts работает".into(),
        }];
        s
    }

    #[test]
    fn a_phrase_is_put_right_then_kept_then_typed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dictation.json");
        let mut log = PhraseLog::load(&file);
        let heard = "тиц работай";
        // The correction is of the word as it is spelled: so the words go first.
        let text = put_right(heard, &person());
        assert_eq!(text, "Tyts работает");

        let typed = Cell::new(None);
        let kept = keep_and_type(Some(&mut log), text, heard.into(), |text| {
            assert!(fs::read_to_string(&file).unwrap().contains("Tyts работает"));
            typed.set(Some(text));
        });
        assert!(kept);
        assert_eq!(typed.take().as_deref(), Some("Tyts работает "));
        assert_eq!(log.list()[0].text, "Tyts работает");
        assert_eq!(log.list()[0].heard.as_deref(), Some(heard));
    }

    #[test]
    fn a_phrase_the_log_did_not_take_is_typed_all_the_same() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in the file's place.
        let file = dir.path().join("dictation.json");
        fs::create_dir(&file).unwrap();
        let mut log = PhraseLog::load(&file);
        for with in [Some(&mut log), None] {
            let typed = Cell::new(None);
            assert!(!keep_and_type(with, "a".into(), "a".into(), |t| {
                typed.set(Some(t));
            }));
            assert_eq!(typed.take().as_deref(), Some("a "));
        }
        assert_eq!(log.list()[0].text, "a", "still in the list");
    }

    #[test]
    fn what_is_printed_of_it_has_no_texts() {
        let secret = || "secret".to_string();
        let (text, heard) = (secret(), secret());
        let all = [
            Do::Type { text, heard },
            Do::Paste(secret()),
            Do::Keep {
                text: secret(),
                heard: secret(),
            },
        ];
        let printed = format!("{all:?}");
        assert!(!printed.contains("secret"), "{printed}");
    }
}
