//! The monitors, and a window over the others.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, GetWindowThreadProcessId, LWA_ALPHA, MONITORINFOF_PRIMARY,
    STYLESTRUCT, SetLayeredWindowAttributes, SetWindowLongPtrW, WM_NCDESTROY, WM_STYLECHANGING,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use raw_window_handle::{RawWindowHandle, WindowHandle};

use crate::{Rect, Screen};

/// Ours among those who listen to one window.
const LISTENER: usize = 0x2b7a;

pub fn screens() -> Vec<Screen> {
    let mut monitors: Vec<HMONITOR> = vec![];
    // SAFETY: `note` is called only during the call, with this very list.
    unsafe {
        let list = LPARAM((&raw mut monitors) as isize);
        let _ = EnumDisplayMonitors(None, None, Some(note), list);
    }
    let mut screens: Vec<_> = monitors.into_iter().filter_map(screen).collect();
    screens.sort_by_key(|(is_main, _)| !is_main);
    screens.into_iter().map(|(_, screen)| screen).collect()
}

unsafe extern "system" fn note(monitor: HMONITOR, _: HDC, _: *mut RECT, monitors: LPARAM) -> BOOL {
    // SAFETY: the list of `screens`, which waits for this call and does not touch it.
    unsafe { (*(monitors.0 as *mut Vec<HMONITOR>)).push(monitor) };
    true.into()
}

/// Whether it is the main one. None: it was unplugged this moment.
fn screen(monitor: HMONITOR) -> Option<(bool, Screen)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the places are ours, of the size said, and alive for the calls.
    unsafe {
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    let screen = Screen {
        bounds: rect(info.rcMonitor),
        work: rect(info.rcWork),
        scale: f64::from(dpi) / 96.0,
    };
    Some((info.dwFlags & MONITORINFOF_PRIMARY != 0, screen))
}

fn rect(place: RECT) -> Rect {
    Rect {
        x: place.left,
        y: place.top,
        width: place.right - place.left,
        height: place.bottom - place.top,
    }
}

pub fn float_over(window: WindowHandle) {
    let RawWindowHandle::Win32(handle) = window.as_raw() else {
        return;
    };
    let window = HWND(handle.hwnd.get() as *mut _);
    // SAFETY: a `WindowHandle` is of a window that is alive as long as it is borrowed; Windows
    // refuses a dead one. `keep_style` lives as long as the program.
    unsafe {
        // Only a window of this thread can be listened to.
        if GetWindowThreadProcessId(window, None) != GetCurrentThreadId()
            || !SetWindowSubclass(window, Some(keep_style), LISTENER, 0).as_bool()
        {
            return;
        }
        // The same style again: `keep_style` puts its own part in.
        SetWindowLongPtrW(window, GWL_EXSTYLE, GetWindowLongPtrW(window, GWL_EXSTYLE));
        // A layered window is not drawn until it is said how: winit makes it one to let clicks
        // through, and does not say.
        // https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#layered-windows
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
        // Refused by Windows 10: the corners stay square.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
    }
}

/// winit writes the whole style anew each time it shows a window or changes it (0.30.13,
/// `WindowFlags::apply_diff`), so what is set once would be gone.
unsafe extern "system" fn keep_style(
    window: HWND,
    message: u32,
    what: WPARAM,
    more: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: with WM_STYLECHANGING Windows passes a STYLESTRUCT to be changed, alive for the
    // call; the rest is what Windows gave us, passed on.
    unsafe {
        match message {
            WM_STYLECHANGING if what.0 as i32 == GWL_EXSTYLE.0 => {
                let answer = DefSubclassProc(window, message, what, more);
                let style = &mut (*(more.0 as *mut STYLESTRUCT)).styleNew;
                *style = with_ours(*style);
                return answer;
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(window, Some(keep_style), LISTENER);
            }
            _ => {}
        }
        DefSubclassProc(window, message, what, more)
    }
}

fn with_ours(style: u32) -> u32 {
    // That one would bring the button on the taskbar back.
    style & !WS_EX_APPWINDOW.0 | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED).0
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroIsize;
    use std::thread;

    use raw_window_handle::Win32WindowHandle;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetLayeredWindowAttributes, LAYERED_WINDOW_ATTRIBUTES_FLAGS, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT,
    };

    use super::super::testing::{Front, real_windows};
    use super::*;

    fn float(window: isize) {
        let handle = Win32WindowHandle::new(NonZeroIsize::new(window).unwrap());
        // SAFETY: a window of the test's, alive for the call.
        float_over(unsafe { WindowHandle::borrow_raw(handle.into()) });
    }

    fn style(window: HWND) -> u32 {
        // SAFETY: only asks the system.
        unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 }
    }

    #[test]
    fn the_main_screen_comes_first() {
        let _turn = real_windows();
        let screens = screens();
        // The main one's corner is where Windows counts from.
        assert_eq!((screens[0].bounds.x, screens[0].bounds.y), (0, 0));
    }

    #[test]
    fn the_style_stays_when_winit_writes_its_own() {
        let _turn = real_windows();
        let front = Front::new();
        let window = front.window;
        float(window.0 as isize);
        let ours = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED).0;
        assert_eq!(style(window) & ours, ours);
        let winit = WS_EX_APPWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        for theirs in [winit, WS_EX_APPWINDOW | WS_EX_TOPMOST] {
            // SAFETY: a number for our own window.
            unsafe { SetWindowLongPtrW(window, GWL_EXSTYLE, theirs.0 as isize) };
            let now = style(window);
            assert_eq!(now & ours, ours);
            assert_eq!(now & WS_EX_APPWINDOW.0, 0);
            assert_eq!(now & WS_EX_TRANSPARENT.0, theirs.0 & WS_EX_TRANSPARENT.0);
        }
        let (mut alpha, mut how) = (0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
        // SAFETY: the places are ours and alive for the call.
        unsafe { GetLayeredWindowAttributes(window, None, Some(&mut alpha), Some(&mut how)) }
            .unwrap();
        assert_eq!((alpha, how), (255, LWA_ALPHA));
        assert!(front.is_in_front());
    }

    #[test]
    fn a_window_of_another_thread_is_left_alone() {
        let _turn = real_windows();
        let front = Front::new();
        let (window, before) = (front.window.0 as isize, style(front.window));
        thread::spawn(move || float(window)).join().unwrap();
        assert_eq!(style(front.window), before);
    }
}
