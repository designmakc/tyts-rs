//! What the person has, replaced whole or not at all: restored from a backup, or the settings reset.
//!
//! It works on copies, on a thread of the disk's own. Meanwhile nobody else may write these files:
//! see `jobs`.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use tyts_core::{
    Backup, BackupHolds, PhraseLog, Settings, TranslationLog, keep_earlier as copy_earlier,
};
use tyts_layout::Learning;

/// All that a backup holds, and where it is kept.
#[derive(Clone)]
pub struct Here {
    pub settings: Settings,
    /// None: there is no place for the settings, or they could not be read and are to stay.
    pub settings_file: Option<PathBuf>,
    /// The last change of the settings is not on the disk.
    pub settings_unsaved: bool,
    pub learning: Learning,
    pub learning_unsaved: bool,
    /// None: there is no place for them.
    pub phrases: Option<PhraseLog>,
    /// None: the disk has not lent them yet.
    pub translations: Option<TranslationLog>,
}

pub enum With {
    Backup(Box<Backup>),
    Reset,
}

/// What came of it. In all but the last the files are what they were.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Came {
    /// With how much was added.
    Done(BackupHolds),
    /// The settings could not be put aside.
    NotKept,
    /// Something could not be written.
    NotReplaced,
    /// Nor could everything be put back.
    Partly,
}

/// The files that are written, in this order: the settings last, as the lists only grow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Learned,
    Logs,
    Settings,
    PutBack(File),
}

/// In the order they are put back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum File {
    Learned,
    Phrases,
    Translations,
    Settings,
}

/// Those that may be others now.
#[derive(Default)]
struct Written {
    learned: bool,
    phrases: bool,
    translations: bool,
    settings: bool,
}

/// What is to be here from now on, and what came of it.
pub fn replace(with: With, here: Here) -> (Here, Came) {
    by_steps(with, here, |_| {})
}

/// `before` is called before each step.
fn by_steps(with: With, mut here: Here, mut before: impl FnMut(Step)) -> (Here, Came) {
    if matches!(with, With::Backup(_)) {
        if here.phrases.is_none() {
            return (here, Came::NotKept);
        }
        if here.ready().inspect_err(failed).is_err() {
            return (here, Came::NotReplaced);
        }
    }
    if !here.put_aside() {
        return (here, Came::NotKept);
    }
    let mut new = here.clone();
    let mut written = Written::default();
    let came = catch_unwind(AssertUnwindSafe(|| {
        new.become_other(with, &mut written, &mut before)
    }));
    match came {
        Ok(Ok(added)) => return (new, Came::Done(added)),
        Ok(Err(e)) => failed(&e),
        Err(_) => tyts_core::log!("the replacing broke"),
    }
    let came = if here.put_back(&written, &mut before) {
        Came::NotReplaced
    } else {
        Came::Partly
    };
    (here, came)
}

fn failed(e: &io::Error) {
    tyts_core::log!("not everything could be replaced: {}", e.kind());
}

fn check(unsaved: bool) -> io::Result<()> {
    if unsaved {
        return Err(io::Error::other("not written"));
    }
    Ok(())
}

impl Here {
    /// An error: a list is there that cannot be read, so it could not be put back.
    fn ready(&mut self) -> io::Result<()> {
        if let Some(phrases) = &mut self.phrases {
            phrases.ready()?;
        }
        let translations = self.translations.as_mut();
        translations.map_or(Ok(()), TranslationLog::ready)
    }

    /// What is not on the disk is tried once more.
    pub fn write_again(&mut self) {
        if let Some(file) = &self.settings_file {
            self.settings_unsaved = self.settings_unsaved && self.settings.save(file).is_err();
        }
        self.learning_unsaved = self.learning_unsaved && self.learning.save().is_err();
        let phrases = self.phrases.as_mut().filter(|log| log.is_unsaved());
        // It knows what came of it.
        let _ = phrases.map(PhraseLog::write_back);
    }

    /// Before others replace the settings. False: they could not be put aside, and are to stay.
    fn put_aside(&mut self) -> bool {
        let Some(file) = &self.settings_file else {
            return false;
        };
        // The copy is made of the file.
        if self.settings_unsaved && self.settings.save(file).is_err() {
            return false;
        }
        self.settings_unsaved = false;
        copy_earlier(file).is_ok()
    }

    fn become_other(
        &mut self,
        with: With,
        written: &mut Written,
        before: &mut impl FnMut(Step),
    ) -> io::Result<BackupHolds> {
        let mut added = BackupHolds {
            learned: 0,
            phrases: 0,
            translations: 0,
        };
        match with {
            With::Reset => self.settings.reset(),
            With::Backup(backup) => {
                before(Step::Learned);
                added.learned = self.learning.add_backup(backup.learned());
                written.learned = added.learned > 0;
                // A file is changed whole or stays: one that failed needs no putting back.
                self.learning
                    .save()
                    .inspect_err(|_| written.learned = false)?;
                before(Step::Logs);
                let (Some(phrases), Some(translations)) =
                    (&mut self.phrases, &mut self.translations)
                else {
                    return Err(io::ErrorKind::NotFound.into());
                };
                (written.phrases, written.translations) = (true, true);
                let rest = backup.restore(&mut self.settings, phrases, translations);
                written.phrases = rest.phrases > 0 && !rest.phrases_unsaved;
                written.translations = rest.translations > 0 && !rest.translations_unsaved;
                check(rest.phrases_unsaved || rest.translations_unsaved)?;
                (added.phrases, added.translations) = (rest.phrases, rest.translations);
            }
        }
        before(Step::Settings);
        let Some(file) = &self.settings_file else {
            return Err(io::ErrorKind::NotFound.into());
        };
        written.settings = true;
        self.settings
            .save(file)
            .inspect_err(|_| written.settings = false)?;
        Ok(added)
    }

    /// The files become what they were. False: not all of them; the next change tries again.
    fn put_back(&mut self, written: &Written, before: &mut impl FnMut(Step)) -> bool {
        // Each is tried, whatever happened to the one before.
        let mut back = |file, work: &mut dyn FnMut() -> io::Result<()>| {
            let came = catch_unwind(AssertUnwindSafe(|| {
                before(Step::PutBack(file));
                work()
            }));
            came.unwrap_or_else(|_| Err(io::Error::other("it broke")))
                .inspect_err(|e| tyts_core::log!("{file:?} not put back: {}", e.kind()))
                .is_ok()
        };
        let learned = !written.learned || back(File::Learned, &mut || self.learning.write_back());
        let phrases = !written.phrases
            || back(File::Phrases, &mut || {
                self.phrases.as_mut().map_or(Ok(()), PhraseLog::write_back)
            });
        let translations = !written.translations
            || back(File::Translations, &mut || {
                let log = self.translations.as_mut();
                log.map_or(Ok(()), TranslationLog::write_back)
            });
        let settings = !written.settings
            || back(File::Settings, &mut || {
                let file = self.settings_file.as_ref();
                file.map_or(Ok(()), |file| self.settings.save(file))
            });
        self.learning_unsaved |= !learned;
        self.settings_unsaved |= !settings;
        learned && phrases && translations && settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    use serde_json::json;
    use tempfile::TempDir;
    use tyts_core::{BackupParts, make_backup, read_backup};
    use tyts_layout::LearnedList;

    const FILES: [&str; 4] = [
        "learning.json",
        "dictation.json",
        "translations.json",
        "settings.json",
    ];

    /// What one computer has, all invented.
    fn place(key: &str, word: &str) -> (TempDir, Here) {
        let dir = tempfile::tempdir().unwrap();
        let file = |name| dir.path().join(name);
        let mut learning = Learning::load(file("learning.json"), 20_000).0;
        let words = json!({ "alwaysFix": [{ "word": word, "lang": "uk" }] });
        learning.add_backup(words.as_object().unwrap().clone());
        learning.save().unwrap();
        let mut phrases = PhraseLog::load(&file("dictation.json"));
        phrases.add(format!("the {word} waits"), None).unwrap();
        let mut translations = TranslationLog::load(&file("translations.json"));
        translations.add("en", "uk", word, "чапля").unwrap();
        let mut settings = Settings::default();
        settings.dictate_key = key.into();
        settings.save(&file("settings.json")).unwrap();
        let here = Here {
            settings,
            settings_file: Some(file("settings.json")),
            settings_unsaved: false,
            learning,
            learning_unsaved: false,
            phrases: Some(phrases),
            translations: Some(translations),
        };
        (dir, here)
    }

    fn backup() -> With {
        let (dir, here) = place("F9", "heron");
        let parts = BackupParts {
            settings: &here.settings,
            learned: here.learning.for_backup(),
            phrases: here.phrases.as_ref().unwrap(),
            translations: here.translations.as_ref().unwrap(),
        };
        let file = dir.path().join("backup.json");
        fs::write(
            &file,
            make_backup(parts, "1", jiff::Timestamp::now()).unwrap(),
        )
        .unwrap();
        With::Backup(Box::new(read_backup(&file).ok().unwrap()))
    }

    fn files(dir: &Path) -> Vec<serde_json::Value> {
        let read = |name| serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap();
        FILES.into_iter().map(read).collect()
    }

    /// A folder with something in it where a file is written first: the write fails.
    fn block(dir: &Path, name: &str) {
        fs::create_dir_all(dir.join(format!("{name}.new")).join("full")).unwrap();
    }

    fn stays(here: &Here) {
        assert_eq!(here.settings.dictate_key, "F7");
        let learned = here.learning.list(LearnedList::AlwaysFix);
        assert_eq!(learned.len(), 1);
        assert_eq!(here.phrases.as_ref().unwrap().list().len(), 1);
        assert_eq!(here.translations.as_ref().unwrap().list().len(), 1);
    }

    #[test]
    fn everything_becomes_what_the_backup_has_and_keeps_its_own() {
        let (dir, here) = place("F7", "fog");
        let (new, came) = replace(backup(), here);
        let one_each = BackupHolds {
            learned: 1,
            phrases: 1,
            translations: 1,
        };
        assert_eq!(came, Came::Done(one_each));
        assert_eq!(new.settings.dictate_key, "F9");
        assert_eq!(new.phrases.unwrap().list().len(), 2);
        let files = files(dir.path());
        assert_eq!(files[0]["alwaysFix"].as_array().unwrap().len(), 2);
        assert_eq!(files[1].as_array().unwrap().len(), 2);
        assert_eq!(files[2].as_array().unwrap().len(), 2);
        assert_eq!(files[3]["dictateKey"], "F9");
    }

    #[test]
    fn a_failure_at_any_file_leaves_all_of_them_as_they_were() {
        for name in FILES {
            let (dir, here) = place("F7", "fog");
            let before = files(dir.path());
            block(dir.path(), name);
            let (here, came) = replace(backup(), here);
            assert_eq!(came, Came::NotReplaced, "{name}");
            assert!(files(dir.path()) == before, "{name}");
            stays(&here);
            assert!(!here.settings_unsaved && !here.learning_unsaved);
        }
        let (dir, here) = place("F7", "fog");
        let before = files(dir.path());
        block(dir.path(), "settings.json");
        let (here, came) = replace(With::Reset, here);
        assert_eq!(came, Came::NotReplaced);
        assert!(files(dir.path()) == before);
        stays(&here);
    }

    #[test]
    fn a_break_at_any_step_leaves_all_as_it_was() {
        for at in [Step::Learned, Step::Logs, Step::Settings] {
            let (dir, here) = place("F7", "fog");
            let before = files(dir.path());
            let (here, came) = by_steps(backup(), here, |step| assert_ne!(step, at));
            assert_eq!(came, Came::NotReplaced, "{at:?}");
            assert!(files(dir.path()) == before, "{at:?}");
            stays(&here);
        }
    }

    #[test]
    fn what_could_not_be_put_back_is_told_and_the_rest_is_back() {
        for name in &FILES[..3] {
            let (dir, here) = place("F7", "fog");
            let before = files(dir.path());
            block(dir.path(), "settings.json");
            let (here, came) = by_steps(backup(), here, |step| {
                // The first that is put back.
                if step == Step::PutBack(File::Learned) {
                    block(dir.path(), name);
                }
            });
            assert_eq!(came, Came::Partly, "{name}");
            stays(&here);
            assert_eq!(here.learning_unsaved, *name == "learning.json");
            let after = files(dir.path());
            for (i, one) in FILES.iter().enumerate() {
                assert_eq!(after[i] == before[i], one != name, "{name}: {one}");
            }
            let earlier = fs::read(dir.path().join("settings.json.earlier")).unwrap();
            assert!(String::from_utf8(earlier).unwrap().contains("\"F7\""));
        }
    }

    /// All four were written, and the last step broke.
    #[test]
    fn a_break_at_putting_one_back_leaves_only_that_one() {
        let each = [
            File::Learned,
            File::Phrases,
            File::Translations,
            File::Settings,
        ];
        for (at, broken) in each.into_iter().enumerate() {
            let (dir, mut here) = place("F7", "fog");
            let before = files(dir.path());
            let (other, _) = replace(backup(), here.clone());
            let new = files(dir.path());
            assert!((0..4).all(|i| new[i] != before[i]));
            drop(other);
            let all = Written {
                learned: true,
                phrases: true,
                translations: true,
                settings: true,
            };
            let done = here.put_back(&all, &mut |step| assert_ne!(step, Step::PutBack(broken)));
            assert!(!done, "{broken:?}");
            let after = files(dir.path());
            for i in 0..4 {
                let is = if i == at { &new[i] } else { &before[i] };
                assert!(after[i] == *is, "{broken:?}: {}", FILES[i]);
            }
            stays(&here);
            assert_eq!(here.learning_unsaved, broken == File::Learned);
            assert_eq!(here.settings_unsaved, broken == File::Settings);
        }
    }

    #[test]
    fn a_break_at_any_step_of_the_putting_back_is_told() {
        for broken in [File::Learned, File::Phrases, File::Translations] {
            let (dir, here) = place("F7", "fog");
            block(dir.path(), "settings.json");
            let (here, came) = by_steps(backup(), here, |step| {
                assert_ne!(step, Step::PutBack(broken));
            });
            assert_eq!(came, Came::Partly, "{broken:?}");
            stays(&here);
        }
    }

    /// Such a list could not be put back.
    #[test]
    fn a_list_that_cannot_be_read_stops_it_before_anything_is_written() {
        for name in ["dictation.json", "translations.json"] {
            let (dir, mut here) = place("F7", "fog");
            fs::remove_file(dir.path().join(name)).unwrap();
            fs::create_dir(dir.path().join(name)).unwrap();
            here.phrases = Some(PhraseLog::load(&dir.path().join("dictation.json")));
            here.translations = Some(TranslationLog::load(&dir.path().join("translations.json")));
            let (_, came) = replace(backup(), here);
            assert_eq!(came, Came::NotReplaced, "{name}");
            assert!(!dir.path().join("settings.json.earlier").exists());
            let learned = fs::read_to_string(dir.path().join("learning.json")).unwrap();
            assert!(!learned.contains("heron"));
        }
    }

    #[test]
    fn what_was_not_on_the_disk_yet_is_put_aside_too() {
        let (dir, mut here) = place("F7", "fog");
        here.settings.dictate_key = "F6".into();
        here.settings_unsaved = true;
        let (here, came) = replace(With::Reset, here);
        assert!(matches!(came, Came::Done(_)));
        assert!(!here.settings_unsaved);
        let earlier = fs::read_to_string(dir.path().join("settings.json.earlier")).unwrap();
        assert!(earlier.contains("\"F6\""));
    }
}
