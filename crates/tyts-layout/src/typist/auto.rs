//! Words fixed as one types.

use super::hold::Fix;
use super::run::{Span, Typed};
use super::{Desk, Do, Front, Last, Press, Told, Typist};
use crate::fix::{core_of, letters_of};
use crate::{Reading, Slip, Stroke, case_slip, choose_fix, words_meant};

/// Words this long at most go along with the word fixed after them.
const SHORT: usize = 3;
/// On a pause a word looking this much like its language is left: it may yet become one.
const MAY_BECOME: f64 = 0.6;

/// The last word fixed by itself: the fix key right after takes it back.
pub(super) struct AutoFixed {
    /// With the short words before it and the key that ended it.
    span: Span,
    from: u16,
    word: String,
    /// The keys as typed, but for the one that ended the word.
    typed: Vec<Typed>,
    caps_off: bool,
}

/// The key that ends a word, and what it types; Enter and Tab type nothing.
pub(super) type Ending = (Stroke, Option<char>);

impl Typist {
    /// The word from `start` to the end of the run, typed in one layout: fixed into the layout
    /// that makes a word of it, with the short words before it that were meant there too, or set
    /// right when a capital slipped. Without an `ending` it stopped on a pause. True when fixed.
    pub(super) fn auto_fix(
        &mut self,
        start: usize,
        ending: Option<Ending>,
        front: &Front,
        at: u64,
        desk: &impl Desk,
    ) -> bool {
        if self.hold.behind() {
            return false;
        }
        let end = self.run.len();
        let word = self.run.strokes(start..end);
        let Some(own) = word.last().map(|s| s.layout) else {
            return false;
        };
        if word.iter().any(|s| s.layout != own) {
            return false;
        }
        // A stray capital is set right only in a word of the lists, in some layout: sRGB or iOS
        // typed with Caps Lock on are as meant.
        let slip = case_slip(&word, |s| self.is_letter_key(s)).filter(|slip| {
            let wanted = match slip.kind {
                Slip::TwoCapitals => self.rules.two_caps,
                Slip::CapsLock => self.rules.caps_lock,
            };
            let mut layouts = std::iter::once(&own).chain(&self.cycle);
            wanted && layouts.any(|&l| self.is_listed(&self.reading(&slip.strokes, l)))
        });
        let caps_off = slip.as_ref().is_some_and(|s| s.kind == Slip::CapsLock);
        let slipped = slip.is_some();
        let keys = slip.map_or(word, |s| s.strokes);
        let typed = self.reading(&keys, own);
        if self.rules.keep_caps && !slipped && in_capitals(&typed.text) {
            return false;
        }
        let core = core_of(&typed.text);
        let Some(to) = self.choose(&typed, &keys, core.as_deref(), ending.is_none(), slipped)
        else {
            return false;
        };
        // The window already types in the layout the word would go into: the keys were taken for
        // the layout the system still named after a switch, and the word on screen is right.
        if to != own && self.layout_now(front, at, desk) == Some(to) {
            self.run.stamp(start..end, to);
            return false;
        }
        let from = if to == own {
            start
        } else {
            self.start_with_short_words(start, own, to)
        };

        let mut before = self.run.keys[from..].to_vec();
        for (key, meant) in self.run.keys[start..].iter_mut().zip(&keys) {
            key.stroke = *meant;
        }
        self.run.stamp(from..end, to);
        let mut text = self.reading(&self.run.strokes(from..end), to).text;
        let word = core.unwrap_or_else(|| typed.text.to_lowercase());
        let typed = before.clone();
        if let Some((stroke, Some(c))) = ending {
            let there = self.reading(&[stroke], to).text;
            if there.is_empty() {
                text.push(c);
            } else {
                text.push_str(&there);
            }
            before.push(Typed { stroke, end: true });
            self.run.keys.push(Typed {
                stroke: Stroke {
                    layout: to,
                    ..stroke
                },
                end: true,
            });
        }
        let bare = matches!(ending, Some((_, None)));
        let span = from..self.run.len();
        self.auto_fixed = (!bare).then_some(AutoFixed {
            span,
            from: own,
            word,
            typed,
            caps_off,
        });
        self.cycling = None;
        self.last = Last::Typed;
        let fix = Fix {
            erase: end - from,
            text,
            key: ending.filter(|_| bare).map(|(stroke, _)| stroke.vk),
            to,
            window: front.window,
            turn_caps: caps_off,
            auto: true,
            plain: ending
                .map(|(stroke, c)| c.map_or(Press::Key(stroke.vk), |c| Press::Text(c.to_string()))),
            before: (from, before),
            run: self.run.id,
        };
        self.schedule(fix, at);
        true
    }

    /// The layout a word goes into; its own when only a stray capital is set right.
    fn choose(
        &self,
        typed: &Reading,
        keys: &[Stroke],
        core: Option<&str>,
        paused: bool,
        slipped: bool,
    ) -> Option<u16> {
        let others = self.other_readings(keys, typed.layout);
        let languages = &self.rules.languages;
        let choice = choose_fix(
            typed,
            &others,
            &self.lexicons,
            &self.keep,
            &self.always,
            languages,
        );
        let may_become = || {
            let looks = self
                .lexicons
                .get(&typed.lang)
                .zip(core)
                .map(|(l, c)| l.plausibility(c));
            looks.is_some_and(|looks| looks >= MAY_BECOME)
        };
        match choice {
            Some(choice) if !(paused && may_become()) => Some(choice.layout),
            _ => (slipped && self.is_listed(typed)).then_some(typed.layout),
        }
    }

    /// Where the fix begins: short words just before `start`, typed in `own` too and meant in
    /// `to`, go with the word ("z rfr" → "я как").
    fn start_with_short_words(&self, start: usize, own: u16, to: u16) -> usize {
        let words = self.run.typed_in(&self.run.words(), own);
        let along = words_meant(
            &self.pairs(&words, own, to),
            &self.lexicons,
            &self.keep,
            SHORT,
        );
        words
            .get(words.len().saturating_sub(along))
            .map_or(start, |w| w.start.min(start))
    }

    /// Each word as typed in `from` and as it reads in `to`.
    pub(super) fn pairs(&self, words: &[Span], from: u16, to: u16) -> Vec<(Reading, Reading)> {
        let pair = |word: &Span| {
            let strokes = self.run.strokes(word.clone());
            (self.reading(&strokes, from), self.reading(&strokes, to))
        };
        words.iter().map(pair).collect()
    }

    /// Whether a reading is a word of its language's list, not one the person taught: that may
    /// have capitals of its own.
    fn is_listed(&self, reading: &Reading) -> bool {
        let Some(core) = core_of(&reading.text) else {
            return false;
        };
        let lexicon = self.lexicons.get(&reading.lang);
        lexicon.is_some_and(|l| l.rank(&core).is_some() && !l.is_own(&core))
    }

    /// The fix key right after a word was fixed by itself: it goes back as typed, case and all,
    /// and is kept so from now on. False: there is no such word.
    pub(super) fn take_back(&mut self, at: u64) -> bool {
        let end = self.run.len();
        let Some(fixed) = self.auto_fixed.take().filter(|f| f.span.end == end) else {
            return false;
        };
        let start = fixed.span.start;
        let before = self.run.keys[start..].to_vec();
        for (key, typed) in self.run.keys[start..].iter_mut().zip(fixed.typed) {
            *key = typed;
        }
        self.run.stamp(start..end, fixed.from);
        self.out.push(Do::Tell(Told::Kept(fixed.word.clone())));
        self.always.remove(&fixed.word);
        self.keep.insert(fixed.word);
        self.own_switch = Some(fixed.from);
        let fix = Fix {
            erase: end - start,
            text: self.reading(&self.run.strokes(start..end), fixed.from).text,
            key: None,
            to: fixed.from,
            window: self.run.window,
            turn_caps: fixed.caps_off,
            auto: false,
            plain: None,
            before: (start, before),
            run: self.run.id,
        };
        self.schedule(fix, at);
        true
    }
}

fn in_capitals(text: &str) -> bool {
    letters_of(text) >= 2 && text == text.to_uppercase()
}
