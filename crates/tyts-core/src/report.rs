//! A report of a problem: one zip the person sends by hand. Tyts sends nothing itself.
//!
//! In it are the logs, what this computer and Tyts are, the settings and what the person wrote. The person's own
//! lists are only counted, and the names of the account and of the computer are taken out.

use std::fs;
use std::io::{self, Cursor, Write};
use std::path::Path;

use jiff::Zoned;
use regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::{Map, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::files::write_whole;
use crate::log::{LOG, OLD_LOG, flush_log};
use crate::{CallAuto, Hotkey, Lang, Settings, Theme};

/// "0.3.0", "macOS 15.2", "arm64".
#[derive(Clone, Debug)]
pub struct Facts {
    pub version: String,
    pub system: String,
    pub arch: String,
}

/// Whom a report must not name.
#[derive(Clone)]
pub struct Names {
    /// The account's name, the person's in it, and the name of the home folder.
    pub you: Vec<String>,
    /// All the names the computer goes by.
    pub computer: Vec<String>,
}

pub struct Report<'a> {
    /// What the person wrote. It goes as written.
    pub message: &'a str,
    pub facts: &'a Facts,
    /// A line each on the state of the parts: the models, what the system allows.
    pub status: &'a [String],
    pub settings: &'a Settings,
    pub names: &'a Names,
    pub at: &'a Zoned,
}

/// "Tyts report 2026-10-31 14-05.zip".
pub fn report_name(at: &Zoned) -> String {
    format!("Tyts report {}.zip", at.strftime("%Y-%m-%d %H-%M"))
}

/// Writes the report to `out`, with the logs that are in `dir`.
pub fn make_report(report: &Report, dir: &Path, out: &Path) -> io::Result<()> {
    flush_log();
    let cleaner = Cleaner::new(report.names);
    let mut text = report.text(&cleaner);
    let mut files = Vec::new();
    for name in [OLD_LOG, LOG] {
        match fs::read(dir.join(name)) {
            // A disk that went wrong may be the very problem: what is no text is shown as such.
            Ok(bytes) => files.push((name, cleaner.clean(&String::from_utf8_lossy(&bytes)))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => text += &format!("\n{name} could not be read: {}\n", e.kind()),
        }
    }
    files.insert(0, ("report.txt", text));
    write_whole(out, &zipped(&files, report.at)?)
}

fn zipped(files: &[(&str, String)], at: &Zoned) -> io::Result<Vec<u8>> {
    let part = |n: i8| n.unsigned_abs();
    let time = DateTime::from_date_and_time(
        at.year().unsigned_abs(),
        part(at.month()),
        part(at.day()),
        part(at.hour()),
        part(at.minute()),
        part(at.second()),
    );
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(time.unwrap_or_default());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, options)?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

impl Report<'_> {
    fn text(&self, cleaner: &Cleaner) -> String {
        let Facts {
            version,
            system,
            arch,
        } = self.facts;
        let message = match self.message.trim() {
            "" => "(nothing written)",
            message => message,
        };
        let mut tyts = format!("Tyts {version} · {system} · {arch}\n");
        for line in self.status {
            tyts += &format!("{line}\n");
        }
        tyts += "\nSettings (lists are only counted)\n";
        tyts += &format!("{:#}\n", Value::Object(summary(self.settings)));
        format!(
            "Tyts problem report, {}\n\nWhat happened\n{message}\n\n{}",
            self.at.strftime("%Y-%m-%d %H:%M %:z"),
            cleaner.clean(&tyts)
        )
    }
}

const NOT_SHOWN: &str = "not shown";

/// The languages a setting may name; another word in its place is the person's.
const LANGUAGES: [&str; 35] = [
    "en", "es", "de", "fr", "it", "pt", "ru", "uk", "pl", "cs", "nl", "sv", "nb", "da", "fi", "el",
    "tr", "ro", "hu", "bg", "sr", "hr", "ka", "hy", "kk", "ar", "he", "fa", "hi", "zh", "ja", "ko",
    "vi", "th", "id",
];

/// The settings, but for what only the person could have written. Of what a newer Tyts wrote not even the names are
/// told.
fn summary(settings: &Settings) -> Map<String, Value> {
    let fields = |settings: &Settings| match serde_json::to_value(settings) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    let known = fields(&Settings::default());
    let mut shown = fields(settings);
    let all = shown.len();
    shown.retain(|name, _| known.contains_key(name));
    let newer = all - shown.len();
    for (name, value) in &mut shown {
        *value = shown_of(name, value);
    }
    if newer > 0 {
        let count = format!("{newer} {NOT_SHOWN}");
        shown.insert("fields of a newer Tyts".into(), count.into());
    }
    shown
}

/// A setting as a report shows it: a new one is not shown by oversight.
fn shown_of(name: &str, value: &Value) -> Value {
    let language = |code: &Value| match code.as_str() {
        Some(code) if LANGUAGES.contains(&code) => code.into(),
        _ => NOT_SHOWN.into(),
    };
    let count = |items: usize| format!("{items} {NOT_SHOWN}").into();
    match (name, value) {
        (_, Value::Null | Value::Bool(_) | Value::Number(_)) => value.clone(),
        ("native", _) => language(value),
        ("languages", Value::Array(codes)) => codes.iter().map(language).collect(),
        ("uiLanguage", _) if Lang::deserialize(value).is_ok() => value.clone(),
        ("theme", _) if Theme::deserialize(value).is_ok() => value.clone(),
        ("callAuto", _) if CallAuto::deserialize(value).is_ok() => value.clone(),
        (_, Value::Array(items)) => count(items.len()),
        (_, Value::Object(items)) => count(items.len()),
        (_, Value::String(text)) if text.is_empty() => value.clone(),
        (_, Value::String(text)) => match Hotkey::parse(text) {
            Some(key) if name.ends_with("Key") => key.to_string().into(),
            _ => NOT_SHOWN.into(),
        },
    }
}

/// Takes the names out of a text.
struct Cleaner {
    /// The longest first: a computer is often named after the person.
    names: Vec<(Regex, &'static str)>,
    folders: [Regex; 2],
    addresses: Regex,
    long_unc: Regex,
    unc: Regex,
}

/// The person's folder in a path, on Windows and on a Mac, also in JSON, where a backslash is two.
const USERS: &str = r"(?i)([\\/]Users(?:\\{1,2}|/))";

/// A computer's name or number in a network path, with the port and the account that may be there.
const SERVER: &str = r#"[^\\/\s"'<>|:*?;,()]+(?::\d+)?"#;
const COMPUTER: &str = "<computer>";

impl Cleaner {
    fn new(names: &Names) -> Cleaner {
        let you = names.you.iter().map(|name| (name, "<you>"));
        let computer = names.computer.iter().map(|name| (name, "<computer>"));
        let mut names: Vec<(String, &str)> = you
            .chain(computer)
            .map(|(name, mark)| (composed(name.trim()), mark))
            // A shorter one would hide words too; in a path it goes with the folder.
            .filter(|(name, _)| name.chars().count() >= 3)
            .collect();
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.chars().count()));
        let names = names
            .iter()
            .filter_map(|(name, mark)| Some((whole_word(name)?, *mark)))
            .collect();
        let regex = |pattern: &str| Regex::new(pattern).expect("a right pattern");
        let folder = |name: &str| regex(&format!("{USERS}{name}"));
        Cleaner {
            names,
            folders: [
                // Up to the next folder, spaces and all; or at the end of a path, a word.
                folder(r#"[^\\/\r\n"<>|:*?;,]+([\\/])"#),
                folder(r#"[^\s\\/"<>|:*?;,]+()"#),
            ],
            addresses: regex(r#"(?i)\b([a-z][a-z0-9+.-]*)://([^\\/\s"'<>()|,]+)"#),
            // The same in JSON, where a backslash is two.
            long_unc: regex(&format!(
                r"(?i)(\\\\\?\\UNC\\|\\{{4}}\?\\{{2}}UNC\\{{2}}){SERVER}"
            )),
            unc: regex(&format!(r"(\\+)({SERVER})(\\*)")),
        }
    }

    fn clean(&self, text: &str) -> String {
        // First, or a name within a server's would leave the rest of it.
        let mut text = self.without_servers(text);
        for (name, mark) in &self.names {
            text = name.replace_all(&text, *mark).into_owned();
        }
        // Whoever they are: another account, or this one by its older name.
        for folder in &self.folders {
            let hidden = |found: &Captures| format!("{}<you>{}", &found[1], &found[2]);
            text = folder.replace_all(&text, hidden).into_owned();
        }
        text
    }

    fn without_servers(&self, text: &str) -> String {
        // An address of a site stays, unless there is an account in it.
        let text = self.addresses.replace_all(text, |found: &Captures| {
            let (scheme, server) = (&found[1], &found[2]);
            let of_files = ["file", "smb", "afp", "cifs", "nfs"];
            let hidden = of_files.iter().any(|s| s.eq_ignore_ascii_case(scheme));
            if hidden || server.contains('@') {
                format!("{scheme}://{COMPUTER}")
            } else {
                found[0].to_owned()
            }
        });
        let hidden = format!("${{1}}{COMPUTER}");
        let text = self.long_unc.replace_all(&text, hidden);
        let shown = |found: &Captures| {
            let start = found.get_match().start();
            let begins = text[..start]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || "\"'(=[,;".contains(c));
            // Two backslashes may also part the folders of a path in JSON. There the next part has two after it too,
            // and something before.
            let is_server = match (found[1].len(), found[3].len()) {
                (0 | 1, _) => false,
                (2, after) => after == 1 || begins,
                _ => true,
            };
            if is_server && &found[2] != "." {
                format!("{}{COMPUTER}{}", &found[1], &found[3])
            } else {
                found[0].to_owned()
            }
        };
        self.unc.replace_all(&text, shown).into_owned()
    }
}

/// Letters a Mac may write in a path as two: the letter and its mark.
const IN_TWO: [(&str, &str); 3] = [("й", "и\u{306}"), ("ї", "і\u{308}"), ("ё", "е\u{308}")];

fn composed(name: &str) -> String {
    let mut name = name.to_owned();
    for (one, two) in IN_TWO {
        name = name
            .replace(two, one)
            .replace(&two.to_uppercase(), &one.to_uppercase());
    }
    name
}

/// The name in either case and never inside a longer word: "ann" stays in "announce".
fn whole_word(name: &str) -> Option<Regex> {
    let mut pattern = regex::escape(&name.to_lowercase());
    for (one, two) in IN_TWO {
        pattern = pattern.replace(one, &format!("(?:{one}|{two})"));
    }
    Regex::new(&format!(r"(?i)\b{{start-half}}{pattern}\b{{end-half}}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use jiff::tz::TimeZone;
    use std::collections::BTreeMap;
    use std::io::Read;

    fn names(you: &[&str], computer: &[&str]) -> Names {
        let owned = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        Names {
            you: owned(you),
            computer: owned(computer),
        }
    }

    fn clean(text: &str, names: &Names) -> String {
        Cleaner::new(names).clean(text)
    }

    fn settings(json: Value) -> Settings {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, json.to_string()).unwrap();
        Settings::load(&file).0
    }

    fn at() -> Zoned {
        let at = date(2026, 10, 31).at(14, 5, 0, 0);
        at.to_zoned(TimeZone::UTC).unwrap()
    }

    fn facts() -> Facts {
        Facts {
            version: "0.3.0".into(),
            system: "macOS 15.2".into(),
            arch: "arm64".into(),
        }
    }

    // From old Tyts's tests.

    #[test]
    fn the_account_and_the_computer_are_hidden_and_longer_words_left() {
        let names = names(&["creoo", "creoo"], &["DESKTOP-K7"]);
        let line = r#"left in C:\Users\creoo\AppData\Local\Altype; "C:\\Users\\creoo\\x"; c:/users/Creoo/a; creoo on DESKTOP-K7; creoosaurus"#;
        let clear = r#"left in C:\Users\<you>\AppData\Local\Altype; "C:\\Users\\<you>\\x"; c:/users/<you>/a; <you> on <computer>; creoosaurus"#;
        assert_eq!(clean(line, &names), clear);
    }

    #[test]
    fn a_short_name_is_hidden_in_a_path_only() {
        for short in ["al", "Ян"] {
            assert_eq!(
                clean(
                    &format!(r"C:\Users\{short}\x, {short} said, /Users/{short}"),
                    &names(&[short], &["PC"])
                ),
                format!(r"C:\Users\<you>\x, {short} said, /Users/<you>")
            );
        }
    }

    #[test]
    fn lists_are_counted_and_the_rest_is_kept() {
        let shown = summary(&settings(serde_json::json!({
            "theme": "dark", "keepWords": ["ghbdtn", "hello"], "leftOut": ["code.exe"],
            "languages": ["uk"], "layoutKeys": {"a": "F9"}, "callAuto": "ask",
            "vocabulary": ["Olena"], "corrections": [{"heard": "secret", "right": "Secret"}],
            "future": ["secret"], "futureText": "secret",
        })));
        for (name, value) in [
            ("theme", "dark"),
            ("callAuto", "ask"),
            ("keepWords", "2 not shown"),
            ("leftOut", "1 not shown"),
            ("vocabulary", "1 not shown"),
            ("corrections", "1 not shown"),
            ("layouts", "0 not shown"),
            ("layoutKeys", "1 not shown"),
            ("fields of a newer Tyts", "2 not shown"),
        ] {
            assert_eq!(shown[name], value, "{name}");
        }
        assert_eq!(shown["languages"], serde_json::json!(["uk"]));
        assert_eq!(shown["learn"], true);
        assert!(!shown.contains_key("future") && !shown.contains_key("futureText"));
    }

    #[test]
    fn only_what_is_known_of_a_text_is_shown() {
        let shown = summary(&settings(serde_json::json!({
            "languages": ["uk", "olena", "de"], "native": "olena", "uiLanguage": "ru",
            "windowKey": "olena", "pauseKey": "Shift+Control+F8", "dictateKey": "LeftControl*2",
        })));
        assert_eq!(
            shown["languages"],
            serde_json::json!(["uk", "not shown", "de"])
        );
        for (name, value) in [
            ("native", "not shown"),
            ("uiLanguage", "ru"),
            ("windowKey", "not shown"),
            ("pauseKey", "Control+Shift+F8"),
            ("dictateKey", "LeftControl*2"),
            ("againKey", ""),
        ] {
            assert_eq!(shown[name], value, "{name}");
        }
        assert!(!shown.contains_key("fields of a newer Tyts"));
    }

    /// Whatever field joins the settings, a text in it stays here.
    #[test]
    fn a_text_in_any_field_is_not_shown() {
        const MARK: &str = "zqolena";
        let Ok(Value::Object(fields)) = serde_json::to_value(Settings::default()) else {
            panic!("settings are fields");
        };
        for name in fields.keys() {
            for value in [
                serde_json::json!(MARK),
                serde_json::json!([MARK, {"heard": MARK, "right": MARK}]),
                serde_json::json!({ MARK: MARK }),
            ] {
                let mut json = Map::new();
                json.insert(name.clone(), value.clone());
                let shown = Value::Object(summary(&settings(Value::Object(json))));
                assert!(!shown.to_string().contains(MARK), "{name}");
                // As if the settings kept it as it is.
                assert!(!shown_of(name, &value).to_string().contains(MARK), "{name}");
            }
        }
        assert_eq!(shown_of("newField", &MARK.into()), "not shown");
        assert_eq!(shown_of("newKey", &MARK.into()), "not shown");
        assert_eq!(shown_of("newKey", &true.into()), true);
    }

    #[test]
    fn a_server_is_hidden_however_short_and_however_written() {
        let nobody = names(&[], &[]);
        for (line, clear) in [
            (r"no \\\\k7\\x\\a", r"no \\\\<computer>\\x\\a"),
            (r"no \\k7\\x\\a", r"no \\<computer>\\x\\a"),
            (r"no \\k7\x\a", r"no \\<computer>\x\a"),
            (r"no:\\k7\x", r"no:\\<computer>\x"),
            (r#"{"a":"\\\\Ян\\x"}"#, r#"{"a":"\\\\<computer>\\x"}"#),
            (r"\\k7: gone, (\\k7)", r"\\<computer>: gone, (\\<computer>)"),
            (
                r"\\k7@SSL\x \\k7@SSL@8080\x \\k7:445\x",
                r"\\<computer>\x \\<computer>\x \\<computer>\x",
            ),
            (r"\\?\UNC\k7\x", r"\\?\UNC\<computer>\x"),
            (r#""\\\\?\\UNC\\k7\\x""#, r#""\\\\?\\UNC\\<computer>\\x""#),
            (
                "smb://olena@k7/x file://k7/x",
                "smb://<computer>/x file://<computer>/x",
            ),
            (
                "SMB://k7:445, afp://home;olena:pw@k7",
                "SMB://<computer>, afp://<computer>",
            ),
            ("https://olena:pw@k7.org/x", "https://<computer>/x"),
            (r"\\k7\Users\olena\x", r"\\<computer>\Users\<you>\x"),
            // No server.
            (
                r#"{"a":"C:\\Temp\\x (1)\\y"}"#,
                r#"{"a":"C:\\Temp\\x (1)\\y"}"#,
            ),
            (
                r"C:\Temp\x \\?\C:\y \\.\pipe\z",
                r"C:\Temp\x \\?\C:\y \\.\pipe\z",
            ),
            (
                "https://example.org/x file:///tmp/x",
                "https://example.org/x file:///tmp/x",
            ),
            ("src//lib.rs", "src//lib.rs"),
        ] {
            assert_eq!(clean(line, &nobody), clear);
        }
        // Whole, though the person's name is in it.
        let olena = names(&["olena"], &[]);
        assert_eq!(clean(r"\\olena-pc\x", &olena), r"\\<computer>\x");
    }

    #[test]
    fn no_list_of_the_settings_is_shown_but_the_languages() {
        for (name, value) in summary(&Settings::default()) {
            let list = value.is_array() || value.is_object();
            assert!(!list || name == "languages", "{name}");
        }
    }

    #[test]
    fn a_report_is_named_by_the_local_time() {
        assert_eq!(report_name(&at()), "Tyts report 2026-10-31 14-05.zip");
    }

    /// The files of a report, by name.
    fn made(report: &Report, dir: &Path) -> BTreeMap<String, String> {
        let out = tempfile::tempdir().unwrap();
        let out = out.path().join("Reports").join(report_name(report.at));
        for _ in 0..2 {
            // The second goes in place of the first.
            make_report(report, dir, &out).unwrap();
        }
        assert_eq!(fs::read_dir(out.parent().unwrap()).unwrap().count(), 1);
        let mut zip = zip::ZipArchive::new(fs::File::open(&out).unwrap()).unwrap();
        (0..zip.len())
            .map(|i| {
                let mut file = zip.by_index(i).unwrap();
                let mut text = String::new();
                file.read_to_string(&mut text).unwrap();
                (file.name().unwrap().into_owned(), text)
            })
            .collect()
    }

    #[test]
    fn a_report_has_the_logs_cleaned_and_nothing_else_of_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| fs::write(dir.path().join(name), bytes).unwrap();
        put(
            LOG,
            b"no models in C:\\Users\\creoo\\models\nbad \xff\xfe bytes, creoo\n",
        );
        put(OLD_LOG, b"before\n");
        put("dictation.json", b"[]");
        put("settings.json", b"{}");
        let settings = settings(serde_json::json!({
            "keepWords": ["secret"], "vocabulary": ["secret"], "future": {"a": "secret"},
            "windowKey": "/Users/olena/Downloads", "native": "creoo",
        }));
        let names = names(&["creoo"], &["K7-LAPTOP"]);
        let status = ["models: 2, in /Users/creoo/models on K7-Laptop".to_owned()];
        let report = Report {
            message: " It broke, says creoo\nтак ",
            facts: &facts(),
            status: &status,
            settings: &settings,
            names: &names,
            at: &at(),
        };
        let files = made(&report, dir.path());
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            ["report.txt", LOG, OLD_LOG]
        );
        assert_eq!(files[OLD_LOG], "before\n");
        assert_eq!(
            files[LOG],
            "no models in C:\\Users\\<you>\\models\nbad \u{fffd}\u{fffd} bytes, <you>\n"
        );
        let text = &files["report.txt"];
        // What the person wrote goes as written.
        assert!(text.contains("What happened\nIt broke, says creoo\nтак\n"));
        assert!(text.contains("Tyts 0.3.0 · macOS 15.2 · arm64\n"));
        assert!(text.contains("models: 2, in /Users/<you>/models on <computer>\n"));
        assert!(text.contains(r#""keepWords": "1 not shown""#));
        assert!(text.contains(r#""windowKey": "not shown""#));
        assert!(text.contains(r#""native": "not shown""#));
        assert!(!text.contains("secret") && !text.contains("olena"));
    }

    // Tyts's own.

    #[test]
    fn a_report_is_made_without_a_log_and_with_one_that_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::default();
        let report = Report {
            message: "",
            facts: &facts(),
            status: &[],
            settings: &settings,
            names: &names(&[], &[]),
            at: &at(),
        };
        let files = made(&report, dir.path());
        assert_eq!(files.len(), 1);
        assert!(files["report.txt"].contains("(nothing written)"));
        fs::create_dir(dir.path().join(LOG)).unwrap();
        let files = made(&report, dir.path());
        assert_eq!(files.len(), 1);
        assert!(files["report.txt"].contains("tyts.log could not be read"));
    }

    #[test]
    fn a_report_that_cannot_be_written_leaves_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("taken");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("x"), "").unwrap();
        let settings = Settings::default();
        let report = Report {
            message: "",
            facts: &facts(),
            status: &[],
            settings: &settings,
            names: &names(&[], &[]),
            at: &at(),
        };
        assert!(make_report(&report, dir.path(), &out).is_err());
        assert!(out.join("x").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_cyrillic_name_is_hidden_however_it_is_written() {
        let names = names(&["Андрій Їжак", "Андрій"], &["Ноутбук Андрій"]);
        for (line, clear) in [
            ("АНДРІЙ, андрій: Андрійко", "<you>, <you>: Андрійко"),
            // As a Mac writes a path: the letter, then its mark.
            (
                "/Volumes/Андріи\u{306}/a, Андріи\u{306}ко",
                "/Volumes/<you>/a, Андріи\u{306}ко",
            ),
            ("Андріи\u{306} І\u{308}жак!", "<you>!"),
            ("on Ноутбук Андрій", "on <computer>"),
            ("ТАндрій", "ТАндрій"),
        ] {
            assert_eq!(clean(line, &names), clear);
        }
        // Given in two, met in one.
        let in_two = Names {
            you: vec!["Андріи\u{306}".into()],
            computer: Vec::new(),
        };
        assert_eq!(clean("Андрій", &in_two), "<you>");
    }

    #[test]
    fn the_folder_of_a_person_is_hidden_whoever_they_are() {
        let nobody = names(&["", " "], &[""]);
        for (line, clear) in [
            (
                r"C:\Users\Іван Петренко\AppData, D:\USERS\IVANPE~1\x",
                r"C:\Users\<you>\AppData, D:\USERS\<you>\x",
            ),
            (
                r#"{"a":"C:\\Users\\O'Neil B\\x"} \\?\C:\Users\ann\y"#,
                r#"{"a":"C:\\Users\\<you>\\x"} \\?\C:\Users\<you>\y"#,
            ),
            (
                "file:///Users/%D0%86/x (/Users/olena: denied)",
                "file:///Users/<you>/x (/Users/<you>: denied)",
            ),
            (
                "no such file: /Users/olena\nnext",
                "no such file: /Users/<you>\nnext",
            ),
            ("3 users / 2 layouts", "3 users / 2 layouts"),
        ] {
            assert_eq!(clean(line, &nobody), clear);
        }
    }

    #[test]
    fn a_name_that_looks_like_a_pattern_is_a_name() {
        assert_eq!(
            clean("a.b*(c axb", &names(&["a.b*(c", "a.b"], &[])),
            "<you> axb"
        );
    }
}
