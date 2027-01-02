//! What the person's typing teaches: a word fixed by hand, and a word of theirs in no list typed
//! right again and again. Only in a field that said it is no password, asked while the word is
//! being typed: later the keyboard may be in another field. Until it says so nothing is told, not
//! even a fingerprint.

use sha2::{Digest, Sha256};

use super::run::Typed;
use super::{Desk, Do, Field, Front, Learned, Told, Typist};
use crate::fix::core_of;
use crate::learnable;
use crate::table::is_letter;

/// A word typed right this many times is the person's.
const LEARN_AFTER: u32 = 3;
/// Keys erased are compared with a word typed again this long after.
const ERASED_MS: u64 = 10_000;
/// A field that has not answered by then would not say.
const FIELD_WAIT_MS: u64 = 300;

/// Programs whose typing teaches no words: terminals (a password typed at ssh or sudo is in a
/// field that says it is no password) and password managers. Fixing still works there.
const UNLEARNED: [&str; 35] = [
    "windowsterminal.exe",
    "conhost.exe",
    "openconsole.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wsl.exe",
    "mintty.exe",
    "putty.exe",
    "kitty.exe",
    "mobaxterm.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "tabby.exe",
    "conemu.exe",
    "conemu64.exe",
    "hyper.exe",
    "warp.exe",
    "termius.exe",
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
    "enpass.exe",
    "dashlane.exe",
    "proton pass.exe",
    // A Mac's.
    "terminal",
    "iterm2",
    "ghostty",
    "alacritty",
    "kitty",
    "wezterm-gui",
    "1password",
    "bitwarden",
    "keepassxc",
];

/// The keys erased by Backspace lately, in the order typed.
pub(super) struct Erased {
    keys: Vec<Typed>,
    at: u64,
}

/// Something to learn once the field is known to be no password.
pub(super) enum Lesson {
    ByHand(Learned),
    Right(Learned),
}

/// The last question about the field.
pub(super) struct Question {
    number: u32,
    since: u64,
    /// The run it was asked in: the answer is about no other.
    run: u64,
    open: bool,
}

impl Question {
    fn late(&self, at: u64) -> bool {
        at.saturating_sub(self.since) > FIELD_WAIT_MS
    }
}

#[cfg(test)]
impl Question {
    pub(super) fn number(&self) -> u32 {
        self.number
    }

    pub(super) fn since(&self) -> u64 {
        self.since
    }
}

fn only_letters(word: &str) -> bool {
    word.chars().all(is_letter)
}

impl Typist {
    /// Whether typing teaches anything here: only what fixing can use, so not without the lists.
    pub(super) fn learns(&self, front: &Front, desk: &impl Desk) -> bool {
        self.rules.learn
            && !self.lexicons.is_empty()
            && !self.left_out(front)
            && !self.quiet(desk)
            && !UNLEARNED.contains(&front.program.as_str())
    }

    // ------------------------------------------------------------ the field

    pub(super) fn ask_if_unknown(&mut self, at: u64) {
        if self.secret.is_none() {
            self.ask(at);
        }
    }

    /// Asks about the field, unless this run's question is still open.
    pub(super) fn ask(&mut self, at: u64) {
        let last = self.question.as_ref();
        if last.is_some_and(|q| q.open && q.run == self.run.id) {
            return;
        }
        let number = last.map_or(0, |q| q.number.wrapping_add(1));
        // What waited for an answer about the field before waits in vain.
        self.drop_lessons();
        self.question = Some(Question {
            number,
            since: at,
            run: self.run.id,
            open: true,
        });
        self.out.push(Do::AskField(number));
    }

    /// The answer to `AskField`. One about a field left since counts only for what was typed there.
    /// One too late tells no more than none, but a password is one whenever it is said.
    pub fn field(&mut self, ask: u32, answer: Field, at_ms: u64) -> Vec<Do> {
        let late = self.question.as_ref().is_some_and(|q| q.late(at_ms));
        let answer = if late && answer == Field::Plain {
            Field::Unknown
        } else {
            answer
        };
        self.answered(ask, answer, at_ms);
        self.take()
    }

    fn answered(&mut self, ask: u32, answer: Field, at: u64) {
        let Some(question) = self.question.as_mut().filter(|q| q.number == ask) else {
            return;
        };
        question.open = false;
        let run = question.run;
        if run == self.run.id {
            self.secret = Some(answer);
        }
        if answer == Field::Plain {
            for lesson in std::mem::take(&mut self.lessons) {
                self.learn(lesson);
            }
        } else {
            self.drop_lessons();
        }
        self.field_known(answer, run, at);
    }

    /// True when a field has just been given up on.
    pub(super) fn field_timed_out(&mut self, at: u64) -> bool {
        let late = |q: &&Question| q.open && q.late(at);
        let Some(number) = self.question.as_ref().filter(late).map(|q| q.number) else {
            return false;
        };
        self.answered(number, Field::Unknown, at);
        true
    }

    /// A fix by hand dropped is said, for the log; a word typed right is not: that is every word.
    fn drop_lessons(&mut self) {
        let by_hand = self.lessons.iter().any(|l| matches!(l, Lesson::ByHand(_)));
        self.lessons.clear();
        if by_hand {
            self.out.push(Do::Tell(Told::NotLearned));
        }
    }

    /// Learned now, or once the field answers; never when it was not asked while it was typed in.
    fn learn_here(&mut self, lesson: Lesson) {
        let open = self
            .question
            .as_ref()
            .is_some_and(|q| q.open && q.run == self.run.id);
        match self.secret {
            Some(Field::Plain) => self.learn(lesson),
            None if open => self.lessons.push(lesson),
            _ => {
                self.lessons.push(lesson);
                self.drop_lessons();
            }
        }
    }

    fn learn(&mut self, lesson: Lesson) {
        let word = match lesson {
            Lesson::ByHand(word) => return self.out.push(Do::Tell(Told::FixedByHand(word))),
            Lesson::Right(word) => word,
        };
        let hash = self.fingerprint(&word);
        let count = self.tally.get(&hash).map_or(1, |n| n.saturating_add(1));
        let word = (count >= LEARN_AFTER).then_some(word);
        if let Some(word) = &word {
            self.tally.remove(&hash);
            if let Some(lexicon) = self.lexicons.get_mut(&word.lang) {
                lexicon.add_own(&word.word);
            }
            self.own.push(word.clone());
        } else {
            self.tally.insert(hash.clone(), count);
        }
        self.out.push(Do::Tell(Told::Tally { hash, count, word }));
    }

    /// As the old Tyts kept it: half of a hash, salted.
    fn fingerprint(&self, word: &Learned) -> String {
        let hash = Sha256::digest(format!("{}\n{}\n{}", self.salt, word.lang, word.word));
        hash.iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    // ------------------------------------------------------------ words fixed by hand

    pub(super) fn erased_key(&mut self, key: Typed, at: u64) {
        match &mut self.erased {
            Some(e) if self.erasing && at.saturating_sub(e.at) < ERASED_MS => {
                e.keys.insert(0, key);
                e.at = at;
            }
            _ => {
                self.erased = Some(Erased {
                    keys: vec![key],
                    at,
                })
            }
        }
        self.erasing = true;
    }

    /// The word from `start` just ended, typed with the same keys as a word just erased but in
    /// another layout: fixed by hand.
    pub(super) fn learn_retyped(&mut self, start: usize, front: &Front, at: u64, desk: &impl Desk) {
        let Some(erased) = self.erased.take() else {
            return;
        };
        if at.saturating_sub(erased.at) > ERASED_MS || !self.learns(front, desk) {
            return;
        }
        let gone: Vec<_> = erased
            .keys
            .iter()
            .take_while(|k| !k.end)
            .map(|k| k.stroke)
            .collect();
        let word = self.run.strokes(start..self.run.len());
        let (Some(was), Some(now)) = (gone.first(), word.first()) else {
            return;
        };
        let (was, now) = (was.layout, now.layout);
        let same_keys = gone.len() == word.len()
            && gone
                .iter()
                .zip(&word)
                .all(|(a, b)| (a.vk, a.shift) == (b.vk, b.shift));
        if was == now || !same_keys || gone.iter().any(|s| s.layout != was) {
            return;
        }
        self.ask_if_unknown(at);
        self.learn_by_hand(&gone, was, now);
    }

    /// The fix key's conversion stands, as typing went on: each of its words was fixed by hand.
    pub(super) fn settle_cycling(&mut self) {
        let Some(c) = self.cycling.take() else { return };
        if c.to != c.from && c.teaches {
            for word in c.words {
                self.learn_by_hand(&self.run.strokes(word), c.from, c.to);
            }
        }
    }

    fn learn_by_hand(&mut self, strokes: &[crate::Stroke], from: u16, to: u16) {
        let (typed, there) = (self.reading(strokes, from), self.reading(strokes, to));
        let Some(word) = core_of(&typed.text).filter(|w| only_letters(w)) else {
            return;
        };
        if learnable(&typed, &there, &self.lexicons) {
            self.learn_here(Lesson::ByHand(Learned {
                word,
                lang: there.lang,
            }));
        } else {
            self.out.push(Do::Tell(Told::NotLearned));
        }
    }

    // ------------------------------------------------------------ the person's own words

    /// The word from `start` was left as typed: one of the person's when it is in no list and
    /// reads as no word elsewhere. It counts once typing goes on past it.
    pub(super) fn note_candidate(
        &mut self,
        start: usize,
        front: &Front,
        at: u64,
        desk: &impl Desk,
    ) {
        self.candidate = None;
        let strokes = self.run.strokes(start..self.run.len());
        let Some(first) = strokes.first() else { return };
        if !self.learns(front, desk) {
            return;
        }
        let typed = self.reading(&strokes, first.layout);
        let known = |lang: &str, word: &str| {
            self.lexicons
                .get(lang)
                .is_some_and(|l| l.rank(word).is_some())
        };
        let Some(word) = core_of(&typed.text) else {
            return;
        };
        if word.chars().nth(2).is_none()
            || !only_letters(&word)
            || !self.lexicons.contains_key(&typed.lang)
            || known(&typed.lang, &word)
            || self.keep.contains(&word)
            || self.always.contains_key(&word)
        {
            return;
        }
        let elsewhere = self
            .other_readings(&strokes, first.layout)
            .iter()
            .any(|r| core_of(&r.text).is_some_and(|c| known(&r.lang, &c)));
        if !elsewhere {
            self.candidate = Some(Learned {
                word,
                lang: typed.lang,
            });
            self.ask_if_unknown(at);
        }
    }

    pub(super) fn confirm_candidate(&mut self) {
        if let Some(word) = self.candidate.take() {
            self.learn_here(Lesson::Right(word));
        }
    }
}
