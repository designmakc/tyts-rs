//! Tyts starting by itself when the person logs in.
//!
//! The system alone keeps whether it does: the person may turn it off there too, and a setting of
//! Tyts's own would then say something else.

use crate::sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtLogin {
    Off,
    On,
    /// It is on, but the person has turned it off in the system. On Windows `set_at_login` turns
    /// it on again; on a Mac only they can, in the settings of the system.
    Blocked,
}

/// What Tyts gets when the system starts it.
pub(crate) const ARGUMENT: &str = "--at-login";

/// `None` when Tyts is not installed, but built from source or opened from its disk image, or when
/// the system does not say.
///
/// It reads a file or the registry, and a Mac also asks another process: not for the hook's
/// thread.
pub fn at_login() -> Option<AtLogin> {
    login()?.state()
}

/// Whether it was done. `false` for a Tyts that is not installed. Look at `at_login` after it.
pub fn set_at_login(on: bool) -> bool {
    login().is_some_and(|login| login.set(on).is_ok())
}

/// Puts right what an earlier Tyts or its move to another folder has left. Turns nothing on, and
/// writes nothing when all is right. Once at each start, not on the main thread.
pub fn mend_at_login() {
    if let Some(login) = login() {
        // The next start tries again.
        let _ = login.mend();
    }
}

/// Whether the system started this Tyts, and not the person: then it opens no window.
pub fn started_at_login() -> bool {
    std::env::args_os().any(|argument| argument == ARGUMENT)
}

/// Not of a trial run, which has a folder of its own (`tyts_core::data_dir`) and must leave the
/// system alone.
fn login() -> Option<sys::Login> {
    let trial = std::env::var_os("TYTS_RS_HOME").is_some_and(|dir| !dir.is_empty());
    if trial { None } else { sys::Login::new() }
}

/// What Windows keeps, as texts and bytes.
#[cfg(any(windows, test))]
pub(crate) mod win {
    use std::path::Path;

    use super::ARGUMENT;

    /// Windows takes no longer ones:
    /// https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys
    const LONGEST: usize = 260;

    /// What starts `program`. `None` for a path that cannot be written so.
    pub fn command(program: &Path) -> Option<String> {
        let command = format!("\"{}\" {ARGUMENT}", program.to_str()?);
        (command.encode_utf16().count() <= LONGEST).then_some(command)
    }

    /// Whether `command`, found in the registry, is to be written anew for `program`: it is an
    /// older one of the same Tyts, or of one that is gone. Another Tyts that is still there keeps
    /// it.
    pub fn is_stale(command: &str, program: &Path, is_there: impl Fn(&Path) -> bool) -> bool {
        // Windows does not tell large letters from small ones in a path.
        let same = |a: Option<&str>, b: &str| a.is_some_and(|a| a.eq_ignore_ascii_case(b));
        if same(self::command(program).as_deref(), command) {
            return false;
        }
        let quoted = command
            .strip_prefix('"')
            .and_then(|rest| rest.split_once('"'));
        quoted.is_none_or(|(path, _)| same(program.to_str(), path) || !is_there(Path::new(path)))
    }

    /// `approved`: what the Task Manager has written down of the program, a number of flags and
    /// the time. Windows does not describe it; the lowest bit is set for one that is turned off.
    pub fn is_off(approved: &[u8]) -> bool {
        approved.first().is_some_and(|flags| flags & 1 == 1)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const HERE: &str = r"C:\Users\a b\AppData\Local\Programs\Tyts RS\tyts.exe";

        #[test]
        fn a_program_is_started_by_its_path_in_quotes() {
            let expected = format!("\"{HERE}\" --at-login");
            assert_eq!(command(Path::new(HERE)), Some(expected));
            assert_eq!(command(Path::new(&"a".repeat(260))), None);
        }

        #[test]
        fn only_a_command_that_starts_nothing_or_an_older_one_of_its_own_is_mended() {
            let here = Path::new(HERE);
            let own = command(here).unwrap();
            let other = r#""D:\Tyts RS\tyts.exe" --at-login"#;
            let (there, gone) = (|_: &Path| true, |_: &Path| false);
            assert!(!is_stale(&own, here, there));
            assert!(!is_stale(
                &own.to_uppercase().replace("--AT-LOGIN", "--at-login"),
                here,
                there
            ));
            assert!(is_stale(&format!("\"{HERE}\""), here, there));
            assert!(!is_stale(other, here, there));
            assert!(is_stale(other, here, gone));
            is_stale(other, here, |path| {
                assert_eq!(path, Path::new(r"D:\Tyts RS\tyts.exe"));
                true
            });
            // Not Tyts's way to write it, so it is not known what it starts.
            assert!(is_stale(r"D:\tyts.exe", here, there));
        }

        #[test]
        fn what_the_task_manager_turned_off_is_known_by_the_lowest_bit() {
            for (first, off) in [(2, false), (6, false), (3, true), (7, true)] {
                assert_eq!(is_off(&[first, 0, 0, 0, 9, 9, 9, 9, 9, 9, 9, 9]), off);
            }
            assert!(!is_off(&[]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `set_at_login` is not tried here: were it wrong, it would change this computer.
    #[test]
    fn a_program_built_from_source_is_not_installed() {
        assert_eq!(at_login(), None);
        assert!(!started_at_login());
    }
}
