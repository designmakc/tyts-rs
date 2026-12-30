//! The field with the keyboard, asked through UI Automation.

use std::cell::RefCell;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2};
use windows::core::Result;

use crate::FieldKind;

/// How long the program in front may take to answer, in milliseconds; Windows would wait for 2 s
/// and then for 20 s.
const ANSWERS_IN: u32 = 250;

thread_local! {
    /// Kept: making one takes longer than the question.
    static AUTOMATION: RefCell<Option<IUIAutomation2>> = const { RefCell::new(None) };
}

/// For a thread without windows: this one makes COM free-threaded there.
pub fn field_kind() -> FieldKind {
    match AUTOMATION.with_borrow_mut(ask) {
        Ok(true) => FieldKind::Password,
        Ok(false) => FieldKind::Plain,
        Err(_) => FieldKind::Unknown,
    }
}

fn ask(kept: &mut Option<IUIAutomation2>) -> Result<bool> {
    let automation = match kept {
        Some(automation) => automation,
        None => kept.insert(automation()?),
    };
    // SAFETY: COM is on for this thread; the element is released by its own `Drop`.
    unsafe {
        let password = automation.GetFocusedElement()?.CurrentIsPassword()?;
        Ok(password.as_bool())
    }
}

fn automation() -> Result<IUIAutomation2> {
    // SAFETY: COM stays on as long as the thread lives, so all made here is released before.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(ANSWERS_IN)?;
        automation.SetTransactionTimeout(ANSWERS_IN)?;
        Ok(automation)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
    use windows::core::w;

    use super::super::testing::{Front, pump, real_windows};
    use crate::{FieldKind, ask_field};

    const EM_SETPASSWORDCHAR: u32 = 0xcc;

    /// Asks from another thread while this one, the window's, answers.
    fn asked() -> Option<FieldKind> {
        let (tell, told) = channel();
        ask_field(move |kind| {
            let _ = tell.send(kind);
        });
        let mut kind = None;
        pump(Duration::from_secs(5), || {
            kind = told.try_recv().ok();
            kind.is_some()
        });
        kind
    }

    #[test]
    fn a_password_field_is_told_from_a_plain_one() {
        let _turn = real_windows();
        let front = Front::of(w!("EDIT"));
        // The first question also loads UI Automation: that may take longer than an answer may.
        let plain = (0..5)
            .map(|_| asked())
            .find(|k| *k != Some(FieldKind::Unknown));
        assert_eq!(plain, Some(Some(FieldKind::Plain)));
        // SAFETY: a number for our own window.
        unsafe {
            let star = WPARAM('*' as usize);
            SendMessageW(
                front.window,
                EM_SETPASSWORDCHAR,
                Some(star),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(asked(), Some(FieldKind::Password));
    }
}
