//! The person's settings: settings.json in Tyts's folder.

use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, io, mem};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::corrections::correction_list;
use crate::files::{Earlier, LoadProblem, beside, load_fields, write_whole};
use crate::words::vocabulary_lines;
use crate::{Correction, Lang};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// What Tyts does when a call takes the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CallAuto {
    Off,
    Ask,
    Record,
}

/// A field joins together with the feature that reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub ui_language: Lang,
    /// A code, not a `Lang`: translation and the layouts know more languages than Tyts speaks.
    pub native: String,
    /// The codes of every language the person uses, their own included.
    pub languages: Vec<String>,
    pub theme: Theme,
    /// Check GitHub for a stable release. Installation always needs a separate yes.
    pub auto_updates: bool,
    /// The key that opens the window, as `Hotkey::parse` reads it; empty for none.
    pub window_key: String,
    /// The key that pauses Tyts and resumes it; empty for none.
    pub pause_key: String,
    /// The key that types what is said; empty for none.
    pub dictate_key: String,
    /// The key that types the last phrase once more; empty for none.
    pub again_key: String,
    /// Whether the recording badge is shown; an error is shown either way.
    pub dictation_badge: bool,
    /// Words to spell, a line each, as in old Tyts: "Tyts (тиц, тыц)".
    pub vocabulary: Vec<String>,
    /// What dictation learned from the person's own fixes, the newest last.
    pub corrections: Vec<Correction>,
    /// The key that switches to the next of `layouts`; empty for none.
    pub switch_key: String,
    /// The key that types the last words again in the right layout; empty for none.
    pub fix_key: String,
    /// The key of a layout's own, by the layout's id as the system names it.
    pub layout_keys: BTreeMap<String, String>,
    /// The layouts the keys go through, by id, in order; empty: those of the person's languages.
    pub layouts: Vec<String>,
    /// Words typed in the wrong layout are fixed as one types.
    pub auto_fix: bool,
    /// So are two capitals at a word's start.
    pub fix_two_caps: bool,
    /// And a word typed with Caps Lock left on.
    pub fix_caps_lock: bool,
    /// Words in capitals are left as typed.
    pub keep_caps: bool,
    /// A word is fixed after a pause too, not only when it ends.
    pub fix_on_pause: bool,
    /// Tyts learns from what is typed.
    pub learn: bool,
    /// Words never fixed by themselves, in lower case.
    pub keep_words: Vec<String>,
    /// Programs where nothing is fixed as one types or switched, in lower case.
    pub left_out: Vec<String>,
    /// The layouts are left alone while a program fills the screen.
    pub quiet_full_screen: bool,
    /// The key that translates the selection in a card; empty for none.
    pub translate_key: String,
    /// The key that translates the text in a piece of the screen; empty for none.
    pub text_key: String,
    /// The key that puts the translation in place of the selection; empty for none.
    pub in_place_key: String,
    /// The key that opens an empty card to type a text into; empty for none.
    pub type_key: String,
    /// How wide the person made the card, in points.
    pub card_width: u32,
    /// The key that starts and stops the recording of a call; empty for none.
    pub call_key: String,
    pub call_auto: CallAuto,
    /// The call programs `call_auto` leaves alone, by name; those only a newer Tyts knows are kept.
    pub call_auto_skip: Vec<String>,
    /// The person was told once of the others' consent.
    pub call_consent_seen: bool,
    /// What a newer Tyts wrote: kept, so that going back a version loses nothing.
    #[serde(flatten)]
    unknown: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            ui_language: Lang::En,
            native: "uk".into(),
            languages: ["en", "ru", "uk"].map(String::from).into(),
            theme: Theme::System,
            auto_updates: true,
            window_key: String::new(),
            pause_key: String::new(),
            dictate_key: String::new(),
            again_key: String::new(),
            dictation_badge: true,
            vocabulary: Vec::new(),
            corrections: Vec::new(),
            switch_key: String::new(),
            fix_key: String::new(),
            layout_keys: BTreeMap::new(),
            layouts: Vec::new(),
            auto_fix: false,
            fix_two_caps: true,
            fix_caps_lock: true,
            keep_caps: false,
            fix_on_pause: false,
            learn: true,
            keep_words: Vec::new(),
            left_out: Vec::new(),
            quiet_full_screen: true,
            translate_key: String::new(),
            text_key: String::new(),
            in_place_key: String::new(),
            type_key: String::new(),
            card_width: 440,
            call_key: String::new(),
            call_auto: CallAuto::Off,
            call_auto_skip: Vec::new(),
            call_consent_seen: false,
            unknown: Map::new(),
        }
    }
}

impl Settings {
    pub fn load(file: &Path) -> (Settings, Option<LoadProblem>) {
        let (fields, problem) = load_fields(file, Earlier::Replaced);
        (Settings::from_fields(fields), problem)
    }

    /// All as it came, but for the person's languages and what they wrote or taught.
    pub fn reset(&mut self) {
        *self = Settings {
            ui_language: self.ui_language,
            native: mem::take(&mut self.native),
            languages: mem::take(&mut self.languages),
            vocabulary: mem::take(&mut self.vocabulary),
            corrections: mem::take(&mut self.corrections),
            keep_words: mem::take(&mut self.keep_words),
            ..Settings::default()
        };
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        write_whole(file, &serde_json::to_vec_pretty(self)?)
    }

    /// Field by field: a wrong value costs only its own field.
    pub(crate) fn from_fields(mut fields: Map<String, Value>) -> Settings {
        let usual = Settings::default();
        Settings {
            ui_language: take(&mut fields, "uiLanguage").unwrap_or(usual.ui_language),
            native: take(&mut fields, "native")
                .and_then(code)
                .unwrap_or(usual.native),
            languages: take(&mut fields, "languages")
                .map(codes)
                .filter(|l| !l.is_empty())
                .unwrap_or(usual.languages),
            theme: take(&mut fields, "theme").unwrap_or(usual.theme),
            auto_updates: take(&mut fields, "autoUpdates").unwrap_or(usual.auto_updates),
            window_key: key(take(&mut fields, "windowKey")),
            pause_key: key(take(&mut fields, "pauseKey")),
            dictate_key: key(take(&mut fields, "dictateKey")),
            again_key: key(take(&mut fields, "againKey")),
            dictation_badge: take(&mut fields, "dictationBadge").unwrap_or(usual.dictation_badge),
            vocabulary: take(&mut fields, "vocabulary")
                .map(vocabulary_lines)
                .unwrap_or_default(),
            corrections: take(&mut fields, "corrections")
                .map(correction_list)
                .unwrap_or_default(),
            switch_key: key(take(&mut fields, "switchKey")),
            fix_key: key(take(&mut fields, "fixKey")),
            layout_keys: take(&mut fields, "layoutKeys")
                .map(keys_by_layout)
                .unwrap_or_default(),
            layouts: strings(take(&mut fields, "layouts"), trimmed),
            auto_fix: take(&mut fields, "autoFix").unwrap_or(usual.auto_fix),
            fix_two_caps: take(&mut fields, "fixTwoCaps").unwrap_or(usual.fix_two_caps),
            fix_caps_lock: take(&mut fields, "fixCapsLock").unwrap_or(usual.fix_caps_lock),
            keep_caps: take(&mut fields, "keepCaps").unwrap_or(usual.keep_caps),
            fix_on_pause: take(&mut fields, "fixOnPause").unwrap_or(usual.fix_on_pause),
            learn: take(&mut fields, "learn").unwrap_or(usual.learn),
            keep_words: strings(take(&mut fields, "keepWords"), lower),
            left_out: strings(take(&mut fields, "leftOut"), lower),
            quiet_full_screen: take(&mut fields, "quietFullScreen")
                .unwrap_or(usual.quiet_full_screen),
            translate_key: key(take(&mut fields, "translateKey")),
            text_key: key(take(&mut fields, "textKey")),
            in_place_key: key(take(&mut fields, "inPlaceKey")),
            type_key: key(take(&mut fields, "typeKey")),
            card_width: take(&mut fields, "cardWidth").map_or(usual.card_width, card_width),
            call_key: key(take(&mut fields, "callKey")),
            call_auto: take(&mut fields, "callAuto").unwrap_or(usual.call_auto),
            call_auto_skip: strings(take(&mut fields, "callAutoSkip"), trimmed),
            call_consent_seen: take(&mut fields, "callConsentSeen")
                .unwrap_or(usual.call_consent_seen),
            unknown: fields,
        }
    }
}

/// Copies the settings to `settings.json.earlier`, in place of an earlier copy, before others replace them. Nothing to
/// copy is no error.
pub fn keep_earlier(settings_file: &Path) -> io::Result<()> {
    match fs::read(settings_file) {
        Ok(bytes) => write_whole(&beside(settings_file, ".earlier"), &bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The field taken out of `fields`; None when it is missing or of another kind.
fn take<T: DeserializeOwned>(fields: &mut Map<String, Value>, name: &str) -> Option<T> {
    serde_json::from_value(fields.remove(name)?).ok()
}

fn trimmed(text: &str) -> String {
    text.trim().to_owned()
}

/// The form of a word kept, a program and a language's code.
pub(crate) fn lower(text: &str) -> String {
    text.trim().to_lowercase()
}

fn code(v: Value) -> Option<String> {
    Some(lower(v.as_str()?)).filter(|code| !code.is_empty())
}

fn codes(items: Vec<Value>) -> Vec<String> {
    strings(Some(items), lower)
}

/// The texts among `items`, tidied by `form`, each once.
pub(crate) fn strings(items: Option<Vec<Value>>, form: fn(&str) -> String) -> Vec<String> {
    let mut texts = Vec::new();
    for text in items.iter().flatten().filter_map(Value::as_str).map(form) {
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    texts
}

/// Only the layouts that have a key.
fn keys_by_layout(keys: Map<String, Value>) -> BTreeMap<String, String> {
    keys.into_iter()
        .map(|(id, v)| (trimmed(&id), trimmed(v.as_str().unwrap_or_default())))
        .filter(|(id, key)| !id.is_empty() && !key.is_empty())
        .collect()
}

/// No key is set by default, so a wrong one is none.
fn key(v: Option<String>) -> String {
    v.unwrap_or_default().trim().to_owned()
}

/// Between the narrowest and the widest card that is still of use.
fn card_width(width: f64) -> u32 {
    width.clamp(320.0, 1200.0).round() as u32
}

/// Adds a word to those kept as typed; false when it is there already or is none.
pub fn add_kept(words: &mut Vec<String>, word: &str) -> bool {
    let word = lower(word);
    let new = !word.is_empty() && !words.contains(&word);
    if new {
        words.push(word);
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// A folder with a settings.json holding `bytes`.
    fn holding(bytes: impl AsRef<[u8]>) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, bytes).unwrap();
        (dir, file)
    }

    fn loaded(json: &str) -> Settings {
        let (_dir, file) = holding(json);
        let (settings, problem) = Settings::load(&file);
        assert!(problem.is_none(), "{problem:?}");
        settings
    }

    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn automatic_updates_can_be_switched_off_and_old_settings_still_check() {
        assert!(loaded("{}").auto_updates);
        assert!(loaded(r#"{"autoUpdates":"no"}"#).auto_updates);
        let settings = loaded(r#"{"autoUpdates":false}"#);
        assert!(!settings.auto_updates);
        assert_eq!(loaded(&serde_json::to_string(&settings).unwrap()), settings);
    }

    #[test]
    fn no_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let (s, problem) = Settings::load(&dir.path().join("settings.json"));
        assert!(problem.is_none());
        assert_eq!(s.ui_language, Lang::En);
        assert_eq!(s.native, "uk");
        assert_eq!(s.languages, ["en", "ru", "uk"]);
        assert_eq!(s.theme, Theme::System);
        assert_eq!((s.window_key.as_str(), s.pause_key.as_str()), ("", ""));
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn a_broken_file_is_set_aside_as_it_was() {
        for bytes in [
            &b"{"[..],
            b"",
            b"[]",
            b"\"nonsense\"",
            b"{\"native\":\"\xff\"}",
        ] {
            let (dir, file) = holding(bytes);
            fs::write(dir.path().join("settings.json.broken"), "an earlier one").unwrap();
            let (s, problem) = Settings::load(&file);
            assert_eq!(s, Settings::default());
            let Some(LoadProblem::Broken { kept }) = problem else {
                panic!("{problem:?}")
            };
            assert_eq!(kept, dir.path().join("settings.json.broken"));
            assert_eq!(fs::read(kept).unwrap(), bytes);
            assert_eq!(names(&dir), ["settings.json.broken"]);
        }
    }

    #[test]
    fn a_broken_file_that_cannot_be_set_aside_stays() {
        let (dir, file) = holding("{");
        // A folder in the way that no rename replaces.
        fs::create_dir(dir.path().join("settings.json.broken")).unwrap();
        fs::write(dir.path().join("settings.json.broken/a"), "").unwrap();
        let (s, problem) = Settings::load(&file);
        assert_eq!(s, Settings::default());
        assert!(matches!(problem, Some(LoadProblem::Unreadable(_))));
        assert_eq!(fs::read(&file).unwrap(), b"{");
    }

    #[test]
    fn an_unreadable_file_is_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::create_dir(&file).unwrap();
        let (s, problem) = Settings::load(&file);
        assert_eq!(s, Settings::default());
        assert!(matches!(problem, Some(LoadProblem::Unreadable(_))));
        assert!(file.is_dir());
        assert_eq!(names(&dir), ["settings.json"]);
    }

    #[test]
    fn a_wrong_value_costs_only_its_own_field() {
        let right = r#"{"uiLanguage":"ru","native":"pl","languages":["pl","en"],"theme":"dark","windowKey":"F9","pauseKey":"F10"}"#;
        let all = loaded(right);
        assert_eq!(all.theme, Theme::Dark);
        assert_eq!(all.ui_language, Lang::Ru);

        let with = |key: &str, wrong: Value| {
            let mut json: Value = serde_json::from_str(right).unwrap();
            json[key] = wrong;
            loaded(&json.to_string())
        };
        let usual = Settings::default();
        assert_eq!(
            with("theme", "blue".into()),
            Settings {
                theme: usual.theme,
                ..all.clone()
            }
        );
        assert_eq!(
            with("uiLanguage", "de".into()),
            Settings {
                ui_language: usual.ui_language,
                ..all.clone()
            }
        );
        for wrong in [Value::from(7), "  ".into(), Value::Null] {
            assert_eq!(
                with("native", wrong),
                Settings {
                    native: usual.native.clone(),
                    ..all.clone()
                }
            );
        }
        for wrong in [Value::from("en"), Value::Array(vec![]), vec![7].into()] {
            assert_eq!(
                with("languages", wrong),
                Settings {
                    languages: usual.languages.clone(),
                    ..all.clone()
                }
            );
        }
        assert_eq!(
            with("windowKey", 7.into()),
            Settings {
                window_key: String::new(),
                ..all.clone()
            }
        );
        assert_eq!(
            with("pauseKey", true.into()),
            Settings {
                pause_key: String::new(),
                dictate_key: String::new(),
                again_key: String::new(),
                dictation_badge: true,
                vocabulary: Vec::new(),
                corrections: Vec::new(),
                ..all.clone()
            }
        );
    }

    #[test]
    fn values_are_tidied() {
        let s = loaded(
            r#"{"native":" UK ","languages":["UK","en",7," ","de","uk"],"windowKey":" Control+Alt+L ","pauseKey":" "}"#,
        );
        assert_eq!(s.native, "uk");
        assert_eq!(s.languages, ["uk", "en", "de"]);
        assert_eq!(s.window_key, "Control+Alt+L");
        assert_eq!(s.pause_key, "");
    }

    #[test]
    fn a_mark_put_by_notepad_is_no_damage() {
        assert_eq!(loaded("\u{feff}{\"theme\":\"dark\"}").theme, Theme::Dark);
    }

    #[test]
    fn fields_of_a_newer_version_survive() {
        let (_dir, file) = holding(r#"{"future":1,"more":{"a":[null,"б"]},"theme":"dark"}"#);
        let (mut s, _) = Settings::load(&file);
        s.theme = Theme::Light;
        s.save(&file).unwrap();
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["future"], 1);
        assert_eq!(json["more"], serde_json::json!({ "a": [null, "б"] }));
        assert_eq!(json["theme"], "light");
    }

    #[test]
    fn what_is_saved_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        // The first run: no folder yet.
        let file = dir.path().join("Tyts RS").join("settings.json");
        let s = Settings {
            ui_language: Lang::Uk,
            native: "pl".into(),
            languages: vec!["pl".into(), "en".into()],
            theme: Theme::Dark,
            window_key: "Control+Alt+T".into(),
            pause_key: "RightControl*2".into(),
            ..Settings::default()
        };
        Settings::default().save(&file).unwrap();
        s.save(&file).unwrap();
        let (back, problem) = Settings::load(&file);
        assert!(problem.is_none());
        assert_eq!(back, s);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file() {
        let (dir, file) = holding(r#"{"theme":"dark"}"#);
        fs::create_dir(dir.path().join("settings.json.new")).unwrap();
        assert!(Settings::default().save(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), br#"{"theme":"dark"}"#);
    }

    #[test]
    fn dictation_is_off_until_it_has_a_key() {
        let s = Settings::default();
        assert_eq!((s.dictate_key.as_str(), s.again_key.as_str()), ("", ""));
        assert!(s.dictation_badge);
        assert!(s.vocabulary.is_empty() && s.corrections.is_empty());
    }

    #[test]
    fn dictation_survives_a_save() {
        let s = loaded(
            r#"{"dictateKey": "RightAlt", "againKey": " F9 ", "dictationBadge": false,
                "vocabulary": ["Tyts (тиц, тыц)"], "corrections": [{"heard": "тицц", "right": "Tyts"}]}"#,
        );
        assert_eq!(
            (s.dictate_key.as_str(), s.again_key.as_str()),
            ("RightAlt", "F9")
        );
        assert!(!s.dictation_badge);
        assert_eq!(s.vocabulary, ["Tyts (тиц, тыц)"]);
        assert_eq!(s.corrections[0].right, "Tyts");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file).0, s);
    }

    #[test]
    fn a_wrong_list_costs_only_itself() {
        let s = loaded(
            r#"{"vocabulary": 5, "corrections": [{"heard": "тицц", "right": "Tyts"}, {"heard": 1}],
                "dictationBadge": "no", "dictateKey": "F8"}"#,
        );
        assert!(s.vocabulary.is_empty());
        assert_eq!(s.corrections.len(), 1);
        assert!(s.dictation_badge);
        assert_eq!(s.dictate_key, "F8");
    }

    #[test]
    fn no_layout_key_is_set_and_nothing_is_fixed_by_itself_at_first() {
        let s = loaded("{}");
        assert_eq!(s, Settings::default());
        assert_eq!((s.switch_key.as_str(), s.fix_key.as_str()), ("", ""));
        assert!(s.layout_keys.is_empty() && s.layouts.is_empty());
        assert!(!s.auto_fix && !s.keep_caps && !s.fix_on_pause);
        assert!(s.fix_two_caps && s.fix_caps_lock && s.learn && s.quiet_full_screen);
        assert!(s.keep_words.is_empty() && s.left_out.is_empty());
    }

    const LAYOUTS: &str = r#"{"switchKey": " RightControl ", "fixKey": "Pause",
        "layoutKeys": {"com.apple.keylayout.ABC": " F9 ", "04190419": "", "04220422": 7, " ": "F8"},
        "layouts": ["04090409", " com.apple.keylayout.Russian ", 5, "", "04090409"],
        "autoFix": true, "fixTwoCaps": false, "fixCapsLock": false, "keepCaps": true,
        "fixOnPause": true, "learn": false, "quietFullScreen": false,
        "keepWords": ["jwt", " JWT ", "", 5, "Ghbdtn"], "leftOut": [" Game.EXE ", "game.exe", null]}"#;

    #[test]
    fn lists_of_layouts_words_and_programs_are_tidied() {
        let s = loaded(LAYOUTS);
        assert_eq!(
            (s.switch_key.as_str(), s.fix_key.as_str()),
            ("RightControl", "Pause")
        );
        let keys = [("com.apple.keylayout.ABC".to_owned(), "F9".to_owned())];
        assert_eq!(s.layout_keys, BTreeMap::from(keys));
        assert_eq!(s.layouts, ["04090409", "com.apple.keylayout.Russian"]);
        assert_eq!(s.keep_words, ["jwt", "ghbdtn"]);
        assert_eq!(s.left_out, ["game.exe"]);
        assert!(s.auto_fix && s.keep_caps && s.fix_on_pause);
        assert!(!s.fix_two_caps && !s.fix_caps_lock && !s.learn && !s.quiet_full_screen);
    }

    #[test]
    fn layouts_survive_a_save() {
        let s = loaded(LAYOUTS);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file).0, s);
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["layoutKeys"]["com.apple.keylayout.ABC"], "F9");
        assert_eq!(json["keepWords"], serde_json::json!(["jwt", "ghbdtn"]));
    }

    #[test]
    fn a_wrong_value_of_the_layouts_costs_only_its_own_field() {
        let right = loaded(LAYOUTS);
        for name in [
            "switchKey",
            "fixKey",
            "layoutKeys",
            "layouts",
            "autoFix",
            "fixTwoCaps",
            "fixCapsLock",
            "keepCaps",
            "fixOnPause",
            "learn",
            "quietFullScreen",
            "keepWords",
            "leftOut",
        ] {
            let mut json: Value = serde_json::from_str(LAYOUTS).unwrap();
            json[name] = 7.into();
            let wrong = serde_json::to_value(loaded(&json.to_string())).unwrap();
            let mut expected = serde_json::to_value(&right).unwrap();
            expected[name] = serde_json::to_value(Settings::default()).unwrap()[name].clone();
            assert_eq!(wrong, expected, "{name}");
        }
    }

    #[test]
    fn a_word_is_kept_once_and_in_lower_case() {
        let mut words = vec!["vbh".to_owned()];
        assert!(add_kept(&mut words, " GHBDTN"));
        assert!(!add_kept(&mut words, "Ghbdtn"));
        assert!(!add_kept(&mut words, "   "));
        assert_eq!(words, ["vbh", "ghbdtn"]);
    }

    #[test]
    fn no_translation_key_is_set_at_first() {
        let s = loaded("{}");
        let keys = [s.translate_key, s.text_key, s.in_place_key, s.type_key];
        assert_eq!(keys, [""; 4]);
        assert_eq!(s.card_width, 440);
    }

    #[test]
    fn translation_survives_a_save() {
        let s = loaded(
            r#"{"translateKey": " Control+C*2 ", "textKey": "Control+Alt+T", "inPlaceKey": "F7",
                "typeKey": "F8", "cardWidth": 500.4}"#,
        );
        let keys = [&s.translate_key, &s.text_key, &s.in_place_key, &s.type_key];
        assert_eq!(keys, ["Control+C*2", "Control+Alt+T", "F7", "F8"]);
        assert_eq!(s.card_width, 500);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file).0, s);
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["inPlaceKey"], "F7");
        assert_eq!(json["cardWidth"], 500);
    }

    #[test]
    fn the_card_is_never_too_narrow_or_too_wide() {
        for (width, kept) in [
            ("1", 320),
            ("-5", 320),
            ("1e300", 1200),
            ("1200", 1200),
            ("\"wide\"", 440),
            ("null", 440),
        ] {
            let s = loaded(&format!(r#"{{"cardWidth": {width}, "typeKey": "F8"}}"#));
            assert_eq!((s.card_width, s.type_key.as_str()), (kept, "F8"), "{width}");
        }
    }

    const CALLS: &str = r#"{"callKey": " F7 ", "callAuto": "ask", "callConsentSeen": true,
        "callAutoSkip": [" Zoom ", "Zoom", 5, "", "Some Newer One"]}"#;

    #[test]
    fn no_call_is_recorded_by_itself_at_first() {
        let s = loaded("{}");
        assert_eq!((s.call_key.as_str(), s.call_auto), ("", CallAuto::Off));
        assert!(s.call_auto_skip.is_empty() && !s.call_consent_seen);
    }

    #[test]
    fn the_settings_of_calls_survive_a_save() {
        let s = loaded(CALLS);
        assert_eq!((s.call_key.as_str(), s.call_auto), ("F7", CallAuto::Ask));
        assert_eq!(s.call_auto_skip, ["Zoom", "Some Newer One"]);
        assert!(s.call_consent_seen);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file).0, s);
        let json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(json["callAuto"], "ask");
        assert_eq!(
            loaded(r#"{"callAuto": "record"}"#).call_auto,
            CallAuto::Record
        );
    }

    #[test]
    fn a_wrong_value_of_the_calls_costs_only_its_own_field() {
        let right = serde_json::to_value(loaded(CALLS)).unwrap();
        let usual = serde_json::to_value(Settings::default()).unwrap();
        for name in ["callKey", "callAuto", "callAutoSkip", "callConsentSeen"] {
            let mut json: Value = serde_json::from_str(CALLS).unwrap();
            json[name] = serde_json::json!({"a": 1});
            let mut expected = right.clone();
            expected[name] = usual[name].clone();
            let got = serde_json::to_value(loaded(&json.to_string())).unwrap();
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn a_reset_keeps_the_languages_and_what_the_person_wrote_or_taught() {
        let mut s = loaded(LAYOUTS);
        let kept = r#"{"uiLanguage": "ru", "native": "pl", "languages": ["pl", "de"],
            "vocabulary": ["Vorkle"], "corrections": [{"heard": "a", "right": "b"}], "keepWords": ["jwt"]"#;
        assert_ne!(s, Settings::default());
        s = Settings {
            theme: Theme::Dark,
            window_key: "F8".into(),
            call_auto: CallAuto::Record,
            left_out: s.left_out,
            layout_keys: s.layout_keys,
            ..loaded(&format!(
                r#"{kept}, "future": 1, "autoFix": true, "callConsentSeen": true}}"#
            ))
        };
        s.reset();
        assert_eq!(s, loaded(&format!("{kept}}}")));
        let once = s.clone();
        s.reset();
        assert_eq!(s, once);
    }

    #[test]
    fn the_earlier_settings_are_kept_beside_and_only_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        keep_earlier(&file).unwrap();
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            0,
            "there were none"
        );
        for text in [r#"{"theme": "dark"}"#, "{}"] {
            fs::write(&file, text).unwrap();
            keep_earlier(&file).unwrap();
            let kept = fs::read_to_string(dir.path().join("settings.json.earlier"));
            assert_eq!(kept.unwrap(), text);
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(
            keep_earlier(dir.path()).is_err(),
            "what cannot be read is no copy"
        );
    }
}
