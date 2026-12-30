//! What the person taught old Tyts, taken over. Its folder is only read.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::corrections::{MOST_CORRECTIONS, correction_list, heard_key};
use crate::files::read_fields;
use crate::paths::old_tyts_dir;
use crate::settings::{lower, strings};
use crate::words::{MOST_WORDS, vocabulary_lines, word_key};
use crate::{Correction, Settings};

/// Old Tyts's two lists, in the form of the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldWords {
    pub vocabulary: Vec<String>,
    pub corrections: Vec<Correction>,
}

/// None: there is no old Tyts, or both its lists are empty.
pub fn old_words() -> Option<OldWords> {
    words_in(&old_tyts_dir()?)
}

fn words_in(folder: &Path) -> Option<OldWords> {
    let mut fields = read_fields(&folder.join("settings.json"))?;
    let mut list = |name| match fields.remove(name) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    let old = OldWords {
        vocabulary: vocabulary_lines(list("vocabulary")),
        corrections: correction_list(list("corrections")),
    };
    (!old.vocabulary.is_empty() || !old.corrections.is_empty()).then_some(old)
}

/// Adds what the person does not have here yet, as far as there is room; how many were added.
pub fn take_over(s: &mut Settings, old: OldWords) -> usize {
    let mine: HashSet<String> = s.vocabulary.iter().map(|l| word_key(l)).collect();
    let mut words = old.vocabulary;
    words.retain(|l| !mine.contains(&word_key(l)));
    words.truncate(MOST_WORDS.saturating_sub(s.vocabulary.len()));

    let mine: HashSet<String> = s.corrections.iter().map(heard_key).collect();
    let mut pairs = old.corrections;
    pairs.retain(|c| !mine.contains(&heard_key(c)));
    // The newest are last, and the oldest leave first: so of the old ones the newest, and all before the person's own.
    let room = MOST_CORRECTIONS.saturating_sub(s.corrections.len());
    pairs.drain(..pairs.len().saturating_sub(room));

    let added = words.len() + pairs.len();
    s.vocabulary.append(&mut words);
    s.corrections.splice(0..0, pairs);
    added
}

/// What old Tyts was told about the layouts. No `Debug`: the words and the programs are the
/// person's.
#[derive(Clone, PartialEq, Eq)]
pub struct OldLayout {
    /// Words it leaves as typed.
    pub keep_words: Vec<String>,
    /// Programs where it does not fix as one types.
    pub left_out: Vec<String>,
    /// It fixes words by itself: two that do would fix each other's.
    pub auto_fix: bool,
}

/// None: there is no old Tyts.
pub fn old_layout() -> Option<OldLayout> {
    layout_in(&old_tyts_dir()?)
}

fn layout_in(folder: &Path) -> Option<OldLayout> {
    let mut fields = read_fields(&folder.join("settings.json"))?;
    let mut list = |name| match fields.remove(name) {
        Some(Value::Array(items)) => Some(items),
        _ => None,
    };
    let no_fixing = |mut rule: Value| {
        let fix = rule["off"].as_array()?.iter().any(|part| part == "fix");
        fix.then(|| rule["exe"].take())
    };
    // Before there were rules for each program, there was a list of those where nothing is fixed.
    let left_out = match list("apps") {
        Some(rules) => Some(rules.into_iter().filter_map(no_fixing).collect()),
        None => list("fixApps"),
    };
    Some(OldLayout {
        keep_words: strings(list("keepWords"), lower),
        left_out: strings(left_out, lower),
        auto_fix: fields.get("autoFix").is_some_and(|v| v == true),
    })
}

/// Adds the words and the programs the person does not have here yet; how many of each.
pub fn take_over_layout(s: &mut Settings, old: OldLayout) -> (usize, usize) {
    let add = |mine: &mut Vec<String>, mut old: Vec<String>| {
        old.retain(|text| !mine.contains(text));
        mine.extend_from_slice(&old);
        old.len()
    };
    (
        add(&mut s.keep_words, old.keep_words),
        add(&mut s.left_out, old.left_out),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};

    fn settings(vocabulary: Vec<String>, corrections: Vec<Correction>) -> Settings {
        let mut s = Settings::default();
        s.vocabulary = vocabulary;
        s.corrections = corrections;
        s
    }

    fn pair(heard: &str, right: &str) -> Correction {
        Correction {
            heard: heard.into(),
            right: right.into(),
        }
    }

    /// A folder as old Tyts leaves it, with invented words.
    fn old_folder(settings: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), settings).unwrap();
        fs::write(dir.path().join("dictation.json"), "[]").unwrap();
        dir
    }

    const OLD: &str = r#"{"theme": "dark", "vocabulary": ["Vorkle (воркл)", 5, "Zindar"],
        "corrections": [{"heard": "зиндарр", "right": "Zindar"}, {"heard": "x"}]}"#;

    #[test]
    fn both_lists_are_read() {
        let old = words_in(old_folder(OLD).path()).unwrap();
        assert_eq!(old.vocabulary, ["Vorkle (воркл)", "Zindar"]);
        assert_eq!(old.corrections, [pair("зиндарр", "Zindar")]);
        let one = words_in(
            old_folder("\u{feff}{\"vocabulary\": [\"Zindar\"], \"corrections\": 7}").path(),
        );
        assert_eq!(one.unwrap().vocabulary, ["Zindar"]);
    }

    #[test]
    fn nothing_to_take_is_none() {
        assert_eq!(words_in(Path::new("/no such folder")), None);
        assert_eq!(words_in(tempfile::tempdir().unwrap().path()), None);
        for settings in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"vocabulary": [], "corrections": []}"#,
        ] {
            assert_eq!(words_in(old_folder(settings).path()), None);
        }
    }

    #[test]
    fn the_old_folder_stays_as_it_was() {
        for settings in [OLD, "{ broken"] {
            let dir = old_folder(settings);
            let past = SystemTime::now() - Duration::from_secs(1_000_000);
            for name in ["settings.json", "dictation.json"] {
                let file = fs::File::options()
                    .write(true)
                    .open(dir.path().join(name))
                    .unwrap();
                file.set_modified(past).unwrap();
            }
            let look = || {
                let mut seen: Vec<_> = fs::read_dir(dir.path())
                    .unwrap()
                    .map(|e| {
                        let path = e.unwrap().path();
                        let modified = fs::metadata(&path).unwrap().modified().unwrap();
                        (fs::read(&path).unwrap(), modified, path)
                    })
                    .collect();
                seen.sort();
                (seen, fs::metadata(dir.path()).unwrap().modified().unwrap())
            };
            let before = look();
            let old = words_in(dir.path());
            if let Some(old) = old {
                take_over(&mut Settings::default(), old);
            }
            assert_eq!(look(), before);
        }
    }

    #[test]
    fn the_persons_own_words_stay_and_a_second_time_adds_nothing() {
        let mut s = settings(vec!["VORKLE (мой)".into()], vec![pair("Мояя", "моя")]);
        let old = OldWords {
            vocabulary: vec!["Vorkle (воркл)".into(), "Zindar".into()],
            corrections: vec![pair("мояя", "чужая"), pair("зиндарр", "Zindar")],
        };
        assert_eq!(take_over(&mut s, old.clone()), 2);
        assert_eq!(s.vocabulary, ["VORKLE (мой)", "Zindar"]);
        // The oldest leave first, so the person's own are the newest.
        assert_eq!(
            s.corrections,
            [pair("зиндарр", "Zindar"), pair("Мояя", "моя")]
        );
        let once = s.clone();
        assert_eq!(take_over(&mut s, old), 0);
        assert_eq!(s, once);
    }

    #[test]
    fn a_full_list_does_not_lose_the_persons_own() {
        let words = |name: &str, n: usize| (0..n).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
        let pairs = |name: &str, n| {
            words(name, n)
                .iter()
                .map(|w| pair(w, "right"))
                .collect::<Vec<_>>()
        };
        let mut s = settings(words("own", 199), pairs("own", 499));
        let old = OldWords {
            vocabulary: words("old", 3),
            corrections: pairs("old", 3),
        };
        assert_eq!(take_over(&mut s, old), 2);
        assert_eq!((s.vocabulary.len(), s.corrections.len()), (200, 500));
        assert_eq!(
            (s.vocabulary[0].as_str(), s.vocabulary[199].as_str()),
            ("own0", "old0")
        );
        assert_eq!(
            (
                s.corrections[0].heard.as_str(),
                s.corrections[1].heard.as_str()
            ),
            ("old2", "own0")
        );
    }

    const OLD_LAYOUT: &str = r#"{"autoFix": true, "keepWords": ["jwt", " Vbh ", 5],
        "apps": [{"exe": " Game.exe ", "off": ["badge", "fix"], "layout": "04190419"},
                 {"exe": "editor.exe", "off": ["switch"]}, {"exe": "game.exe", "off": ["fix"]},
                 {"off": ["fix"]}, 7]}"#;

    fn old_layout_of(json: &str) -> Option<OldLayout> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, json).unwrap();
        let old = layout_in(dir.path());
        assert_eq!(fs::read_to_string(&file).unwrap(), json, "only read");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        old
    }

    #[test]
    fn the_old_words_kept_and_the_programs_not_fixed_in_are_read() {
        let old = old_layout_of(OLD_LAYOUT).unwrap();
        assert_eq!(old.keep_words, ["jwt", "vbh"]);
        assert_eq!(old.left_out, ["game.exe"]);
        assert!(old.auto_fix);
        // Before it had rules for programs, it had a list.
        let older = old_layout_of(r#"{"fixApps": ["Game.exe", 7]}"#).unwrap();
        assert_eq!(older.left_out, ["game.exe"]);
        assert!(older.keep_words.is_empty() && !older.auto_fix);
        let both = old_layout_of(r#"{"apps": [], "fixApps": ["game.exe"]}"#).unwrap();
        assert!(both.left_out.is_empty());
    }

    #[test]
    fn no_old_layout_without_the_old_tyts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(layout_in(&dir.path().join("nothing")).is_none());
        assert!(old_layout_of("{").is_none());
    }

    #[test]
    fn old_words_and_programs_are_added_to_the_persons_own_once() {
        let mut s = Settings::default();
        s.keep_words = vec!["jwt".into()];
        s.left_out = vec!["mine.exe".into()];
        let old = old_layout_of(OLD_LAYOUT).unwrap();
        assert_eq!(take_over_layout(&mut s, old.clone()), (1, 1));
        assert_eq!(s.keep_words, ["jwt", "vbh"]);
        assert_eq!(s.left_out, ["mine.exe", "game.exe"]);
        assert!(!s.auto_fix, "that is the person's to turn on");
        assert_eq!(take_over_layout(&mut s, old), (0, 0));
    }
}
