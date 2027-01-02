//! A backup: one file with the settings, what was learned from typing, the phrases and the translations, to keep or
//! to take to another computer.
//!
//! The calls and the models are not in it, and neither are the fingerprints of what is typed: those are of this
//! computer alone. The texts in it are the person's, so nothing here says any of them, and there is no `Debug`.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use jiff::{Timestamp, Zoned};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::corrections::{MOST_CORRECTIONS, heard_key};
use crate::files::plain;
use crate::report::LANGUAGES;
use crate::words::{MOST_WORDS, word_key};
use crate::{Hotkey, PhraseLog, Settings, TranslationLog};

const KIND: &str = "tyts-rs-backup";
/// Goes up when an older Tyts would read the file wrong; a new setting is no reason.
const FORMAT: u64 = 1;
/// A backup is far smaller, even a full one.
const LARGEST: u64 = 50_000_000;

pub struct BackupParts<'a> {
    pub settings: &'a Settings,
    /// As tyts-layout gives it.
    pub learned: Map<String, Value>,
    pub phrases: &'a PhraseLog,
    pub translations: &'a TranslationLog,
}

/// A backup read and not yet taken in.
pub struct Backup {
    /// None: that part is damaged, and the settings here stay.
    settings: Option<Map<String, Value>>,
    learned: Map<String, Value>,
    phrases: Vec<Value>,
    translations: Vec<Value>,
}

/// Why a file is not taken in; nothing was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// The system did not let it be read.
    Unreadable,
    /// It is damaged, or cut short.
    Broken,
    /// It is something else.
    NotBackup,
    /// A newer Tyts made it, in a way this one does not know.
    Newer,
}

/// How much a backup holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupHolds {
    pub learned: usize,
    pub phrases: usize,
    pub translations: usize,
}

/// How much was added.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub phrases: usize,
    pub translations: usize,
    /// The phrases are here, but not on the disk yet.
    pub phrases_unsaved: bool,
    pub translations_unsaved: bool,
}

/// "Tyts backup 2026-12-31.json".
pub fn backup_name(at: &Zoned) -> String {
    format!("Tyts backup {}.json", at.strftime("%Y-%m-%d"))
}

/// The bytes of a backup, for `write_picked`. `FileTooLarge`: `read_backup` would not take it back.
pub fn make_backup(parts: BackupParts, version: &str, at: Timestamp) -> io::Result<Vec<u8>> {
    make_within(LARGEST, parts, version, at)
}

fn make_within(
    largest: u64,
    parts: BackupParts,
    version: &str,
    at: Timestamp,
) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(&json!({
        "kind": KIND,
        "format": FORMAT,
        "version": version,
        "at": at,
        "settings": parts.settings,
        "learned": parts.learned,
        "dictation": parts.phrases.list(),
        "translations": parts.translations.list(),
    }))?;
    if bytes.len() as u64 > largest {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// Changes nothing. A damaged part of a backup costs only itself.
pub fn read_backup(file: &Path) -> Result<Backup, BackupError> {
    read_within(LARGEST, file)
}

fn read_within(largest: u64, file: &Path) -> Result<Backup, BackupError> {
    let mut bytes = Vec::new();
    // Not by its length first: it may be anything the person picked.
    File::open(file)
        .and_then(|file| file.take(largest + 1).read_to_end(&mut bytes))
        .map_err(|_| BackupError::Unreadable)?;
    if bytes.len() as u64 > largest {
        return Err(BackupError::NotBackup);
    }
    let Ok(all) = serde_json::from_slice::<Value>(plain(&bytes)) else {
        return Err(BackupError::Broken);
    };
    let Value::Object(mut fields) = all else {
        return Err(BackupError::NotBackup);
    };
    if fields.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err(BackupError::NotBackup);
    }
    match fields.get("format").and_then(Value::as_u64) {
        Some(FORMAT) => {}
        Some(format) if format > FORMAT => return Err(BackupError::Newer),
        _ => return Err(BackupError::Broken),
    }
    Ok(Backup {
        settings: object(&mut fields, "settings"),
        learned: object(&mut fields, "learned").unwrap_or_default(),
        phrases: list(&mut fields, "dictation"),
        translations: list(&mut fields, "translations"),
    })
}

fn object(fields: &mut Map<String, Value>, name: &str) -> Option<Map<String, Value>> {
    match fields.remove(name) {
        Some(Value::Object(fields)) => Some(fields),
        _ => None,
    }
}

fn list(fields: &mut Map<String, Value>, name: &str) -> Vec<Value> {
    match fields.remove(name) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

impl Backup {
    pub fn holds(&self) -> BackupHolds {
        let lists = self.learned.values().filter_map(Value::as_array);
        BackupHolds {
            learned: lists.map(Vec::len).sum(),
            phrases: self.phrases.len(),
            translations: self.translations.len(),
        }
    }

    /// For tyts-layout to add.
    pub fn learned(&self) -> Map<String, Value> {
        self.learned.clone()
    }

    /// The settings become those of the backup. The person's lists of words and programs, the phrases and the
    /// translations are added to what is here; where the two differ on one word, what is here stays.
    /// `keep_earlier` is to come first.
    pub fn restore(
        self,
        settings: &mut Settings,
        phrases: &mut PhraseLog,
        translations: &mut TranslationLog,
    ) -> Restored {
        self.restore_on(cfg!(windows), settings, phrases, translations)
    }

    fn restore_on(
        self,
        windows: bool,
        settings: &mut Settings,
        phrases: &mut PhraseLog,
        translations: &mut TranslationLog,
    ) -> Restored {
        if let Some(fields) = self.settings {
            *settings = restored(fields, settings, windows);
        }
        let before = (phrases.list().len(), translations.list().len());
        let added = (
            phrases.merge(self.phrases),
            translations.merge(self.translations),
        );
        Restored {
            phrases_unsaved: added.0.is_err(),
            translations_unsaved: added.1.is_err(),
            // A log keeps what it could not write: what it has more of now was added all the same.
            phrases: (added.0).unwrap_or_else(|_| phrases.list().len().saturating_sub(before.0)),
            translations: (added.1)
                .unwrap_or_else(|_| translations.list().len().saturating_sub(before.1)),
        }
    }
}

/// The settings of a backup, with what is not to be lost of those here.
fn restored(backup: Map<String, Value>, here: &Settings, windows: bool) -> Settings {
    // A setting that joined after the backup was made stays as it is here.
    let mut fields = fields_of(here);
    let usual = fields_of(Settings::default());
    for (name, value) in backup {
        if let Some(value) = usable(&name, value, &usual) {
            fields.insert(name, value);
        }
    }
    let mut s = Settings::from_fields(fields);

    s.vocabulary = joined(&here.vocabulary, s.vocabulary, |line| word_key(line));
    s.vocabulary.truncate(MOST_WORDS.max(here.vocabulary.len()));
    s.keep_words = joined(&here.keep_words, s.keep_words, String::clone);
    s.left_out = joined(&here.left_out, s.left_out, String::clone);
    let known: HashSet<String> = here.corrections.iter().map(heard_key).collect();
    s.corrections.retain(|c| !known.contains(&heard_key(c)));
    // The newest are last, and the oldest leave first: the person's own are to stay.
    let room = MOST_CORRECTIONS.saturating_sub(here.corrections.len());
    let extra = s.corrections.len().saturating_sub(room);
    s.corrections.drain(..extra);
    s.corrections.extend_from_slice(&here.corrections);

    // Windows and a Mac name the layouts each in its own way. Of the other system's none is here.
    let ours = |id: &String| is_of_windows(id) == windows;
    let all = s.layouts.len();
    s.layouts.retain(ours);
    if s.layouts.is_empty() && all > 0 {
        s.layouts.clone_from(&here.layouts);
    }
    let all = s.layout_keys.len();
    s.layout_keys.retain(|id, _| ours(id));
    if s.layout_keys.is_empty() && all > 0 {
        let busy: Vec<Hotkey> = action_keys(&s)
            .into_iter()
            .filter_map(Hotkey::parse)
            .collect();
        let free = |key: &String| Hotkey::parse(key).is_none_or(|key| !busy.contains(&key));
        s.layout_keys.clone_from(&here.layout_keys);
        s.layout_keys.retain(|_, key| free(key));
    }
    s
}

/// A field of a backup, as far as this Tyts can use it; None leaves the one here. A list loses what is wrong in it
/// alone. What this Tyts does not know at all is kept for a newer one.
fn usable(name: &str, value: Value, usual: &Map<String, Value>) -> Option<Value> {
    let Some(usual) = usual.get(name) else {
        return Some(value);
    };
    let one = Map::from_iter([(name.to_owned(), value.clone())]);
    let mut read = fields_of(Settings::from_fields(one)).remove(name)?;
    let known = |code: &Value| code.as_str().is_some_and(|code| LANGUAGES.contains(&code));
    let is_key = |key: &Value| key.as_str().is_some_and(|key| Hotkey::parse(key).is_some());
    let fits = match &mut read {
        Value::Array(codes) if name == "languages" => {
            codes.retain(known);
            !codes.is_empty()
        }
        Value::Object(keys) if name == "layoutKeys" => {
            keys.retain(|_, key| is_key(key));
            true
        }
        code if name == "native" => known(code),
        key if name.ends_with("Key") => key == "" || is_key(key),
        _ => true,
    };
    // A list with nothing right in it reads as none was given.
    let tidied = match &value {
        Value::Array(_) => read.is_array() && read != *usual,
        Value::Object(_) => read.is_object() && read != *usual,
        _ => false,
    };
    (fits && (read == value || tidied)).then_some(read)
}

fn fields_of(settings: impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

/// `mine`, then those of `others` that are not among them.
fn joined(mine: &[String], others: Vec<String>, key: fn(&String) -> String) -> Vec<String> {
    let known: HashSet<String> = mine.iter().map(key).collect();
    let new = others
        .into_iter()
        .filter(|text| !known.contains(&key(text)));
    mine.iter().cloned().chain(new).collect()
}

/// Eight hex digits; a Mac's are like "com.apple.keylayout.ABC".
fn is_of_windows(layout: &str) -> bool {
    layout.len() == 8 && layout.bytes().all(|b| b.is_ascii_hexdigit())
}

fn action_keys(s: &Settings) -> [&str; 11] {
    [
        &s.window_key,
        &s.pause_key,
        &s.dictate_key,
        &s.again_key,
        &s.switch_key,
        &s.fix_key,
        &s.translate_key,
        &s.text_key,
        &s.in_place_key,
        &s.type_key,
        &s.call_key,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CallAuto, Correction, Lang, Theme};
    use jiff::tz::TimeZone;
    use std::fs;
    use tempfile::TempDir;

    const MAC: bool = false;
    const WINDOWS: bool = true;

    /// What one computer has.
    struct Place {
        dir: TempDir,
        s: Settings,
        phrases: PhraseLog,
        translations: TranslationLog,
    }

    fn place(settings: Value) -> Place {
        let dir = tempfile::tempdir().unwrap();
        let Value::Object(fields) = settings else {
            panic!("settings are fields");
        };
        Place {
            s: Settings::from_fields(fields),
            phrases: PhraseLog::load(&dir.path().join("dictation.json")),
            translations: TranslationLog::load(&dir.path().join("translations.json")),
            dir,
        }
    }

    impl Place {
        fn bytes(&self) -> Vec<u8> {
            self.bytes_within(LARGEST).unwrap()
        }

        fn bytes_within(&self, largest: u64) -> io::Result<Vec<u8>> {
            let learned = json!({"fixedOnce": [], "alwaysFix": [{"word": "ghbdtn", "lang": "ru"}],
                "myWords": [{"word": "Tyts", "lang": "en"}]});
            let parts = BackupParts {
                settings: &self.s,
                learned: learned.as_object().unwrap().clone(),
                phrases: &self.phrases,
                translations: &self.translations,
            };
            make_within(
                largest,
                parts,
                "0.6.0",
                "2026-12-31T10:00:00Z".parse().unwrap(),
            )
        }

        fn backup(&self) -> Backup {
            read(&self.bytes()).ok().unwrap()
        }

        fn restore(&mut self, backup: Backup, windows: bool) -> Restored {
            let (phrases, translations) = (&mut self.phrases, &mut self.translations);
            backup.restore_on(windows, &mut self.s, phrases, translations)
        }

        fn texts(&self) -> Vec<&str> {
            let phrases = self.phrases.list().iter().map(|p| p.text.as_str());
            let translations = self.translations.list().iter().map(|t| t.text.as_str());
            phrases.chain(translations).collect()
        }
    }

    fn read(bytes: &[u8]) -> Result<Backup, BackupError> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a backup.json");
        fs::write(&file, bytes).unwrap();
        let backup = read_backup(&file);
        assert_eq!(fs::read(&file).unwrap(), bytes, "only read");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        backup
    }

    fn json_of(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

    fn full() -> Place {
        let mut full = place(json!({
            "uiLanguage": "uk", "native": "pl", "languages": ["pl", "en"], "theme": "dark",
            "windowKey": "F8", "dictateKey": "F9", "vocabulary": ["Vorkle (воркл)"],
            "corrections": [{"heard": "зиндарр", "right": "Zindar"}], "keepWords": ["jwt"],
            "leftOut": ["game.exe"], "layouts": ["com.apple.keylayout.ABC"],
            "layoutKeys": {"com.apple.keylayout.ABC": "F10"}, "autoFix": true, "learn": false,
            "cardWidth": 600, "callAuto": "ask", "callAutoSkip": ["Zoom"], "future": {"a": 1},
        }));
        full.phrases
            .add("Привет".into(), Some("превет".into()))
            .unwrap();
        full.translations.add("en", "uk", "one", "один").unwrap();
        full
    }

    // From old Tyts's tests.

    #[test]
    fn reads_back_what_it_wrote_and_says_what_it_holds() {
        let full = full();
        let file = json_of(&full.bytes());
        assert_eq!(file["kind"], "tyts-rs-backup");
        assert_eq!(file["format"], 1);
        assert_eq!(file["version"], "0.6.0");
        assert_eq!(file["at"], "2026-12-31T10:00:00Z");
        let backup = full.backup();
        let holds = BackupHolds {
            learned: 2,
            phrases: 1,
            translations: 1,
        };
        assert_eq!(backup.holds(), holds);
        assert_eq!(backup.learned()["myWords"][0]["word"], "Tyts");
    }

    #[test]
    fn refuses_what_is_no_backup_and_skips_parts_that_are_no_lists() {
        for (text, why) in [
            ("[1, 2]", BackupError::NotBackup),
            (r#""text""#, BackupError::NotBackup),
            ("{}", BackupError::NotBackup),
            (
                r#"{"theme": "light", "windowKey": "F8"}"#,
                BackupError::NotBackup,
            ),
            (
                r#"{"kind": "tyts-backup", "settings": {}}"#,
                BackupError::NotBackup,
            ),
            ("", BackupError::Broken),
            ("\u{0}\u{1}PNG", BackupError::Broken),
            (r#"{"kind": "tyts-rs-backup"}"#, BackupError::Broken),
            (
                r#"{"kind": "tyts-rs-backup", "format": 2}"#,
                BackupError::Newer,
            ),
        ] {
            assert_eq!(read(text.as_bytes()).err(), Some(why), "{text}");
        }
        let odd = json!({"kind": KIND, "format": 1, "settings": [], "learned": 5,
            "dictation": "many", "translations": [7, {"at": "x"}]});
        let mut here = full();
        let (before, texts) = (here.s.clone(), here.texts().len());
        let backup = read(format!("\u{feff}{odd}").as_bytes()).ok().unwrap();
        assert_eq!(here.restore(backup, MAC), Restored::default());
        assert!(here.s == before);
        assert_eq!(here.texts().len(), texts);
    }

    // Tyts's own.

    #[test]
    fn a_backup_is_named_by_the_local_day() {
        let at = jiff::civil::date(2026, 12, 31).at(23, 5, 0, 0);
        let at = at.to_zoned(TimeZone::UTC).unwrap();
        assert_eq!(backup_name(&at), "Tyts backup 2026-12-31.json");
    }

    #[test]
    fn a_file_cut_short_or_not_there_is_told_apart() {
        let bytes = full().bytes();
        for part in 1..8 {
            let cut = &bytes[..bytes.len() * part / 8];
            assert_eq!(read(cut).err(), Some(BackupError::Broken));
        }
        let dir = tempfile::tempdir().unwrap();
        for nothing in [dir.path().to_owned(), dir.path().join("nothing")] {
            assert_eq!(read_backup(&nothing).err(), Some(BackupError::Unreadable));
        }
        let huge = dir.path().join("huge");
        File::create(&huge).unwrap().set_len(LARGEST + 1).unwrap();
        assert_eq!(read_backup(&huge).err(), Some(BackupError::NotBackup));
    }

    #[test]
    fn an_empty_tyts_becomes_as_the_one_backed_up() {
        let full = full();
        let mut empty = place(json!({}));
        let restored = empty.restore(full.backup(), MAC);
        let one_each = Restored {
            phrases: 1,
            translations: 1,
            ..Restored::default()
        };
        assert_eq!(restored, one_each);
        assert!(empty.s == full.s, "with what a newer Tyts wrote too");
        assert!(empty.phrases.list() == full.phrases.list());
        assert!(empty.translations.list() == full.translations.list());
        // It is on the disk.
        let again = PhraseLog::load(&empty.dir.path().join("dictation.json"));
        assert!(again.list() == full.phrases.list());

        assert_eq!(empty.restore(full.backup(), MAC), Restored::default());
        assert!(empty.s == full.s, "a second time adds nothing");
    }

    #[test]
    fn the_settings_are_replaced_and_what_the_person_gathered_since_stays() {
        let old = full().backup();
        let mut here = place(json!({
            "theme": "light", "windowKey": "F5", "pauseKey": "F6",
            "vocabulary": ["VORKLE (мой)", "Newer"], "keepWords": ["vbh"], "leftOut": ["mine.exe"],
            "corrections": [{"heard": "Зиндарр", "right": "mine"}, {"heard": "б", "right": "a"}],
        }));
        here.phrases.add("since".into(), None).unwrap();
        here.restore(old, MAC);
        let s = &here.s;
        assert_eq!((s.theme, s.ui_language), (Theme::Dark, Lang::Uk));
        assert_eq!((s.window_key.as_str(), s.pause_key.as_str()), ("F8", ""));
        assert_eq!(s.call_auto, CallAuto::Ask);
        assert_eq!(s.vocabulary, ["VORKLE (мой)", "Newer"]);
        assert_eq!(s.keep_words, ["vbh", "jwt"]);
        assert_eq!(s.left_out, ["mine.exe", "game.exe"]);
        let right: Vec<_> = s.corrections.iter().map(|c| c.right.as_str()).collect();
        assert_eq!(right, ["mine", "a"]);
        assert_eq!(here.texts(), ["since", "Привет", "one"]);
    }

    #[test]
    fn full_lists_lose_nothing_of_the_persons_own() {
        let pairs = |name: &str, n| -> Vec<Correction> {
            (0..n)
                .map(|i| Correction {
                    heard: format!("{name}{i}"),
                    right: "right".into(),
                })
                .collect()
        };
        let words = |name: &str, n| (0..n).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
        let mut other = place(json!({}));
        other.s.vocabulary = words("old", 3);
        other.s.corrections = pairs("old", 3);
        let mut here = place(json!({}));
        here.s.vocabulary = words("own", MOST_WORDS - 1);
        here.s.corrections = pairs("own", MOST_CORRECTIONS - 1);
        here.restore(other.backup(), MAC);
        let s = &here.s;
        assert_eq!(
            (s.vocabulary.len(), s.corrections.len()),
            (MOST_WORDS, MOST_CORRECTIONS)
        );
        assert_eq!(
            (
                s.vocabulary[0].as_str(),
                s.vocabulary[MOST_WORDS - 1].as_str()
            ),
            ("own0", "old0")
        );
        // The newest of the old, before the person's own.
        assert_eq!(
            (
                s.corrections[0].heard.as_str(),
                s.corrections[1].heard.as_str()
            ),
            ("old2", "own0")
        );
    }

    #[test]
    fn a_setting_the_backup_does_not_know_stays() {
        let mut file = json_of(&full().bytes());
        file["settings"]
            .as_object_mut()
            .unwrap()
            .remove("cardWidth");
        let mut here = place(json!({"cardWidth": 500}));
        here.restore(read(file.to_string().as_bytes()).ok().unwrap(), MAC);
        assert_eq!((here.s.card_width, here.s.theme), (500, Theme::Dark));
    }

    #[test]
    fn a_backup_of_a_newer_tyts_in_the_same_format_is_read() {
        let mut file = json_of(&full().bytes());
        file["version"] = "9.0.0".into();
        file["more"] = json!([1]);
        file["settings"]["newer"] = json!({"b": 2});
        file["settings"]["theme"] = "sepia".into();
        let mut here = place(json!({}));
        here.restore(read(file.to_string().as_bytes()).ok().unwrap(), MAC);
        assert_eq!(here.s.theme, Theme::System);
        assert_eq!(
            serde_json::to_value(&here.s).unwrap()["newer"],
            json!({"b": 2})
        );
    }

    #[test]
    fn layouts_of_the_other_system_are_left_there() {
        let mine =
            json!({"layouts": ["04090409"], "layoutKeys": {"04090409": "F6", "04220422": "F8"}});
        let mut here = place(mine);
        // F8 opens the window now.
        here.restore(full().backup(), WINDOWS);
        assert_eq!(here.s.layouts, ["04090409"]);
        let keys: Vec<_> = here.s.layout_keys.iter().collect();
        assert_eq!(keys, [(&"04090409".to_owned(), &"F6".to_owned())]);

        // Those of this system are taken as they are, and so is their absence.
        let mut other = place(json!({"layouts": ["com.apple.keylayout.ABC", "04190419"]}));
        here.restore(other.backup(), WINDOWS);
        assert_eq!(here.s.layouts, ["04190419"]);
        assert!(here.s.layout_keys.is_empty());
        other.s.layouts.clear();
        here.restore(other.backup(), WINDOWS);
        assert!(here.s.layouts.is_empty());
    }

    #[test]
    fn a_log_that_cannot_be_written_is_told() {
        let mut here = place(json!({}));
        let no_folder = here.dir.path().join("a file");
        fs::write(&no_folder, "").unwrap();
        here.translations = TranslationLog::load(&no_folder.join("translations.json"));
        let restored = here.restore(full().backup(), MAC);
        let told = Restored {
            phrases: 1,
            translations: 1,
            translations_unsaved: true,
            ..Restored::default()
        };
        assert_eq!(restored, told);
    }

    #[test]
    fn a_wrong_value_in_any_field_leaves_the_one_here() {
        let here = json!({
            "uiLanguage": "uk", "native": "pl", "languages": ["pl", "en"], "theme": "dark",
            "windowKey": "F1", "pauseKey": "F2", "dictateKey": "F3", "againKey": "F4",
            "dictationBadge": false, "vocabulary": ["Vorkle"],
            "corrections": [{"heard": "a", "right": "b"}], "switchKey": "F5", "fixKey": "F6",
            "layoutKeys": {"com.apple.keylayout.ABC": "F7"}, "layouts": ["com.apple.keylayout.ABC"],
            "autoFix": true, "fixTwoCaps": false, "fixCapsLock": false, "keepCaps": true,
            "fixOnPause": true, "learn": false, "keepWords": ["jwt"], "leftOut": ["game.exe"],
            "quietFullScreen": false, "translateKey": "F8", "textKey": "F9", "inPlaceKey": "F10",
            "typeKey": "F11", "cardWidth": 600, "callKey": "F12", "callAuto": "ask",
            "callAutoSkip": ["Zoom"], "callConsentSeen": true,
        });
        let usual = fields_of(Settings::default());
        let bad = [
            json!(null),
            json!(true),
            json!(0),
            json!(-1),
            json!(99_999),
            json!(1.5),
            json!(1e300),
            json!("zq"),
            json!(""),
            json!([]),
            json!([5, null]),
            json!([["zq"]]),
            json!({}),
            json!({"zq": 5}),
            json!({"com.apple.keylayout.ABC": "zq"}),
        ];
        for (name, usual) in &usual {
            let mine = &here[name];
            assert_ne!(mine, usual, "{name} is to be another one than by default");
            for bad in &bad {
                // What the field may well hold: a switch, no key, an empty list.
                let good = match (mine, bad) {
                    (Value::Bool(_), Value::Bool(_)) => true,
                    (Value::String(_), Value::String(text)) => {
                        name.ends_with("Key") && text.is_empty()
                    }
                    (Value::Array(_), Value::Array(list)) => name != "languages" && list.is_empty(),
                    (Value::Object(_), Value::Object(all)) => all.is_empty(),
                    _ => false,
                };
                if good {
                    continue;
                }
                let mut place = place(here.clone());
                let before = place.s.clone();
                let file = json!({"kind": KIND, "format": 1, "settings": {name: bad}});
                place.restore(read(file.to_string().as_bytes()).ok().unwrap(), MAC);
                assert!(place.s == before, "{name}: {bad}");
            }
        }
        // Of languages unknown here, too, only they are skipped.
        let mut place = place(here);
        let file = json!({"kind": KIND, "format": 1, "settings": {
            "native": "zq", "languages": ["zq", "de", 5], "callAutoSkip": [7, "Slack"],
            "layoutKeys": {"com.apple.keylayout.ABC": "zq", "com.apple.keylayout.US": "Alt+1"},
        }});
        place.restore(read(file.to_string().as_bytes()).ok().unwrap(), MAC);
        assert_eq!(
            (place.s.native.as_str(), &place.s.languages[..]),
            ("pl", &["de".to_owned()][..])
        );
        assert_eq!(place.s.call_auto_skip, ["Slack"]);
        assert_eq!(place.s.layout_keys.len(), 1);
        assert_eq!(place.s.layout_keys["com.apple.keylayout.US"], "Alt+1");
    }

    #[test]
    fn full_logs_let_nothing_of_the_persons_own_go() {
        let filled = |days: i64, count: usize, name: &str| {
            let place = place(json!({}));
            let at = |i: usize| {
                let seconds = days * 24 * 3600 + i64::try_from(i).unwrap();
                Timestamp::now() - jiff::SignedDuration::from_secs(seconds)
            };
            let phrases: Vec<Value> = (0..count)
                .map(|i| json!({"at": at(i), "text": format!("{name} {i}")}))
                .collect();
            let translations: Vec<Value> = (0..count)
                .map(|i| {
                    json!({"at": at(i), "from": "en", "to": "uk", "text": format!("{name} {i}"),
                        "translation": "x"})
                })
                .collect();
            let Place { dir, s, .. } = place;
            let put = |file: &str, items| {
                fs::write(dir.path().join(file), json!(items).to_string()).unwrap()
            };
            put("dictation.json", phrases);
            put("translations.json", translations);
            Place {
                phrases: PhraseLog::load(&dir.path().join("dictation.json")),
                translations: TranslationLog::load(&dir.path().join("translations.json")),
                dir,
                s,
            }
        };
        let newer = filled(1, 200, "backup");
        for (mine, added) in [(200, 0), (197, 3), (0, 200)] {
            let mut here = filled(5, mine, "mine");
            let restored = here.restore(newer.backup(), MAC);
            assert_eq!((restored.phrases, restored.translations), (added, added));
            assert_eq!(
                (here.phrases.list().len(), here.translations.list().len()),
                (200, 200)
            );
            let texts = here.texts();
            let own = texts.iter().filter(|text| text.starts_with("mine")).count();
            assert_eq!(own, mine * 2);
            // The newest first.
            if added > 0 {
                assert_eq!(texts[..3], ["backup 0", "backup 1", "backup 2"]);
            }
            let again = here.restore(newer.backup(), MAC);
            assert_eq!((again.phrases, again.translations), (0, 0));
        }
    }

    #[test]
    fn a_backup_too_large_to_be_read_is_not_made() {
        let full = full();
        let bytes = full.bytes();
        let size = bytes.len() as u64;
        assert_eq!(full.bytes_within(size).unwrap(), bytes);
        let error = full.bytes_within(size - 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
        let file = full.dir.path().join("a backup.json");
        fs::write(&file, &bytes).unwrap();
        assert!(read_within(size, &file).is_ok());
        assert_eq!(
            read_within(size - 1, &file).err(),
            Some(BackupError::NotBackup)
        );
    }
}
