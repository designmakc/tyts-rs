use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, IsIconic, IsWindowVisible, SetForegroundWindow,
};

use super::paste::process_of;

pub fn pointer() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: the place is ours and alive for the call.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
}

#[derive(Clone)]
pub struct InFront {
    /// A number: it goes to other threads.
    window: isize,
    process: u32,
}

fn front() -> HWND {
    // SAFETY: only asks the system.
    unsafe { GetForegroundWindow() }
}

impl InFront {
    pub fn now() -> Option<InFront> {
        InFront::first().filter(|front| front.process != std::process::id())
    }

    pub fn first() -> Option<InFront> {
        let front = front();
        let process = process_of(front)?;
        let window = front.0 as isize;
        Some(InFront { window, process })
    }

    fn window(&self) -> HWND {
        HWND(self.window as _)
    }

    /// Windows gives the numbers of closed windows to new ones.
    fn is_open(&self) -> bool {
        process_of(self.window()) == Some(self.process)
    }

    pub fn give_back(&self) -> bool {
        let window = self.window();
        if process_of(front()) != Some(std::process::id()) || !self.is_open() || !is_seen(window) {
            return false;
        }
        // SAFETY: passes numbers; Windows refuses a window that is gone.
        unsafe {
            // Shut off by a dialog of its own, it does not take the keys.
            IsWindowEnabled(window).as_bool() && SetForegroundWindow(window).as_bool()
        }
    }

    pub fn has_the_keyboard(&self) -> bool {
        front() == self.window() && self.is_open()
    }

    /// Windows always tells the window.
    pub fn may_be_read(&self) -> bool {
        self.has_the_keyboard()
    }
}

/// Neither folded nor on another desktop, where Windows would take the person to.
fn is_seen(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is ours, of the size said, and alive for the call.
    unsafe {
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of_val(&cloaked) as u32,
        );
        IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && cloaked == 0
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, stdin};
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SetCursorPos,
        ShowWindowAsync, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::PCWSTR;

    use super::super::testing::{CLASS, Front, pump, real_windows};
    use super::*;

    const LONG: Duration = Duration::from_secs(5);

    /// Another program with a window. Its test below is its `main`.
    struct Other(Child);

    impl Other {
        /// It is in front when this returns.
        fn new() -> (Other, InFront) {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "--nocapture"])
                .arg("sys::front::tests::another_program")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = BufReader::new(child.stdout.take().unwrap()).lines();
            let other = Other(child);
            let ready = lines.map_while(Result::ok).any(|l| l.contains("in front"));
            assert!(ready, "the other program has no window");
            let front = InFront::now().unwrap();
            assert_eq!(front.process, other.0.id());
            (other, front)
        }
    }

    impl Drop for Other {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "the other program of the tests below"]
    fn another_program() {
        let _front = Front::new();
        println!("in front");
        let ends = std::thread::spawn(|| stdin().read(&mut [0]));
        pump(Duration::from_secs(30), || ends.is_finished());
    }

    #[test]
    fn the_pointer_is_where_it_was_put() {
        let _turn = real_windows();
        let before = pointer().unwrap();
        // SAFETY: passes numbers.
        unsafe { SetCursorPos(123, 45) }.unwrap();
        let now = pointer();
        // SAFETY: as above.
        let _ = unsafe { SetCursorPos(before.0, before.1) };
        assert_eq!(now, Some((123, 45)));
    }

    #[test]
    fn the_keyboard_goes_back_to_the_program_that_had_it() {
        let _turn = real_windows();
        let (_other, was) = Other::new();
        assert!(was.has_the_keyboard());
        let ours = Front::new();
        assert!(InFront::now().is_none());
        assert!(!was.has_the_keyboard());
        assert!(was.give_back());
        pump(LONG, || was.has_the_keyboard());
        assert!(was.has_the_keyboard());
        // The person is elsewhere: it is not called again.
        assert!(!was.give_back());
        drop(ours);
    }

    /// Our window has kept the front and the keyboard, also once Windows is done with `step`.
    #[track_caller]
    fn assert_kept(ours: &Front, was: &InFront, step: &str) {
        pump(Duration::from_millis(100), || false);
        let whose = |window: HWND| match process_of(window) {
            _ if window == ours.window => "ours",
            _ if window == was.window() => "the other program's",
            None => "none",
            Some(process) if process == std::process::id() => "another one of ours",
            Some(_) => "a third program's",
        };
        // SAFETY: only asks the system.
        let focus = unsafe { GetFocus() };
        let now = (whose(front()), whose(focus));
        assert_eq!(now, ("ours", "ours"), "(in front, focus) after: {step}");
    }

    #[test]
    fn a_window_that_is_folded_or_gone_is_left_alone() {
        let _turn = real_windows();
        let (other, was) = Other::new();
        let ours = Front::new();
        assert_kept(&ours, &was, "our window came");
        // Not `SW_MINIMIZE`: that one also activates the next window in the Z order, by itself.
        // SAFETY: passes numbers.
        unsafe {
            let _ = ShowWindowAsync(was.window(), SW_SHOWMINNOACTIVE);
            pump(LONG, || IsIconic(was.window()).as_bool());
            assert!(IsIconic(was.window()).as_bool());
        }
        assert_kept(&ours, &was, "the other one was folded");
        assert!(!was.give_back());
        assert_kept(&ours, &was, "give_back to the folded one");
        // SAFETY: as above.
        unsafe {
            let _ = ShowWindowAsync(was.window(), SW_SHOWNOACTIVATE);
            pump(LONG, || !IsIconic(was.window()).as_bool());
            assert!(!IsIconic(was.window()).as_bool());
        }
        assert_kept(&ours, &was, "the other one was unfolded");
        drop(other);
        assert_kept(&ours, &was, "the other program ended");
        assert!(!was.give_back());
        assert_kept(&ours, &was, "give_back to the one that is gone");
    }

    #[test]
    fn another_window_of_the_same_program_is_not_the_one() {
        let _turn = real_windows();
        let first = Front::new();
        // As if this were another program.
        let of = |window: HWND| InFront {
            window: window.0 as isize,
            process: std::process::id(),
        };
        let was = of(first.window);
        assert!(was.has_the_keyboard());
        // SAFETY: passes a window of ours.
        let dialog = unsafe { owned_by(first.window) };
        // SAFETY: a window of ours, in front as our other one was.
        assert!(unsafe { SetForegroundWindow(dialog) }.as_bool());
        pump(LONG, || front() == dialog);
        assert!(of(dialog).has_the_keyboard());
        assert!(!was.has_the_keyboard());
        // Shut off by it, it does not get the keyboard, and nor does the dialog.
        // SAFETY: windows of ours, on this thread.
        unsafe {
            let _ = EnableWindow(first.window, false);
            assert!(!was.give_back());
            let _ = EnableWindow(first.window, true);
            DestroyWindow(dialog).unwrap();
        }
        let gone = of(dialog);
        assert!(!gone.has_the_keyboard());
        assert!(!gone.give_back());
    }

    /// A window over that one, as a dialog is.
    ///
    /// # Safety
    ///
    /// `owner` is a window of this thread.
    unsafe fn owned_by(owner: HWND) -> HWND {
        // SAFETY: the class is registered by `Front`; the strings are constants.
        unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                CLASS,
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE,
                10,
                10,
                100,
                100,
                Some(owner),
                None,
                None,
                None,
            )
        }
        .unwrap()
    }

    #[test]
    fn a_third_program_keeps_the_keyboard() {
        let _turn = real_windows();
        let (_other, was) = Other::new();
        let _ours = Front::new();
        let (_third, third) = Other::new();
        assert!(!was.give_back());
        pump(Duration::from_millis(200), || false);
        assert!(third.has_the_keyboard());
    }
}
