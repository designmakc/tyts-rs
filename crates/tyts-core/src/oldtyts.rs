//! What the person taught old Tyts, taken over. Its folder is only read.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::corrections::{MOST_CORRECTIONS, correction_list, heard_key};
use crate::files::plain;
use crate::paths::old_tyts_dir;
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
    let bytes = fs::read(folder.join("settings.json")).ok()?;
    let mut fields: Map<String, Value> = serde_json::from_slice(plain(&bytes)).ok()?;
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
}
