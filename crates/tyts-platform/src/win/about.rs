//! The names and the version, from the system and its registry.

use std::ffi::c_void;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::SystemInformation::{
    ComputerNameDnsFullyQualified, ComputerNameNetBIOS, GetComputerNameExW,
};
use windows::Win32::System::WindowsProgramming::GetUserNameW;
use windows::core::{PCWSTR, PWSTR, w};

use crate::about::{parts_of, windows_name};

/// Longer than any of the names may be.
const ROOM: usize = 1024;

pub fn account() -> Vec<Option<String>> {
    vec![
        // SAFETY: the room is as long as said.
        told(|to, room| unsafe { GetUserNameW(Some(to), room) }.is_ok()),
        // An account of this computer alone has none.
        // SAFETY: as above.
        told(|to, room| unsafe { GetUserNameExW(NameDisplay, Some(to), room) } != 0),
    ]
}

pub fn computer_names() -> Vec<Option<String>> {
    let name = |kind| {
        // SAFETY: the room is as long as said.
        told(|to, room| unsafe { GetComputerNameExW(kind, Some(to), room) }.is_ok())
    };
    let mut names = vec![name(ComputerNameNetBIOS)];
    names.extend(parts_of(name(ComputerNameDnsFullyQualified)));
    names
}

pub fn system_name() -> String {
    windows_name(
        text(w!("ProductName")),
        text(w!("DisplayVersion")),
        text(w!("CurrentBuild")),
        number(w!("UBR")),
    )
}

/// `tell` writes a text with its end and gives whether it could.
fn told(tell: impl FnOnce(PWSTR, &mut u32) -> bool) -> Option<String> {
    let mut text = [0u16; ROOM];
    let mut room = ROOM as u32;
    tell(PWSTR(text.as_mut_ptr()), &mut room).then(|| until_end(&text))
}

fn until_end(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

fn text(name: PCWSTR) -> Option<String> {
    let mut text = [0u16; ROOM];
    let size = size_of_val(&text);
    value(name, RRF_RT_REG_SZ, text.as_mut_ptr().cast(), size).then(|| until_end(&text))
}

fn number(name: PCWSTR) -> Option<u32> {
    let mut number = 0u32;
    let size = size_of_val(&number);
    value(name, RRF_RT_REG_DWORD, (&raw mut number).cast(), size).then_some(number)
}

/// Reads a value on this Windows into `to`, which has `size` bytes.
fn value(name: PCWSTR, kind: REG_ROUTINE_FLAGS, to: *mut c_void, size: usize) -> bool {
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let mut size = size as u32;
    // SAFETY: `to` has `size` bytes, as the two callers say; a text is given with its end.
    let told = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            kind,
            None,
            Some(to),
            Some(&mut size),
        )
    };
    told == ERROR_SUCCESS
}
