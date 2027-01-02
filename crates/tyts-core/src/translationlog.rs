//! The texts translated lately: translations.json in Tyts's folder.

use std::io;
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::recent::{Entry, Recent};

/// The text is the person's, so there is no `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Translated {
    /// When it was translated. No two have the same: it is also the translation's name.
    pub at: Timestamp,
    /// The codes of the languages.
    pub from: String,
    pub to: String,
    pub text: String,
    pub translation: String,
}

impl Entry for Translated {
    fn at(&self) -> Timestamp {
        self.at
    }

    fn set_at(&mut self, at: Timestamp) {
        self.at = at;
    }

    /// The same text the same way, whatever came of it.
    fn same(&self, other: &Translated) -> bool {
        self.text == other.text && self.from == other.from && self.to == other.to
    }

    const ONCE: bool = true;
}

/// 200 translations at most, none older than 30 days.
///
/// A change that could not be written is an error, and holds all the same: the list has it, and the next change that
/// can be written brings it to the disk. The errors say nothing of the texts or of where they are kept.
#[derive(Clone)]
pub struct TranslationLog(Recent<Translated>);

impl TranslationLog {
    /// A file that is no log is set aside as `.broken`, in place of an earlier one, for as long as a translation is kept.
    pub fn load(file: &Path) -> TranslationLog {
        TranslationLog::load_at(file, Timestamp::now())
    }

    fn load_at(file: &Path, now: Timestamp) -> TranslationLog {
        TranslationLog(Recent::load(file, now))
    }

    /// The newest first.
    pub fn list(&self) -> &[Translated] {
        self.0.list()
    }

    /// The same text translated the same way again only moves up, with what came of it now.
    pub fn add(&mut self, from: &str, to: &str, text: &str, translation: &str) -> io::Result<()> {
        self.add_at([from, to, text, translation], Timestamp::now())
    }

    fn add_at(
        &mut self,
        [from, to, text, translation]: [&str; 4],
        now: Timestamp,
    ) -> io::Result<()> {
        let (text, translation) = (text.trim(), translation.trim());
        if text.is_empty() || translation.is_empty() {
            return Ok(());
        }
        let entry = Translated {
            at: now,
            from: from.into(),
            to: to.into(),
            text: text.into(),
            translation: translation.into(),
        };
        self.0.add(entry, now)
    }

    pub fn remove(&mut self, at: Timestamp) -> io::Result<()> {
        self.0.remove(at)
    }

    /// Forgets every translation, those in a broken or half-written file too.
    pub fn clear(&mut self) -> io::Result<()> {
        self.0.clear()
    }

    /// The translations of a backup that are not here; how many were added. A wrong item costs only itself.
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
    use serde_json::json;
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
        let file = dir.path().join("translations.json");
        (dir, file)
    }

    fn texts(log: &TranslationLog) -> Vec<&str> {
        log.list().iter().map(|t| t.text.as_str()).collect()
    }

    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn written(file: &Path) -> Vec<Value> {
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    fn item(at: Timestamp, text: &str) -> Value {
        json!({"at": at, "from": "en", "to": "ru", "text": text, "translation": "перевод"})
    }

    /// The log's own name taken by a folder with something in it: it can be neither read nor replaced.
    fn block(file: &Path) {
        fs::create_dir(file).unwrap();
        fs::write(file.join("x"), "").unwrap();
    }

    fn unblock(file: &Path) {
        fs::remove_dir_all(file).unwrap();
    }

    // From old Tyts's tests.

    #[test]
    fn translations_are_newest_first_and_survive_a_restart() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        assert!(log.list().is_empty());
        log.add_at(["ru", "en", "Привет", "Hello"], start())
            .unwrap();
        log.add_at(["en", "ru", "Bye", "Пока"], start() + SECOND)
            .unwrap();
        assert_eq!(texts(&log), ["Bye", "Привет"]);
        let again = TranslationLog::load_at(&file, start() + SECOND);
        assert!(again.list() == log.list());
    }

    #[test]
    fn everything_of_a_translation_is_kept() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        log.add_at(["de", "ru", "  Hallo \n", " Привет  "], start())
            .unwrap();
        let kept = json!([
            {"at": start(), "from": "de", "to": "ru", "text": "Hallo", "translation": "Привет"}
        ]);
        assert_eq!(json!(log.list()), kept);
        assert_eq!(json!(written(&file)), kept);
    }

    #[test]
    fn a_text_or_a_translation_that_is_empty_is_not_kept() {
        let (dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        log.add_at(["en", "ru", "   ", "x"], start()).unwrap();
        log.add_at(["en", "ru", "x", ""], start()).unwrap();
        assert!(log.list().is_empty() && names(&dir).is_empty());
    }

    #[test]
    fn the_same_text_the_same_way_only_moves_up() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        log.add_at(["en", "ru", "one", "один"], start()).unwrap();
        log.add_at(["en", "ru", "two", "два"], start() + SECOND)
            .unwrap();
        log.add_at(["en", "ru", " one ", "раз"], start() + SECOND * 2)
            .unwrap();
        assert_eq!(texts(&log), ["one", "two"]);
        assert_eq!(log.list()[0].translation, "раз");
    }

    #[test]
    fn the_same_text_into_another_language_is_kept_apart() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        log.add_at(["en", "ru", "Hello", "Привет"], start())
            .unwrap();
        log.add_at(["en", "de", "Hello", "Hallo"], start() + SECOND)
            .unwrap();
        let to: Vec<_> = log.list().iter().map(|t| t.to.as_str()).collect();
        assert_eq!(to, ["de", "ru"]);
    }

    #[test]
    fn the_201st_translation_pushes_the_oldest_out() {
        let (_dir, file) = place();
        // Written out of order, and more than are kept.
        let old: Vec<Value> = (0..203)
            .map(|i| item(start() + SECOND * i, &format!("text {i}")))
            .collect();
        fs::write(&file, json!(old).to_string()).unwrap();
        let now = start() + SECOND * 300;
        let mut log = TranslationLog::load_at(&file, now);
        assert_eq!(log.list().len(), 200);
        assert_eq!((texts(&log)[0], texts(&log)[199]), ("text 202", "text 3"));
        assert_eq!(written(&file).len(), 200);
        log.add_at(["en", "ru", "newest", "новейшее"], now).unwrap();
        assert_eq!(log.list().len(), 200);
        assert_eq!((texts(&log)[0], texts(&log)[199]), ("newest", "text 4"));
    }

    #[test]
    fn translations_leave_after_30_days() {
        let (_dir, file) = place();
        let mut now = start();
        let mut log = TranslationLog::load_at(&file, now);
        log.add_at(["en", "ru", "old", "старое"], now).unwrap();
        now += DAY * 29;
        log.add_at(["en", "ru", "newer", "новее"], now).unwrap();
        now += DAY * 2;
        log.add_at(["en", "ru", "newest", "новейшее"], now).unwrap();
        assert_eq!(texts(&log), ["newest", "newer"]);
        now += DAY * 29;
        assert_eq!(texts(&TranslationLog::load_at(&file, now)), ["newest"]);
        assert_eq!(written(&file).len(), 1);
    }

    #[test]
    fn wrong_items_cost_only_themselves() {
        let (_dir, file) = place();
        let mut items = vec![item(start(), "x"); 3];
        items[0]["at"] = "never".into();
        items[1]["translation"].take();
        items[2]["to"] = 5.into();
        items.extend([Value::Null, 7.into(), item(start(), "kept")]);
        fs::write(&file, format!("\u{feff}{}", json!(items))).unwrap();
        assert_eq!(texts(&TranslationLog::load_at(&file, start())), ["kept"]);
    }

    #[test]
    fn a_folder_that_is_not_there_is_made() {
        let (dir, _) = place();
        let file = dir.path().join("deeper/translations.json");
        let mut log = TranslationLog::load(&file);
        log.add("en", "ru", "a", "б").unwrap();
        assert_eq!(written(&file).len(), 1);
    }

    #[test]
    fn a_backups_translations_are_added_once() {
        let (_dir, file) = place();
        let now = Timestamp::now();
        let mut log = TranslationLog::load(&file);
        log.add("en", "ru", "Hi", "Привет").unwrap();
        let backup = vec![
            item(now - DAY, "Hi"),
            item(now - DAY * 3, "Build"),
            item(now - DAY * 2, "Build"),
            item(now - DAY * 31, "Old"),
            json!({"at": now, "text": "no translation"}),
            7.into(),
        ];
        assert_eq!(log.merge(backup.clone()).unwrap(), 1);
        assert_eq!(texts(&log), ["Hi", "Build"]);
        assert_eq!(log.list()[0].translation, "Привет");
        // Of two in the backup the newer one.
        assert_eq!(log.list()[1].at, now - DAY * 2);
        assert_eq!(log.merge(backup).unwrap(), 0);
        assert!(TranslationLog::load(&file).list() == log.list());
    }

    // Tyts's own.

    #[test]
    fn a_full_log_takes_from_a_backup_only_what_has_room() {
        let (_dir, file) = place();
        let now = Timestamp::now();
        let mine: Vec<Value> = (0..199)
            .map(|i| item(now - DAY - SECOND * i, &format!("mine {i}")))
            .collect();
        fs::write(&file, json!(mine).to_string()).unwrap();
        let mut log = TranslationLog::load(&file);
        let backup = vec![item(now - DAY * 2, "older"), item(now, "a"), item(now, "b")];
        assert_eq!(log.merge(backup).unwrap(), 1);
        assert_eq!(texts(&log)[..2], ["a", "mine 0"]);
        assert_eq!(texts(&log)[199], "mine 198");
    }

    #[test]
    fn a_log_read_late_keeps_its_own_before_a_backups() {
        let (_dir, file) = place();
        let now = Timestamp::now();
        let mut mine: Vec<Value> = (0..199)
            .map(|i| item(now - DAY - SECOND * i, &format!("mine {i}")))
            .collect();
        mine[5] = item(now - DAY - SECOND * 5, "both");
        // It cannot be read: a folder has its name.
        fs::create_dir(&file).unwrap();
        let mut log = TranslationLog::load(&file);
        let backup = vec![item(now, "a"), item(now - SECOND, "b"), item(now, "both")];
        assert!(log.merge(backup).is_err());
        assert_eq!(log.list().len(), 3);
        fs::remove_dir(&file).unwrap();
        fs::write(&file, json!(mine).to_string()).unwrap();
        log.remove(log.list()[0].at).unwrap();
        let own = texts(&log).iter().filter(|t| t.starts_with("mine")).count();
        assert_eq!((own, log.list().len()), (198, 200));
        assert_eq!(texts(&log).iter().filter(|t| **t == "both").count(), 1);
        assert_eq!(texts(&log)[6], "both", "the one of the file");
    }

    #[test]
    fn a_broken_file_is_set_aside_as_it_was() {
        for bytes in [&b"{ not json"[..], b"", b"{\"at\":1}", b"[\"\xff\"]"] {
            let (dir, file) = place();
            fs::write(&file, bytes).unwrap();
            let mut log = TranslationLog::load(&file);
            assert!(log.list().is_empty());
            log.add("en", "ru", "a", "б").unwrap();
            assert_eq!(
                names(&dir),
                ["translations.json", "translations.json.broken"]
            );
            assert_eq!(fs::read(beside(&file, ".broken")).unwrap(), bytes);
        }
    }

    #[test]
    fn clear_leaves_no_translation_anywhere() {
        let (dir, file) = place();
        fs::write(&file, "broken").unwrap();
        let mut log = TranslationLog::load(&file);
        log.add("en", "ru", "gone", "ушло").unwrap();
        fs::write(beside(&file, ".new"), "half a write").unwrap();
        log.clear().unwrap();
        assert!(log.list().is_empty() && names(&dir).is_empty());
        assert!(TranslationLog::load(&file).list().is_empty());
    }

    #[test]
    fn a_removed_translation_is_the_one_meant() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load_at(&file, start());
        for text in ["one", "two", "three"] {
            // All at the same moment, and still each its own.
            log.add_at(["en", "ru", text, "x"], start()).unwrap();
        }
        log.remove(log.list()[1].at).unwrap();
        log.remove(start() - DAY).unwrap();
        assert_eq!(texts(&log), ["three", "one"]);
        assert!(TranslationLog::load_at(&file, start()).list() == log.list());
    }

    #[test]
    fn what_could_not_be_saved_stays_in_the_list() {
        let (dir, file) = place();
        let mut log = TranslationLog::load(&file);
        block(&file);
        let error = log.add("en", "ru", "secret", "секрет").unwrap_err();
        assert!(log.merge(vec![item(Timestamp::now(), "backup")]).is_err());
        assert_eq!(log.list().len(), 2);
        let said = format!("{error} {error:?}");
        assert!(!said.contains("secret") && !said.contains("translations"));
        assert_eq!(names(&dir), ["translations.json"]);
        unblock(&file);
        log.add("en", "ru", "next", "x").unwrap();
        assert_eq!(texts(&log)[0], "next");
        assert_eq!(log.list().len(), 3);
        assert!(TranslationLog::load(&file).list() == log.list());
    }

    #[test]
    fn a_file_read_late_brings_no_text_twice() {
        let (_dir, file) = place();
        block(&file);
        let mut log = TranslationLog::load_at(&file, start());
        assert!(log.add_at(["en", "ru", "a", "new"], start()).is_err());
        assert!(file.join("x").exists());
        unblock(&file);
        let items = [item(start() - DAY, "a"), item(start() - DAY, "b")];
        fs::write(&file, json!(items).to_string()).unwrap();
        log.add_at(["en", "ru", "c", "x"], start() + SECOND)
            .unwrap();
        assert_eq!(texts(&log), ["c", "a", "b"]);
        assert_eq!(log.list()[1].translation, "new");
        assert!(TranslationLog::load_at(&file, start() + SECOND).list() == log.list());
    }

    #[test]
    fn translations_from_the_future_age_and_give_way_as_others() {
        // The clock was years ahead for a while, long enough to fill the log.
        let (_dir, file) = place();
        let ahead = start() + DAY * 2000;
        let items: Vec<Value> = (0..200)
            .map(|i| item(ahead - SECOND * i, &format!("ahead {i}")))
            .collect();
        fs::write(&file, json!(items).to_string()).unwrap();
        let mut log = TranslationLog::load_at(&file, start());
        // In the same order, and none is ahead any more, on the disk too.
        assert_eq!((texts(&log)[0], texts(&log)[199]), ("ahead 0", "ahead 199"));
        assert!(log.list().iter().all(|t| t.at <= start()));
        log.add_at(["en", "ru", "new", "x"], start() + SECOND)
            .unwrap();
        let mut log = TranslationLog::load_at(&file, start() + SECOND);
        assert_eq!((texts(&log)[0], texts(&log)[199]), ("new", "ahead 198"));
        // Untouched since, they leave with their 30 days.
        assert!(
            TranslationLog::load_at(&file, start() + DAY * 31)
                .list()
                .is_empty()
        );

        // Put right while Tyts runs.
        log.add_at(["en", "ru", "ahead", "x"], ahead).unwrap();
        assert_eq!(texts(&log), ["ahead"]);
        log.add_at(["en", "ru", "now", "x"], start()).unwrap();
        assert_eq!(texts(&log), ["now", "ahead"]);
        assert!(log.list()[1].at <= start());
        assert!(TranslationLog::load_at(&file, start()).list() == log.list());
    }

    #[test]
    fn a_backup_from_the_future_does_not_push_the_new_ones_out() {
        let (_dir, file) = place();
        let mut log = TranslationLog::load(&file);
        let ahead = Timestamp::now() + DAY * 400;
        assert_eq!(log.merge(vec![item(ahead, "ahead")]).unwrap(), 1);
        log.add("en", "ru", "new", "x").unwrap();
        assert_eq!(texts(&log), ["new", "ahead"]);
        assert_eq!(texts(&TranslationLog::load(&file)), ["new", "ahead"]);
    }

    #[test]
    fn reading_the_file_drops_no_translation() {
        let (_dir, file) = place();
        let ahead = start() + DAY * 400;
        let items = [item(ahead, "a"), item(ahead + DAY, "a"), item(start(), "a")];
        fs::write(&file, json!(items).to_string()).unwrap();
        for _ in 0..2 {
            assert_eq!(TranslationLog::load_at(&file, start()).list().len(), 3);
        }
    }

    #[test]
    fn the_same_backup_brings_a_translation_once_whatever_its_time() {
        let now = Timestamp::now();
        for at in [now - DAY, now + DAY * 400] {
            let (_dir, file) = place();
            fs::write(&file, json!([item(at, "mine")]).to_string()).unwrap();
            let backup = vec![item(at, "theirs"), item(at, "theirs")];
            for added in [1, 0, 0] {
                let mut log = TranslationLog::load(&file);
                assert_eq!(log.merge(backup.clone()).unwrap(), added);
                assert_eq!(log.list().len(), 2);
            }
        }
    }
}
