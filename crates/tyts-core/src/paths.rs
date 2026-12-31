//! Where Tyts keeps its data.

use std::ffi::OsString;
use std::path::PathBuf;

/// Beside old Tyts's own folder ("Tyts"), so that the two never touch each other's files.
const FOLDER: &str = "Tyts RS";

/// Tyts's folder; it may not exist yet. None: the system names no place for it.
pub fn data_dir() -> Option<PathBuf> {
    locate(cfg!(windows), |name| std::env::var_os(name))
}

fn locate(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    match full(&var, "TYTS_RS_HOME") {
        Some(dir) => Some(dir),
        None => Some(beside_others(windows, &var)?.join(FOLDER)),
    }
}

/// Old Tyts's folder, never written to; it may not exist.
pub fn old_tyts_dir() -> Option<PathBuf> {
    locate_old(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_old(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(beside_others(windows, &var)?.join("Tyts"))
}

/// Where the downloaded models are: what is big does not travel with the profile from one Windows to another.
pub fn models_dir() -> Option<PathBuf> {
    locate_models(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_models(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(locate_big(windows, var)?.join("models"))
}

/// Where the recorded calls are, as big as the models.
pub fn calls_dir() -> Option<PathBuf> {
    locate_calls(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_calls(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(locate_big(windows, var)?.join("calls"))
}

fn locate_big(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    match full(&var, "TYTS_RS_HOME") {
        Some(dir) => Some(dir),
        None if windows => Some(full(&var, "LOCALAPPDATA")?.join(FOLDER)),
        None => locate(windows, var),
    }
}

/// The folder of the translator's compiled code alone: it may be deleted whole at any time.
pub fn translator_cache_dir() -> Option<PathBuf> {
    locate_cache(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_cache(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let caches = match full(&var, "TYTS_RS_HOME") {
        Some(dir) => dir.join("cache"),
        None if windows => full(&var, "LOCALAPPDATA")?.join(FOLDER).join("cache"),
        None => full(&var, "HOME")?.join("Library/Caches").join(FOLDER),
    };
    Some(caches.join("translator"))
}

/// Old Tyts's translation models, never written to; the folder may not exist.
pub fn old_models_dir() -> Option<PathBuf> {
    locate_old_models(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_old_models(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let local = if windows {
        full(&var, "LOCALAPPDATA")?
    } else {
        full(&var, "HOME")?.join("Library/Local")
    };
    Some(local.join("Tyts").join("models"))
}

/// Where the system has every program keep its folder.
fn beside_others(windows: bool, var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if windows {
        full(var, "APPDATA")
    } else {
        Some(full(var, "HOME")?.join("Library/Application Support"))
    }
}

fn full(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    var(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(set: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into())
    }

    #[test]
    fn each_system_has_its_own_place() {
        let mac = locate(false, vars(&[("HOME", "/Users/a")]));
        assert_eq!(
            mac,
            Some(PathBuf::from(
                "/Users/a/Library/Application Support/Tyts RS"
            ))
        );
        let win = locate(true, vars(&[("APPDATA", "roaming"), ("HOME", "/Users/a")]));
        assert_eq!(win, Some(PathBuf::from("roaming").join("Tyts RS")));
    }

    #[test]
    fn a_folder_named_for_a_check_wins() {
        for windows in [false, true] {
            let var = vars(&[
                ("TYTS_RS_HOME", "/tmp/check"),
                ("HOME", "/Users/a"),
                ("APPDATA", "roaming"),
            ]);
            assert_eq!(locate(windows, var), Some(PathBuf::from("/tmp/check")));
        }
    }

    #[test]
    fn an_empty_variable_is_no_variable() {
        let var = vars(&[("TYTS_RS_HOME", ""), ("HOME", "/Users/a")]);
        assert_eq!(
            locate(false, var),
            Some(PathBuf::from(
                "/Users/a/Library/Application Support/Tyts RS"
            ))
        );
        assert_eq!(locate(true, vars(&[("APPDATA", "")])), None);
        assert_eq!(locate(false, vars(&[])), None);
    }

    #[test]
    fn old_tyts_stays_where_it_was() {
        let set = &[
            ("HOME", "/Users/a"),
            ("APPDATA", "C:/a"),
            ("TYTS_RS_HOME", "/tmp/b"),
        ];
        let mac = locate_old(false, vars(set)).unwrap();
        assert_eq!(
            mac,
            PathBuf::from("/Users/a/Library/Application Support/Tyts")
        );
        assert_eq!(
            locate_old(true, vars(set)),
            Some(PathBuf::from("C:/a").join("Tyts"))
        );
        assert_eq!(locate_old(true, vars(&[])), None);
    }

    #[test]
    fn what_is_big_does_not_travel_with_the_windows_profile() {
        let win = &[
            ("APPDATA", "roaming"),
            ("LOCALAPPDATA", "local"),
            ("HOME", "/Users/a"),
        ];
        let own = PathBuf::from("local").join("Tyts RS");
        assert_eq!(locate_models(true, vars(win)), Some(own.join("models")));
        assert_eq!(locate_calls(true, vars(win)), Some(own.join("calls")));
        assert_eq!(locate_calls(true, vars(&[("APPDATA", "roaming")])), None);
        assert_eq!(
            locate_calls(false, vars(win)),
            Some("/Users/a/Library/Application Support/Tyts RS/calls".into())
        );
        assert_eq!(
            locate_cache(true, vars(win)),
            Some(own.join("cache").join("translator"))
        );
        assert_eq!(
            locate_old_models(true, vars(win)),
            Some(PathBuf::from("local").join("Tyts").join("models"))
        );

        let mac = |path: &str| Some(PathBuf::from("/Users/a/Library").join(path));
        assert_eq!(
            locate_models(false, vars(win)),
            mac("Application Support/Tyts RS/models")
        );
        assert_eq!(
            locate_cache(false, vars(win)),
            mac("Caches/Tyts RS/translator")
        );
        assert_eq!(
            locate_old_models(false, vars(win)),
            mac("Local/Tyts/models")
        );

        for windows in [false, true] {
            assert_eq!(
                locate_models(windows, vars(&[("APPDATA", "roaming")])),
                None
            );
            assert_eq!(locate_cache(windows, vars(&[("APPDATA", "roaming")])), None);
            assert_eq!(locate_old_models(windows, vars(&[])), None);
        }
    }

    #[test]
    fn a_folder_named_for_a_check_holds_what_is_big_too() {
        for windows in [false, true] {
            let set = &[
                ("TYTS_RS_HOME", "/tmp/check"),
                ("LOCALAPPDATA", "local"),
                ("HOME", "/Users/a"),
            ];
            let check = PathBuf::from("/tmp/check");
            assert_eq!(
                locate_models(windows, vars(set)),
                Some(check.join("models"))
            );
            assert_eq!(
                locate_cache(windows, vars(set)),
                Some(check.join("cache").join("translator"))
            );
            assert_ne!(
                locate_old_models(windows, vars(set)),
                Some(check.join("models"))
            );
        }
    }
}
