//! What the tests with the real Windows share. They run in CI alone, never on a person's computer:
//! they press keys and take the clipboard.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::Input::{
    RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RIDEV_DEVNOTIFY, RIDEV_REMOVE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SetForegroundWindow, TranslateMessage, WINDOW_EX_STYLE, WM_XBUTTONDOWN, WM_XBUTTONUP,
    WNDCLASSW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

/// What one test asks of Windows holds for the whole process: those with the real one take turns.
pub fn real_windows() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A window that does nothing with a key.
pub const CLASS: PCWSTR = w!("Tyts test");

/// A window in front with the keyboard, and a hidden one that raw input is sent to, as winit
/// has them.
pub struct Front {
    pub window: HWND,
    hidden: HWND,
}

impl Front {
    /// A plain window.
    pub fn new() -> Front {
        Front::of(CLASS)
    }

    /// `class`: that of the window in front.
    pub fn of(class: PCWSTR) -> Front {
        // SAFETY: `on_test_window` is a window procedure and lives as long as the program; the
        // strings are constants.
        unsafe {
            let module = GetModuleHandleW(None).unwrap().into();
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_test_window),
                hInstance: module,
                lpszClassName: CLASS,
                ..Default::default()
            });
            // Under the pointer: a side button that no hook takes must reach no other program.
            let mut at = POINT::default();
            GetCursorPos(&mut at).unwrap();
            let make = |ex, class, style| {
                let (x, y) = (at.x - 100, at.y - 100);
                let (none, module) = (PCWSTR::null(), Some(module));
                CreateWindowExW(
                    ex, class, none, style, x, y, 200, 200, None, None, module, None,
                )
                .unwrap()
            };
            let front = Front {
                window: make(WS_EX_TOPMOST, class, WS_POPUP | WS_VISIBLE),
                hidden: make(WINDOW_EX_STYLE(0), CLASS, WS_POPUP),
            };
            front.come_forward();
            front
        }
    }

    /// Windows lets only the program in front give its place away: for a moment this thread
    /// is one with that program's.
    fn come_forward(&self) {
        let end = Instant::now() + Duration::from_secs(3);
        while !self.is_in_front() {
            assert!(
                Instant::now() < end,
                "the test's window did not come to the front: nothing is learned"
            );
            // SAFETY: passes numbers and our own window.
            unsafe {
                let other = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let this = GetCurrentThreadId();
                let one =
                    other != 0 && other != this && AttachThreadInput(this, other, true).as_bool();
                let _ = SetForegroundWindow(self.window);
                let _ = SetFocus(Some(self.window));
                if one {
                    let _ = AttachThreadInput(this, other, false);
                }
            }
            pump(Duration::from_millis(50), || false);
        }
    }

    pub fn is_in_front(&self) -> bool {
        // SAFETY: only asks the system.
        unsafe { GetForegroundWindow() == self.window && GetFocus() == self.window }
    }

    /// Raw input as winit 0.30.13 asks for it: `register_all_mice_and_keyboards_for_raw_input`
    /// with `WhenFocused`, and with `Never` to end it.
    pub fn raw_input(&self, on: bool) {
        let (flags, target) = if on {
            (RIDEV_DEVNOTIFY, self.hidden)
        } else {
            (RIDEV_REMOVE, HWND::default())
        };
        raw_input(flags, target).unwrap();
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        let _ = raw_input(RIDEV_REMOVE, HWND::default());
        // SAFETY: the windows of `new`, on the thread that made them.
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = DestroyWindow(self.hidden);
        }
    }
}

fn raw_input(flags: RAWINPUTDEVICE_FLAGS, target: HWND) -> windows::core::Result<()> {
    const GENERIC: u16 = 1;
    const MOUSE: u16 = 2;
    const KEYBOARD: u16 = 6;
    let devices = [MOUSE, KEYBOARD].map(|usage| RAWINPUTDEVICE {
        usUsagePage: GENERIC,
        usUsage: usage,
        dwFlags: flags,
        hwndTarget: target,
    });
    // SAFETY: a slice of devices with the size of one.
    unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }
}

unsafe extern "system" fn on_test_window(
    window: HWND,
    message: u32,
    what: WPARAM,
    more: LPARAM,
) -> LRESULT {
    // Windows would make "back" of it.
    if matches!(message, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        return LRESULT(1);
    }
    // SAFETY: what Windows gave us, passed on.
    unsafe { DefWindowProcW(window, message, what, more) }
}

/// Lets the windows of this thread live until `done`, or for `time`.
pub fn pump(time: Duration, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + time;
    while !done() && Instant::now() < end {
        let mut msg = MSG::default();
        // SAFETY: `msg` is ours and alive for the calls.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                // A text field takes Ctrl+V as the character it makes.
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}
