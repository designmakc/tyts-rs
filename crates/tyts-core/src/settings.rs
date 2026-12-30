//! The person's settings: settings.json in Tyts's folder.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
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
    /// The key that opens the window, as `Hotkey::parse` reads it; empty for none.
    pub window_key: String,
    /// The key that pauses Tyts and resumes it; empty for none.
    pub pause_key: String,
    /// What a newer Tyts wrote: kept, so that going back a version loses nothing.
    #[serde(flatten)]
    unknown: Map<String, Value>,
}

/// Why the settings are the defaults although there is a file.
#[derive(Debug)]
pub enum LoadProblem {
    /// Not settings at all. The file is set aside as `kept`; saving is safe.
    Broken { kept: PathBuf },
    /// The file could not be read or set aside, and may be good: saving now would lose it.
    Unreadable(io::Error),
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            ui_language: Lang::En,
            native: "uk".into(),
            languages: ["en", "ru", "uk"].map(String::from).into(),
            theme: Theme::System,
            window_key: String::new(),
            pause_key: String::new(),
            unknown: Map::new(),
        }
    }
}

impl Settings {
    pub fn load(file: &Path) -> (Settings, Option<LoadProblem>) {
        let bytes = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Settings::default(), None),
            Err(e) => return (Settings::default(), Some(LoadProblem::Unreadable(e))),
        };
        // Notepad may put a byte order mark at the start.
        let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        if let Ok(fields) = serde_json::from_slice(json) {
            return (Settings::from_fields(fields), None);
        }
        let kept = beside(file, ".broken");
        let problem = match fs::rename(file, &kept) {
            Ok(()) => LoadProblem::Broken { kept },
            Err(e) => LoadProblem::Unreadable(e),
        };
        (Settings::default(), Some(problem))
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let new = beside(file, ".new");
        let mut out = File::create(&new)?;
        out.write_all(&serde_json::to_vec_pretty(self)?)?;
        out.sync_all()?;
        drop(out);
        fs::rename(new, file)
    }

    /// Field by field: a wrong value costs only its own field.
    fn from_fields(mut fields: Map<String, Value>) -> Settings {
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
            window_key: key(take(&mut fields, "windowKey")),
            pause_key: key(take(&mut fields, "pauseKey")),
            unknown: fields,
        }
    }
}

/// `settings.json` → `settings.json.new`, in the same folder.
fn beside(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The field taken out of `fields`; None when it is missing or of another kind.
fn take<T: DeserializeOwned>(fields: &mut Map<String, Value>, name: &str) -> Option<T> {
    serde_json::from_value(fields.remove(name)?).ok()
}

fn code(v: Value) -> Option<String> {
    let code = v.as_str()?.trim().to_lowercase();
    (!code.is_empty()).then_some(code)
}

/// The good ones among `items`, each once.
fn codes(items: Vec<Value>) -> Vec<String> {
    let mut codes = Vec::new();
    for c in items.into_iter().filter_map(code) {
        if !codes.contains(&c) {
            codes.push(c);
        }
    }
    codes
}

/// No key is set by default, so a wrong one is none.
fn key(v: Option<String>) -> String {
    v.unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
