//! A value in the person's own part of the registry, where the Task Manager shows it too.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY,
    RRF_RT_REG_SZ, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::micusers::Key;
use crate::login::AtLogin;
use crate::login::win::{command, is_off, is_stale};
use crate::micusers::{Refused, said};

/// As packaging/win/installer.nsi removes it.
const NAME: PCWSTR = w!("Tyts RS");
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// What the person has turned off in the Task Manager or in the settings.
const APPROVED: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

pub struct Login {
    program: PathBuf,
    run: HSTRING,
    approved: HSTRING,
}

impl Login {
    /// `None` when this program is not installed.
    pub fn new() -> Option<Login> {
        let program = std::env::current_exe().ok()?;
        is_installed(&program).then(|| Login {
            program,
            run: RUN.into(),
            approved: APPROVED.into(),
        })
    }

    pub fn state(&self) -> Option<AtLogin> {
        if self.command().ok()?.is_none() {
            return Some(AtLogin::Off);
        }
        let approved = self.approved().ok()?;
        Some(if approved.is_some_and(|flags| is_off(&flags)) {
            AtLogin::Blocked
        } else {
            AtLogin::On
        })
    }

    /// Turned on here, it is no longer turned off in the Task Manager: the person asks for it.
    pub fn set(&self, on: bool) -> Result<(), Refused> {
        if !on {
            return remove(&self.run);
        }
        self.write()?;
        remove(&self.approved)
    }

    /// Leaves what the person has turned off as it is.
    pub fn mend(&self) -> Result<(), Refused> {
        let is_there = |path: &Path| path.try_exists().unwrap_or(true);
        match self.command()? {
            Some(command) if is_stale(&command, &self.program, is_there) => self.write(),
            _ => Ok(()),
        }
    }

    fn write(&self) -> Result<(), Refused> {
        let text = command(&self.program).ok_or(Refused)?;
        let text: Vec<u8> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut key = Key(HKEY::default());
        // SAFETY: the place for the key is ours; the key is closed once. The text has its end.
        unsafe {
            let told = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &self.run,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key.0,
                None,
            );
            if told != ERROR_SUCCESS {
                return Err(Refused);
            }
            let told = RegSetValueExW(key.0, NAME, None, REG_SZ, Some(&text));
            (told == ERROR_SUCCESS).then_some(()).ok_or(Refused)
        }
    }

    fn command(&self) -> Result<Option<String>, Refused> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: `text` has as many bytes as said, and is alive for the call.
        let told = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &self.run,
                NAME,
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let end = text.iter().position(|unit| *unit == 0);
        let text = String::from_utf16_lossy(&text[..end.unwrap_or(text.len())]);
        said(told, ERROR_SUCCESS, &[ERROR_FILE_NOT_FOUND], text)
    }

    fn approved(&self) -> Result<Option<Vec<u8>>, Refused> {
        let mut flags = [0u8; 64]; // Windows writes 12
        let mut size = flags.len() as u32;
        // SAFETY: as in `command`.
        let told = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &self.approved,
                NAME,
                RRF_RT_REG_BINARY,
                None,
                Some(flags.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let flags = flags[..flags.len().min(size as usize)].to_vec();
        said(told, ERROR_SUCCESS, &[ERROR_FILE_NOT_FOUND], flags)
    }
}

/// Tyts's value alone. One that is gone already is no error.
fn remove(place: &HSTRING) -> Result<(), Refused> {
    // SAFETY: passes texts that outlive the call.
    let told = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, place, NAME) };
    said(told, ERROR_SUCCESS, &[ERROR_FILE_NOT_FOUND], ()).map(|_| ())
}

/// The installer leaves its other half beside the program.
fn is_installed(program: &Path) -> bool {
    program.with_file_name("uninstall.exe").is_file()
}

/// In a place of the registry made for the test, never in the person's own.
#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    use windows::Win32::System::Registry::{
        KEY_ALL_ACCESS, REG_BINARY, REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, REG_VALUE_TYPE,
        RegDeleteTreeW,
    };

    use super::*;

    const OLD_TYTS: PCWSTR = w!("electron.app.Tyts");

    struct Made {
        place: String,
        folder: PathBuf,
    }

    impl Made {
        fn new() -> Made {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("Tyts RS test {}-{next}", std::process::id());
            let place = format!("Software\\{name}");
            let (mut key, mut how) = (Key(HKEY::default()), Default::default());
            // SAFETY: the places are ours; the key is closed once.
            let told = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(&place),
                    None,
                    None,
                    REG_OPTION_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut key.0,
                    Some(&mut how),
                )
            };
            assert_eq!((told, how), (ERROR_SUCCESS, REG_CREATED_NEW_KEY));
            let folder = std::env::temp_dir().join(name);
            fs::create_dir(&folder).unwrap();
            let made = Made { place, folder };
            made.put("Run", OLD_TYTS, REG_SZ, &[b'x', 0, 0, 0]);
            made.put("Approved", OLD_TYTS, REG_BINARY, &[3; 12]);
            made
        }

        fn put(&self, key: &str, name: PCWSTR, kind: REG_VALUE_TYPE, data: &[u8]) {
            let mut open = Key(HKEY::default());
            // SAFETY: as in `new`.
            unsafe {
                let told = RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(format!("{}\\{key}", self.place)),
                    None,
                    None,
                    REG_OPTION_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut open.0,
                    None,
                );
                assert_eq!(told, ERROR_SUCCESS);
                let told = RegSetValueExW(open.0, name, None, kind, Some(data));
                assert_eq!(told, ERROR_SUCCESS);
            }
        }

        /// The Task Manager's switch.
        fn approves(&self, flags: u8) {
            let mut data = [0; 12];
            data[0] = flags;
            self.put("Approved", NAME, REG_BINARY, &data);
        }

        /// Of a program in a folder of its own.
        fn login(&self, folder: &str) -> Login {
            let folder = self.folder.join(folder);
            fs::create_dir_all(&folder).unwrap();
            let program = folder.join("tyts.exe");
            fs::write(&program, "").unwrap();
            Login {
                program,
                run: format!("{}\\Run", self.place).into(),
                approved: format!("{}\\Approved", self.place).into(),
            }
        }

        fn old_tyts_is_as_before(&self) -> bool {
            let mut size = 0;
            ["Run", "Approved"].iter().all(|key| {
                // SAFETY: only the size is asked for.
                let told = unsafe {
                    RegGetValueW(
                        HKEY_CURRENT_USER,
                        &HSTRING::from(format!("{}\\{key}", self.place)),
                        OLD_TYTS,
                        RRF_RT_REG_SZ | RRF_RT_REG_BINARY,
                        None,
                        None,
                        Some(&mut size),
                    )
                };
                told == ERROR_SUCCESS
            })
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            // SAFETY: a key that `new` made, and no one else's.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.place)) };
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn it_is_turned_on_and_off_and_the_values_of_others_stay() {
        let made = Made::new();
        let login = made.login("a b");
        assert_eq!(login.state(), Some(AtLogin::Off));
        login.set(false).unwrap();
        login.set(true).unwrap();
        login.set(true).unwrap();
        assert_eq!(login.state(), Some(AtLogin::On));
        let expected = format!("\"{}\" --at-login", login.program.display());
        assert_eq!(login.command(), Ok(Some(expected)));
        assert!(made.old_tyts_is_as_before());
        login.set(false).unwrap();
        assert_eq!(login.state(), Some(AtLogin::Off));
        assert!(made.old_tyts_is_as_before());
    }

    #[test]
    fn what_the_task_manager_turned_off_is_told_and_turned_on_again() {
        let made = Made::new();
        let login = made.login("a");
        login.set(true).unwrap();
        made.approves(2);
        assert_eq!(login.state(), Some(AtLogin::On));
        made.approves(3);
        assert_eq!(login.state(), Some(AtLogin::Blocked));
        login.mend().unwrap();
        assert_eq!(login.state(), Some(AtLogin::Blocked));
        login.set(true).unwrap();
        assert_eq!(login.state(), Some(AtLogin::On));
        assert!(made.old_tyts_is_as_before());
    }

    #[test]
    fn a_program_that_was_moved_is_found_again_and_a_second_one_takes_nothing() {
        let made = Made::new();
        let (first, second) = (made.login("first"), made.login("second"));
        second.mend().unwrap();
        assert_eq!(second.state(), Some(AtLogin::Off));
        first.set(true).unwrap();
        second.mend().unwrap();
        assert_eq!(second.command(), Ok(command(&first.program)));
        fs::remove_file(&first.program).unwrap();
        second.mend().unwrap();
        assert_eq!(second.command(), Ok(command(&second.program)));
    }

    #[test]
    fn a_program_is_installed_when_it_can_be_uninstalled() {
        let made = Made::new();
        let program = made.login("a").program;
        assert!(!is_installed(&program));
        fs::write(program.with_file_name("uninstall.exe"), "").unwrap();
        assert!(is_installed(&program));
    }
}
