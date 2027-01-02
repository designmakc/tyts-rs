//! Translation: how a selection, a piece of the screen or a typed text becomes a card or a text in
//! place. What happens comes in, what to do comes out: no system in it.

mod hands;
#[cfg(test)]
mod tests;

pub use hands::Hands;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::ops::Range;
use std::time::Instant;

use tyts_core::DownloadError;
use tyts_translate::{Ask, Card, Do, Done, NotRead, Place, Side, Stage, Told};

use crate::dictation::Trouble;

/// What a key of Tyts's is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// The selection, in a card.
    Translate,
    /// The selection, replaced.
    InPlace,
    /// A piece of the screen.
    Screen,
    /// An empty card.
    Type,
}

/// What the program does after a call, in this order.
#[derive(PartialEq)]
pub enum Does {
    /// To the translator; `told` hears.
    Ask(Place, u64, Ask),
    Forget(Place),
    /// Take the selection of the program in front; `selected` hears.
    Select(u64),
    /// Put this where that key was pressed: over the selection, or at the cursor; `replaced` hears.
    Replace {
        turn: u64,
        to: Option<u64>,
        text: String,
    },
    /// Let the person select a piece of the screen; `snipped` or `not_snipped` hears, then `read`.
    Snip(u64),
    /// Neither the selection nor the reading goes on.
    StopSnip,
    /// One language; `downloading` and `downloaded` hear.
    Download(String),
    StopDownload,
    /// Among the recent translations.
    Keep {
        from: String,
        to: String,
        text: String,
        translation: String,
    },
    /// Into the card's field.
    Fill(String),
    /// The card, with the keyboard and its text.
    Show,
    /// The card's window goes, and the keyboard to where that key was pressed. None: to the program
    /// before the card.
    Hide(Option<u64>),
    Say(Trouble),
}

// What the person translates is never printed.
impl fmt::Debug for Does {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |text: &str| text.chars().count();
        match self {
            Does::Ask(place, number, ask) => write!(f, "Ask({place:?}, {number}, {ask:?})"),
            Does::Forget(place) => write!(f, "Forget({place:?})"),
            Does::Select(turn) => write!(f, "Select({turn})"),
            Does::Replace { turn, to, text } => {
                write!(f, "Replace({turn}, {to:?}, {} characters)", count(text))
            }
            Does::Snip(turn) => write!(f, "Snip({turn})"),
            Does::StopSnip => write!(f, "StopSnip"),
            Does::Download(language) => write!(f, "Download({language})"),
            Does::StopDownload => write!(f, "StopDownload"),
            Does::Keep { from, to, text, .. } => {
                write!(f, "Keep({from}-{to}, {} characters)", count(text))
            }
            Does::Fill(text) => write!(f, "Fill({} characters)", count(text)),
            Does::Show => write!(f, "Show"),
            Does::Hide(to) => write!(f, "Hide({to:?})"),
            Does::Say(why) => write!(f, "Say({why:?})"),
        }
    }
}

/// What became of a text that was to go into a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Put {
    There,
    /// The window or the selection is not the same any more: nothing was pasted.
    Moved,
    /// The program did not take it, or the system did not let it be pasted.
    NotTaken,
}

/// What the last key began, until the card has it.
enum Job {
    /// The selection is on its way.
    Select { in_place: bool },
    /// The translation in place of this is on its way.
    Translate(Ask),
    /// It is being put there.
    Replace(Ask, Done),
    /// The same of the card's paste of this number.
    Paste(u64),
    /// The person selects a piece of the screen.
    Snip,
    /// It is being read, for the card's question of this number.
    Read(u64),
}

type Guess = Box<dyn Fn(&str) -> (String, String)>;

pub struct Translating {
    pub card: Card,
    guess: Guess,
    /// Of the last job. What comes with another number is late.
    turn: u64,
    job: Option<Job>,
    /// The piece of the screen is being read for so long that the person is told why.
    pub slow: bool,
    /// Paused while a text was being put in its place: nothing opens after it.
    stopped: bool,
    /// The key whose place the card's translation goes to.
    to: Option<u64>,
    /// Nothing is selected there: the text goes to the cursor.
    pub at_cursor: bool,
    /// Why the last text is not in its program, until something is done.
    pub refused: Option<Put>,
    /// The first is being downloaded, the rest wait for it.
    queue: VecDeque<String>,
    /// How many bytes of the first are here.
    got: u64,
    /// What came of the last download of a language.
    pub failed: BTreeMap<String, DownloadError>,
}

impl Translating {
    pub fn busy_for_update(&self) -> bool {
        self.job.is_some() || !self.queue.is_empty()
    }

    /// `guess`: the language of a text and the one to translate it into, as the card's.
    pub fn new(card: Card, guess: impl Fn(&str) -> (String, String) + 'static) -> Translating {
        Translating {
            card,
            guess: Box::new(guess),
            turn: 0,
            job: None,
            slow: false,
            stopped: false,
            to: None,
            at_cursor: false,
            refused: None,
            queue: VecDeque::new(),
            got: 0,
            failed: BTreeMap::new(),
        }
    }

    /// `known`: Tyts knows the window in front, and an empty card can paste there.
    pub fn pressed(&mut self, want: Want, known: bool, now: Instant) -> Vec<Does> {
        match self.job {
            // It is over in a moment, and nothing may come between.
            Some(Job::Replace(..) | Job::Paste(_)) => return vec![],
            Some(Job::Snip) if want == Want::Screen => return vec![],
            _ => {}
        }
        let mut does = self.drop_job();
        if self.card.stage() == Stage::Reading {
            // Nothing comes into it any more, and it would be in the way.
            does.extend(self.with_card(Card::close));
        }
        match want {
            Want::Translate | Want::InPlace => {
                let in_place = want == Want::InPlace;
                self.job = Some(Job::Select { in_place });
                does.push(Does::Select(self.turn));
            }
            Want::Screen => {
                self.job = Some(Job::Snip);
                does.push(Does::Snip(self.turn));
            }
            Want::Type => {
                let to = known.then_some(self.turn);
                does.extend(self.open(String::new(), to, now));
            }
        }
        does
    }

    /// What was selected where the key was pressed. `known`: a text can be put over it.
    pub fn selected(
        &mut self,
        turn: u64,
        text: Option<String>,
        known: bool,
        now: Instant,
    ) -> Vec<Does> {
        let Some(&Job::Select { in_place }) = self.job_of(turn) else {
            return vec![];
        };
        self.job = None;
        let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
            return vec![Does::Say(Trouble::NothingSelected)];
        };
        if !in_place || !known {
            return self.open(text, known.then_some(turn), now);
        }
        let (from, to) = (self.guess)(&text);
        let ask = Ask { text, from, to };
        self.job = Some(Job::Translate(ask.clone()));
        vec![Does::Ask(Place::InPlace, turn, ask)]
    }

    /// The person had gone to another window before the selection was taken.
    pub fn moved(&mut self, turn: u64) -> Vec<Does> {
        if !matches!(self.job_of(turn), Some(Job::Select { .. })) {
            return vec![];
        }
        self.job = None;
        vec![Does::Say(Trouble::Moved)]
    }

    /// The translator's answer.
    pub fn told(&mut self, place: Place, number: u64, told: Told, now: Instant) -> Vec<Does> {
        if place == Place::Card {
            let does = self.card.told(number, told);
            return self.carry(does);
        }
        let ask = match self.job_of(number) {
            Some(Job::Translate(ask)) => ask.clone(),
            _ => return vec![],
        };
        let Told::Done(done) = told else {
            // The card asks once more, and says what is missing.
            self.job = None;
            return self.open(ask.text, Some(number), now);
        };
        let text = done.whole();
        self.job = Some(Job::Replace(ask, done));
        vec![Does::Replace {
            turn: number,
            to: Some(number),
            text,
        }]
    }

    pub fn replaced(&mut self, turn: u64, put: Put, now: Instant) -> Vec<Does> {
        if turn != self.turn {
            return vec![];
        }
        let stopped = std::mem::take(&mut self.stopped);
        match self.job.take() {
            Some(Job::Paste(number)) => {
                let does = self.card.pasted(number, put == Put::There);
                let mut does = self.carry(does);
                // It is hidden already.
                does.retain(|d| !matches!(d, Does::Hide(_)));
                if put != Put::There {
                    // After a pause too: what the person wrote is nowhere else.
                    self.refuse(put);
                    does.push(Does::Show);
                }
                does
            }
            Some(Job::Replace(ask, done)) if put == Put::There => {
                let Ask { text, from, to } = ask;
                vec![Does::Keep {
                    from,
                    to,
                    text,
                    translation: done.text(),
                }]
            }
            Some(Job::Replace(..)) if stopped => vec![],
            Some(Job::Replace(ask, done)) => {
                let does = self.open(ask.text.clone(), Some(turn), now);
                let does = self.answered(does, &ask, done);
                self.refuse(put);
                does
            }
            other => {
                self.job = other;
                vec![]
            }
        }
    }

    /// The card says so, and stays when the person goes to look at that program.
    fn refuse(&mut self, put: Put) {
        self.refused = Some(put);
        if !self.card.pinned() {
            self.card.pin();
        }
    }

    /// The card asks for a translation that is here already.
    fn answered(&mut self, does: Vec<Does>, known: &Ask, done: Done) -> Vec<Does> {
        let mut done = Some(done);
        let mut left = Vec::new();
        for what in does {
            match what {
                Does::Ask(Place::Card, number, ask) if ask == *known => {
                    if let Some(done) = done.take() {
                        let todo = self.card.told(number, Told::Done(done));
                        left.extend(self.carry(todo));
                    }
                }
                what => left.push(what),
            }
        }
        left
    }

    /// The person has selected a piece of the screen: the card is no longer in the way.
    pub fn snipped(&mut self, turn: u64, now: Instant) -> Vec<Does> {
        if !matches!(self.job_of(turn), Some(Job::Snip)) {
            return vec![];
        }
        self.refused = None;
        self.to = None;
        self.slow = false;
        let (number, does) = self.card.open_screen(now);
        self.job = Some(Job::Read(number));
        let mut does = self.carry(does);
        does.push(Does::Show);
        does
    }

    /// The reading takes long.
    pub fn is_slow(&mut self, turn: u64) {
        self.slow |= matches!(self.job_of(turn), Some(Job::Read(_)));
    }

    /// The person changed their mind.
    pub fn not_snipped(&mut self, turn: u64) {
        if matches!(self.job_of(turn), Some(Job::Snip)) {
            self.job = None;
        }
    }

    /// The text of the piece. It may come without `snipped`, when there was none to read.
    pub fn read(&mut self, turn: u64, words: Result<String, NotRead>, now: Instant) -> Vec<Does> {
        let mut does = self.snipped(turn, now);
        let Some(&Job::Read(number)) = self.job_of(turn) else {
            return does;
        };
        self.job = None;
        let todo = self.card.read(number, words);
        if self.card.stage() == Stage::Text {
            does.push(Does::Fill(self.card.text().to_owned()));
        }
        does.extend(self.carry(todo));
        does
    }

    /// What the person does in the card.
    pub fn with_card(&mut self, work: impl FnOnce(&mut Card) -> Vec<Do>) -> Vec<Does> {
        self.refused = None;
        let does = work(&mut self.card);
        self.carry(does)
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Does> {
        let does = self.card.tick(now);
        self.carry(does)
    }

    /// The person wants a language's models.
    pub fn download(&mut self, language: &str) -> Vec<Does> {
        if self.queue.iter().any(|l| l == language) {
            return vec![];
        }
        self.failed.remove(language);
        self.queue.push_back(language.to_owned());
        self.card.downloading(language, 0);
        if self.queue.len() > 1 {
            return vec![];
        }
        self.got = 0;
        vec![Does::Download(language.to_owned())]
    }

    /// The bytes that are here of a language being downloaded, or waiting for that.
    pub fn progress(&self, language: &str) -> Option<u64> {
        match self.queue.iter().position(|l| l == language)? {
            0 => Some(self.got),
            _ => Some(0),
        }
    }

    pub fn downloading(&mut self, language: &str, got: u64) {
        self.got = got;
        self.card.downloading(language, got);
    }

    pub fn downloaded(&mut self, language: &str, how: Result<(), DownloadError>) -> Vec<Does> {
        self.queue.retain(|l| l != language);
        if let Err(why) = how
            && why != DownloadError::Cancelled
        {
            self.failed.insert(language.to_owned(), why);
        }
        let does = self.card.downloaded(language, how);
        let mut does = self.carry(does);
        self.got = 0;
        does.extend(self.queue.front().cloned().map(Does::Download));
        does
    }

    pub fn stop_download(&mut self, language: &str) -> Vec<Does> {
        match self.queue.iter().position(|l| l == language) {
            None => vec![],
            Some(0) => vec![Does::StopDownload],
            Some(waits) => {
                self.queue.remove(waits);
                let does = self
                    .card
                    .downloaded(language, Err(DownloadError::Cancelled));
                self.carry(does)
            }
        }
    }

    /// A pause, or the end of Tyts: the card closes, and no answer changes anything any more. A text
    /// on its way into its place still gets there, and one from the card that does not comes back.
    pub fn stop(&mut self) -> Vec<Does> {
        let mut does = match self.job {
            Some(Job::Replace(..) | Job::Paste(_)) => {
                self.stopped = true;
                vec![]
            }
            _ => self.drop_job(),
        };
        if !matches!(self.job, Some(Job::Paste(_))) {
            does.extend(self.with_card(Card::close));
        }
        does
    }

    /// Another window has the keyboard.
    pub fn left(&mut self, now: Instant) -> Vec<Does> {
        let does = self.card.focus_lost(now);
        self.carry(does)
    }

    /// The other half, and what is marked there.
    pub fn other_side(&self, side: Side) -> (Side, Option<Range<usize>>) {
        let marked = self.card.marked();
        match side {
            Side::Text => (Side::Translation, marked.map(|p| p.translation.clone())),
            Side::Translation => (Side::Text, marked.and_then(|p| p.text.clone())),
        }
    }

    /// Of the last key.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// Whether a text may still go to where the key of this turn was pressed.
    pub fn needs(&self, turn: u64) -> bool {
        let card = self.card.stage() != Stage::Closed && self.to == Some(turn);
        card || self.job_of(turn).is_some()
    }

    /// There is no text at work.
    pub fn is_idle(&self) -> bool {
        self.job.is_none() && self.card.stage() == Stage::Closed
    }

    fn job_of(&self, turn: u64) -> Option<&Job> {
        self.job.as_ref().filter(|_| self.turn == turn)
    }

    /// Whatever the last key began is over, and the next has a number of its own.
    fn drop_job(&mut self) -> Vec<Does> {
        self.turn += 1;
        match self.job.take() {
            Some(Job::Translate(_)) => vec![Does::Forget(Place::InPlace)],
            Some(Job::Snip | Job::Read(_)) => vec![Does::StopSnip],
            _ => vec![],
        }
    }

    /// `to`: the key whose place the translation may go to.
    fn open(&mut self, text: String, to: Option<u64>, now: Instant) -> Vec<Does> {
        self.refused = None;
        self.to = to;
        self.at_cursor = text.is_empty();
        let does = self.card.open(text.clone(), to.is_some(), now);
        let mut does = self.carry(does);
        does.extend([Does::Show, Does::Fill(text)]);
        does
    }

    fn carry(&mut self, todo: Vec<Do>) -> Vec<Does> {
        let mut does = Vec::new();
        for what in todo {
            match what {
                Do::Ask { number, ask } => does.push(Does::Ask(Place::Card, number, ask)),
                Do::Forget => does.push(Does::Forget(Place::Card)),
                Do::Fill(text) => does.push(Does::Fill(text)),
                Do::Paste { number, text } => {
                    does.extend(self.drop_job());
                    self.job = Some(Job::Paste(number));
                    let (turn, to) = (self.turn, self.to);
                    does.extend([Does::Hide(to), Does::Replace { turn, to, text }]);
                }
                Do::Download(languages) => {
                    for language in languages {
                        does.extend(self.download(&language));
                    }
                }
                Do::Remember {
                    from,
                    to,
                    text,
                    translation,
                } => does.push(Does::Keep {
                    from,
                    to,
                    text,
                    translation,
                }),
                Do::Hide => does.push(Does::Hide(None)),
            }
        }
        if matches!(self.job, Some(Job::Read(_))) && self.card.stage() != Stage::Reading {
            // The person did not wait for it.
            does.extend(self.drop_job());
        }
        does
    }
}
