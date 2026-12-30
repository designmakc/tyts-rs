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
    let var = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("TYTS_RS_HOME") {
        return Some(dir);
    }
    let parent = if windows {
        var("APPDATA")?
    } else {
        var("HOME")?.join("Library/Application Support")
    };
    Some(parent.join(FOLDER))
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
}
