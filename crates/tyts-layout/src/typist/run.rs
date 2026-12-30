//! The keys typed since the last click, move or shortcut.

use std::ops::Range;

use crate::Stroke;

/// Enough for a few sentences.
const MOST: usize = 500;

#[derive(Clone, Copy)]
pub(super) struct Typed {
    pub stroke: Stroke,
    /// It ended a word: a space, a sign.
    pub end: bool,
}

/// Where a word is among the keys.
pub(super) type Span = Range<usize>;

#[derive(Default)]
pub(super) struct Run {
    /// A new one with every new run.
    pub id: u64,
    pub window: u64,
    pub keys: Vec<Typed>,
    /// Where the person switched the layout: the fix key never reaches back over it.
    pub boundary: usize,
}

impl Run {
    pub fn clear(&mut self) {
        self.id += 1;
        self.keys.clear();
        self.boundary = 0;
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn push(&mut self, key: Typed) {
        self.keys.push(key);
        let extra = self.len().saturating_sub(MOST);
        self.keys.drain(..extra);
        self.boundary = self.boundary.saturating_sub(extra);
    }

    pub fn strokes(&self, span: Span) -> Vec<Stroke> {
        self.keys[span].iter().map(|k| k.stroke).collect()
    }

    /// The first key of the word being typed.
    pub fn word_start(&self) -> usize {
        self.keys.iter().rposition(|k| k.end).map_or(0, |i| i + 1)
    }

    /// The words since the boundary.
    pub fn words(&self) -> Vec<Span> {
        let mut words: Vec<Span> = Vec::new();
        for (i, key) in self.keys.iter().enumerate().skip(self.boundary) {
            match words.last_mut() {
                _ if key.end => {}
                Some(word) if word.end == i => word.end = i + 1,
                _ => words.push(i..i + 1),
            }
        }
        words
    }

    /// The last of `words`, as many as were typed in `layout` with nothing else between.
    pub fn typed_in(&self, words: &[Span], layout: u16) -> Vec<Span> {
        let other = |w: &Span| {
            self.keys[w.clone()]
                .iter()
                .any(|k| k.stroke.layout != layout)
        };
        let from = words.iter().rposition(other).map_or(0, |i| i + 1);
        words[from..].to_vec()
    }

    /// The keys of `span` are of `layout` from now on.
    pub fn stamp(&mut self, span: Span, layout: u16) {
        for key in &mut self.keys[span] {
            key.stroke.layout = layout;
        }
    }
}
