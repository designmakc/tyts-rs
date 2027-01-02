//! What dictation learned from the person's own fixes of its phrases.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::worddiff::{changes, word_diff};
use crate::words::{lower, squeeze};

/// What the recognizer wrote, and what the person wants instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    pub heard: String,
    pub right: String,
}

/// What a fixed phrase teaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Pair(Correction),
    /// No word was replaced by another.
    Nothing,
    /// Two changes, or one that is too long.
    TooBig,
    /// So short a word would be changed in every phrase.
    TooShort,
}

pub(crate) const MOST_CORRECTIONS: usize = 500;
const MOST_WORDS: usize = 5;
const FEWEST_LETTERS: usize = 4;
/// Characters on each side.
const SIDE: usize = 80;

/// The phrase as it was against the person's fix of it.
pub fn find_correction(was: &str, now: &str) -> Found {
    let parts = word_diff(was, now);
    let has_word = |s: &str| s.contains(char::is_alphanumeric);
    let mut changed = changes(&parts)
        .into_iter()
        .filter(|(wrong, right)| has_word(wrong) || has_word(right));
    let Some((wrong, right)) = changed.next() else {
        return Found::Nothing;
    };
    if changed.next().is_some() {
        return Found::TooBig;
    }
    let bare = |s: &str| squeeze(s.trim_matches(|c: char| !c.is_alphanumeric()));
    let (heard, right) = (bare(wrong), bare(right));
    // A word only added or only taken out was not misheard.
    if heard.is_empty() || right.is_empty() {
        return Found::Nothing;
    }
    let big = |s: &str| s.split(' ').count() > MOST_WORDS || !fits(s);
    if big(&heard) || big(&right) {
        return Found::TooBig;
    }
    if heard.chars().filter(|c| c.is_alphanumeric()).count() < FEWEST_LETTERS {
        return Found::TooShort;
    }
    Found::Pair(Correction { heard, right })
}

/// Adds `c` as the newest, in place of one with the same left side; the oldest leave a full list.
pub fn add_correction(list: &mut Vec<Correction>, c: Correction) {
    list.push(c);
    *list = tidy(std::mem::take(list));
}

/// The pairs of a settings file, without what is not one.
pub(crate) fn correction_list(items: Vec<Value>) -> Vec<Correction> {
    tidy(
        items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
    )
}

/// The same left side once, the later one kept; the newest `MOST_CORRECTIONS`.
fn tidy(list: Vec<Correction>) -> Vec<Correction> {
    let mut seen = HashSet::new();
    let mut kept: Vec<Correction> = list
        .into_iter()
        .rev()
        .map(|c| Correction {
            heard: squeeze(&c.heard),
            right: squeeze(&c.right),
        })
        .filter(|c| !c.heard.is_empty() && !c.right.is_empty() && c.heard != c.right)
        // Not cut short: half of a correction is a wrong one.
        .filter(|c| fits(&c.heard) && fits(&c.right))
        .filter(|c| seen.insert(lower(&c.heard)))
        .take(MOST_CORRECTIONS)
        .collect();
    kept.reverse();
    kept
}

fn fits(side: &str) -> bool {
    side.chars().count() <= SIDE
}

/// What tells one left side from another.
pub(crate) fn heard_key(c: &Correction) -> String {
    lower(&squeeze(&c.heard))
}

/// Every pair put right in `text`: whole words, in any case, in one pass, so that a fix is never fixed again.
pub fn apply_corrections(text: &str, list: &[Correction]) -> String {
    // The longest first, so that "visual studio" wins over "visual"; of two alike, the later.
    let mut pairs: Vec<(String, &str)> = list
        .iter()
        .rev()
        .map(|c| (heard_key(c), c.right.as_str()))
        .filter(|(heard, _)| !heard.is_empty())
        .collect();
    pairs.sort_by_key(|(heard, _)| std::cmp::Reverse(heard.chars().count()));

    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut in_word = false;
    while let Some(c) = rest.chars().next() {
        let found = (!in_word)
            .then(|| pairs.iter().find_map(|(h, r)| Some((starts(rest, h)?, *r))))
            .flatten();
        let end = match found {
            Some((end, right)) => {
                out.push_str(&in_case_of(&rest[..end], right));
                end
            }
            None => {
                out.push(c);
                c.len_utf8()
            }
        };
        in_word = rest[..end].ends_with(char::is_alphanumeric);
        rest = &rest[end..];
    }
    out
}

/// Where `heard` ends when `text` starts with it as whole words; a space in it is any run of them.
fn starts(text: &str, heard: &str) -> Option<usize> {
    let mut rest = text;
    let mut want = heard.chars().peekable();
    while let Some(w) = want.peek() {
        if *w == ' ' {
            let after = rest.trim_start();
            if after.len() == rest.len() {
                return None;
            }
            rest = after;
            want.next();
            continue;
        }
        let c = rest.chars().next()?;
        if !c.to_lowercase().all(|l| want.next() == Some(l)) {
            return None;
        }
        rest = &rest[c.len_utf8()..];
    }
    (!rest.starts_with(char::is_alphanumeric)).then(|| text.len() - rest.len())
}

/// `right` as written when it has capitals of its own, a name; else in the case of what it replaces.
fn in_case_of(found: &str, right: &str) -> String {
    let small = lower(found);
    if right != lower(right) || found == small {
        return right.into();
    }
    if found.chars().count() > 1 && found == found.to_uppercase() {
        return right.to_uppercase();
    }
    let mut letters = right.chars();
    match letters.next() {
        Some(first) if found.starts_with(char::is_uppercase) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => right.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pair(heard: &str, right: &str) -> Correction {
        Correction {
            heard: heard.into(),
            right: right.into(),
        }
    }

    #[test]
    fn a_few_words_changed_are_a_correction() {
        for (was, now, heard, right) in [
            (
                "Открой тицц, пожалуйста.",
                "Открой Tyts, пожалуйста.",
                "тицц",
                "Tyts",
            ),
            (
                "we use visual studio code",
                "we use VS code",
                "visual studio",
                "VS",
            ),
            (
                "send it to peshinsky",
                "send it to Peshynskyi",
                "peshinsky",
                "Peshynskyi",
            ),
        ] {
            assert_eq!(find_correction(was, now), Found::Pair(pair(heard, right)));
        }
    }

    #[test]
    fn signs_or_a_word_added_teach_nothing() {
        assert_eq!(
            find_correction("hello world", "hello world."),
            Found::Nothing
        );
        assert_eq!(
            find_correction("hello world", "hello big world"),
            Found::Nothing
        );
        assert_eq!(
            find_correction("hello big world", "hello world"),
            Found::Nothing
        );
        assert_eq!(find_correction("same", "same"), Found::Nothing);
    }

    #[test]
    fn a_rewrite_is_too_big() {
        for (was, now) in [
            ("one two three four five six", "a b c d e f"),
            (
                "the tyts app and the titts app",
                "the Tyts app and the Tyts app",
            ),
            ("open word", &format!("open {}", "x".repeat(81))),
        ] {
            assert_eq!(find_correction(was, now), Found::TooBig);
        }
    }

    #[test]
    fn a_short_word_is_refused() {
        assert_eq!(
            find_correction("I saw the cat", "I saw the dog"),
            Found::TooShort
        );
    }

    fn list() -> Vec<Correction> {
        vec![
            pair("тицц", "Tyts"),
            pair("джейсон", "JSON"),
            pair("visual studio", "vs code"),
            pair("tehh", "the"),
        ]
    }

    #[test]
    fn whole_words_are_put_right_in_any_case() {
        for (said, written) in [
            ("Тицц и тиццы, ТИЦЦ", "Tyts и тиццы, Tyts"),
            ("open Visual   Studio now", "open Vs code now"),
            ("TEHH end, Tehh start, tehh", "THE end, The start, the"),
            ("тицц тицц\nтицц", "Tyts Tyts\nTyts"),
            ("атицц тицц2 (тицц)", "атицц тицц2 (Tyts)"),
        ] {
            assert_eq!(apply_corrections(said, &list()), written);
        }
    }

    #[test]
    fn a_fix_is_never_fixed_again() {
        let chain = [pair("aaaa", "bbbb"), pair("bbbb", "cccc")];
        assert_eq!(apply_corrections("aaaa bbbb", &chain), "bbbb cccc");
        assert_eq!(apply_corrections("тицц", &[]), "тицц");
    }

    #[test]
    fn the_longest_wins_and_signs_are_only_signs() {
        let list = [
            pair("visual", "Visuals"),
            pair("visual studio", "VS"),
            pair("a.c*", "ok"),
        ];
        assert_eq!(
            apply_corrections("visual studio, visual", &list),
            "VS, Visuals"
        );
        assert_eq!(apply_corrections("abcc a.c*", &list), "abcc ok");
    }

    #[test]
    fn a_left_side_comes_once_and_the_oldest_leave() {
        let mut list = vec![pair("Тицц", "Tits"), pair("other", "Other")];
        add_correction(&mut list, pair("тицц", "Tyts"));
        assert_eq!(list, [pair("other", "Other"), pair("тицц", "Tyts")]);

        let mut many = Vec::new();
        for i in 0..MOST_CORRECTIONS + 3 {
            add_correction(&mut many, pair(&format!("word{i}"), &format!("w{i}")));
        }
        assert_eq!(many.len(), MOST_CORRECTIONS);
        assert_eq!(many[0].heard, "word3");
        let raw = (0..MOST_CORRECTIONS + 3)
            .map(|i| json!({"heard": format!("word{i}"), "right": "w"}))
            .collect();
        let kept = correction_list(raw);
        assert_eq!(
            (kept.len(), kept[0].heard.as_str()),
            (MOST_CORRECTIONS, "word3")
        );
    }

    #[test]
    fn only_pairs_of_words_are_kept() {
        let raw = vec![
            json!({"heard": " тицц ", "right": "Tyts"}),
            json!({"heard": "x"}),
            json!("nope"),
            json!(null),
            json!({"heard": "same", "right": "same"}),
            json!({"heard": "", "right": "x"}),
            json!({"heard": "long", "right": "x".repeat(81)}),
        ];
        assert_eq!(correction_list(raw), [pair("тицц", "Tyts")]);
    }

    #[test]
    fn a_full_list_and_a_long_phrase_take_no_time() {
        let list: Vec<_> = (0..MOST_CORRECTIONS)
            .map(|i| {
                pair(
                    &format!("слово номер {i} из очень длинного списка исправлений"),
                    "x",
                )
            })
            .collect();
        let text = "слово номер ".repeat(1000);
        assert_eq!(apply_corrections(&text, &list), text);
    }
}
