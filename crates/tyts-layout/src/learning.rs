//! What Tyts learned from the person's typing, kept in learning.json in its folder, on this
//! computer only and in the form old Tyts gave it:
//! - `fixedOnce`: words fixed by hand once, as typed, and the language they went into. Fixed by
//!   hand again they move to
//! - `alwaysFix`: words fixed by themselves from then on;
//! - `myWords`: words of the person's, in no list, typed right three times: never fixed, and fixed
//!   into;
//! - `tally`: words on their way there, by a salted fingerprint only: how many times, and the day
//!   last seen. One not seen for a month is forgotten.
//!
//! The newest are first. The words kept as typed are among the settings, but change together with
//! these: a word kept is fixed no more, and one fixed by hand again is kept no more.

use std::collections::{BTreeMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tyts_core::{
    Earlier, LoadProblem, add_kept, load_fields, old_tyts_dir, read_fields, write_whole,
};

use crate::{Known, Learned, Told};

const ONCE_MOST: usize = 200;
const TALLY_MOST: usize = 2000;
const TALLY_DAYS: i64 = 30;

/// A list on the page of what was learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnedList {
    AlwaysFix,
    MyWords,
}

/// No `Debug` here and below: these are the person's words.
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Lists {
    fixed_once: Vec<Learned>,
    always_fix: Vec<Learned>,
    my_words: Vec<Learned>,
}

/// How many times a word was typed right, and the day it last was.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Seen(u32, i64);

#[derive(Serialize)]
struct Data {
    salt: String,
    #[serde(flatten)]
    lists: Lists,
    tally: BTreeMap<String, Seen>,
    /// What a newer Tyts wrote.
    #[serde(flatten)]
    unknown: Map<String, Value>,
}

/// Times are days since 1970.
pub struct Learning {
    /// None when there is a file that could not be read: it may be good, so nothing is written.
    file: Option<PathBuf>,
    data: Data,
    today: i64,
    changed: bool,
}

/// What old Tyts had learned.
#[derive(Clone)]
pub struct OldLearning(Lists);

/// None: there is no old Tyts, or it learned nothing. Its file is only read.
pub fn old_learning() -> Option<OldLearning> {
    learning_in(&old_tyts_dir()?)
}

fn learning_in(folder: &Path) -> Option<OldLearning> {
    let lists = Lists::from_fields(&mut read_fields(&folder.join("learning.json"))?);
    let any =
        !lists.fixed_once.is_empty() || !lists.always_fix.is_empty() || !lists.my_words.is_empty();
    any.then_some(OldLearning(lists))
}

impl Learning {
    pub fn load(file: PathBuf, today: i64) -> (Learning, Option<LoadProblem>) {
        let (mut fields, problem) = load_fields(&file, Earlier::Kept);
        let salt = match fields.remove("salt") {
            Some(Value::String(salt)) if !salt.is_empty() => Some(salt),
            _ => None,
        };
        let mut learning = Learning {
            file: (!matches!(problem, Some(LoadProblem::Unreadable(_)))).then_some(file),
            changed: salt.is_none(),
            data: Data {
                salt: salt.unwrap_or_else(new_salt),
                lists: Lists::from_fields(&mut fields),
                tally: tally_of(fields.remove("tally")),
                unknown: fields,
            },
            today,
        };
        learning.prune();
        (learning, problem)
    }

    /// What `Typist` told. True when its words or `keep`, the settings' words kept as typed,
    /// changed: it is to be configured again and all to be saved. Otherwise there may be something
    /// to save too, but that can wait: it comes with every few words typed.
    pub fn hear(&mut self, told: &Told, keep: &mut Vec<String>, today: i64) -> bool {
        self.today = today;
        match told {
            Told::Kept(word) => {
                let forgotten = self.unlearn(word);
                add_kept(keep, word) || forgotten
            }
            Told::Unlearn(word) => self.unlearn(word),
            Told::FixedByHand(word) => self.fixed_by_hand(word, keep),
            Told::Tally { hash, count, word } => self.typed_right(hash, *count, word.as_ref()),
            Told::NotLearned | Told::SwitchIgnored => false,
        }
    }

    fn unlearn(&mut self, word: &str) -> bool {
        let Lists {
            fixed_once,
            always_fix,
            ..
        } = &mut self.data.lists;
        let before = fixed_once.len() + always_fix.len();
        fixed_once.retain(|l| l.word != word);
        always_fix.retain(|l| l.word != word);
        let gone = fixed_once.len() + always_fix.len() < before;
        self.changed |= gone;
        gone
    }

    /// Noted the first time; the second, it is fixed always.
    fn fixed_by_hand(&mut self, word: &Learned, keep: &mut Vec<String>) -> bool {
        let Lists {
            fixed_once,
            always_fix,
            ..
        } = &mut self.data.lists;
        if always_fix.contains(word) {
            return false;
        }
        self.changed = true;
        if let Some(i) = fixed_once.iter().position(|l| l == word) {
            fixed_once.remove(i);
            always_fix.retain(|l| l.word != word.word);
            always_fix.insert(0, word.clone());
            keep.retain(|kept| *kept != word.word);
            return true;
        }
        fixed_once.insert(0, word.clone());
        fixed_once.truncate(ONCE_MOST);
        false
    }

    /// With the word when it is learned.
    fn typed_right(&mut self, hash: &str, count: u32, word: Option<&Learned>) -> bool {
        self.changed = true;
        let Some(word) = word else {
            let seen = Seen(count, self.today);
            self.data.tally.insert(hash.to_owned(), seen);
            return false;
        };
        self.data.tally.remove(hash);
        let lists = &mut self.data.lists;
        if !lists.my_words.contains(word) {
            lists.my_words.insert(0, word.clone());
        }
        lists.always_fix.retain(|l| l.word != word.word);
        true
    }

    /// What `Typist` is to know of it.
    pub fn known(&self) -> Known {
        let tally = self.data.tally.iter();
        Known {
            always: self.data.lists.always_fix.clone(),
            words: self.data.lists.my_words.clone(),
            tally: tally.map(|(hash, seen)| (hash.clone(), seen.0)).collect(),
            salt: self.data.salt.clone(),
        }
    }

    pub fn list(&self, list: LearnedList) -> &[Learned] {
        match list {
            LearnedList::AlwaysFix => &self.data.lists.always_fix,
            LearnedList::MyWords => &self.data.lists.my_words,
        }
    }

    pub fn remove(&mut self, list: LearnedList, word: &str) {
        let list = match list {
            LearnedList::AlwaysFix => &mut self.data.lists.always_fix,
            LearnedList::MyWords => &mut self.data.lists.my_words,
        };
        list.retain(|l| l.word != word);
        self.changed = true;
    }

    /// Everything goes, the fingerprints too.
    pub fn forget_all(&mut self) {
        self.data.salt = new_salt();
        self.data.lists = Lists::default();
        self.data.tally.clear();
        self.changed = true;
    }

    /// How many words `take_over` would add.
    pub fn new_in(&self, old: &OldLearning) -> usize {
        self.data.lists.clone().add(old.clone())
    }

    /// Adds what old Tyts learned, but for the words that are in some list here; how many.
    pub fn take_over(&mut self, old: OldLearning) -> usize {
        let added = self.data.lists.add(old);
        self.changed |= added > 0;
        added
    }

    /// Writes the file when there is something new. After a failure the next call tries again.
    pub fn save(&mut self) -> io::Result<()> {
        let Some(file) = self.file.as_ref().filter(|_| self.changed) else {
            return Ok(());
        };
        let file = file.clone();
        self.prune();
        write_whole(&file, &serde_json::to_vec_pretty(&self.data)?)?;
        self.changed = false;
        Ok(())
    }

    /// Fingerprints not seen for too long go, and past the limit the oldest.
    fn prune(&mut self) {
        let tally = &mut self.data.tally;
        tally.retain(|_, seen| self.today.saturating_sub(seen.1) <= TALLY_DAYS);
        let extra = tally.len().saturating_sub(TALLY_MOST);
        if extra > 0 {
            let mut days: Vec<(i64, String)> =
                tally.iter().map(|(h, seen)| (seen.1, h.clone())).collect();
            days.sort_unstable();
            for (_, hash) in &days[..extra] {
                tally.remove(hash);
            }
        }
    }
}

impl Lists {
    /// The lists taken out of the fields of a file, but for what is no word.
    fn from_fields(fields: &mut Map<String, Value>) -> Lists {
        let mut list = |name| match fields.remove(name) {
            Some(Value::Array(items)) => items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .filter(|l: &Learned| !l.word.is_empty() && !l.lang.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        Lists {
            fixed_once: list("fixedOnce"),
            always_fix: list("alwaysFix"),
            my_words: list("myWords"),
        }
    }

    /// Adds to the end of each list the words that are in none; how many.
    fn add(&mut self, OldLearning(old): OldLearning) -> usize {
        let all = [&self.fixed_once, &self.always_fix, &self.my_words];
        let mut known: HashSet<String> =
            all.into_iter().flatten().map(|l| l.word.clone()).collect();
        let mut added = 0;
        for (list, old) in [
            (&mut self.my_words, old.my_words),
            (&mut self.always_fix, old.always_fix),
            (&mut self.fixed_once, old.fixed_once),
        ] {
            let before = list.len();
            list.extend(old.into_iter().filter(|l| known.insert(l.word.clone())));
            added += list.len() - before;
        }
        let extra = self.fixed_once.len().saturating_sub(ONCE_MOST);
        self.fixed_once.truncate(ONCE_MOST);
        added.saturating_sub(extra)
    }
}

fn tally_of(fields: Option<Value>) -> BTreeMap<String, Seen> {
    let Some(Value::Object(fields)) = fields else {
        return BTreeMap::new();
    };
    let seen = |(hash, v)| Some((hash, serde_json::from_value(v).ok()?));
    fields.into_iter().filter_map(seen).collect()
}

/// 32 hex digits from the system's randomness, by way of the keys std gives each hash map. No
/// secret (it stands in the same file): it is only to be another one on each computer.
fn new_salt() -> String {
    let random = || RandomState::new().hash_one(0u8);
    format!("{:016x}{:016x}", random(), random())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    const TODAY: i64 = 100;

    fn word(word: &str, lang: &str) -> Learned {
        Learned {
            word: word.into(),
            lang: lang.into(),
        }
    }

    fn by_hand(text: &str, lang: &str) -> Told {
        Told::FixedByHand(word(text, lang))
    }

    fn tally(hash: &str, count: u32, learned: Option<Learned>) -> Told {
        Told::Tally {
            hash: hash.into(),
            count,
            word: learned,
        }
    }

    fn pairs(list: &[Learned]) -> Vec<(&str, &str)> {
        list.iter()
            .map(|l| (l.word.as_str(), l.lang.as_str()))
            .collect()
    }

    fn fresh() -> (TempDir, PathBuf, Learning) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("learning.json");
        let (learning, problem) = Learning::load(file.clone(), TODAY);
        assert!(problem.is_none());
        (dir, file, learning)
    }

    fn holding(text: &str) -> (TempDir, PathBuf, Learning) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("learning.json");
        fs::write(&file, text).unwrap();
        let (learning, problem) = Learning::load(file.clone(), TODAY);
        assert!(problem.is_none());
        (dir, file, learning)
    }

    fn json(file: &Path) -> Value {
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn a_word_fixed_by_hand_twice_is_fixed_always() {
        let (_dir, _, mut s) = fresh();
        let keep = &mut vec!["vs".to_owned(), "jwt".to_owned()];
        assert!(!s.hear(&by_hand("vs", "ru"), keep, TODAY));
        assert!(s.known().always.is_empty());
        assert_eq!(keep.len(), 2, "kept as typed until then");
        assert!(s.hear(&by_hand("vs", "ru"), keep, TODAY));
        assert_eq!(pairs(&s.known().always), [("vs", "ru")]);
        assert_eq!(pairs(s.list(LearnedList::AlwaysFix)), [("vs", "ru")]);
        assert_eq!(*keep, ["jwt"], "and kept no more");
        assert!(!s.hear(&by_hand("vs", "ru"), keep, TODAY), "known already");
        assert_eq!(s.known().always.len(), 1);
    }

    #[test]
    fn a_word_fixed_always_goes_into_one_language() {
        let (_dir, _, mut s) = fresh();
        for lang in ["ru", "uk", "ru", "uk"] {
            s.hear(&by_hand("vs", lang), &mut vec![], TODAY);
        }
        assert_eq!(pairs(&s.known().always), [("vs", "uk")]);
    }

    #[test]
    fn a_word_kept_as_typed_is_fixed_no_more() {
        let (_dir, _, mut s) = fresh();
        let keep = &mut vec![];
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        assert!(s.hear(&Told::Kept("vs".into()), keep, TODAY));
        assert!(s.known().always.is_empty());
        assert_eq!(*keep, ["vs"]);
        assert!(!s.hear(&Told::Kept("vs".into()), keep, TODAY));
        // Noted once it goes too, and a word never learned is only kept.
        s.hear(&by_hand("yf", "ru"), keep, TODAY);
        assert!(s.hear(&Told::Kept("yf".into()), keep, TODAY));
        assert!(!s.hear(&by_hand("yf", "ru"), keep, TODAY));
        assert!(s.hear(&Told::Kept("rfr".into()), keep, TODAY));
        assert_eq!(*keep, ["vs", "yf", "rfr"]);
    }

    #[test]
    fn a_learned_fix_found_wrong_is_forgotten_but_not_kept() {
        let (_dir, _, mut s) = fresh();
        let keep = &mut vec![];
        assert!(!s.hear(&Told::Unlearn("vs".into()), keep, TODAY));
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        assert!(s.hear(&Told::Unlearn("vs".into()), keep, TODAY));
        assert!(s.known().always.is_empty() && keep.is_empty());
        assert!(!s.hear(&Told::NotLearned, keep, TODAY));
        assert!(!s.hear(&Told::SwitchIgnored, keep, TODAY));
    }

    #[test]
    fn a_word_of_the_persons_is_kept_by_its_fingerprint_until_it_is_learned() {
        let (_dir, file, mut s) = fresh();
        let keep = &mut vec![];
        assert!(!s.hear(&tally("abc", 1, None), keep, TODAY));
        s.save().unwrap();
        assert_eq!(json(&file)["tally"], serde_json::json!({ "abc": [1, 100] }));
        assert_eq!(s.known().tally, [("abc".to_owned(), 1)].into());
        s.hear(&by_hand("tyts", "ru"), keep, TODAY);
        s.hear(&by_hand("tyts", "ru"), keep, TODAY);
        assert!(s.hear(&tally("abc", 3, Some(word("tyts", "en"))), keep, TODAY));
        assert_eq!(pairs(&s.known().words), [("tyts", "en")]);
        assert_eq!(pairs(s.list(LearnedList::MyWords)), [("tyts", "en")]);
        assert!(s.known().tally.is_empty());
        assert!(s.known().always.is_empty(), "in one list at a time");
        s.hear(&tally("abc", 3, Some(word("tyts", "en"))), keep, TODAY);
        assert_eq!(s.known().words.len(), 1);
    }

    #[test]
    fn fingerprints_unseen_for_a_month_are_forgotten() {
        let (_dir, file, mut s) = fresh();
        s.hear(&tally("old", 1, None), &mut vec![], TODAY);
        s.hear(&tally("again", 1, None), &mut vec![], TODAY);
        s.hear(&tally("again", 2, None), &mut vec![], TODAY + 1);
        s.hear(&tally("new", 1, None), &mut vec![], TODAY + 31);
        s.save().unwrap();
        let left = |s: &Learning| {
            let mut left: Vec<String> = s.known().tally.into_keys().collect();
            left.sort();
            left
        };
        assert_eq!(left(&s), ["again", "new"]);
        // While Tyts was not running, too.
        let (s, _) = Learning::load(file, TODAY + 60);
        assert_eq!(left(&s), ["new"]);
    }

    #[test]
    fn the_lists_that_grow_by_themselves_have_an_end() {
        let (_dir, file, mut s) = fresh();
        for i in 0..205 {
            s.hear(&by_hand(&format!("w{i}"), "ru"), &mut vec![], TODAY);
        }
        for i in 0..2005 {
            let day = if i < 5 { TODAY } else { TODAY + 1 };
            s.hear(&tally(&format!("h{i}"), 1, None), &mut vec![], day);
        }
        s.save().unwrap();
        let once = json(&file)["fixedOnce"].as_array().unwrap().clone();
        assert_eq!(once.len(), 200);
        assert_eq!(once[0]["word"], "w204");
        let left = s.known().tally;
        assert_eq!(left.len(), 2000);
        assert!((0..5).all(|i| !left.contains_key(&format!("h{i}"))));
    }

    #[test]
    fn forgetting_all_takes_everything_and_a_new_salt() {
        let (_dir, file, mut s) = fresh();
        let keep = &mut vec!["jwt".to_owned()];
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        s.hear(&by_hand("vs", "ru"), keep, TODAY);
        s.hear(&by_hand("yf", "ru"), keep, TODAY);
        s.hear(&tally("a", 1, None), keep, TODAY);
        s.hear(&tally("b", 3, Some(word("tyts", "en"))), keep, TODAY);
        let salt = s.known().salt;
        s.forget_all();
        s.save().unwrap();
        let known = s.known();
        assert!(known.always.is_empty() && known.words.is_empty() && known.tally.is_empty());
        assert_ne!(known.salt, salt);
        assert_eq!(json(&file)["fixedOnce"], serde_json::json!([]));
        assert_eq!(*keep, ["jwt"]);
    }

    #[test]
    fn a_word_is_taken_out_of_its_list() {
        let (_dir, file, mut s) = fresh();
        for text in ["vs", "vs", "yf", "yf"] {
            s.hear(&by_hand(text, "ru"), &mut vec![], TODAY);
        }
        s.hear(&tally("b", 3, Some(word("vs", "en"))), &mut vec![], TODAY);
        s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY);
        s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY);
        s.save().unwrap();
        s.remove(LearnedList::AlwaysFix, "vs");
        assert_eq!(pairs(s.list(LearnedList::AlwaysFix)), [("yf", "ru")]);
        assert_eq!(pairs(s.list(LearnedList::MyWords)), [("vs", "en")]);
        s.remove(LearnedList::MyWords, "vs");
        s.save().unwrap();
        let (s, _) = Learning::load(file, TODAY);
        assert!(s.known().words.is_empty());
        assert_eq!(s.known().always.len(), 1);
    }

    #[test]
    fn it_is_read_back_from_its_file() {
        let (_dir, file, mut s) = fresh();
        s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY);
        s.save().unwrap();
        // Noted once before Tyts was closed.
        let (mut again, _) = Learning::load(file, TODAY);
        assert_eq!(again.known().salt, s.known().salt);
        assert!(again.hear(&by_hand("vs", "ru"), &mut vec![], TODAY));
    }

    #[test]
    fn each_computer_has_a_salt_of_its_own_and_keeps_it() {
        let (_dir, file, mut s) = fresh();
        let salt = s.known().salt;
        assert!(salt.len() == 32 && salt.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(salt, fresh().2.known().salt);
        s.save().unwrap();
        assert_eq!(json(&file)["salt"], salt.as_str());
    }

    /// Written by old Tyts, but for the words.
    const OLD: &str = r#"{
  "salt": "00112233445566778899aabbccddeeff",
  "fixedOnce": [
    {
      "word": "yf",
      "lang": "ru"
    }
  ],
  "alwaysFix": [
    {
      "word": "vs",
      "lang": "ru"
    }
  ],
  "myWords": [
    {
      "word": "tyts",
      "lang": "en"
    }
  ],
  "tally": {
    "0123456789abcdef": [
      2,
      99
    ]
  }
}
"#;

    #[test]
    fn the_file_has_the_form_of_the_old_one() {
        let (_dir, file, mut s) = holding(OLD);
        let known = s.known();
        assert_eq!(known.salt, "00112233445566778899aabbccddeeff");
        assert_eq!(pairs(&known.always), [("vs", "ru")]);
        assert_eq!(pairs(&known.words), [("tyts", "en")]);
        assert_eq!(known.tally, [("0123456789abcdef".to_owned(), 2)].into());
        s.save().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), OLD, "nothing to write");
        s.hear(&by_hand("rfr", "ru"), &mut vec![], TODAY);
        s.save().unwrap();
        let mut expected: Value = serde_json::from_str(OLD).unwrap();
        expected["fixedOnce"] = serde_json::json!([
            { "word": "rfr", "lang": "ru" }, { "word": "yf", "lang": "ru" }]);
        assert_eq!(json(&file), expected);
    }

    #[test]
    fn a_wrong_entry_costs_only_itself_and_what_is_unknown_stays() {
        let (_dir, file, mut s) = holding(
            r#"{"salt": 5, "fixedOnce": "junk", "future": {"a": [1]},
                "alwaysFix": [{"word": "vs", "lang": "ru"}, {"word": "", "lang": "ru"},
                    {"word": "yf"}, 7, {"word": "yf", "lang": ""}],
                "myWords": [null, {"word": "tyts", "lang": "en", "more": 1}],
                "tally": {"a": [1, 99], "b": [1], "c": "x", "d": [-1, 99], "e": [1, 99, 5]}}"#,
        );
        assert_eq!(pairs(&s.known().always), [("vs", "ru")]);
        assert_eq!(pairs(&s.known().words), [("tyts", "en")]);
        assert_eq!(s.known().tally.get("a"), Some(&1));
        assert!(
            ["b", "c", "d"]
                .iter()
                .all(|k| !s.known().tally.contains_key(*k))
        );
        assert_eq!(s.known().salt.len(), 32);
        s.save().unwrap();
        assert_eq!(json(&file)["future"], serde_json::json!({ "a": [1] }));
    }

    #[test]
    fn a_broken_file_is_set_aside_and_nothing_of_it_lost() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("learning.json");
        fs::write(&file, "{\"salt\": ").unwrap();
        let (mut s, problem) = Learning::load(file.clone(), TODAY);
        let Some(LoadProblem::Broken { kept }) = problem else {
            panic!("{problem:?}")
        };
        s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY);
        s.save().unwrap();
        assert_eq!(kept, dir.path().join("learning.json.broken"));
        assert_eq!(fs::read_to_string(kept).unwrap(), "{\"salt\": ");
        assert_eq!(json(&file)["fixedOnce"][0]["word"], "vs");
    }

    #[test]
    fn a_file_broken_again_leaves_the_earlier_ones() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("learning.json");
        for (name, text) in [
            ("learning.json.broken", "{1"),
            ("learning.json.broken-2", "{2"),
            ("learning.json.broken-3", "{3"),
        ] {
            fs::write(&file, text).unwrap();
            let (mut s, problem) = Learning::load(file.clone(), TODAY);
            let Some(LoadProblem::Broken { kept }) = problem else {
                panic!("{problem:?}")
            };
            assert_eq!(kept, dir.path().join(name));
            s.save().unwrap();
        }
        for (name, text) in [("broken", "{1"), ("broken-2", "{2"), ("broken-3", "{3")] {
            let kept = dir.path().join(format!("learning.json.{name}"));
            assert_eq!(fs::read_to_string(kept).unwrap(), text);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("learning.json");
        fs::create_dir(&file).unwrap();
        let (mut s, problem) = Learning::load(file.clone(), TODAY);
        assert!(matches!(problem, Some(LoadProblem::Unreadable(_))));
        // Learning goes on, in memory.
        s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY);
        assert!(s.hear(&by_hand("vs", "ru"), &mut vec![], TODAY));
        s.forget_all();
        s.save().unwrap();
        assert!(file.is_dir());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file_and_is_tried_again() {
        let (dir, file, mut s) = holding(OLD);
        let way = dir.path().join("learning.json.new");
        fs::create_dir(&way).unwrap();
        s.hear(&by_hand("vs", "uk"), &mut vec![], TODAY);
        assert!(s.save().is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), OLD);
        fs::remove_dir(&way).unwrap();
        s.save().unwrap();
        assert_eq!(json(&file)["fixedOnce"][0]["lang"], "uk");
    }

    #[test]
    fn what_old_tyts_learned_is_added_unless_a_list_here_has_the_word() {
        let old = tempfile::tempdir().unwrap();
        let there = old.path().join("learning.json");
        let text = r#"{"salt": "old", "tally": {"a": [2, 99]}, "fixedOnce": "junk",
            "alwaysFix": [{"word": "ghbdtn", "lang": "ru"}, {"word": "tyts", "lang": "ru"}],
            "myWords": [{"word": "figma", "lang": "en"}]}"#;
        fs::write(&there, text).unwrap();
        let found = learning_in(old.path()).unwrap();
        assert_eq!(fs::read_to_string(&there).unwrap(), text, "only read");
        assert_eq!(fs::read_dir(old.path()).unwrap().count(), 1);

        let (_dir, file, mut s) = fresh();
        s.hear(&tally("h", 3, Some(word("tyts", "en"))), &mut vec![], TODAY);
        assert_eq!(s.new_in(&found), 2);
        assert_eq!(s.take_over(found.clone()), 2);
        assert_eq!((s.new_in(&found), s.take_over(found)), (0, 0));
        assert_eq!(pairs(s.list(LearnedList::AlwaysFix)), [("ghbdtn", "ru")]);
        assert_eq!(
            pairs(s.list(LearnedList::MyWords)),
            [("tyts", "en"), ("figma", "en")]
        );
        assert!(s.known().tally.is_empty() && s.known().salt != "old");
        s.save().unwrap();
        assert_eq!(Learning::load(file, TODAY).0.known().words.len(), 2);
    }

    #[test]
    fn nothing_is_taken_where_nothing_was_learned() {
        let dir = tempfile::tempdir().unwrap();
        assert!(learning_in(&dir.path().join("nothing")).is_none());
        for text in [
            "{",
            r#"{"salt": "a", "alwaysFix": [], "tally": {"a": [1, 99]}}"#,
        ] {
            fs::write(dir.path().join("learning.json"), text).unwrap();
            assert!(learning_in(dir.path()).is_none());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
