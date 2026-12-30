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
pub(crate) fn old_tyts_dir() -> Option<PathBuf> {
    locate_old(cfg!(windows), |name| std::env::var_os(name))
}

fn locate_old(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(beside_others(windows, &var)?.join("Tyts"))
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
}
