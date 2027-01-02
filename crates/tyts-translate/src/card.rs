//! The card with a translation, without its window: what it shows, and what is to be done after each thing the
//! person does. No clock and no threads: the time comes as `now`.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::time::{Duration, Instant};

use tyts_core::DownloadError;

use crate::sentences::is_space;
use crate::text::Line;
use crate::{Ask, Done, Told, TranslateError};

/// After an edit the text is translated again once the typing pauses this long.
const PAUSE: Duration = Duration::from_millis(700);
/// A card that has only just opened stays when its window loses the keyboard.
const JUST_OPENED: Duration = Duration::from_millis(400);

/// What the program does after a call, in this order.
#[derive(Clone, PartialEq, Eq)]
pub enum Do {
    /// Ask the translator; the answer goes to `told` with the number.
    Ask { number: u64, ask: Ask },
    /// The last question needs no answer any more.
    Forget,
    /// Put this into the field: the languages changed places.
    Fill(String),
    /// Paste this over the selection the text came from, the card out of the way; then `pasted`
    /// with the number.
    Paste { number: u64, text: String },
    /// Download these languages, one after another; `downloading` and `downloaded` hear of each.
    Download(Vec<String>),
    /// Keep a translation among the recent ones.
    Remember {
        from: String,
        to: String,
        text: String,
        translation: String,
    },
    /// The card is closed.
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Closed,
    /// The words of a piece of the screen are being read.
    Reading,
    NotRead(NotRead),
    /// The text and its translation.
    Text,
    /// Out of the way while the translation is pasted.
    Pasting,
}

/// Why there is no text from the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRead {
    NoText,
    /// The system reads none of the person's languages.
    NoEngine,
    /// The system does not let Tyts see the screen.
    Denied,
    Failed,
}

/// What goes under the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There is no text.
    None,
    /// On its way, or waiting for the typing to pause.
    Translating,
    /// The languages have no models here: their size and a button.
    Missing {
        languages: Vec<String>,
        bytes: u64,
    },
    Downloading {
        got: u64,
        total: u64,
    },
    /// `shown` has it.
    Ready,
    Failed(Why),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Translate(TranslateError),
    Download(DownloadError),
}

/// Where a sentence is, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    /// In the card's text; None when it was not found there.
    pub text: Option<Range<usize>>,
    /// In `Done::text`.
    pub translation: Range<usize>,
}

/// A half of the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Text,
    Translation,
}

// What the person translates is never printed.
impl fmt::Debug for Do {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |text: &str| text.chars().count();
        match self {
            Do::Ask { number, ask } => write!(f, "Ask({number}, {ask:?})"),
            Do::Forget => write!(f, "Forget"),
            Do::Fill(text) => write!(f, "Fill({} characters)", count(text)),
            Do::Paste { number, text } => write!(f, "Paste({number}, {} characters)", count(text)),
            Do::Download(languages) => write!(f, "Download({languages:?})"),
            Do::Remember {
                from,
                to,
                text,
                translation,
            } => write!(
                f,
                "Remember({from}-{to}, {} characters into {})",
                count(text),
                count(translation)
            ),
            Do::Hide => write!(f, "Hide"),
        }
    }
}

type Guess = Box<dyn Fn(&str) -> (String, String)>;

/// One for the whole life of the program: a card that opens takes the place of the one before.
pub struct Card {
    /// The languages there are models for.
    languages: Vec<String>,
    guess: Guess,
    stage: Stage,
    /// Of the last question or reading. An answer with another number is late.
    number: u64,
    text: String,
    from: String,
    to: String,
    /// The card opened empty and no language was picked: the languages follow the text.
    guessing: bool,
    /// The text was selected somewhere, and the translation may take its place.
    over: bool,
    /// Never `Downloading`: see `outcome`.
    outcome: Outcome,
    /// The bytes of the languages of a `Missing` that have come since.
    came: u64,
    /// The last translation of this card. It is of the text as it stands only when the outcome is `Ready`.
    last: Option<Done>,
    pairs: Vec<Pair>,
    marked: Option<usize>,
    /// When the edited text is to be translated.
    due: Option<Instant>,
    /// Of the last paste. An answer with another number is late.
    pasting: u64,
    /// Paste was asked for before the translation came.
    paste_when_ready: bool,
    /// The translation is among the recent ones already.
    remembered: bool,
    /// The bytes that have come of the languages that are being downloaded, by whoever asked.
    downloads: BTreeMap<String, u64>,
    opened: Option<Instant>,
    pinned: bool,
    /// The card fills the screen; whether it was pinned before.
    expanded: Option<bool>,
}

impl Card {
    /// `languages`: those there are models for (`Models::languages`). `guess`: the language of a text and the
    /// one to translate it into (`language_of` and `target_for`).
    pub fn new(languages: Vec<String>, guess: impl Fn(&str) -> (String, String) + 'static) -> Card {
        Card {
            languages,
            guess: Box::new(guess),
            stage: Stage::Closed,
            number: 0,
            text: String::new(),
            from: "en".into(),
            to: "en".into(),
            guessing: false,
            over: false,
            outcome: Outcome::None,
            came: 0,
            last: None,
            pairs: Vec::new(),
            marked: None,
            due: None,
            pasting: 0,
            paste_when_ready: false,
            remembered: false,
            downloads: BTreeMap::new(),
            opened: None,
            pinned: false,
            expanded: None,
        }
    }

    // What the window draws.

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn from(&self) -> &str {
        &self.from
    }

    pub fn to(&self) -> &str {
        &self.to
    }

    pub fn outcome(&self) -> Outcome {
        match &self.outcome {
            Outcome::Missing { languages, bytes } if self.is_downloading(languages) => {
                let now = languages.iter().filter_map(|l| self.downloads.get(l));
                Outcome::Downloading {
                    got: (self.came + now.sum::<u64>()).min(*bytes),
                    total: *bytes,
                }
            }
            outcome => outcome.clone(),
        }
    }

    /// The last translation, and whether it is of the text as it stands. If not, it is drawn faded.
    pub fn shown(&self) -> Option<(&Done, bool)> {
        let last = self.last.as_ref()?;
        Some((last, self.outcome == Outcome::Ready))
    }

    /// The sentences of the text and of its translation, once it is ready.
    pub fn pairs(&self) -> &[Pair] {
        &self.pairs
    }

    /// The pair the person clicked on.
    pub fn marked(&self) -> Option<&Pair> {
        self.pairs.get(self.marked?)
    }

    /// Whether the card has Paste. It may be pressed before the translation is ready.
    pub fn can_paste(&self) -> bool {
        self.stage == Stage::Text && self.over
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn expanded(&self) -> bool {
        self.expanded.is_some()
    }

    /// When `tick` is to be called.
    pub fn wake(&self) -> Option<Instant> {
        self.due
    }

    // How it opens.

    /// Opens with a text, empty for the person to type one, or puts it into the card that is open.
    /// `over`: it was selected in a window the translation can be pasted into.
    pub fn open(&mut self, text: String, over: bool, now: Instant) -> Vec<Do> {
        let mut todo = self.begin(Stage::Text, now);
        self.over = over;
        todo.extend(self.fill(text));
        todo
    }

    /// Opens while a piece of the screen is read. `read` takes the number.
    pub fn open_screen(&mut self, now: Instant) -> (u64, Vec<Do>) {
        let todo = self.begin(Stage::Reading, now);
        (self.number, todo)
    }

    /// What was read from the screen.
    pub fn read(&mut self, number: u64, words: Result<String, NotRead>) -> Vec<Do> {
        if self.stage != Stage::Reading || self.number != number {
            return Vec::new();
        }
        match words {
            Ok(text) if !is_blank(&text) => {
                self.stage = Stage::Text;
                self.fill(text)
            }
            words => {
                self.stage = Stage::NotRead(words.err().unwrap_or(NotRead::NoText));
                Vec::new()
            }
        }
    }

    // What the person does.

    /// The field holds this text now.
    pub fn edit(&mut self, text: String, now: Instant) -> Vec<Do> {
        if self.stage != Stage::Text || self.text == text {
            return Vec::new();
        }
        self.text = text;
        self.paste_when_ready = false;
        let todo = self.unanswered();
        if is_blank(&self.text) {
            self.last = None;
        } else {
            self.due = Some(now + PAUSE);
            self.outcome = Outcome::Translating;
        }
        todo
    }

    pub fn pick_from(&mut self, code: &str) -> Vec<Do> {
        let to = if code == self.to {
            self.from.clone()
        } else {
            self.to.clone()
        };
        self.pick(code.to_string(), to)
    }

    pub fn pick_to(&mut self, code: &str) -> Vec<Do> {
        let from = if code == self.from {
            self.to.clone()
        } else {
            self.from.clone()
        };
        self.pick(from, code.to_string())
    }

    /// The languages change places. A ready translation becomes the text and is translated back.
    pub fn swap(&mut self) -> Vec<Do> {
        if self.stage != Stage::Text {
            return Vec::new();
        }
        self.guessing = false;
        std::mem::swap(&mut self.from, &mut self.to);
        let mut todo = Vec::new();
        if let (Outcome::Ready, Some(done)) = (&self.outcome, &self.last) {
            self.text = done.whole();
            todo.push(Do::Fill(self.text.clone()));
        }
        todo.extend(self.ask());
        todo
    }

    /// The button, or Enter. A translation on its way is pasted when it is ready.
    pub fn paste(&mut self) -> Vec<Do> {
        if !self.can_paste() {
            return Vec::new();
        }
        match self.outcome() {
            Outcome::Ready => self.paste_now(),
            Outcome::Translating | Outcome::Downloading { .. } => {
                self.paste_when_ready = true;
                match self.due {
                    Some(_) => self.ask(),
                    None => Vec::new(),
                }
            }
            Outcome::None | Outcome::Missing { .. } | Outcome::Failed(_) => Vec::new(),
        }
    }

    /// After a failure.
    pub fn retry(&mut self) -> Vec<Do> {
        match self.outcome {
            Outcome::Failed(_) => self.ask(),
            _ => Vec::new(),
        }
    }

    /// The person wants the missing models.
    pub fn download(&mut self) -> Vec<Do> {
        let Outcome::Missing { languages, .. } = &self.outcome else {
            return Vec::new();
        };
        let new = |code: &&String| !self.downloads.contains_key(*code);
        let new: Vec<String> = languages.iter().filter(new).cloned().collect();
        if new.is_empty() {
            return Vec::new();
        }
        self.downloads.extend(new.iter().map(|l| (l.clone(), 0)));
        vec![Do::Download(new)]
    }

    pub fn pin(&mut self) {
        self.pinned = !self.pinned;
    }

    /// Fills the screen, pinned meanwhile, or goes back.
    pub fn expand(&mut self) {
        match self.expanded.take() {
            Some(pinned) => self.pinned = pinned,
            None => {
                self.expanded = Some(self.pinned);
                self.pinned = true;
            }
        }
    }

    /// A click at this byte of a half: the sentence there and its other side are marked, or nothing.
    pub fn mark(&mut self, side: Side, byte: usize) {
        self.marked = self.pairs.iter().position(|pair| match side {
            Side::Text => pair.text.as_ref().is_some_and(|text| text.contains(&byte)),
            Side::Translation => pair.translation.contains(&byte),
        });
    }

    /// Another window has the keyboard: the card closes, unless it is pinned or has only just opened.
    pub fn focus_lost(&mut self, now: Instant) -> Vec<Do> {
        let new = self
            .opened
            .is_some_and(|at| now.saturating_duration_since(at) <= JUST_OPENED);
        if self.pinned || new || self.stage == Stage::Pasting {
            return Vec::new();
        }
        self.close()
    }

    pub fn close(&mut self) -> Vec<Do> {
        if self.stage == Stage::Closed {
            return Vec::new();
        }
        let mut todo: Vec<Do> = self.remember().into_iter().collect();
        todo.extend(self.unanswered());
        self.clear();
        self.stage = Stage::Closed;
        self.pinned = false;
        self.expanded = None;
        self.opened = None;
        todo.push(Do::Hide);
        todo
    }

    // What the program tells.

    /// The time of `wake` has come.
    pub fn tick(&mut self, now: Instant) -> Vec<Do> {
        match self.due {
            Some(due) if due <= now => self.ask(),
            _ => Vec::new(),
        }
    }

    /// The translator's answer.
    pub fn told(&mut self, number: u64, told: Told) -> Vec<Do> {
        let waits = self.stage == Stage::Text
            && self.number == number
            && self.outcome == Outcome::Translating
            && self.due.is_none();
        if !waits {
            return Vec::new();
        }
        match told {
            Told::Done(done) => {
                self.pairs = pairs(&self.text, &done.lines);
                self.last = Some(done);
                self.outcome = Outcome::Ready;
                self.remembered = false;
                if self.paste_when_ready {
                    return self.paste_now();
                }
            }
            Told::Missing { languages, bytes } => {
                self.paste_when_ready &= self.is_downloading(&languages);
                self.outcome = Outcome::Missing { languages, bytes };
                self.came = 0;
            }
            Told::Failed(why) => self.fail(Why::Translate(why)),
        }
        Vec::new()
    }

    /// How much of a language has come, whoever asked for it.
    pub fn downloading(&mut self, language: &str, got: u64) {
        self.downloads.insert(language.to_string(), got);
    }

    /// A download has ended.
    pub fn downloaded(&mut self, language: &str, how: Result<(), DownloadError>) -> Vec<Do> {
        let got = self.downloads.remove(language).unwrap_or(0);
        let Outcome::Missing { languages, .. } = &mut self.outcome else {
            return Vec::new();
        };
        if !languages.iter().any(|l| l == language) {
            return Vec::new();
        }
        match how {
            Ok(()) => {
                let left: Vec<String> = languages
                    .iter()
                    .filter(|l| *l != language)
                    .cloned()
                    .collect();
                if !left.is_empty() && self.is_downloading(&left) {
                    self.came += got;
                    if let Outcome::Missing { languages, .. } = &mut self.outcome {
                        *languages = left;
                    }
                    return Vec::new();
                }
                self.ask()
            }
            Err(DownloadError::Cancelled) => {
                self.paste_when_ready = false;
                Vec::new()
            }
            Err(why) => {
                self.fail(Why::Download(why));
                Vec::new()
            }
        }
    }

    /// Whether the paste with this number came off. If not, the card comes back with the translation.
    pub fn pasted(&mut self, number: u64, well: bool) -> Vec<Do> {
        if self.stage != Stage::Pasting || self.pasting != number {
            return Vec::new();
        }
        if well {
            return self.close();
        }
        self.stage = Stage::Text;
        Vec::new()
    }

    // Inside.

    /// A new card in the place of this one. An open one stays where it is, pinned if it was.
    fn begin(&mut self, stage: Stage, now: Instant) -> Vec<Do> {
        let mut todo: Vec<Do> = self.remember().into_iter().collect();
        todo.extend(self.unanswered());
        self.clear();
        if self.stage == Stage::Closed {
            self.opened = Some(now);
        }
        self.stage = stage;
        todo
    }

    fn clear(&mut self) {
        self.text.clear();
        self.last = None;
        self.over = false;
        self.paste_when_ready = false;
    }

    /// The first text of a card.
    fn fill(&mut self, text: String) -> Vec<Do> {
        self.guessing = is_blank(&text);
        self.text = text;
        self.guess_languages();
        self.ask()
    }

    fn guess_languages(&mut self) {
        let known = |code: String| {
            if self.knows(&code) {
                code
            } else {
                "en".to_string()
            }
        };
        let (from, to) = (self.guess)(&self.text);
        let (from, to) = (known(from), known(to));
        (self.from, self.to) = (from, to);
    }

    fn knows(&self, code: &str) -> bool {
        code == "en" || self.languages.iter().any(|l| l == code)
    }

    fn pick(&mut self, from: String, to: String) -> Vec<Do> {
        if self.stage != Stage::Text || !self.knows(&from) || !self.knows(&to) {
            return Vec::new();
        }
        self.guessing = false;
        if (&from, &to) == (&self.from, &self.to) {
            return Vec::new();
        }
        (self.from, self.to) = (from, to);
        self.ask()
    }

    /// Whatever was asked, its answer is late now; what it would have shown is gone.
    fn unanswered(&mut self) -> Vec<Do> {
        let asked = self.outcome == Outcome::Translating && self.due.is_none();
        self.number += 1;
        self.due = None;
        self.outcome = Outcome::None;
        self.pairs.clear();
        self.marked = None;
        if asked { vec![Do::Forget] } else { Vec::new() }
    }

    /// Asks for the translation of the text as it stands.
    fn ask(&mut self) -> Vec<Do> {
        let mut todo = self.unanswered();
        if is_blank(&self.text) {
            return todo;
        }
        if self.guessing {
            self.guess_languages();
        }
        self.outcome = Outcome::Translating;
        // The new question takes the place of the old one.
        todo.clear();
        todo.push(Do::Ask {
            number: self.number,
            ask: Ask {
                text: self.text.clone(),
                from: self.from.clone(),
                to: self.to.clone(),
            },
        });
        todo
    }

    fn paste_now(&mut self) -> Vec<Do> {
        let Some(whole) = self.last.as_ref().map(Done::whole) else {
            return Vec::new();
        };
        self.paste_when_ready = false;
        let mut todo: Vec<Do> = self.remember().into_iter().collect();
        self.stage = Stage::Pasting;
        self.pasting += 1;
        todo.push(Do::Paste {
            number: self.pasting,
            text: whole,
        });
        todo
    }

    fn fail(&mut self, why: Why) {
        self.paste_when_ready = false;
        self.outcome = Outcome::Failed(why);
    }

    /// Only a ready translation of the text as it stands, and once. Of a long text, what was translated.
    fn remember(&mut self) -> Option<Do> {
        let done = self.last.as_ref()?;
        if self.outcome != Outcome::Ready || std::mem::replace(&mut self.remembered, true) {
            return None;
        }
        let text = self.text.strip_suffix(&done.rest).unwrap_or(&self.text);
        Some(Do::Remember {
            from: self.from.clone(),
            to: self.to.clone(),
            text: text.to_string(),
            translation: done.text(),
        })
    }

    fn is_downloading(&self, languages: &[String]) -> bool {
        languages.iter().any(|l| self.downloads.contains_key(l))
    }
}

fn is_blank(text: &str) -> bool {
    text.chars().all(is_space)
}

/// Finds the sentences in the text the translator was given and in the plain text of the translation.
fn pairs(text: &str, lines: &[Line]) -> Vec<Pair> {
    // Lines were joined and words broken by a hyphen mended before translating: only the rest is compared.
    let kept = |c: &char| !is_space(*c) && !matches!(c, '-' | '\u{2010}' | '\u{2011}');
    let mut letters = String::new();
    // Where each byte of `letters` is in the text.
    let mut places = Vec::new();
    for (at, c) in text.char_indices().filter(|(_, c)| kept(c)) {
        letters.push(c);
        places.extend(at..at + c.len_utf8());
    }
    let mut from = 0;
    let mut find = |sentence: &str| {
        let sentence: String = sentence.chars().filter(kept).collect();
        let start = from
            + letters[from..]
                .find(&sentence)
                .filter(|_| !sentence.is_empty())?;
        from = start + sentence.len();
        Some(places[start]..places[from - 1] + 1)
    };
    let mut pairs = Vec::new();
    // As `plain_text` puts them together.
    let mut at = 0;
    for line in lines {
        at += line.prefix.len();
        for (i, (sentence, translation)) in line.pairs.iter().enumerate() {
            at += usize::from(i > 0);
            pairs.push(Pair {
                text: find(sentence),
                translation: at..at + translation.len(),
            });
            at += translation.len();
        }
        at += 1;
    }
    pairs
}

#[cfg(test)]
mod tests;
