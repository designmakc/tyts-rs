//! The names and the version, from Foundation and the system's settings.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFRetained, CFString};
use objc2_foundation::{NSFullUserName, NSProcessInfo, NSUserName};

use crate::about::parts_of;

pub fn account() -> Vec<Option<String>> {
    vec![
        Some(NSUserName().to_string()),
        Some(NSFullUserName().to_string()),
    ]
}

/// The name in Settings, the one other computers see, and the one the terminal shows.
pub fn computer_names() -> Vec<Option<String>> {
    // SAFETY: both may be asked with no session and no place for the encoding.
    let (shown, seen) = unsafe {
        (
            SCDynamicStoreCopyComputerName(ptr::null(), ptr::null_mut()),
            SCDynamicStoreCopyLocalHostName(ptr::null()),
        )
    };
    let text = |name: Option<NonNull<CFString>>| {
        // SAFETY: the name is ours to release, as with all that `Copy` gives.
        name.map(|name| unsafe { CFRetained::from_raw(name) }.to_string())
    };
    let mut names = vec![text(shown), text(seen)];
    names.extend(parts_of(host()));
    names
}

pub fn system_name() -> String {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    let (major, minor, patch) = (
        version.majorVersion,
        version.minorVersion,
        version.patchVersion,
    );
    match patch {
        0 => format!("macOS {major}.{minor}"),
        _ => format!("macOS {major}.{minor}.{patch}"),
    }
}

fn host() -> Option<String> {
    let mut name = [0; 256]; // the longest there can be, and its end
    // SAFETY: `name` is as long as said.
    if unsafe { gethostname(name.as_mut_ptr().cast::<c_char>(), name.len()) } != 0 {
        return None;
    }
    let name = CStr::from_bytes_until_nul(&name).ok()?;
    Some(name.to_string_lossy().into_owned())
}

unsafe extern "C" {
    fn gethostname(name: *mut c_char, length: usize) -> c_int;
}

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyComputerName(
        store: *const c_void,
        encoding: *mut u32,
    ) -> Option<NonNull<CFString>>;
    fn SCDynamicStoreCopyLocalHostName(store: *const c_void) -> Option<NonNull<CFString>>;
}
