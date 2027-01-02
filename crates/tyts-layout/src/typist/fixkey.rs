//! The fix key.

use super::hold::Fix;
use super::run::Span;
use super::{Desk, Do, Keyboard, Last, Typist};
use crate::table::is_letter;
use crate::{best_layout, convert_text, layouts_after, next_layout, source_layout, words_meant};

/// A conversion of the selection not done by then is taken as lost.
const CONVERT_MS: u64 = 5000;
/// Presses kept while a conversion runs: each one more layout round the cycle.
const AGAIN_MOST: u32 = 4;

/// The fix key's last conversion of typed keys: pressed again, it goes on to the next layout;
/// typing on, its words are learned.
pub(super) struct Cycling {
    span: Span,
    pub from: u16,
    pub to: u16,
    pub words: Vec<Span>,
    /// Whether the person's typing teaches anything here.
    pub teaches: bool,
}

/// The selection is being converted.
pub(super) struct Converting {
    since: u64,
    /// Presses made meanwhile.
    again: u32,
}

impl Typist {
    /// The fix key was pressed. The words at the end of what was typed that read as words in
    /// another layout are typed again in the layout that makes the best word of the last (pressed
    /// again, in the next round the cycle), never reaching back over a word right as typed, a word
    /// with digits or a switch of the person's; signs alone at the end ("&&&&" → "????"); or the
    /// selection is to be converted; or the last fix by itself is taken back.
    pub fn fix(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do> {
        if !self.quiet(desk) && !self.hold.waits() && !self.hold.behind() {
            self.fix_key(at_ms, desk);
        }
        self.take()
    }

    fn fix_key(&mut self, at: u64, desk: &impl Desk) {
        if let Some(c) = &mut self.converting
            && at.saturating_sub(c.since) < CONVERT_MS
        {
            c.again = (c.again + 1).min(AGAIN_MOST);
            return;
        }
        self.converting = None;
        if self.take_back(at) {
            return;
        }
        if self.last == Last::Selected {
            return self.convert_selected(0, at, desk);
        }
        let front = desk.front();
        if self.last != Last::Typed || front.window != self.run.window {
            return;
        }
        self.candidate = None;
        let end = self.run.len();
        let again = self.cycling.take().filter(|c| c.span.end == end);
        let next = again.and_then(|c| {
            let to = next_layout(&self.cycle, Some(c.to))?;
            Some(Cycling { to, ..c })
        });
        let Some(mut cycling) = next.or_else(|| self.signs()).or_else(|| self.last_words()) else {
            return;
        };
        cycling.teaches = self.learns(&front, desk);
        if cycling.teaches && !cycling.words.is_empty() {
            self.ask_if_unknown(at);
        }
        let (start, to) = (cycling.span.start, cycling.to);
        let before = self.run.keys[start..].to_vec();
        let text = self.reading(&self.run.strokes(start..end), to).text;
        self.run.stamp(start..end, to);
        self.cycling = Some(cycling);
        self.own_switch = Some(to);
        let fix = Fix {
            erase: end - start,
            text,
            key: None,
            to,
            window: self.run.window,
            turn_caps: false,
            auto: false,
            plain: None,
            before: (start, before),
            run: self.run.id,
        };
        self.schedule(fix, at);
    }

    /// The last word, and those before it meant in the same layout.
    fn last_words(&self) -> Option<Cycling> {
        let words = self.run.words();
        let last = words.last()?.clone();
        let strokes = self.run.strokes(last);
        let from = strokes.last()?.layout;
        let others = self.other_readings(&strokes, from);
        let typed = self.reading(&strokes, from);
        let to = best_layout(&typed, &others, &self.lexicons, &self.rules.languages)
            .map(|r| r.layout)
            .or_else(|| next_layout(&self.cycle, Some(from)))?;
        let mut words = self.run.typed_in(&words, from);
        // Asked for, so a kept word goes too.
        let pairs = self.pairs(&words, from, to);
        let along = words_meant(&pairs, &self.lexicons, &Default::default(), usize::MAX);
        words.drain(..words.len() - along);
        let span = words.first()?.start..self.run.len();
        Some(Cycling {
            span,
            from,
            to,
            words,
            teaches: false,
        })
    }

    /// Signs at the end of what was typed with no word touching them ("&&&&", "hello &&&&", spaces
    /// after them too), and the first layout round the cycle that reads them otherwise. `None` when
    /// a word touches them ("ghbdtn&" goes as a word) or every layout reads them alike ("!!!!").
    fn signs(&self) -> Option<Cycling> {
        let keys = &self.run.keys[self.run.boundary..];
        let is_space = |s| {
            self.reading(&[s], s.layout)
                .text
                .contains(char::is_whitespace)
        };
        let end = keys.iter().rposition(|k| !is_space(k.stroke))? + 1;
        let start = keys[..end]
            .iter()
            .rposition(|k| !k.end || is_space(k.stroke))
            .map_or(0, |i| i + 1);
        if start == end || (start > 0 && !keys[start - 1].end) {
            return None;
        }
        let from = keys[end - 1].stroke.layout;
        let span = self.run.boundary + start..self.run.len();
        let strokes = self.run.strokes(span.clone());
        let typed = self.reading(&strokes, from).text;
        let to = layouts_after(&self.cycle, Some(from))
            .into_iter()
            .find(|&l| self.reading(&strokes, l).text != typed)?;
        Some(Cycling {
            span,
            from,
            to,
            words: Vec::new(),
            teaches: false,
        })
    }

    fn convert_selected(&mut self, again: u32, at: u64, desk: &impl Desk) {
        self.last = Last::Other;
        self.converting = Some(Converting { since: at, again });
        let now = self.layout_now(&desk.front(), at, desk);
        self.out.push(Do::ConvertSelection {
            cycle: self.cycle.clone(),
            now,
        });
    }

    /// The conversion is over. `to`: the layout the text went into, for the window to go on in;
    /// `selected`: it is selected again, so the fix key goes on with it, a press made meanwhile at
    /// once.
    pub fn converted(
        &mut self,
        to: Option<u16>,
        selected: bool,
        at_ms: u64,
        desk: &impl Desk,
    ) -> Vec<Do> {
        let again = self.converting.take().map_or(0, |c| c.again);
        if let Some(to) = to {
            self.own_switch = Some(to);
            self.switch_window(desk.front().window, to, at_ms);
        }
        if selected {
            self.last = Last::Selected;
            if again > 0 {
                self.convert_selected(again - 1, at_ms, desk);
            }
        }
        self.take()
    }
}

/// The selection's text as the same keys type it in the next layout of the cycle, and that layout;
/// signs alone go into the first that reads them otherwise. `now`: the layout in front. `None`:
/// no other layout reads it.
pub fn convert_selection(
    text: &str,
    keyboards: &[Keyboard],
    cycle: &[u16],
    now: Option<u16>,
) -> Option<(String, u16)> {
    let table = |l: u16| keyboards.get(usize::from(l)).map(|k| &k.table);
    let layouts = cycle.iter().filter_map(|&l| Some((l, table(l)?)));
    let from = source_layout(text, layouts, now)?;
    let convert = |to: u16| Some(convert_text(text, table(from)?, table(to)?));
    if text.contains(is_letter) {
        let to = next_layout(cycle, Some(from)).filter(|&to| to != from)?;
        return Some((convert(to)?, to));
    }
    let others = layouts_after(cycle, Some(from)).into_iter();
    others
        .filter_map(|to| Some((convert(to)?, to)))
        .find(|(converted, _)| converted != text)
}
