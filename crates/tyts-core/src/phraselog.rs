//! The phrases dictated lately: dictation.json in Tyts's folder.

use std::io;
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::recent::{Entry, Recent};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phrase {
    /// When it was said. No two phrases have the same: it is also the phrase's name.
    pub at: Timestamp,
    /// What was typed, or what the person made of it since.
    pub text: String,
    /// What was recognized, when that is something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
}

impl Entry for Phrase {
    fn at(&self) -> Timestamp {
        self.at
    }

    fn set_at(&mut self, at: Timestamp) {
        self.at = at;
    }

    /// Heard as the same: the person may have fixed one of the two since.
    fn same(&self, other: &Phrase) -> bool {
        fn heard(p: &Phrase) -> &String {
            p.heard.as_ref().unwrap_or(&p.text)
        }
        heard(self) == heard(other)
    }

    const ONCE: bool = false;
}

/// 200 phrases at most, none older than 30 days.
///
/// A change that could not be written is an error, and holds all the same: the list has it, and the next change that
/// can be written brings it to the disk. The errors say nothing of the phrases or of where they are kept.
#[derive(Clone)]
pub struct PhraseLog(Recent<Phrase>);

impl PhraseLog {
    /// A file that is no log is set aside as `.broken`, in place of an earlier one, for as long as a phrase is kept.
    pub fn load(file: &Path) -> PhraseLog {
        PhraseLog::load_at(file, Timestamp::now())
    }

    fn load_at(file: &Path, now: Timestamp) -> PhraseLog {
        PhraseLog(Recent::load(file, now))
    }

    /// The newest first.
    pub fn list(&self) -> &[Phrase] {
        self.0.list()
    }

    /// `heard`: what was recognized, before the person's words and corrections.
    pub fn add(&mut self, text: String, heard: Option<String>) -> io::Result<()> {
        self.add_at(text, heard, Timestamp::now())
    }

    fn add_at(&mut self, text: String, heard: Option<String>, now: Timestamp) -> io::Result<()> {
        let heard = heard.filter(|h| *h != text);
        let at = now;
        self.0.add(Phrase { at, text, heard }, now)
    }

    /// The phrase as the person corrected it; what was heard stays. An empty text changes nothing.
    pub fn fix(&mut self, at: Timestamp, text: &str) -> io::Result<()> {
        let text = text.trim();
        let Some(p) = self.0.find(at) else {
            return Ok(());
        };
        if text.is_empty() || p.text == text {
            return Ok(());
        }
        let was = std::mem::replace(&mut p.text, text.into());
        p.heard = p.heard.take().or(Some(was)).filter(|h| h != text);
        self.0.save(Timestamp::now())
    }

    pub fn remove(&mut self, at: Timestamp) -> io::Result<()> {
        self.0.remove(at)
    }

    /// Forgets every phrase, those in a broken or half-written file too.
    pub fn clear(&mut self) -> io::Result<()> {
        self.0.clear()
    }

    /// The phrases of a backup that are not here; how many were added. One fixed since stays as the person fixed it.
    /// A wrong item costs only itself.
    pub fn merge(&mut self, items: Vec<Value>) -> io::Result<usize> {
        self.0.merge(items, Timestamp::now())
    }

    /// An error: there is a file that cannot be read, and nothing is written until it can be.
    pub fn ready(&mut self) -> io::Result<()> {
        self.0.ready(Timestamp::now())
    }

    /// Writes the list as it is here, whatever the file has.
    pub fn write_back(&mut self) -> io::Result<()> {
        self.0.save(Timestamp::now())
    }

    /// The last change is not on the disk.
    pub fn is_unsaved(&self) -> bool {
        self.0.is_unsaved()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::beside;
    use jiff::SignedDuration;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    const SECOND: SignedDuration = SignedDuration::from_secs(1);
    const DAY: SignedDuration = SignedDuration::from_hours(24);

    fn start() -> Timestamp {
        "2026-10-28T12:00:00Z".parse().unwrap()
    }

    fn place() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dictation.json");
        (dir, file)
    }

    fn texts(log: &PhraseLog) -> Vec<&str> {
        log.list().iter().map(|p| p.text.as_str()).collect()
    }

    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The log's own name taken by a folder with something in it: it can be neither read nor replaced.
    fn block(file: &Path) {
        fs::create_dir(file).unwrap();
        fs::write(file.join("x"), "").unwrap();
    }

    fn unblock(file: &Path) {
        fs::remove_dir_all(file).unwrap();
    }

    #[test]
    fn phrases_are_newest_first_and_survive_a_restart() {
        let (dir, file) = place();
        let mut log = PhraseLog::load_at(&file, start());
        assert!(log.list().is_empty());
        log.add_at("first".into(), Some("first".into()), start())
            .unwrap();
        log.add_at("Tyts".into(), Some("тиц".into()), start() + SECOND)
            .unwrap();
        assert_eq!(texts(&log), ["Tyts", "first"]);
        assert_eq!(log.list()[0].heard.as_deref(), Some("тиц"));
        // Said as it was typed: nothing more to keep.
        assert_eq!(log.list()[1].heard, None);
        let again = PhraseLog::load_at(&file, start() + SECOND);
        assert_eq!(again.list(), log.list());
        assert_eq!(names(&dir), ["dictation.json"]);
    }

    #[test]
    fn the_201st_phrase_pushes_the_oldest_out() {
        let (_dir, file) = place();
        let old: Vec<Value> = (0..200)
            .map(|i| json!({"at": start() + SECOND * i, "text": format!("phrase {i}")}))
            .collect();
        fs::write(&file, json!(old).to_string()).unwrap();
        let now = start() + SECOND * 300;
        let mut log = PhraseLog::load_at(&file, now);
        assert_eq!(log.list().len(), 200);
        log.add_at("newest".into(), None, now).unwrap();
        assert_eq!(log.list().len(), 200);
        assert_eq!(texts(&log)[0], "newest");
        assert_eq!(texts(&log)[199], "phrase 1");
    }

    #[test]
    fn phrases_leave_after_30_days() {
        let (_dir, file) = place();
        let mut now = start();
        let mut log = PhraseLog::load_at(&file, now);
        log.add_at("old".into(), None, now).unwrap();
        now += DAY * 29;
        log.add_at("newer".into(), None, now).unwrap();
        now += DAY * 2;
        log.add_at("newest".into(), None, now).unwrap();
        assert_eq!(texts(&log), ["newest", "newer"]);
        now += DAY * 29;
        assert_eq!(texts(&PhraseLog::load_at(&file, now)), ["newest"]);
        let kept: Vec<Value> = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn a_broken_file_is_set_aside_as_it_was() {
        for bytes in [&b"{ not json"[..], b"", b"{}", b"[\"\xff\"]"] {
            let (dir, file) = place();
            fs::write(&file, bytes).unwrap();
            fs::write(beside(&file, ".broken"), "an earlier one").unwrap();
            let mut log = PhraseLog::load(&file);
            assert!(log.list().is_empty());
            assert_eq!(names(&dir), ["dictation.json.broken"]);
            assert_eq!(fs::read(beside(&file, ".broken")).unwrap(), bytes);
            log.add("next".into(), None).unwrap();
            assert_eq!(names(&dir), ["dictation.json", "dictation.json.broken"]);
        }
    }

    #[test]
    fn wrong_items_cost_only_themselves() {
        let (_dir, file) = place();
        let items = json!([
            {"at": "never", "text": "x"}, {"at": start(), "text": 5}, 7,
            {"at": start(), "text": "y", "heard": 1}, {"at": start(), "mode": "type", "text": "good"},
        ]);
        fs::write(&file, format!("\u{feff}{items}")).unwrap();
        assert_eq!(texts(&PhraseLog::load_at(&file, start())), ["good"]);
    }

    #[test]
    fn a_broken_copy_leaves_after_30_days_too() {
        let (dir, file) = place();
        let broken = beside(&file, ".broken");
        fs::write(&broken, "phrases").unwrap();
        let now = Timestamp::now();
        PhraseLog::load_at(&file, now + DAY * 29);
        assert_eq!(names(&dir), ["dictation.json.broken"]);
        PhraseLog::load_at(&file, now + DAY * 31);
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn clear_leaves_no_phrase_anywhere() {
        let (dir, file) = place();
        fs::write(&file, "broken phrases").unwrap();
        let mut log = PhraseLog::load(&file);
        log.add("gone".into(), None).unwrap();
        fs::write(beside(&file, ".new"), "half a write").unwrap();
        log.clear().unwrap();
        assert!(log.list().is_empty() && names(&dir).is_empty());
        log.clear().unwrap();
        assert!(PhraseLog::load(&file).list().is_empty());
    }

    #[test]
    fn a_phrase_that_could_not_be_saved_stays_in_the_list() {
        let (dir, file) = place();
        let mut log = PhraseLog::load(&file);
        block(&file);
        let secret = "a secret phrase";
        let error = log.add(secret.into(), None).unwrap_err();
        assert_eq!(texts(&log), [secret]);
        let said = format!("{error} {error:?}");
        assert!(
            !said.contains("secret") && !said.contains("dictation"),
            "{said}"
        );
        assert_eq!(names(&dir), ["dictation.json"]);
        // The next write that works brings it along.
        unblock(&file);
        log.add("next".into(), None).unwrap();
        assert_eq!(texts(&PhraseLog::load(&file)), ["next", secret]);
    }

    #[test]
    fn a_log_that_could_not_be_read_is_not_overwritten() {
        let (dir, file) = place();
        let good = json!([{"at": start(), "text": "before"}]).to_string();
        block(&file);
        let mut log = PhraseLog::load_at(&file, start());
        assert!(log.add_at("one".into(), None, start() + SECOND).is_err());
        assert!(file.join("x").exists());
        unblock(&file);
        fs::write(&file, good).unwrap();
        log.add_at("two".into(), None, start() + SECOND * 2)
            .unwrap();
        assert_eq!(texts(&log), ["two", "one", "before"]);
        assert_eq!(
            PhraseLog::load_at(&file, start() + SECOND * 2).list(),
            log.list()
        );
        assert_eq!(names(&dir), ["dictation.json"]);
    }

    #[test]
    fn a_fix_keeps_what_was_heard() {
        let (_dir, file) = place();
        let mut log = PhraseLog::load_at(&file, start());
        log.add_at("открой тицц".into(), None, start()).unwrap();
        let before = log.list()[0].clone();
        log.fix(before.at, " открой Tyts ").unwrap();
        let fixed = Phrase {
            at: before.at,
            text: "открой Tyts".into(),
            heard: Some("открой тицц".into()),
        };
        assert_eq!(PhraseLog::load_at(&file, start()).list(), [fixed]);
        log.fix(before.at, "  ").unwrap();
        log.fix(before.at + SECOND, "another").unwrap();
        assert_eq!(texts(&log), ["открой Tyts"]);
        log.fix(before.at, "открой тицц").unwrap();
        assert_eq!(log.list(), [before]);
    }

    #[test]
    fn a_removed_phrase_is_the_one_meant() {
        let (_dir, file) = place();
        let mut log = PhraseLog::load_at(&file, start());
        for text in ["one", "two", "three"] {
            // All at the same moment, and still each its own.
            log.add_at(text.into(), None, start()).unwrap();
        }
        assert_eq!(texts(&log), ["three", "two", "one"]);
        log.remove(log.list()[1].at).unwrap();
        log.remove(start() - DAY).unwrap();
        assert_eq!(texts(&log), ["three", "one"]);
        assert_eq!(texts(&PhraseLog::load_at(&file, start())), ["three", "one"]);
    }

    /// Every phrase has a name of its own: a fix or a removal of one leaves the others.
    fn each_alone(file: &Path, now: Timestamp, expected: &[&str]) {
        let mut log = PhraseLog::load_at(file, now);
        assert_eq!(texts(&log), expected);
        let ats: Vec<_> = log.list().iter().map(|p| p.at).collect();
        assert!(ats.windows(2).all(|w| w[0] > w[1]), "{ats:?}");
        for (i, at) in ats.iter().enumerate() {
            log.fix(*at, &format!("fixed {i}")).unwrap();
        }
        let fixed: Vec<_> = (0..ats.len()).map(|i| format!("fixed {i}")).collect();
        assert_eq!(texts(&log), fixed);
        log.remove(ats[1]).unwrap();
        assert_eq!(log.list().len(), ats.len() - 1);
        assert!(!texts(&log).contains(&"fixed 1"));
        assert_eq!(PhraseLog::load_at(file, now).list(), log.list());
    }

    #[test]
    fn phrases_of_one_moment_in_the_file_are_told_apart() {
        let (_dir, file) = place();
        let nano = SignedDuration::from_nanos(1);
        // "d" is where the first one moved would land.
        let items = json!([
            {"at": start(), "text": "a"}, {"at": start(), "text": "b"}, {"at": start(), "text": "c"},
            {"at": start() - nano, "text": "d"}, {"at": start() - SECOND, "text": "e"},
        ]);
        fs::write(&file, items.to_string()).unwrap();
        each_alone(&file, start(), &["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn a_phrase_of_the_same_moment_in_a_file_read_late_is_told_apart() {
        let (_dir, file) = place();
        block(&file);
        let mut log = PhraseLog::load_at(&file, start());
        assert!(log.add_at("here".into(), None, start()).is_err());
        let shown = log.list()[0].at;
        unblock(&file);
        let items =
            json!([{"at": start(), "text": "file"}, {"at": start() - SECOND, "text": "older"}]);
        fs::write(&file, items.to_string()).unwrap();
        log.fix(shown, "here still").unwrap();
        // The one the window may be showing keeps its name.
        assert_eq!(log.list()[0].at, shown);
        each_alone(&file, start(), &["here still", "file", "older"]);
    }

    #[test]
    fn a_phrase_on_the_screen_keeps_its_name_when_the_file_is_read_late() {
        let (_dir, file) = place();
        block(&file);
        let mut log = PhraseLog::load_at(&file, start());
        assert!(log.add_at("a".into(), None, start()).is_err());
        assert!(log.add_at("b".into(), None, start()).is_err());
        let (a, b) = (log.list()[1].at, log.list()[0].at);
        assert_eq!(b, a + SignedDuration::from_nanos(1));
        unblock(&file);
        fs::write(&file, json!([{"at": b, "text": "c"}]).to_string()).unwrap();
        log.fix(b, "b fixed").unwrap();
        assert_eq!(texts(&log), ["b fixed", "a", "c"]);
        log.remove(a).unwrap();
        assert_eq!(texts(&log), ["b fixed", "c"]);
        assert_eq!(PhraseLog::load_at(&file, start()).list(), log.list());
    }

    #[test]
    fn a_moment_at_the_edge_of_time_is_no_trouble() {
        let (_dir, file) = place();
        let items = json!([
            {"at": Timestamp::MIN, "text": "a"}, {"at": Timestamp::MIN, "text": "b"},
            {"at": Timestamp::MAX, "text": "c"}, {"at": Timestamp::MAX, "text": "d"},
        ]);
        fs::write(&file, items.to_string()).unwrap();
        each_alone(&file, start(), &["c", "d"]);
    }

    #[test]
    fn a_broken_log_of_phrases_past_their_time_is_not_kept() {
        for (days, left) in [(31, &[][..]), (29, &["dictation.json.broken"])] {
            let (dir, file) = place();
            fs::write(&file, "broken phrases").unwrap();
            let past = std::time::Duration::from_secs(days * 24 * 60 * 60);
            let out = fs::File::options().write(true).open(&file).unwrap();
            out.set_modified(std::time::SystemTime::now() - past)
                .unwrap();
            drop(out);
            assert!(PhraseLog::load(&file).list().is_empty());
            assert_eq!(names(&dir), left);
        }
    }

    #[test]
    fn a_backups_phrases_are_added_once_and_fixes_stay() {
        let (_dir, file) = place();
        let now = Timestamp::now();
        let mut log = PhraseLog::load(&file);
        log.add("открой тицц".into(), None).unwrap();
        log.add("Tyts".into(), Some("тиц".into())).unwrap();
        let mut backup = vec![json!(log.list()[0]), json!(log.list()[1])];
        backup.extend([
            json!({"at": now - DAY, "mode": "english", "text": "Hello", "heard": "Привет"}),
            json!({"at": now - DAY * 31, "text": "old"}),
            json!({"at": "never", "text": "x"}),
        ]);
        log.fix(log.list()[1].at, "открой Tyts").unwrap();
        log.fix(log.list()[0].at, "Тиць").unwrap();
        assert_eq!(log.merge(backup.clone()).unwrap(), 1);
        assert_eq!(texts(&log), ["Тиць", "открой Tyts", "Hello"]);
        assert_eq!(log.merge(backup).unwrap(), 0);
        assert_eq!(PhraseLog::load(&file).list(), log.list());
    }

    #[test]
    fn a_phrase_from_the_future_leaves_after_30_days_too() {
        let (_dir, file) = place();
        let items = json!([{"at": start() + DAY * 400, "text": "ahead"}]);
        fs::write(&file, items.to_string()).unwrap();
        let mut log = PhraseLog::load_at(&file, start());
        log.add_at("new".into(), None, start() + SECOND).unwrap();
        assert_eq!(texts(&log), ["new", "ahead"]);
        let later = start() + DAY * 30 + SECOND;
        assert_eq!(texts(&PhraseLog::load_at(&file, later)), ["new"]);
    }

    #[test]
    fn phrases_heard_alike_are_all_read() {
        // From the future both get the time of now; at one moment they are in the file already.
        for (a, b) in [(DAY * 400, DAY * 401), (DAY * 400, DAY * 400), (-DAY, -DAY)] {
            let (_dir, file) = place();
            let items = json!([
                {"at": start() + a, "text": "открой тицц"},
                {"at": start() + b, "text": "открой Tyts", "heard": "открой тицц"},
            ]);
            fs::write(&file, items.to_string()).unwrap();
            for _ in 0..3 {
                let log = PhraseLog::load_at(&file, start());
                let mut both = texts(&log);
                both.sort();
                assert_eq!(both, ["открой Tyts", "открой тицц"]);
            }
        }
        // And when the clock is put right while Tyts runs.
        let (_dir, file) = place();
        let mut log = PhraseLog::load_at(&file, start());
        let ahead = start() + DAY * 400;
        log.add_at("тицц".into(), None, ahead).unwrap();
        log.add_at("Tyts".into(), Some("тицц".into()), ahead + SECOND)
            .unwrap();
        log.add_at("now".into(), None, start()).unwrap();
        assert_eq!(texts(&log), ["now", "Tyts", "тицц"]);
    }

    #[test]
    fn the_same_backup_brings_a_phrase_once_whatever_its_time() {
        let now = Timestamp::now();
        for at in [now - DAY, now + DAY * 400] {
            let (_dir, file) = place();
            let mine = json!([{"at": at, "text": "mine"}]);
            fs::write(&file, mine.to_string()).unwrap();
            let backup = vec![
                json!({"at": at, "text": "theirs"}),
                json!({"at": at, "text": "their other"}),
            ];
            for added in [2, 0, 0] {
                let mut log = PhraseLog::load(&file);
                assert_eq!(log.merge(backup.clone()).unwrap(), added);
                assert_eq!(log.list().len(), 3);
                // Fixed here after the backup was made.
                if added > 0 {
                    let theirs = log.list().iter().find(|p| p.text == "theirs").unwrap().at;
                    log.fix(theirs, "fixed").unwrap();
                }
                assert!(texts(&log).contains(&"fixed") && !texts(&log).contains(&"theirs"));
            }
        }
    }

    #[test]
    fn a_backup_from_the_future_keeps_what_was_heard_alike() {
        let (_dir, file) = place();
        let ahead = Timestamp::now() + DAY * 400;
        let backup = vec![
            json!({"at": ahead, "text": "тицц"}),
            json!({"at": ahead + DAY, "text": "Tyts", "heard": "тицц"}),
        ];
        for added in [2, 0, 0] {
            let mut log = PhraseLog::load(&file);
            assert_eq!(log.merge(backup.clone()).unwrap(), added);
            assert_eq!(texts(&log), ["Tyts", "тицц"]);
        }
    }

    #[test]
    fn a_phrase_said_again_another_day_is_another_phrase() {
        let (_dir, file) = place();
        let mut log = PhraseLog::load(&file);
        log.add("yes".into(), None).unwrap();
        let backup = vec![json!({"at": Timestamp::now() - DAY, "text": "yes"})];
        assert_eq!(log.merge(backup.clone()).unwrap(), 1);
        assert_eq!(log.merge(backup).unwrap(), 0);
        assert_eq!(texts(&log), ["yes", "yes"]);
    }

    #[test]
    fn it_knows_that_it_is_not_on_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dictation.json");
        let mut log = PhraseLog::load(&file);
        assert!(!log.is_unsaved());
        let new = dir.path().join("dictation.json.new");
        fs::create_dir_all(new.join("full")).unwrap();
        assert!(log.add("one".into(), None).is_err() && log.is_unsaved());
        assert!(log.write_back().is_err() && log.is_unsaved());
        fs::remove_dir_all(new).unwrap();
        assert!(log.write_back().is_ok() && !log.is_unsaved());
        assert_eq!(PhraseLog::load(&file).list()[0].text, "one");
    }
}
