use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use crate::{Access, Permission};

/// The switches of Settings › Privacy › Microphone.
const MICROPHONE: PCWSTR = w!(
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
);
/// "Let desktop apps access your microphone": it covers Tyts.
const DESKTOP_APPS: PCWSTR = w!(
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone\NonPackaged"
);

pub fn access(p: Permission) -> Access {
    match p {
        // Windows asks a desktop program nothing: the microphone is off only by these switches.
        Permission::Microphone => {
            let off = denied(HKEY_LOCAL_MACHINE, MICROPHONE)
                || denied(HKEY_CURRENT_USER, MICROPHONE)
                || denied(HKEY_CURRENT_USER, DESKTOP_APPS);
            if off { Access::Denied } else { Access::Allowed }
        }
        Permission::Accessibility | Permission::ScreenRecording => Access::Allowed,
    }
}

pub fn ask_for_microphone(answered: impl FnOnce(bool) + Send + 'static) {
    answered(access(Permission::Microphone) == Access::Allowed);
}

/// The person selects the piece themselves: there is nothing to ask.
pub fn ask_for_screen_recording() {}

/// A switch never touched, or an old Windows without it, denies nothing.
fn denied(root: HKEY, key: PCWSTR) -> bool {
    let mut value = [0u16; 16];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: the pointers are to `value` and to its size in bytes, both alive for the call.
    let result = unsafe {
        RegGetValueW(
            root,
            key,
            w!("Value"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let text = value.split(|&c| c == 0).next().unwrap_or_default();
    result == ERROR_SUCCESS && String::from_utf16_lossy(text) == "Deny"
}

pub fn open_access_settings(p: Permission) {
    if p != Permission::Microphone {
        return; // Always allowed: there is no such page.
    }
    // SAFETY: constant strings; no window and no memory of ours is passed.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:privacy-microphone"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_microphone_may_be_denied() {
        assert_ne!(access(Permission::Microphone), Access::NotAsked);
        assert_eq!(access(Permission::Accessibility), Access::Allowed);
        assert_eq!(access(Permission::ScreenRecording), Access::Allowed);
    }

    #[test]
    fn asking_for_the_microphone_tells_what_the_switches_say() {
        let (tell, told) = std::sync::mpsc::channel();
        ask_for_microphone(move |yes| tell.send(yes).unwrap());
        let allowed = access(Permission::Microphone) == Access::Allowed;
        assert_eq!(told.try_recv(), Ok(allowed));
    }

    #[test]
    fn a_switch_that_is_not_there_denies_nothing() {
        assert!(!denied(
            HKEY_CURRENT_USER,
            w!(r"Software\No such key of Tyts")
        ));
    }
}
