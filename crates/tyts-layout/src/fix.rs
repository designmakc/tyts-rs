//! The choice of a layout. The keys pressed are kept, not the letters, so a word can be read in
//! every layout ("ghbdtn" in the Russian one is "привет"). A word is fixed by itself only when it
//! is no word as typed and a frequent word in another layout (or a learned one), short words
//! before it going along when they were meant there; the fix key turns the words at the end that
//! were meant in another layout into the one that makes the best word of the last.

use std::collections::{HashMap, HashSet};

use crate::table::is_letter;
use crate::{Lexicon, Stroke};

/// A piece of text as one layout reads the keys; `lang` is the language whose words it is checked
/// against. No `Debug`: this is what the person types.
#[derive(Clone)]
pub struct Reading {
    pub layout: u16,
    pub lang: String,
    pub text: String,
}

/// A word that is no word of the lists but looks like one ranks after all of them.
const LOOKS_LIKE_A_WORD: u32 = 1_000_000;

/// How common a word of keys that are signs as typed must be there to go along: б, ж, э, є do;
/// х, ъ, ю, ё, ї alone are no words.
const SIGN_WORD: u32 = 1000;

/// The word in a typed piece, in lower case, without the punctuation around it; `None` when
/// punctuation is left inside (other than an apostrophe or a hyphen), so it is no word.
pub(crate) fn core_of(text: &str) -> Option<String> {
    let core = text
        .trim_matches(|c| !is_letter(c))
        .replace(['’', 'ʼ', '`'], "'")
        .to_lowercase();
    let word = !core.is_empty() && core.chars().all(|c| is_letter(c) || c == '\'' || c == '-');
    word.then_some(core)
}

/// The reading to fix a just-typed word into, if it is clearly typed in the wrong layout: not a
/// word as typed (nor a kept one), and a word, or at least a word-shaped run of letters, in
/// another layout.
///
/// - A piece with digits, an @ or a link is left alone.
/// - So is one with a capital inside (iPhone), unless another layout makes a word the person
///   taught of it ("ыКПИ" → "sRGB"), and one of two capitals (NB, KB: an abbreviation).
/// - A word as typed is fixed only when keys that are signs in its layout are letters of a much
///   commoner word in another (";t" → "же"; "it." stays).
/// - A word the person fixed by hand often enough (`always`: the word as typed → the language it
///   goes into) is fixed whatever it is, if it is still `learnable`.
/// - The same word in two languages goes into the layout of the one first in `prefer` (the
///   person's languages, their own first).
pub fn choose_fix<'a>(
    typed: &Reading,
    others: &'a [Reading],
    lexicons: &HashMap<String, Lexicon>,
    keep: &HashSet<String>,
    always: &HashMap<String, String>,
    prefer: &[String],
) -> Option<&'a Reading> {
    let text = &typed.text;
    if has_digit_or_address(text) || starts_as_link(text) {
        return None;
    }
    let lower = text.to_lowercase();
    if capital_inside(text) {
        if keep.contains(&lower) {
            return None;
        }
        return others.iter().find(|o| {
            lexicons
                .get(&o.lang)
                .is_some_and(|l| core_of(&o.text).is_some_and(|c| l.is_own(&c)))
        });
    }
    let own = lexicons.get(&typed.lang)?;
    let core = core_of(text);
    let word = core.as_ref().unwrap_or(&lower);
    if keep.contains(word) || keep.contains(&lower) {
        return None;
    }
    let learned = always.get(word).and_then(|lang| {
        others
            .iter()
            .find(|o| o.lang == *lang && core_of(&o.text).is_some())
    });
    if let Some(there) = learned.filter(|there| learnable(typed, there, lexicons)) {
        return Some(there);
    }
    if two_capitals(text) {
        return None;
    }
    if core.as_ref().is_some_and(|c| own.rank(c).is_some()) {
        let letters = letters_of(text);
        let fits: Vec<&Reading> = others
            .iter()
            .filter(|o| {
                letters_of(&o.text) > letters
                    && meant_there(typed, o, lexicons, &HashSet::new())
                    && trusted_reading(o, lexicons)
            })
            .collect();
        return fits.first().map(|first| own_first(first, &fits, prefer));
    }
    best_reading(
        others,
        lexicons,
        core.map_or(0.0, |c| own.plausibility(&c)),
        prefer,
    )
}

fn has_digit_or_address(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_digit() || c == '@') || text.contains("://")
}

fn starts_as_link(text: &str) -> bool {
    text.get(..4)
        .is_some_and(|start| start.eq_ignore_ascii_case("www."))
}

/// A small letter with a capital right after it.
fn capital_inside(text: &str) -> bool {
    text.chars()
        .zip(text.chars().skip(1))
        .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

/// Whether the letters of a piece are two, both capitals.
fn two_capitals(text: &str) -> bool {
    letters_of(text) == 2
        && text
            .chars()
            .filter(|&c| is_letter(c))
            .all(char::is_uppercase)
}

pub(crate) fn letters_of(text: &str) -> usize {
    text.chars().filter(|&c| is_letter(c)).count()
}

/// How common a reading's word is in its language; `None` when it is no word there.
fn rank_of(
    reading: &Reading,
    core: Option<&str>,
    lexicons: &HashMap<String, Lexicon>,
) -> Option<u32> {
    lexicons.get(&reading.lang)?.rank(core?)
}

/// Whether a fixed word is common enough for its length: a short one must be, to be trusted.
fn trusted(word: &str, rank: u32) -> bool {
    match word.chars().count() {
        0..=2 => rank < 3000,
        3 => rank < 20_000,
        _ => true,
    }
}

fn trusted_reading(reading: &Reading, lexicons: &HashMap<String, Lexicon>) -> bool {
    let Some(word) = core_of(&reading.text) else {
        return false;
    };
    word.chars().nth(1).is_some()
        && rank_of(reading, Some(&word), lexicons).is_some_and(|rank| trusted(&word, rank))
}

/// The rank a word as typed must at least have, by its length, for a word in another layout to win
/// over it: a commoner one stays.
fn rare_from(word: &str) -> u32 {
    match word.chars().count() {
        0 => 0,
        1 => 500,
        2 => 1000,
        _ => 2000,
    }
}

/// Of the readings that make the same text as `chosen` (Russian and Ukrainian share most short
/// words, and either list holds some of the other's), the one in the layout of the language first
/// in `prefer`; `chosen` when none is.
fn own_first<'a>(chosen: &'a Reading, readings: &[&'a Reading], prefer: &[String]) -> &'a Reading {
    let place = |r: &Reading| {
        prefer
            .iter()
            .position(|l| *l == r.lang)
            .unwrap_or(prefer.len())
    };
    let mut first = chosen;
    for r in readings.iter().filter(|r| r.text == chosen.text) {
        if place(r) < place(first) {
            first = r;
        }
    }
    first
}

/// The reading most likely meant: a known word ranks by how common it is (lower is better); an
/// unknown one only when it looks like its language and the typed piece, by `typed_looks` (its
/// plausibility), does not. The same word in two languages goes by `own_first`.
fn best_reading<'a>(
    others: &'a [Reading],
    lexicons: &HashMap<String, Lexicon>,
    typed_looks: f64,
    prefer: &[String],
) -> Option<&'a Reading> {
    let mut words = Vec::new();
    let mut best: Option<(&Reading, u32)> = None;
    for other in others {
        let (Some(lexicon), Some(word)) = (lexicons.get(&other.lang), core_of(&other.text)) else {
            continue;
        };
        let length = word.chars().count();
        if length < 2 {
            continue;
        }
        let score = match lexicon.rank(&word) {
            Some(rank) if trusted(&word, rank) => rank,
            None if length >= 5 && typed_looks < 0.6 && lexicon.plausibility(&word) == 1.0 => {
                LOOKS_LIKE_A_WORD
            }
            _ => continue,
        };
        words.push(other);
        if best.is_none_or(|(_, least)| score < least) {
            best = Some((other, score));
        }
    }
    best.map(|(reading, _)| own_first(reading, &words, prefer))
}

/// Whether a fix by hand may be learned, and a learned one used: never one that turns a word of
/// its own list into no word ("привет" → "ghbdtn": the fix key pressed on a word typed right, or a
/// fix erased and typed again), nor one that turns a common word into another ("и" → "b", "вы" →
/// "ds"). Without both word lists there is nothing to judge by, and it may.
pub fn learnable(typed: &Reading, there: &Reading, lexicons: &HashMap<String, Lexicon>) -> bool {
    let core = core_of(&typed.text);
    let (Some(core), true) = (core, lexicons.contains_key(&there.lang)) else {
        return true;
    };
    let Some(rank) = rank_of(typed, Some(&core), lexicons) else {
        return true;
    };
    let wanted = core_of(&there.text);
    rank_of(there, wanted.as_deref(), lexicons).is_some() && rank >= rare_from(&core)
}

/// Whether a piece typed in one layout was meant in another: it reads as a word there, and as
/// typed it is none, or a much rarer one ("vs" → "мы", "z" → "я"). A word common as typed stays
/// ("в Telegram", "it."). A kept word is never meant elsewhere.
pub fn meant_there(
    typed: &Reading,
    there: &Reading,
    lexicons: &HashMap<String, Lexicon>,
    keep: &HashSet<String>,
) -> bool {
    if has_digit_or_address(&typed.text) || typed.layout == there.layout {
        return false;
    }
    let wanted = core_of(&there.text);
    let Some(there_rank) = rank_of(there, wanted.as_deref(), lexicons) else {
        return false;
    };
    let Some(core) = core_of(&typed.text) else {
        return true;
    };
    if keep.contains(&core) {
        return false;
    }
    rank_of(typed, Some(&core), lexicons)
        .is_none_or(|rank| rank >= rare_from(&core) && rank >= there_rank.saturating_mul(10))
}

/// How many of the last words go with the last one (the fix key's whole piece, or short words
/// typed just before a word fixed by itself): walking back from it, each while it was meant in the
/// layout the last goes into and is no longer than `most`. The last always goes. A piece of signs
/// ("," typed for "б") is as long as its word there and goes only when that word is a common one.
/// `words`: each word as typed and as read there, in order.
pub fn words_meant(
    words: &[(Reading, Reading)],
    lexicons: &HashMap<String, Lexicon>,
    keep: &HashSet<String>,
    most: usize,
) -> usize {
    let Some((_, before)) = words.split_last() else {
        return 0;
    };
    let along = before.iter().rev().take_while(|(typed, there)| {
        let core = core_of(&typed.text);
        let common_there =
            |word: &str| rank_of(there, Some(word), lexicons).is_some_and(|rank| rank < SIGN_WORD);
        let word = match core {
            Some(core) => core,
            None => match core_of(&there.text).filter(|word| common_there(word)) {
                Some(word) => word,
                None => return false,
            },
        };
        word.chars().count() <= most && meant_there(typed, there, lexicons, keep)
    });
    1 + along.count()
}

/// The layout the fix key should turn the last word into: the best reading in another layout with
/// a word list, as `choose_fix` judges one, but without its caution. The person asked, so digits,
/// an @, a capital inside or a kept word do not stop it. `None` when no reading is a word (the key
/// then takes the next layout of the cycle).
pub fn best_layout<'a>(
    typed: &Reading,
    others: &'a [Reading],
    lexicons: &HashMap<String, Lexicon>,
    prefer: &[String],
) -> Option<&'a Reading> {
    // A layout without a word list cannot say the typed piece looks right, so it counts as not.
    let looks = lexicons
        .get(&typed.lang)
        .zip(core_of(&typed.text))
        .map_or(0.0, |(own, core)| own.plausibility(&core));
    best_reading(others, lexicons, looks, prefer)
}

/// A stray capital.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slip {
    /// Two capitals at the start: "ПРивет".
    TwoCapitals,
    /// Caps Lock left on, with Shift held for the first letter: "пРИВЕТ". Caps Lock then goes off.
    CapsLock,
}

/// A word's keys typed with a stray capital, and the keys as meant.
pub struct CaseSlip {
    pub kind: Slip,
    pub strokes: Vec<Stroke>,
}

/// A stray capital in a word, if there is one: two capitals from four letters, Caps Lock from
/// three. `letter` says which keys type a letter.
pub fn case_slip(strokes: &[Stroke], letter: impl Fn(&Stroke) -> bool) -> Option<CaseSlip> {
    let [first, second, rest @ ..] = strokes else {
        return None;
    };
    if rest.is_empty() || !strokes.iter().all(letter) {
        return None;
    }
    let small_rest = rest.iter().all(|s| !s.shift);
    let mut meant = strokes.to_vec();
    if strokes.iter().all(|s| s.caps) && first.shift && !second.shift && small_rest {
        for s in &mut meant {
            s.caps = false;
        }
        return Some(CaseSlip {
            kind: Slip::CapsLock,
            strokes: meant,
        });
    }
    let no_caps = strokes.iter().all(|s| !s.caps);
    if rest.len() >= 2 && no_caps && first.shift && second.shift && small_rest {
        meant[1].shift = false;
        return Some(CaseSlip {
            kind: Slip::TwoCapitals,
            strokes: meant,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{EN, LEXICONS, RU, TABLES, UK, lang, strokes, table};
    use crate::{convert_text, type_in};

    const ALL: &[u16] = &[EN, RU, UK];
    const EN_RU: &[u16] = &[EN, RU];

    fn read(strokes: &[Stroke], layout: u16) -> Reading {
        let text = type_in(strokes, table(layout), |l| TABLES.get(usize::from(l)));
        Reading {
            layout,
            lang: lang(layout).to_owned(),
            text,
        }
    }

    /// How the keys typed as `text` in `from` read in each layout of `cycle`.
    fn readings(text: &str, from: u16, cycle: &[u16]) -> (Reading, Vec<Reading>) {
        let s = strokes(text, from);
        let others = cycle
            .iter()
            .filter(|&&l| l != from)
            .map(|&l| read(&s, l))
            .collect();
        (read(&s, from), others)
    }

    fn set(words: &[&str]) -> HashSet<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn langs(prefer: &[u16]) -> Vec<String> {
        prefer.iter().map(|&l| lang(l).to_owned()).collect()
    }

    fn fix_keeping(text: &str, from: u16, cycle: &[u16], keep: &[&str]) -> Option<String> {
        let (typed, others) = readings(text, from, cycle);
        choose_fix(&typed, &others, &LEXICONS, &set(keep), &HashMap::new(), &[])
            .map(|r| r.text.clone())
    }

    fn fix(text: &str, from: u16, cycle: &[u16]) -> Option<String> {
        fix_keeping(text, from, cycle, &[])
    }

    /// The fix of a word when the person taught that it goes into `to`.
    fn fix_learned(text: &str, from: u16, to: u16) -> Option<String> {
        let (typed, others) = readings(text, from, EN_RU);
        let always = HashMap::from([(text.to_owned(), lang(to).to_owned())]);
        choose_fix(&typed, &others, &LEXICONS, &HashSet::new(), &always, &[])
            .map(|r| r.text.clone())
    }

    fn may_learn(text: &str, from: u16) -> bool {
        let (typed, others) = readings(text, from, EN_RU);
        learnable(&typed, &others[0], &LEXICONS)
    }

    /// The layout the fix key turns the keys typed as `text` in `from` into, judged by the words.
    fn best(text: &str, from: u16, cycle: &[u16]) -> Option<u16> {
        let (typed, others) = readings(text, from, cycle);
        best_layout(&typed, &others, &LEXICONS, &[]).map(|r| r.layout)
    }

    fn pair(text: &str, from: u16, to: u16) -> (Reading, Reading) {
        let (typed, mut others) = readings(text, from, &[to]);
        (typed, others.remove(0))
    }

    /// How many of the words typed in `from` go into `to` with the last.
    fn goes(from: u16, to: u16, words: &[&str]) -> usize {
        let words: Vec<_> = words.iter().map(|w| pair(w, from, to)).collect();
        words_meant(&words, &LEXICONS, &HashSet::new(), 3)
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    // ------------------------------------------------------------ fixing as one types

    #[test]
    fn a_word_typed_in_the_wrong_layout_is_fixed() {
        for (typed, from, fixed) in [
            ("ghbdtn", EN, "привет"),
            ("руддщ", RU, "hello"),
            ("yf", EN, "на"),
            ("cjj,otybt", EN, "сообщение"),
            ("Ghbdtn?", EN, "Привет,"),
            ("ghbdtnbr", EN, "приветик"),
        ] {
            assert_eq!(fix(typed, from, EN_RU), some(fixed));
        }
    }

    #[test]
    fn russian_or_ukrainian_by_the_words() {
        assert_eq!(fix("lzre.", EN, ALL), some("дякую"));
        assert_eq!(fix("ghbdsn", EN, ALL), some("привіт"));
        assert_eq!(fix("pltcm", EN, ALL), some("здесь"));
    }

    #[test]
    fn words_right_as_typed_are_left_alone() {
        for w in ["hello", "world", "to", "ok", "usb", "don't"] {
            assert_eq!(fix(w, EN, EN_RU), None, "{w}");
        }
        for w in ["привет", "на", "мир"] {
            assert_eq!(fix(w, RU, EN_RU), None, "{w}");
        }
    }

    #[test]
    fn keys_that_are_signs_here_and_letters_there() {
        assert_eq!(fix(";t", EN, EN_RU), some("же"));
        assert_eq!(fix(",s", EN, EN_RU), some("бы"));
        for w in ["it.", "to`", ",the", "f'"] {
            assert_eq!(fix(w, EN, EN_RU), None, "{w}");
        }
    }

    #[test]
    fn a_word_learned_to_fix_always_goes_into_its_language() {
        assert_eq!(fix("vs", EN, EN_RU), None);
        assert_eq!(fix_learned("vs", EN, RU), some("мы"));
    }

    #[test]
    fn a_learned_fix_that_makes_no_word_of_a_word_is_not_used_nor_learned() {
        assert_eq!(fix_learned("привет", RU, EN), None);
        assert!(!may_learn("привет", RU));
        // No word as typed, a word or no word there: the person's to teach.
        assert!(may_learn("ghbdtn", EN));
        assert!(may_learn("kryf", EN));
        // A word into a word: "f" → "а".
        assert!(may_learn("f", EN));
        assert_eq!(fix_learned("f", EN, RU), some("а"));
    }

    #[test]
    fn a_common_word_is_neither_learned_nor_changed_by_a_learned_fix() {
        for w in ["и", "вы", "п"] {
            assert_eq!(
                (may_learn(w, RU), fix_learned(w, RU, EN)),
                (false, None),
                "{w}"
            );
        }
        for (w, fixed) in [("ns", "ты"), ("z", "я"), ("b", "и"), ("lf", "да")] {
            assert_eq!(
                (may_learn(w, EN), fix_learned(w, EN, RU)),
                (true, some(fixed)),
                "{w}"
            );
        }
        for (w, fixed) in [("ф", "a"), ("пшерги", "github"), ("мзы", "vps")] {
            assert_eq!(
                (may_learn(w, RU), fix_learned(w, RU, EN)),
                (true, some(fixed)),
                "{w}"
            );
        }
    }

    #[test]
    fn camel_case_digits_mail_links_and_kept_words_are_not_touched() {
        assert_eq!(core_of("iPhone"), some("iphone"));
        assert_eq!(fix("iPhone", EN, EN_RU), None);
        assert_eq!(fix("ghbdtn1", EN, EN_RU), None);
        assert_eq!(fix_keeping("ghbdtn", EN, EN_RU, &["ghbdtn"]), None);
        assert_eq!(fix("f", EN, EN_RU), None);
        for text in [
            "ghbdtn@ghbdtn",
            "ghbdtn://ghbdtn",
            "www.ghbdtn",
            "WWW.ghbdtn",
        ] {
            let typed = Reading {
                layout: EN,
                lang: "en".into(),
                text: text.into(),
            };
            let there = [Reading {
                layout: RU,
                lang: "ru".into(),
                text: "привет".into(),
            }];
            let none = HashMap::new();
            let fixed = choose_fix(&typed, &there, &LEXICONS, &HashSet::new(), &none, &[]);
            assert!(fixed.is_none(), "{text}");
        }
    }

    #[test]
    fn a_capital_inside_is_fixed_only_into_a_word_the_person_taught() {
        let (typed, others) = readings("ыКПИ", RU, EN_RU);
        let mut lexicons = HashMap::from([
            ("en".to_owned(), Lexicon::new("srgb\n".to_owned())),
            ("ru".to_owned(), Lexicon::new("я\n".to_owned())),
        ]);
        let none = HashMap::new();
        let fixed = |lexicons: &_, keep: &[&str]| {
            choose_fix(&typed, &others, lexicons, &set(keep), &none, &[]).map(|r| r.text.clone())
        };
        assert_eq!(fixed(&lexicons, &[]), None);
        // A word of the list too, once taught.
        lexicons.get_mut("en").unwrap().add_own("srgb");
        assert_eq!(fixed(&lexicons, &[]), some("sRGB"));
        assert_eq!(fixed(&lexicons, &["ыкпи"]), None);
    }

    #[test]
    fn a_layout_without_a_word_list_is_not_fixed_from_nor_into() {
        let (typed, others) = readings("ghbdtn", EN, EN_RU);
        for missing in ["en", "ru"] {
            let there = HashMap::from([
                ("en".to_owned(), Lexicon::new("hello\n".to_owned())),
                ("ru".to_owned(), Lexicon::new("привет\n".to_owned())),
            ]);
            let one: HashMap<_, _> = there.into_iter().filter(|(l, _)| l != missing).collect();
            let none = HashMap::new();
            assert!(choose_fix(&typed, &others, &one, &HashSet::new(), &none, &[]).is_none());
        }
    }

    #[test]
    fn a_piece_without_letters_has_no_word() {
        for text in ["", "...", "'", "-", "12"] {
            assert_eq!(core_of(text), None, "{text}");
        }
        assert_eq!(core_of("«Привет»,"), some("привет"));
        assert_eq!(core_of("п’ять"), some("п'ять"));
        assert_eq!(core_of("по-моему"), some("по-моему"));
        assert_eq!(core_of("a.b"), None);
        // A vowel sign is no letter: at the edge it goes, inside it makes no word.
        assert_eq!(core_of("كتاب\u{64e}"), some("كتاب"));
        assert_eq!(core_of("ك\u{64e}تاب"), None);
    }

    // ------------------------------------------------------------ short words meant in another layout

    fn meant(text: &str, from: u16, to: u16) -> bool {
        let (typed, there) = pair(text, from, to);
        meant_there(&typed, &there, &LEXICONS, &HashSet::new())
    }

    #[test]
    fn a_rare_word_as_typed_and_a_common_one_there() {
        for w in ["z", "d", "c", "vs", "lf", "ds"] {
            assert!(meant(w, EN, RU), "{w}");
        }
    }

    #[test]
    fn a_common_word_as_typed_stays() {
        for w in ["в", "с", "я"] {
            assert!(!meant(w, RU, EN), "{w}");
        }
        for w in ["it", "the", "a", "i"] {
            assert!(!meant(w, EN, RU), "{w}");
        }
    }

    #[test]
    fn a_kept_word_is_never_meant_elsewhere() {
        let (typed, there) = pair("vs", EN, RU);
        assert!(!meant_there(&typed, &there, &LEXICONS, &set(&["vs"])));
    }

    #[test]
    fn walking_back_from_the_last_word_while_each_was_meant_there() {
        assert_eq!(goes(EN, RU, &["hello", "z", "rfr"]), 2);
        let words = ["ghbdtn", "vbh"].map(|w| pair(w, EN, RU));
        assert_eq!(
            words_meant(&words, &LEXICONS, &HashSet::new(), usize::MAX),
            2
        );
        assert_eq!(words_meant(&words, &LEXICONS, &HashSet::new(), 3), 1);
        assert_eq!(goes(EN, RU, &[]), 0);
    }

    // ------------------------------------------------------------ one letter and two

    fn letters(text: &str) -> impl Iterator<Item = &str> {
        text.split("").filter(|c| !c.is_empty())
    }

    #[test]
    fn a_letter_alone_is_never_fixed_by_itself_nor_chosen_by_the_fix_key() {
        for (from, row) in [
            (EN, "abcdefghijklmnopqrstuvwxyz"),
            (RU, "йцукенгшщзхъфывапролджэячсмитьбюё"),
            (UK, "йцукенгшщзхїфівапролджєячсмитьбю"),
        ] {
            for c in letters(row) {
                assert_eq!((fix(c, from, ALL), best(c, from, ALL)), (None, None), "{c}");
            }
        }
    }

    #[test]
    fn a_letter_goes_with_the_word_after_it_when_common_there_and_rare_as_typed() {
        for (from, to, row, next, count) in [
            (EN, RU, "zdcefjrbg", "rfr", 2),
            (EN, RU, "aisntlxvpq", "rfr", 1),
            (EN, UK, "sq", "oj", 2),
            (RU, EN, "фшьщ", "еру", 2),
            (RU, EN, "выедутсрнаяи", "еру", 1),
        ] {
            for c in letters(row) {
                assert_eq!(goes(from, to, &[c, next]), count, "{c}");
            }
        }
        assert_eq!(goes(RU, EN, &["Ш", "Вщтэе"]), 2);
        assert_eq!(goes(RU, EN, &["в", "и", "еру"]), 1);
        assert_eq!(goes(EN, RU, &["plan", "b"]), 1);
    }

    #[test]
    fn a_sign_key_alone_goes_along_when_it_is_a_common_word_there() {
        assert_eq!(goes(EN, RU, &["z", ",", "cltkfk"]), 3);
        assert_eq!(goes(EN, UK, &["'", "wt"]), 2);
        assert_eq!(goes(EN, RU, &[";", "yt"]), 2);
        for c in ["[", ".", "`"] {
            assert_eq!(goes(EN, RU, &[c, "rfr"]), 1, "{c}");
        }
    }

    #[test]
    fn russian_words_of_one_to_three_letters_typed_right_stay() {
        let ru = "я в и с у а о к ж б э ы он мы ты вы да не на но из за же бы ну от до по ли их им ей ем ох ах эй ой уж что это как так вот все кто или нет его мне они она там тут вам нас дом год лет раз сам три два ваш наш мой";
        for w in ru.split(' ') {
            assert_eq!(fix(w, RU, ALL), None, "{w}");
        }
    }

    #[test]
    fn ukrainian_words_of_one_or_two_letters_typed_right_stay() {
        let uk = "я в у і и з а ж є б й ю ї ми ви ти це що на не за до як та ні ще із їх їй їм зі чи бо же ну от по";
        for w in uk.split(' ') {
            assert_eq!(
                (fix(w, UK, &[EN, UK]), fix(w, UK, ALL)),
                (None, None),
                "{w}"
            );
        }
    }

    #[test]
    fn english_words_of_one_or_two_letters_typed_right_stay_abbreviations_too() {
        let en = "a i it to in is on no so of if go up us am be we he me my or an as do hi oh ok by at tv pc hp cv fb js ts ui ux ip id io ai ml cs qa os vm ft bg gb mb tb ms dr mr vs ds lf ns ye db ot sp ps oj lj";
        for w in en.split(' ') {
            assert_eq!(fix(w, EN, ALL), None, "{w}");
        }
    }

    #[test]
    fn english_keys_meant_in_russian() {
        for (keys, word) in [
            ("jy", "он"),
            ("yt", "не"),
            ("'nj", "это"),
            (";t", "же"),
            (",s", "бы"),
            ("rfr", "как"),
            ("xnj", "что"),
        ] {
            assert_eq!(fix(keys, EN, EN_RU), some(word), "{keys}");
        }
    }

    #[test]
    fn english_keys_meant_in_ukrainian() {
        for (keys, word) in [
            ("wt", "це"),
            ("nb", "ти"),
            ("vb", "ми"),
            ("zr", "як"),
            ("nf", "та"),
            ("][", "їх"),
            ("xb", "чи"),
            (",j", "бо"),
        ] {
            assert_eq!(fix(keys, EN, ALL), some(word), "{keys}");
        }
    }

    /// `text` as its keys read in layout `to`.
    fn mistyped(text: &str, to: u16) -> String {
        convert_text(text, table(EN), table(to))
    }

    #[test]
    fn english_typed_in_the_russian_layout() {
        for w in "is it to in on no so go up us am be we me my or an as do oh ok".split(' ') {
            assert_eq!(fix(&mistyped(w, RU), RU, ALL), some(w));
        }
    }

    /// A known limit: ру, ща, ша, рш, ин, фе are in the Russian list.
    #[test]
    fn he_of_if_hi_by_at_typed_in_russian_stay_alone_and_go_with_a_word_after() {
        for w in "he of if hi by at".split(' ') {
            let typed = mistyped(w, RU);
            assert_eq!(fix(&typed, RU, ALL), None, "{w}");
            assert_eq!(goes(RU, EN, &[&typed, "шы"]), 2, "{w}");
        }
    }

    /// A known limit.
    #[test]
    fn kb_in_no_english_list_becomes_a_russian_word() {
        assert_eq!(fix("kb", EN, EN_RU), some("ли"));
    }

    #[test]
    fn two_capitals_are_an_abbreviation_but_the_fix_key_takes_them() {
        for w in ["NB", "KB", "VB"] {
            assert_eq!(fix(w, EN, ALL), None, "{w}");
        }
        assert_eq!(fix("ЩЛ", RU, ALL), None);
        assert_eq!(best("NB", EN, ALL), Some(UK));
        assert_eq!(best("ЩЛ", RU, ALL), Some(EN));
    }

    // ------------------------------------------------------------ words with an apostrophe

    #[test]
    fn english_with_an_apostrophe_typed_in_the_russian_layout() {
        let words = "don't Don't i'm it's can't we're you've I'll didn't don't. don't, Don't!";
        for w in words.split(' ') {
            assert_eq!(fix(&mistyped(w, RU), RU, ALL), some(w));
        }
    }

    #[test]
    fn english_with_an_apostrophe_typed_in_the_ukrainian_layout() {
        for w in ["Don't", "i'm"] {
            assert_eq!(fix(&mistyped(w, UK), UK, ALL), some(w));
        }
    }

    #[test]
    fn ukrainian_with_an_apostrophe_typed_in_english() {
        assert_eq!(fix("g`znm", EN, ALL), some("п'ять"));
        assert_eq!(fix("sv`z", EN, ALL), some("ім'я"));
    }

    #[test]
    fn words_with_an_apostrophe_right_as_typed_stay() {
        assert_eq!(fix("don't", EN, ALL), None);
        assert_eq!(fix("п'ять", UK, ALL), None);
        assert_eq!(fix("ім'я", UK, &[EN, UK]), None);
    }

    // ------------------------------------------------------------ the same word in both lists

    fn into(text: &str, prefer: &[u16]) -> Option<u16> {
        let (typed, others) = readings(text, EN, ALL);
        let none = HashMap::new();
        choose_fix(
            &typed,
            &others,
            &LEXICONS,
            &HashSet::new(),
            &none,
            &langs(prefer),
        )
        .map(|r| r.layout)
    }

    #[test]
    fn a_word_of_both_goes_into_the_layout_of_the_persons_own_language() {
        for w in "yf nfr dct yt ckjdj ;t".split(' ') {
            assert_eq!(into(w, &[RU, EN, UK]), Some(RU), "{w}");
            assert_eq!(into(w, &[UK, EN, RU]), Some(UK), "{w}");
        }
    }

    #[test]
    fn a_word_only_one_of_them_has_goes_there() {
        assert_eq!(into("ghbdsn", &[RU, EN]), Some(UK));
        assert_eq!(into("'nj", &[UK, EN]), Some(RU));
        assert_eq!(into("wt", &[RU, EN]), Some(UK));
    }

    #[test]
    fn the_fix_key_goes_by_the_persons_language_too() {
        let (typed, others) = readings("yf", EN, ALL);
        for own in [RU, UK] {
            let chosen = best_layout(&typed, &others, &LEXICONS, &langs(&[own, EN]));
            assert_eq!(chosen.map(|r| r.layout), Some(own));
        }
    }

    // ------------------------------------------------------------ stray capitals

    fn slip(text: &str) -> Option<Slip> {
        case_slip(&strokes(text, EN), |_| true).map(|s| s.kind)
    }

    #[test]
    fn two_capitals_at_the_start_from_four_letters() {
        assert_eq!(slip("HEllo"), Some(Slip::TwoCapitals));
        for text in ["IDs", "Hello", "HELlo", "H", ""] {
            assert_eq!(slip(text), None, "{text}");
        }
        let fixed = case_slip(&strokes("HEllo", EN), |_| true).unwrap();
        assert!(fixed.strokes == strokes("Hello", EN));
        assert!(case_slip(&strokes("HEll1", EN), |s| s.vk != 0x31).is_none());
    }

    #[test]
    fn caps_lock_left_on_with_shift_held_for_the_first() {
        let mut typed = strokes("Ghbdtn", EN);
        for s in &mut typed {
            s.caps = true;
        }
        let slip = case_slip(&typed, |_| true).unwrap();
        assert_eq!(slip.kind, Slip::CapsLock);
        assert_eq!(read(&slip.strokes, RU).text, "Привет");
        assert!(case_slip(&typed[..2], |_| true).is_none());
    }

    // ------------------------------------------------------------ the fix key

    #[test]
    fn the_fix_key_takes_the_layout_that_makes_the_best_word() {
        assert_eq!(best("ghbdtn", EN, ALL), Some(RU));
        assert_eq!(best("ghbdsn", EN, ALL), Some(UK));
        assert_eq!(best("руддщ", RU, ALL), Some(EN));
    }

    #[test]
    fn the_fix_key_converts_what_typing_leaves_alone() {
        for w in ["ghbdtn1", "gHbdtn", "yf"] {
            assert_eq!(best(w, EN, EN_RU), Some(RU), "{w}");
        }
    }

    #[test]
    fn no_word_in_any_layout_gives_the_fix_key_none() {
        assert_eq!(best("hello", EN, EN_RU), None);
        assert_eq!(best("R3", EN, EN_RU), None);
    }

    #[test]
    fn a_layout_without_a_word_list_is_never_chosen() {
        let (typed, mut others) = readings("ghbdtn", EN, EN_RU);
        for o in &mut others {
            o.lang = "xx".into();
        }
        assert!(best_layout(&typed, &others, &LEXICONS, &[]).is_none());
    }
}
