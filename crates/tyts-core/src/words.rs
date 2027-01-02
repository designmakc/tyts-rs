//! Words to spell: the person's own names and terms, and what each may be heard as.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::Settings;

/// How a word is written, and what the recognizer may write instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordEntry {
    pub word: String,
    pub heard: Vec<String>,
}

pub(crate) const MOST_WORDS: usize = 200;
/// Characters in one line of the vocabulary.
const LINE: usize = 120;
/// tinyasr reads no more of them, and says nothing about the rest.
const MOST_HINTS: usize = 64;

/// "Tyts (тиц, тыц)" read; without parentheses nothing is heard.
fn entry(line: &str) -> WordEntry {
    let (word, rest) = line.split_once('(').unwrap_or((line, ""));
    let word = word.trim();
    let mut heard: Vec<String> = Vec::new();
    for form in rest.split(')').next().unwrap_or("").split(',') {
        let form = form.trim();
        if !form.is_empty() && lower(form) != lower(word) && !heard.iter().any(|h| h == form) {
            heard.push(form.into());
        }
    }
    WordEntry {
        word: word.into(),
        heard,
    }
}

/// What tells one line's word from another's; empty when the line has none.
pub(crate) fn word_key(line: &str) -> String {
    lower(line.split('(').next().unwrap_or("").trim())
}

/// Character by character, so that a text can be compared the same way in place.
pub(crate) fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Every run of spaces and line breaks made one space.
pub(crate) fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One short line. It is cut between two heard forms: half of one could be another word.
fn tidy(line: &str) -> String {
    let line = squeeze(line);
    let Some((end, _)) = line.char_indices().nth(LINE) else {
        return line;
    };
    let cut = &line[..end];
    let end = match cut.find('(') {
        Some(open) => cut.rfind(',').filter(|comma| *comma > open).unwrap_or(open),
        None => end,
    };
    cut[..end].trim().into()
}

/// The lines of a settings file: the strings with a word, the same word once.
pub(crate) fn vocabulary_lines(items: Vec<Value>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .iter()
        .filter_map(|item| Some(tidy(item.as_str()?)))
        .filter(|line| {
            let key = word_key(line);
            !key.is_empty() && seen.insert(key)
        })
        .take(MOST_WORDS)
        .collect()
}

/// Adds a word, or puts it in the place of its earlier line. `heard`: what it may be heard as, between commas.
/// False: there is no word, or the list is full.
pub fn add_word(list: &mut Vec<String>, word: &str, heard: &str) -> bool {
    // The word may be typed with its parentheses, as the list shows it.
    let mut typed = entry(word);
    if typed.word.is_empty() {
        return false;
    }
    let heard = heard.replace(['(', ')'], "");
    typed.heard.extend(heard.split(',').map(str::to_owned));
    let forms: Vec<&str> = typed
        .heard
        .iter()
        .map(|h| h.trim())
        .filter(|h| !h.is_empty())
        .collect();
    let line = if forms.is_empty() {
        tidy(&typed.word)
    } else {
        tidy(&format!("{} ({})", typed.word, forms.join(", ")))
    };
    let key = word_key(&line);
    if let Some(old) = list.iter_mut().find(|l| word_key(l) == key) {
        *old = line;
    } else if list.len() < MOST_WORDS {
        list.push(line);
    } else {
        return false;
    }
    true
}

/// The person's own words, then the names and terms (a capital, a digit) on the right of the learned corrections.
/// A word of their own is theirs alone: a correction adds nothing to it.
pub fn word_entries(s: &Settings) -> Vec<WordEntry> {
    let own: Vec<WordEntry> = s
        .vocabulary
        .iter()
        .map(|line| entry(line))
        .filter(|e| !e.word.is_empty())
        .collect();
    let mine: HashSet<String> = own.iter().map(|e| lower(&e.word)).collect();
    let mut learned: Vec<WordEntry> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for c in &s.corrections {
        let key = lower(&c.right);
        let a_name = c
            .right
            .chars()
            .any(|ch| ch.is_uppercase() || ch.is_numeric());
        if !a_name || mine.contains(&key) {
            continue;
        }
        let same = lower(&c.heard) == key;
        let place = *places.entry(key).or_insert_with(|| {
            learned.push(WordEntry {
                word: c.right.clone(),
                heard: Vec::new(),
            });
            learned.len() - 1
        });
        if !same {
            learned[place].heard.push(c.heard.clone());
        }
    }
    own.into_iter().chain(learned).collect()
}

/// The words the speech model is told beforehand: the first ones, each once.
pub fn hints(entries: &[WordEntry]) -> Vec<&str> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .map(|e| e.word.as_str())
        .filter(|w| seen.insert(lower(w)))
        .take(MOST_HINTS)
        .collect()
}

static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\w+(?:['’-]\w+)*").expect("a pattern of our own"));

/// A token as it is compared: whoever writes "е" for "ё" means the same word.
fn plain(token: &str) -> String {
    lower(token).replace('ё', "е")
}

/// The tokens of a word or of what it is heard as. None when a sign stands at its edge: "C++" would be looked for
/// as "C", and ".NET" as "NET".
fn tokens(form: &str) -> Option<Vec<String>> {
    let found: Vec<_> = TOKEN.find_iter(form).collect();
    let whole = found.first()?.start() == 0 && found.last()?.end() == form.len();
    whole.then(|| found.iter().map(|t| plain(t.as_str())).collect())
}

/// A token without its English 's, and the 's as it was written.
fn possessive(token: &str) -> Option<(&str, &str)> {
    ["'s", "’s", "'S", "’S"]
        .iter()
        .find_map(|s| token.strip_suffix(s))
        .map(|stem| (stem, &token[stem.len()..]))
}

/// The text with every word spelled as its entry says: what it was heard as, or its own spelling in another case.
/// The longest name wins; what stands between the words stays.
pub fn spell(text: &str, entries: &[WordEntry]) -> String {
    let mut names: HashMap<Vec<String>, &str> = HashMap::new();
    let heard = entries
        .iter()
        .flat_map(|e| e.heard.iter().map(move |h| (h.trim(), e)));
    let written = entries.iter().map(|e| (e.word.as_str(), e));
    for (form, e) in heard.chain(written) {
        if let Some(tokens) = tokens(form) {
            names.entry(tokens).or_insert(&e.word);
        }
    }
    let longest = names.keys().map(Vec::len).max().unwrap_or(0);

    let found: Vec<_> = TOKEN.find_iter(text).collect();
    let said: Vec<String> = found.iter().map(|t| plain(t.as_str())).collect();
    // Words with anything but spaces between them are not one name.
    let joined = |i: usize| {
        let between = &text[found[i].end()..found[i + 1].start()];
        between.chars().all(char::is_whitespace)
    };
    let name_at = |i: usize| {
        let mut most = 1;
        while most < longest && i + most < found.len() && joined(i + most - 1) {
            most += 1;
        }
        (1..=most).rev().find_map(|n| {
            let last = i + n - 1;
            if let Some(name) = names.get(&said[i..=last]) {
                return Some((last, *name, ""));
            }
            let (stem, suffix) = possessive(found[last].as_str())?;
            let mut run = said[i..last].to_vec();
            run.push(plain(stem));
            Some((last, *names.get(&run)?, suffix))
        })
    };

    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < found.len() {
        if let Some((last, name, suffix)) = name_at(i) {
            out.push_str(&text[copied..found[i].start()]);
            out.push_str(name);
            out.push_str(suffix);
            copied = found[last].end();
            i = last;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(vocabulary: Vec<String>, corrections: Vec<crate::Correction>) -> Settings {
        let mut s = Settings::default();
        s.vocabulary = vocabulary;
        s.corrections = corrections;
        s
    }

    fn e(word: &str, heard: &[&str]) -> WordEntry {
        WordEntry {
            word: word.into(),
            heard: heard.iter().map(|h| h.to_string()).collect(),
        }
    }

    fn lines(list: Value) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, json!({ "vocabulary": list }).to_string()).unwrap();
        Settings::load(&file).0.vocabulary
    }

    #[test]
    fn a_line_is_the_word_then_what_it_is_heard_as() {
        let many: Vec<String> = (0..500).map(|i| format!("h{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let long = "x".repeat(5000);
        let long_list = format!("Word ({})", many.join(", "));
        for (line, word, heard) in [
            ("Peshynskyi", "Peshynskyi", &[][..]),
            (
                "Altype (альтайп, алтайп, all type)",
                "Altype",
                &["альтайп", "алтайп", "all type"],
            ),
            ("Altype ( , altype,, альтайп ", "Altype", &["альтайп"]),
            ("(альтайп)", "", &["альтайп"]),
            ("", "", &[]),
            ("   \t ", "", &[]),
            ("Altype ()", "Altype", &[]),
            ("Altype (   )", "Altype", &[]),
            (
                "  Altype   (  альтайп ,алтайп  ,   all type )  ",
                "Altype",
                &["альтайп", "алтайп", "all type"],
            ),
            (
                "Альтайп (Altype, all type)",
                "Альтайп",
                &["Altype", "all type"],
            ),
            ("Altype (альтайп, алтайп", "Altype", &["альтайп", "алтайп"]),
            ("Altype (", "Altype", &[]),
            ("Altype (альтайп) and more", "Altype", &["альтайп"]),
            (
                "Altype (альтайп, альтайп, алтайп)",
                "Altype",
                &["альтайп", "алтайп"],
            ),
            ("Altype (ALTYPE, altype, Альтайп)", "Altype", &["Альтайп"]),
            (&long, &long, &[]),
            (&long_list, "Word", &many),
        ] {
            assert_eq!(entry(line), e(word, heard), "{line}");
        }
    }

    #[test]
    fn every_line_with_a_word_counts() {
        let s = settings(
            ["Peshynskyi", "(nothing)", "Altype (all type)"]
                .map(String::from)
                .into(),
            vec![],
        );
        assert_eq!(
            word_entries(&s),
            [e("Peshynskyi", &[]), e("Altype", &["all type"])]
        );
    }

    #[test]
    fn a_learned_name_is_a_word_after_the_persons_own() {
        let pair = |heard: &str, right: &str| crate::Correction {
            heard: heard.into(),
            right: right.into(),
        };
        let s = settings(
            vec!["JSON (джейсон)".into()],
            vec![
                pair("тицц", "Tyts"),
                pair("джейсон", "JSON"),
                pair("visual studio", "vs code"),
                pair("tehh", "the"),
                pair("титс", "tYTS"),
                pair("openai", "OpenAI"),
            ],
        );
        assert_eq!(
            word_entries(&s),
            [
                e("JSON", &["джейсон"]),
                e("Tyts", &["тицц", "титс"]),
                e("OpenAI", &[])
            ]
        );
    }

    #[test]
    fn settings_keep_tidy_lines_one_per_word() {
        assert_eq!(
            lines(json!([
                "  Altype \n (all   type) ",
                "altype (альтайп)",
                "x".repeat(300),
                5,
                ""
            ])),
            ["Altype (all type)".to_string(), "x".repeat(120)]
        );
        let many: Vec<String> = (0..300).map(|i| format!("w{i}")).collect();
        assert_eq!(lines(json!(many)).len(), 200);
        assert_eq!(
            lines(json!(["", "   ", "\n\t", "(only heard)", "Altype ()"])),
            ["Altype ()"]
        );
        assert!(lines(json!("Altype")).is_empty());
        assert!(lines(Value::Null).is_empty());
        assert_eq!(
            lines(json!([
                "Altype (альтайп)",
                "ALTYPE",
                "altype (all type)",
                "Альтайп",
                "альтайп"
            ])),
            ["Altype (альтайп)", "Альтайп"]
        );
        let kept = lines(json!(["  Altype  (альтайп ,  алтайп) "]));
        assert_eq!(kept, ["Altype (альтайп , алтайп)"]);
        assert_eq!(entry(&kept[0]), e("Altype", &["альтайп", "алтайп"]));
    }

    #[test]
    fn a_long_line_is_cut_between_heard_forms() {
        let forms: Vec<String> = (0..40).map(|i| format!("form{i}")).collect();
        let kept = lines(json!([format!("Altype ({})", forms.join(", "))])).remove(0);
        assert!(kept.chars().count() <= 120);
        let kept = entry(&kept);
        assert_eq!(kept.word, "Altype");
        assert!(kept.heard.len() > 5);
        // Half a form would be put right wherever it is said.
        assert!(kept.heard.iter().all(|h| forms.contains(h)), "{kept:?}");
        let one = lines(json!([format!("Altype (all {})", "x".repeat(200))]));
        assert_eq!(entry(&one[0]), e("Altype", &[]));
    }

    #[test]
    fn a_word_is_added_or_takes_its_old_line() {
        let mut list = vec!["Tyts (тиц)".to_string(), "Olymp".into()];
        assert!(add_word(&mut list, "  Visual   Studio ", ""));
        assert!(add_word(&mut list, "TYTS", " (тыц),  тиц "));
        assert_eq!(list, ["TYTS (тыц, тиц)", "Olymp", "Visual Studio"]);
        assert!(add_word(&mut list, "JSON (джейсон)", "жсон"));
        assert_eq!(list[3], "JSON (джейсон, жсон)");
        let before = list.clone();
        assert!(!add_word(&mut list, "  ", "тиц"));
        assert!(!add_word(&mut list, "(тиц)", ""));
        assert_eq!(list, before);
    }

    #[test]
    fn a_full_list_takes_only_a_word_it_has() {
        let mut list: Vec<String> = (0..MOST_WORDS).map(|i| format!("w{i}")).collect();
        assert!(!add_word(&mut list, "new", ""));
        assert!(add_word(&mut list, "W7", "seven"));
        assert_eq!(list.len(), MOST_WORDS);
        assert_eq!(list[7], "W7 (seven)");
    }

    #[test]
    fn the_first_64_words_are_hints() {
        let some = [
            e("Altype", &["all type"]),
            e("Lisa", &[]),
            e("ALTYPE", &[]),
            e("Visual Studio", &[]),
        ];
        assert_eq!(hints(&some), ["Altype", "Lisa", "Visual Studio"]);
        let many: Vec<_> = (0..90).map(|i| e(&format!("Name{i}"), &[])).collect();
        let hints = hints(&many);
        assert_eq!((hints.len(), hints[0], hints[63]), (64, "Name0", "Name63"));
        assert!(super::hints(&[]).is_empty());
    }

    fn vocabulary() -> Vec<WordEntry> {
        vec![
            e("Altype", &["альтайп", "алтайп", "all type"]),
            e("Paximizer", &[]),
            e("Peshynskyi", &[]),
            e("Льоша", &["леша"]),
            e("Lisa", &[]),
        ]
    }

    #[test]
    fn words_are_spelled_as_the_person_does() {
        for (said, written) in [
            ("I use альтайп daily.", "I use Altype daily."),
            ("Open all type, then save", "Open Altype, then save"),
            ("Лёша пришёл", "Льоша пришёл"),
            ("ALTYPE's plan", "Altype's plan"),
            ("lisa and Алтайп’s key", "Lisa and Altype’s key"),
            ("All \n type", "Altype"),
            ("the PAXIMIZER report", "the Paximizer report"),
        ] {
            assert_eq!(spell(said, &vocabulary()), written);
        }
        let tyts = [e("Tyts", &["тиц", "тыц"])];
        assert_eq!(spell("тиц, TYTS и Тыц", &tyts), "Tyts, Tyts и Tyts");
    }

    #[test]
    fn the_rest_is_left_alone() {
        for said in [
            "Which type? Alt key. Altai trip. Maximizer on. Make a list.",
            "Паксимайзер",
            "all, type",
            "Paximizer2 and paximizer2",
            "paximiser",
            "",
        ] {
            assert_eq!(spell(said, &vocabulary()), said);
        }
        assert_eq!(spell("all type", &[]), "all type");
    }

    #[test]
    fn what_a_word_is_heard_as_comes_before_a_spelling() {
        let list = [
            e("Visual", &[]),
            e("VS Code", &["visual studio code"]),
            e("Studio", &["visual"]),
        ];
        assert_eq!(
            spell("visual studio code, visual", &list),
            "VS Code, Studio"
        );
    }

    #[test]
    fn signs_at_the_edge_of_a_word_do_not_pile_up() {
        let list = [
            e("C++", &["си плюс плюс", "c+"]),
            e(".NET", &["дотнет"]),
            e("Node.js", &["node js"]),
        ];
        for (said, written) in [
            ("C++ и .NET, vitamin C, net", "C++ и .NET, vitamin C, net"),
            ("си плюс плюс и дотнет", "C++ и .NET"),
            ("Node.js, node js", "Node.js, Node.js"),
        ] {
            assert_eq!(spell(said, &list), written);
        }
    }
}
