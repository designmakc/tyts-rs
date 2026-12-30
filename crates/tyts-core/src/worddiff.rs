//! Two versions of a text compared word by word.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Same,
    /// Struck out.
    Del,
    /// Put in.
    Ins,
}

/// A run of the text. A change is a `Del`, an `Ins`, or a `Del` and then an `Ins`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub kind: Kind,
    pub text: String,
}

/// A word or a single sign, with the spaces before it.
#[derive(Clone, Copy)]
struct Token<'a> {
    space: &'a str,
    word: &'a str,
}

static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}\p{N}\p{M}'’]+|\S").expect("a pattern of our own"));

/// The tokens, and the spaces after the last.
fn tokens(text: &str) -> (Vec<Token<'_>>, &str) {
    let mut end = 0;
    let list = WORD
        .find_iter(text)
        .map(|m| {
            let space = &text[end..m.start()];
            end = m.end();
            Token {
                space,
                word: m.as_str(),
            }
        })
        .collect();
    (list, &text[end..])
}

/// Above this many pairs of words (16 MB) the middle of a text is one change.
const MOST_PAIRS: usize = 4_000_000;

/// The words kept, struck out and put in, in order: the longest run in common is kept.
fn compare<'a>(a: &[Token<'a>], b: &[Token<'a>]) -> Vec<(Kind, Token<'a>)> {
    let same = |(x, y): &(&Token, &Token)| x.word == y.word;
    let start = a.iter().zip(b).take_while(same).count();
    let (x, y) = (&a[start..], &b[start..]);
    let end = x.iter().rev().zip(y.iter().rev()).take_while(same).count();
    let (x, y) = (&x[..x.len() - end], &y[..y.len() - end]);

    let mut ops: Vec<_> = b[..start].iter().map(|t| (Kind::Same, *t)).collect();
    let (n, m) = (x.len(), y.len());
    let (mut i, mut j) = (0, 0);
    if n * m <= MOST_PAIRS {
        // common[i * w + j]: how many words x[i..] and y[j..] have in common.
        let w = m + 1;
        let mut common = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                common[i * w + j] = if x[i].word == y[j].word {
                    common[(i + 1) * w + j + 1] + 1
                } else {
                    common[(i + 1) * w + j].max(common[i * w + j + 1])
                };
            }
        }
        while i < n && j < m {
            if x[i].word == y[j].word {
                ops.push((Kind::Same, y[j]));
                i += 1;
                j += 1;
            } else if common[(i + 1) * w + j] >= common[i * w + j + 1] {
                ops.push((Kind::Del, x[i]));
                i += 1;
            } else {
                ops.push((Kind::Ins, y[j]));
                j += 1;
            }
        }
    }
    ops.extend(x[i..].iter().map(|t| (Kind::Del, *t)));
    ops.extend(y[j..].iter().map(|t| (Kind::Ins, *t)));
    ops.extend(b[b.len() - end..].iter().map(|t| (Kind::Same, *t)));
    ops
}

fn push(parts: &mut Vec<Part>, kind: Kind, text: &str) {
    match parts.last_mut() {
        _ if text.is_empty() => {}
        Some(last) if last.kind == kind => last.text.push_str(text),
        _ => parts.push(Part {
            kind,
            text: text.into(),
        }),
    }
}

/// The words of one kind joined; the space before the first belongs to the text around.
fn join(run: &[(Kind, Token)], kind: Kind) -> String {
    let mut text = String::new();
    for (_, t) in run.iter().filter(|(k, _)| *k == kind) {
        if !text.is_empty() {
            text.push_str(t.space);
        }
        text.push_str(t.word);
    }
    text
}

/// One text compared: in the new one's spaces, all a change strikes out before all it puts in.
fn diff_into(parts: &mut Vec<Part>, was: &str, now: &str) {
    let (a, _) = tokens(was);
    let (b, tail) = tokens(now);
    let ops = compare(&a, &b);
    for run in ops.chunk_by(|x, y| (x.0 == Kind::Same) == (y.0 == Kind::Same)) {
        if run[0].0 == Kind::Same {
            for (_, t) in run {
                push(parts, Kind::Same, t.space);
                push(parts, Kind::Same, t.word);
            }
            continue;
        }
        let first = run.iter().find(|op| op.0 == Kind::Ins).unwrap_or(&run[0]);
        push(parts, Kind::Same, first.1.space);
        push(parts, Kind::Del, &join(run, Kind::Del));
        push(parts, Kind::Ins, &join(run, Kind::Ins));
    }
    push(parts, Kind::Same, tail);
}

/// `was` against `now`, line by line when both have as many lines.
pub(crate) fn word_diff(was: &str, now: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    if was.split('\n').count() != now.split('\n').count() {
        diff_into(&mut parts, was, now);
        return parts;
    }
    for (i, (was, now)) in was.split('\n').zip(now.split('\n')).enumerate() {
        if i > 0 {
            push(&mut parts, Kind::Same, "\n");
        }
        diff_into(&mut parts, was, now);
    }
    parts
}

/// Each change: the words struck out and the words put in; either may be empty.
pub(crate) fn changes(parts: &[Part]) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut parts = parts.iter().peekable();
    while let Some(p) = parts.next() {
        match p.kind {
            Kind::Same => {}
            Kind::Ins => out.push(("", p.text.as_str())),
            Kind::Del => {
                let right = parts.next_if(|n| n.kind == Kind::Ins);
                out.push((p.text.as_str(), right.map_or("", |n| n.text.as_str())));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts as one line: ~~struck~~ and **put in**.
    fn marked(was: &str, now: &str) -> String {
        let parts = word_diff(was, now);
        let mark = |p: &Part| match p.kind {
            Kind::Same => p.text.clone(),
            Kind::Del => format!("~~{}~~", p.text),
            Kind::Ins => format!("**{}**", p.text),
        };
        parts.iter().map(mark).collect()
    }

    #[test]
    fn a_change_is_marked_struck_and_new_together() {
        for (was, now, marks) in [
            (
                "I want to learn English and can we made tutor option?",
                "I want to learn English, and can we make a tutor option?",
                "I want to learn English**,** and can we ~~made~~**make a** tutor option?",
            ),
            (
                "I dictate or tupe in English and you show my my mistake?",
                "I dictate or type in English and you show me my mistakes?",
                "I dictate or ~~tupe~~**type** in English and you show ~~my~~**me** my ~~mistake~~**mistakes**?",
            ),
            (
                "We discussed about the plan.",
                "We discussed the plan.",
                "We discussed ~~about~~ the plan.",
            ),
            (
                "Lets meet tomorow at 10.",
                "Let's meet tomorrow at 10.",
                "~~Lets~~**Let's** meet ~~tomorow~~**tomorrow** at 10.",
            ),
            ("Hello world", "Hello, world", "Hello**,** world"),
            (
                "He don't like it.\n\nShe can speaks.",
                "He doesn't like it.\n\nShe can speak.",
                "He ~~don't~~**doesn't** like it.\n\nShe can ~~speaks~~**speak**.",
            ),
            (
                "The deadline is in monday.",
                "The deadline is on Monday.",
                "The deadline is ~~in monday~~**on Monday**.",
            ),
            ("", "", ""),
            ("one\ntwo", "one two ", "one two "),
        ] {
            assert_eq!(marked(was, now), marks);
        }
    }

    #[test]
    fn a_text_without_mistakes_is_one_part() {
        let same = Part {
            kind: Kind::Same,
            text: "I agree with you.".into(),
        };
        assert_eq!(word_diff("I agree with you.", "I agree with you."), [same]);
    }

    #[test]
    fn what_was_struck_is_paired_with_what_came_in() {
        let parts = word_diff(
            "We discussed about the plan yesterday and can made it",
            "We discussed the plan yesterday, and can make it",
        );
        assert_eq!(
            changes(&parts),
            [("about", ""), ("", ","), ("made", "make")]
        );
    }

    #[test]
    fn two_long_texts_with_nothing_in_common_are_one_change() {
        let parts = word_diff(&"a ".repeat(2100), &"b ".repeat(2100));
        assert_eq!(changes(&parts).len(), 1);
    }
}
