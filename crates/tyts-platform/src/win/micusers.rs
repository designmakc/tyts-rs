//! The microphone's users as Windows writes them down for its privacy settings, and their windows.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_KEY_DELETED, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HWND,
    LPARAM, WIN32_ERROR,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::ProcessStatus::K32EnumProcesses;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_QWORD, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, HSTRING, PWSTR, w};

use super::keyboards::path_of;
use crate::micusers::win::{Holder, Process, users};
use crate::micusers::{Refused, Window, said};

const MICROPHONE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
/// The programs that are not from the Store are under it.
const FILES: &str = "NonPackaged";
const GONE: [WIN32_ERROR; 2] = [ERROR_FILE_NOT_FOUND, ERROR_KEY_DELETED];

pub fn microphone_users() -> Option<Vec<(u32, String, Vec<String>)>> {
    let holders = holders(MICROPHONE)?;
    if holders.is_empty() {
        return Some(vec![]);
    }
    let own = std::process::id();
    let own_path = path_of(own).unwrap_or_default();
    Some(users(&holders, &processes()?, &windows(), (own, &own_path)))
}

/// `None` when the registry cannot be read. With nothing written down no one listens.
fn holders(place: &str) -> Option<Vec<Holder>> {
    let families = open_in(place)?.into_iter().map(Holder::Family);
    let files = open_in(&format!("{place}\\{FILES}"))?;
    let files = files.into_iter().map(Holder::File);
    Some(families.chain(files).collect())
}

/// The names under `place` of those that have not given the microphone back.
fn open_in(place: &str) -> Option<Vec<String>> {
    let mut key = Key(HKEY::default());
    // SAFETY: the place for the key is ours; the key is closed once.
    let told = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(place),
            None,
            KEY_READ,
            &mut key.0,
        )
    };
    if said(told, ERROR_SUCCESS, &GONE, ()).ok()?.is_none() {
        return Some(vec![]);
    }
    let mut open = vec![];
    for index in 0.. {
        let mut name = [0u16; 256]; // the longest there can be, and its end
        let mut length = name.len() as u32;
        // SAFETY: `name` is as long as said.
        let told = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if told == ERROR_NO_MORE_ITEMS {
            break;
        }
        if told != ERROR_SUCCESS {
            return None;
        }
        let name = String::from_utf16_lossy(&name[..length as usize]);
        if stopped(&key, &name).ok()? == Some(0) {
            open.push(name);
        }
    }
    Some(open)
}

/// When it gave the microphone back; 0 while it has it. `None` for one that never had it.
fn stopped(key: &Key, name: &str) -> Result<Option<u64>, Refused> {
    let mut time = 0u64;
    let mut size = size_of_val(&time) as u32;
    // SAFETY: the pointers are to `time` and to its size in bytes, both alive for the call.
    let told = unsafe {
        RegGetValueW(
            key.0,
            &HSTRING::from(name),
            w!("LastUsedTimeStop"),
            RRF_RT_REG_QWORD,
            None,
            Some((&raw mut time).cast()),
            Some(&mut size),
        )
    };
    said(told, ERROR_SUCCESS, &GONE, time)
}

pub struct Key(pub HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the key is ours and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Those that may be looked at. The system's own may not, and there always are some, so one that
/// refuses is taken for one that is not running.
fn processes() -> Option<Vec<Process>> {
    let mut ids = vec![0u32; 1024];
    loop {
        let size = size_of_val(&ids[..]) as u32;
        let mut told = 0;
        // SAFETY: `ids` has `size` bytes.
        if !unsafe { K32EnumProcesses(ids.as_mut_ptr(), size, &mut told) }.as_bool() {
            return None;
        }
        // Full: there may be more.
        if told < size {
            ids.truncate(told as usize / size_of::<u32>());
            break;
        }
        ids.resize(2 * ids.len(), 0);
    }
    let process = |id| {
        Some(Process {
            id,
            path: path_of(id)?,
            family: family_of(id),
        })
    };
    Some(ids.into_iter().filter_map(process).collect())
}

fn family_of(process: u32) -> Option<String> {
    let mut name = [0u16; 256];
    let mut length = name.len() as u32;
    // SAFETY: `name` is as long as said; the handle is ours, closed once.
    let told = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let told = GetPackageFamilyName(handle, &mut length, Some(PWSTR(name.as_mut_ptr())));
        let _ = CloseHandle(handle);
        told
    };
    let name = name.get(..(length as usize).checked_sub(1)?)?; // without its end
    (told == ERROR_SUCCESS).then(|| String::from_utf16_lossy(name))
}

/// The windows the person may see, but for our own: those would be asked, and not the system.
fn windows() -> Vec<Window> {
    let mut windows: Vec<Window> = vec![];
    // SAFETY: `add` gets the list back, which lives through the call.
    let _ = unsafe { EnumWindows(Some(add), LPARAM((&raw mut windows) as isize)) };
    windows
}

unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` is what `windows` passed, and no one else uses it meanwhile.
    let windows = unsafe { &mut *(list.0 as *mut Vec<Window>) };
    let mut process = 0;
    let mut title = [0u16; 512];
    // SAFETY: only asks the system; the places are ours.
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        if process == std::process::id() || !IsWindowVisible(window).as_bool() {
            return true.into();
        }
        GetWindowTextW(window, &mut title)
    };
    let title = title.get(..usize::try_from(length).unwrap_or(0));
    windows.push((process, String::from_utf16_lossy(title.unwrap_or_default())));
    true.into()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use windows::Win32::System::Registry::{
        REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, REG_QWORD, REG_SZ,
        REG_VALUE_TYPE, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
    };

    use super::*;

    /// A place of our own in the registry. It goes when this does, and with the session at last.
    struct Place(String);

    impl Place {
        fn new() -> Place {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let (own, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = format!("Software\\tyts-test-micusers-{own}-{next}");
            let (_, how) = Place::made(&path);
            // Before there is a `Place`, which would remove what is not ours.
            assert_eq!(how, REG_CREATED_NEW_KEY, "somebody else's key");
            Place(path)
        }

        fn key(&self, name: &str) -> Key {
            Place::made(&format!("{}\\{name}", self.0)).0
        }

        fn made(path: &str) -> (Key, REG_CREATE_KEY_DISPOSITION) {
            let mut how = REG_CREATE_KEY_DISPOSITION::default();
            let mut key = Key(HKEY::default());
            // SAFETY: the place for the key is ours; the key is closed once.
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(path),
                    None,
                    None,
                    REG_OPTION_VOLATILE,
                    windows::Win32::System::Registry::KEY_ALL_ACCESS,
                    None,
                    &mut key.0,
                    Some(&mut how),
                )
            }
            .ok()
            .unwrap();
            (key, how)
        }

        fn has(&self, name: &str, kind: REG_VALUE_TYPE, value: &[u8]) {
            let key = self.key(name);
            // SAFETY: the key is open, and the value is as long as it says.
            unsafe { RegSetValueExW(key.0, w!("LastUsedTimeStop"), None, kind, Some(value)) }
                .ok()
                .unwrap();
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            // SAFETY: only what is under our own name.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0[..])) };
        }
    }

    #[test]
    fn those_that_have_not_stopped_are_read() {
        let place = Place::new();
        assert!(holders(&place.0).unwrap().is_empty());
        let time = |time: u64| time.to_le_bytes();
        place.has("MSTeams_8wekyb3d8bbwe", REG_QWORD, &time(0));
        place.has("Other_1", REG_QWORD, &time(133_000_000_000_000_000));
        place.key("Never_1");
        place.has("NonPackaged\\C:#Apps#zoom.exe", REG_QWORD, &time(0));
        place.has("NonPackaged\\C:#Apps#old.exe", REG_QWORD, &time(5));
        let told: Vec<_> = holders(&place.0)
            .unwrap()
            .into_iter()
            .map(|holder| match holder {
                Holder::Family(name) => format!("family {name}"),
                Holder::File(name) => format!("file {name}"),
            })
            .collect();
        let expected = ["family MSTeams_8wekyb3d8bbwe", "file C:#Apps#zoom.exe"];
        assert_eq!(told, expected);
    }

    #[test]
    fn what_cannot_be_read_is_not_passed_over() {
        for name in ["Odd_1", "NonPackaged\\C:#Apps#odd.exe"] {
            let place = Place::new();
            place.has("MSTeams_8wekyb3d8bbwe", REG_QWORD, &0u64.to_le_bytes());
            assert!(holders(&place.0).is_some());
            place.has(name, REG_SZ, &[0, 0]);
            assert!(holders(&place.0).is_none());
        }
    }

    #[test]
    fn with_nothing_written_down_no_one_listens() {
        assert!(
            holders("Software\\tyts-test-micusers-none")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn this_process_is_among_the_running_ones_with_its_path() {
        let own = std::process::id();
        let processes = processes().unwrap();
        let own = processes.iter().find(|process| process.id == own).unwrap();
        let file = std::env::current_exe().unwrap();
        let file = file.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(own.path.contains(":\\") && own.path.to_lowercase().ends_with(&file));
        assert!(own.family.is_none());
        let _ = windows(); // it ends
    }
}
