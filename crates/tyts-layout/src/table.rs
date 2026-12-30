//! Which key types which character in a layout, and text read through another layout.

use std::collections::HashMap;

/// A key pressed: the key, Shift and Caps Lock, and the layout it typed in (its number among the keyboards).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub vk: u16,
    pub shift: bool,
    pub caps: bool,
    pub layout: u16,
}

/// What each key, with or without Shift, types in one layout, and back.
#[derive(Clone, Default)]
pub struct KeyTable {
    chars: HashMap<(u16, bool), char>,
    keys: HashMap<char, (u16, bool)>,
}

impl KeyTable {
    /// A character two keys type (a digit on the number pad) is typed back with the first.
    pub fn new(keys: impl IntoIterator<Item = ((u16, bool), char)>) -> KeyTable {
        let mut table = KeyTable::default();
        for (key, c) in keys {
            table.chars.insert(key, c);
            table.keys.entry(c).or_insert(key);
        }
        table
    }

    /// The character a key types; Caps Lock turns the case of letters.
    pub fn char_of(&self, vk: u16, shift: bool, caps: bool) -> Option<char> {
        let c = *self.chars.get(&(vk, shift))?;
        if !caps {
            return Some(c);
        }
        let lower = single(c.to_lowercase(), c);
        Some(if lower == c {
            single(c.to_uppercase(), c)
        } else {
            lower
        })
    }

    pub fn key_of(&self, c: char) -> Option<(u16, bool)> {
        self.keys.get(&c).copied()
    }
}

/// The other case of `c`, or `c` itself when that takes several characters ("ß").
fn single(mut cased: impl Iterator<Item = char>, c: char) -> char {
    match (cased.next(), cased.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// Whether `c` is a letter. The accents and vowel signs written over letters (Greek, Hebrew,
/// Arabic) are not, though `char::is_alphabetic` counts many of them.
pub(crate) fn is_letter(c: char) -> bool {
    c.is_alphabetic()
        && !matches!(c,
            '\u{0300}'..='\u{036F}'
            | '\u{0591}'..='\u{05C7}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}')
}

/// What the strokes type in `table`; a key that types nothing there stays as it typed in its own
/// layout, found by `own`.
pub fn type_in<'a>(
    strokes: &[Stroke],
    table: &KeyTable,
    own: impl Fn(u16) -> Option<&'a KeyTable>,
) -> String {
    strokes
        .iter()
        .filter_map(|s| {
            table
                .char_of(s.vk, s.shift, s.caps)
                .or_else(|| own(s.layout)?.char_of(s.vk, s.shift, s.caps))
        })
        .collect()
}

/// The layout a text was typed in: the one whose keys type most of its letters; the first on a
/// tie. A text of signs alone goes by its signs ("&&&&" is English's), the layout in front (`now`)
/// winning a tie ("????" is English's and Russian's).
pub fn source_layout<'a>(
    text: &str,
    layouts: impl IntoIterator<Item = (u16, &'a KeyTable)>,
    now: Option<u16>,
) -> Option<u16> {
    let signs = !text.chars().any(is_letter);
    let counted = |c: &char| {
        if signs {
            !c.is_whitespace()
        } else {
            is_letter(*c)
        }
    };
    let mut best: Option<(u16, usize)> = None;
    for (id, table) in layouts {
        let count = text
            .chars()
            .filter(counted)
            .filter(|&c| table.key_of(c).is_some())
            .count();
        if best.is_none_or(|(_, most)| count > most || (signs && count == most && now == Some(id)))
        {
            best = Some((id, count));
        }
    }
    best.filter(|&(_, count)| count > 0).map(|(id, _)| id)
}

/// A text typed in layout `from` as it reads when the same keys are pressed in `to`.
pub fn convert_text(text: &str, from: &KeyTable, to: &KeyTable) -> String {
    text.chars()
        .map(|c| {
            from.key_of(c)
                .and_then(|(vk, shift)| to.char_of(vk, shift, false))
                .unwrap_or(c)
        })
        .collect()
}

/// The layout after `id` in the cycle, round; the first one when `id` is not in it.
pub fn next_layout(cycle: &[u16], id: Option<u16>) -> Option<u16> {
    let next = place(cycle, id).map_or(0, |i| i + 1);
    cycle.get(next).or(cycle.first()).copied()
}

/// The layouts after `id` round the cycle, `id` itself left out; the whole cycle when `id` is not in it.
pub fn layouts_after(cycle: &[u16], id: Option<u16>) -> Vec<u16> {
    match place(cycle, id) {
        Some(i) => [&cycle[i + 1..], &cycle[..i]].concat(),
        None => cycle.to_vec(),
    }
}

fn place(cycle: &[u16], id: Option<u16>) -> Option<usize> {
    cycle.iter().position(|&c| Some(c) == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{EN, RU, TABLES, UK, strokes, table};

    fn typed_in(text: &str, lang: u16, there: u16) -> String {
        type_in(&strokes(text, lang), table(there), |l| {
            TABLES.get(usize::from(l))
        })
    }

    fn source(text: &str, now: Option<u16>) -> Option<u16> {
        source_layout(text, [(EN, table(EN)), (RU, table(RU))], now)
    }

    fn convert(text: &str, from: u16, to: u16) -> String {
        convert_text(text, table(from), table(to))
    }

    #[test]
    fn the_same_keys_read_in_each_layout() {
        assert_eq!(typed_in("ghbdtn", EN, RU), "привет");
        assert_eq!(typed_in("ghbdtn", EN, UK), "привет");
        assert_eq!(typed_in("s]'", EN, RU), "ыъэ");
        assert_eq!(typed_in("s]'", EN, UK), "іїє");
        assert_eq!(typed_in("Ghbdtn?", EN, RU), "Привет,");
    }

    #[test]
    fn a_selected_text_is_converted_key_by_key() {
        assert_eq!(convert("Ghbdtn? vbh!", EN, RU), "Привет, мир!");
        assert_eq!(convert("руддщ цщкдв", RU, EN), "hello world");
        assert_eq!(source("ghbdtn", None), Some(EN));
        assert_eq!(source("руддщ", None), Some(RU));
    }

    #[test]
    fn a_text_of_signs_goes_by_its_signs_and_the_layout_in_front_wins_a_tie() {
        assert_eq!(source("&&&&", Some(RU)), Some(EN));
        assert_eq!(source("????", Some(RU)), Some(RU));
        assert_eq!(source("????", None), Some(EN));
        assert_eq!(source("привет?", Some(EN)), Some(RU));
        assert_eq!(convert("&&&&", EN, RU), "????");
        assert_eq!(convert("????", RU, EN), "&&&&");
    }

    #[test]
    fn the_layouts_after_one_go_round_the_cycle_itself_left_out() {
        assert_eq!(layouts_after(&[EN, RU, UK], Some(RU)), [UK, EN]);
        assert_eq!(layouts_after(&[EN, RU, UK], Some(EN)), [RU, UK]);
        assert_eq!(layouts_after(&[EN, RU], None), [EN, RU]);
        assert_eq!(layouts_after(&[EN, RU], Some(UK)), [EN, RU]);
    }

    #[test]
    fn the_next_layout_goes_round() {
        assert_eq!(next_layout(&[EN, RU], Some(EN)), Some(RU));
        assert_eq!(next_layout(&[EN, RU], Some(RU)), Some(EN));
        assert_eq!(next_layout(&[EN, RU], Some(UK)), Some(EN));
        assert_eq!(next_layout(&[], Some(EN)), None);
    }

    #[test]
    fn caps_lock_turns_letters_and_leaves_signs() {
        let ru = table(RU);
        assert_eq!(ru.char_of(0x47, false, false), Some('п'));
        assert_eq!(ru.char_of(0x47, false, true), Some('П'));
        assert_eq!(ru.char_of(0x47, true, true), Some('п'));
        assert_eq!(ru.char_of(0xbf, true, true), Some(','));
        assert_eq!(ru.char_of(0x70, false, true), None);
        let german = KeyTable::new([((1, false), 'ß')]);
        assert_eq!(german.char_of(1, false, true), Some('ß'));
    }

    #[test]
    fn a_character_of_two_keys_is_typed_back_with_the_first() {
        let digits = KeyTable::new([((0x31, false), '1'), ((0x61, false), '1')]);
        assert_eq!(digits.key_of('1'), Some((0x31, false)));
        assert_eq!(digits.char_of(0x61, false, false), Some('1'));
    }

    #[test]
    fn a_key_empty_in_the_other_layout_stays_as_it_typed() {
        let half = KeyTable::new([((0x47, false), 'п')]);
        let en = table(EN);
        assert_eq!(type_in(&strokes("gh", EN), &half, |_| Some(en)), "пh");
        assert_eq!(type_in(&strokes("gh", EN), &half, |_| None), "п");
        assert_eq!(convert_text("gh", en, &half), "пh");
    }

    #[test]
    fn a_text_no_layout_types_has_no_source() {
        assert_eq!(source("مرحبا", Some(EN)), None);
        assert_eq!(source("  ", Some(EN)), None);
        assert_eq!(source("", None), None);
    }

    #[test]
    fn accents_and_vowel_signs_are_no_letters() {
        for c in ['a', 'я', 'ї', 'ς', 'ש', 'ك', 'ა', 'ʼ'] {
            assert!(is_letter(c), "{c}");
        }
        for c in [
            '\u{5b8}', '\u{64e}', '\u{301}', '\u{345}', '\u{670}', '\'', '-', '1',
        ] {
            assert!(!is_letter(c), "{}", c.escape_unicode());
        }
    }
}
