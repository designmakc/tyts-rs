//! Keyboard layouts, the window in front and the layout of its thread.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SLOCALIZEDLANGUAGENAME,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardLayoutList, HKL, MAPVK_VK_TO_VSC, MapVirtualKeyExW,
    ToUnicodeEx, VK_CAPITAL, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId,
    IsHungAppWindow, IsZoomed, PostMessageW, WM_INPUTLANGCHANGEREQUEST,
};
use windows::core::{PCWSTR, PWSTR};

use crate::SystemKeyboard;
use crate::keyboards::{Latest, language, typed};

/// How often the screen and the list of layouts are looked at: Windows tells of neither.
const LOOK: Duration = Duration::from_secs(1);
/// The keys that may type a character: space, digits, letters, punctuation, the key by the left
/// Shift.
const TYPING: [std::ops::RangeInclusive<u16>; 6] = [
    0x20..=0x20,
    0x30..=0x39,
    0x41..=0x5a,
    0xba..=0xc0,
    0xdb..=0xdf,
    0xe2..=0xe2,
];
/// For `ToUnicodeEx`: a dead key the person has pressed stays pressed.
const KEEP_STATE: u32 = 4;

pub fn keyboards() -> Vec<SystemKeyboard> {
    let mut all: Vec<_> = layouts().into_iter().map(keyboard).collect();
    // Two layouts of one language are told apart.
    let names: Vec<_> = all.iter().map(|k| k.name.clone()).collect();
    for k in &mut all {
        if k.name.is_empty() {
            k.name.clone_from(&k.id);
        } else if names.iter().filter(|name| **name == k.name).count() > 1 {
            k.name = format!("{} ({})", k.name, k.id);
        }
    }
    all
}

fn layouts() -> Vec<HKL> {
    // SAFETY: Windows writes no more than the slice holds.
    unsafe {
        let count = GetKeyboardLayoutList(None);
        let mut list = vec![HKL::default(); usize::try_from(count).unwrap_or(0)];
        let count = GetKeyboardLayoutList(Some(&mut list));
        // One may have been taken away between the calls.
        list.truncate(usize::try_from(count).unwrap_or(0));
        list
    }
}

/// The low half of the handle, as the old Tyts keeps it.
fn id_of(layout: HKL) -> String {
    format!("{:08X}", layout.0 as usize as u32)
}

fn keyboard(layout: HKL) -> SystemKeyboard {
    let (mut tag, mut name) = ([0; 85], [0; 128]);
    // SAFETY: Windows writes no more than the slices hold, and ends the text with a zero.
    let (tag, name) = unsafe {
        let language = layout.0 as usize as u32 & 0xffff;
        let length = LCIDToLocaleName(language, Some(&mut tag), 0);
        let length = if length > 0 {
            GetLocaleInfoEx(
                PCWSTR(tag.as_ptr()),
                LOCALE_SLOCALIZEDLANGUAGENAME,
                Some(&mut name),
            )
        } else {
            0
        };
        // Without a name the first unit is still a zero.
        name[usize::try_from(length).map_or(0, |l| l.min(name.len() - 1))] = 0;
        (text(&tag), text(&name))
    };
    SystemKeyboard {
        id: id_of(layout),
        name,
        lang: language(&tag),
        keys: keys_of(layout),
    }
}

/// Up to the zero.
fn text(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn keys_of(layout: HKL) -> Vec<((u16, bool), char)> {
    let mut keys = vec![];
    for shift in [false, true] {
        let mut state = [0; 256];
        state[usize::from(VK_SHIFT.0)] = if shift { 0x80 } else { 0 };
        for vk in TYPING.into_iter().flatten() {
            let mut units = [0; 8];
            // SAFETY: Windows writes no more than the slice holds.
            let length = unsafe {
                let scan = MapVirtualKeyExW(vk.into(), MAPVK_VK_TO_VSC, Some(layout));
                ToUnicodeEx(
                    vk.into(),
                    scan,
                    &state,
                    &mut units,
                    KEEP_STATE,
                    Some(layout),
                )
            };
            // A dead key gives -1.
            let units = usize::try_from(length).ok().and_then(|l| units.get(..l));
            if let Some(c) = units.and_then(typed) {
                keys.push(((vk, shift), c));
            }
        }
    }
    keys
}

pub struct Desktop {
    /// The last window in front, its process and that one's file: it is not asked for each key.
    program: Latest<(usize, u32, String)>,
    full_screen: Arc<AtomicBool>,
    /// The thread ends without it.
    _running: Sender<()>,
}

impl Desktop {
    pub fn start(changed: Box<dyn Fn() + Send>) -> Desktop {
        let full_screen = Arc::new(AtomicBool::new(false));
        let (running, ended) = channel();
        let seen = full_screen.clone();
        let mut known = ids();
        // Without the thread no program is taken for one on the full screen.
        let _ = thread::Builder::new()
            .name("tyts-screen".into())
            .spawn(move || {
                loop {
                    seen.store(fills_the_screen(), Ordering::Relaxed);
                    let now = ids();
                    if now != known {
                        known = now;
                        let _ = catch_unwind(AssertUnwindSafe(&changed));
                    }
                    if ended.recv_timeout(LOOK) == Err(RecvTimeoutError::Disconnected) {
                        return;
                    }
                }
            });
        Desktop {
            program: Latest::new((0, 0, String::new())),
            full_screen,
            _running: running,
        }
    }

    pub fn front(&self) -> (u64, String) {
        let (window, _, process) = front();
        let number = window.0 as usize;
        let (known, its_process, name) = self.program.get();
        if (known, its_process) == (number, process) {
            return (number as u64, name);
        }
        let name = file_of(process).unwrap_or_default();
        self.program.offer((number, process, name.clone()));
        (number as u64, name)
    }

    pub fn keyboard(&self) -> Option<String> {
        let (_, thread, _) = front();
        // Zero would be this very thread.
        if thread == 0 {
            return None;
        }
        // SAFETY: only asks the system.
        let layout = unsafe { GetKeyboardLayout(thread) };
        (!layout.is_invalid()).then(|| id_of(layout))
    }

    /// A thread without a window is never told of Caps Lock: for a moment this one is one with
    /// that of the window in front, unless that hangs. Attaching resets what `GetKeyState` tells
    /// of held keys, so this is asked when it matters and not all the time:
    /// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-attachthreadinput
    pub fn caps(&self) -> bool {
        let (window, thread, _) = front();
        // SAFETY: passes numbers only; what is attached is let go.
        unsafe {
            let this = GetCurrentThreadId();
            let attached = thread != 0
                && thread != this
                && !IsHungAppWindow(window).as_bool()
                && AttachThreadInput(this, thread, true).as_bool();
            let on = GetKeyState(VK_CAPITAL.0.into()) & 1 == 1;
            if attached {
                let _ = AttachThreadInput(this, thread, false);
            }
            on
        }
    }

    pub fn full_screen(&self) -> bool {
        self.full_screen.load(Ordering::Relaxed)
    }

    /// As Windows' own switch does: both the window with the keyboard and the frame are asked, as
    /// a Chromium program answers for the first and not always for the second.
    pub fn switch_to(&self, window: u64, id: &str) {
        let (front, thread, _) = front();
        if front.is_invalid() || front.0 as usize as u64 != window {
            return;
        }
        let Some(layout) = layouts().into_iter().find(|l| id_of(*l) == id) else {
            return;
        };
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is ours, of the size said; the messages carry a number each. Refused by a
        // program with more rights, the layout stays.
        unsafe {
            let _ = GetGUIThreadInfo(thread, &mut info);
            let layout = LPARAM(layout.0 as isize);
            let ask = |to| PostMessageW(Some(to), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), layout);
            if !info.hwndFocus.is_invalid() && info.hwndFocus != front {
                let _ = ask(info.hwndFocus);
            }
            let _ = ask(front);
        }
    }
}

fn ids() -> Vec<String> {
    layouts().into_iter().map(id_of).collect()
}

/// The window, its thread and its process; zeros when there is none.
pub fn front() -> (HWND, u32, u32) {
    let mut process = 0;
    // SAFETY: only asks the system; the place is ours.
    unsafe {
        let window = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(window, Some(&mut process));
        (window, thread, process)
    }
}

/// "chrome.exe"
pub fn file_of(process: u32) -> Option<String> {
    Some(path_of(process)?.rsplit('\\').next()?.to_lowercase())
}

pub fn path_of(process: u32) -> Option<String> {
    let mut path = [0; 1024];
    let mut length = path.len() as u32;
    // SAFETY: Windows writes no more than `length` units; the handle is ours, closed once.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let told = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        told.ok()?;
    }
    Some(String::from_utf16_lossy(path.get(..length as usize)?))
}

fn fills_the_screen() -> bool {
    // SAFETY: only asks the system; the places are ours, of the size said.
    unsafe {
        let state = SHQueryUserNotificationState().unwrap_or_default();
        let window = GetForegroundWindow();
        let mut place = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let known = GetWindowRect(window, &mut place).is_ok()
            && GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
            .as_bool();
        let place = known.then_some((place, monitor.rcMonitor));
        is_filled(state, place, IsZoomed(window).as_bool())
    }
}

/// Windows says "busy" for any window that fills a monitor, on any of them, and for a maximized one
/// without a frame too: so it counts only when the window in front covers its whole monitor and is
/// not maximized. A Direct3D game and presentation mode always count.
fn is_filled(
    state: QUERY_USER_NOTIFICATION_STATE,
    place: Option<(RECT, RECT)>,
    maximized: bool,
) -> bool {
    match (state, place) {
        (QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE, _) => true,
        (QUNS_BUSY, Some((window, screen))) => {
            !maximized
                && window.left <= screen.left
                && window.top <= screen.top
                && window.right >= screen.right
                && window.bottom >= screen.bottom
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        ACTIVATE_KEYBOARD_LAYOUT_FLAGS, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, LoadKeyboardLayoutW,
        UnloadKeyboardLayout,
    };
    use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, QUNS_NOT_PRESENT};
    use windows::core::{HSTRING, w};

    use super::super::hook::{input, send};
    use super::super::testing::{Front, pump, real_windows};
    use super::*;
    use crate::marks;

    #[test]
    fn only_a_program_on_the_full_screen_fills_it() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let screen = rect(0, 0, 1920, 1080);
        // A game or presentation mode, whatever is in front.
        assert!(is_filled(QUNS_RUNNING_D3D_FULL_SCREEN, None, false));
        assert!(is_filled(QUNS_PRESENTATION_MODE, None, false));
        assert!(is_filled(QUNS_BUSY, Some((screen, screen)), false));
        // Maximized without a frame, a few pixels over the edges: typing in it is no game.
        let over = rect(-8, -8, 1928, 1088);
        assert!(!is_filled(QUNS_BUSY, Some((over, screen)), true));
        // Above the taskbar, or a video on the other monitor.
        let work = rect(0, 0, 1920, 1040);
        assert!(!is_filled(QUNS_BUSY, Some((work, screen)), false));
        assert!(!is_filled(QUNS_BUSY, None, false));
        for state in [QUNS_NOT_PRESENT, QUNS_ACCEPTS_NOTIFICATIONS] {
            assert!(!is_filled(state, Some((screen, screen)), false));
        }
    }

    /// A layout added for a test; one the system had before stays.
    struct Added(HKL, bool);

    impl Added {
        fn new(id: &str) -> Added {
            let before = layouts();
            // SAFETY: the string is alive for the call.
            let layout = unsafe {
                LoadKeyboardLayoutW(&HSTRING::from(id), ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0))
            };
            let layout = layout.unwrap();
            Added(layout, !before.contains(&layout))
        }
    }

    impl Drop for Added {
        fn drop(&mut self) {
            if self.1 {
                // SAFETY: a layout of `new`.
                let _ = unsafe { UnloadKeyboardLayout(self.0) };
            }
        }
    }

    fn types(layout: &Added, vk: u16, shift: bool) -> Option<char> {
        let keys = keys_of(layout.0);
        let key = keys.iter().find(|(key, _)| *key == (vk, shift));
        key.map(|(_, c)| *c)
    }

    #[test]
    fn each_layout_types_its_own_characters() {
        let _turn = real_windows();
        let us = Added::new("00000409");
        for (vk, plain, with_shift) in [
            (0x20, ' ', ' '),
            (0x31, '1', '!'),
            (0x51, 'q', 'Q'),
            (0xba, ';', ':'),
            (0xc0, '`', '~'),
            (0xde, '\'', '"'),
        ] {
            assert_eq!(types(&us, vk, false), Some(plain));
            assert_eq!(types(&us, vk, true), Some(with_shift));
        }
        let ru = Added::new("00000419");
        assert_eq!(types(&ru, 0x51, false), Some('й'));
        assert_eq!(types(&ru, 0xba, true), Some('Ж'));
        let uk = Added::new("00020422");
        assert_eq!(types(&uk, 0x53, false), Some('і'));
        assert_eq!(types(&uk, 0xdd, true), Some('Ї'));
        // The dead circumflex types nothing by itself; asking has not left it pressed.
        let de = Added::new("00000407");
        assert_eq!(types(&de, 0xdc, false), None);
        assert_eq!(types(&de, 0xdc, true), Some('°'));
        assert_eq!(types(&de, 0xdb, false), Some('ß'));
        assert_eq!(types(&de, 0x41, false), Some('a'));
    }

    #[test]
    fn the_layouts_of_the_system_are_told() {
        let _turn = real_windows();
        let ru = Added::new("00000419");
        let all = keyboards();
        let told = all.iter().find(|k| k.id == "04190419").unwrap();
        assert_eq!(told.lang, "ru");
        assert!(!told.name.is_empty());
        assert_eq!(told.keys, keys_of(ru.0));
        let mut names: Vec<_> = all.iter().map(|k| &k.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len());
    }

    #[test]
    fn a_layout_added_or_taken_away_is_told() {
        let _turn = real_windows();
        let (tell, told) = channel();
        let _desktop = Desktop::start(Box::new(move || {
            let _ = tell.send(());
        }));
        let polish = Added::new("00000415");
        assert!(polish.1, "the system had it: nothing is learned");
        told.recv_timeout(3 * LOOK).unwrap();
        drop(polish);
        told.recv_timeout(3 * LOOK).unwrap();
        assert!(told.recv_timeout(2 * LOOK).is_err());
    }

    #[test]
    fn the_window_in_front_takes_another_layout() {
        let _turn = real_windows();
        for class in [super::super::testing::CLASS, w!("EDIT")] {
            let front = Front::of(class);
            let window = front.window.0 as usize as u64;
            let desktop = Desktop::start(Box::new(|| {}));
            let own = std::env::current_exe().unwrap();
            let own = own.file_name().unwrap().to_string_lossy().to_lowercase();
            // The second time it is known already.
            for _ in 0..2 {
                assert_eq!(desktop.front(), (window, own.clone()));
            }
            let _ru = Added::new("00000419");
            let before = desktop.keyboard().unwrap();
            assert_ne!(before, "04190419");
            let becomes = |id: &str| {
                pump(Duration::from_secs(2), || {
                    desktop.keyboard().as_deref() == Some(id)
                });
                assert_eq!(desktop.keyboard().as_deref(), Some(id));
            };
            // Not for a window that is not in front, nor to a layout that is not there.
            desktop.switch_to(window + 1, "04190419");
            desktop.switch_to(window, "00000000");
            pump(Duration::from_millis(300), || false);
            assert_eq!(desktop.keyboard().as_ref(), Some(&before));
            desktop.switch_to(window, "04190419");
            becomes("04190419");
            desktop.switch_to(window, &before);
            becomes(&before);
        }
    }

    /// Asked from another thread, as the hook asks, while the window's own one answers.
    fn asked<R: Send>(ask: impl FnOnce() -> R + Send) -> R {
        thread::scope(|scope| {
            let asking = scope.spawn(ask);
            pump(Duration::from_secs(10), || asking.is_finished());
            asking.join().unwrap()
        })
    }

    #[test]
    fn caps_lock_is_known_on_a_thread_without_windows() {
        let _turn = real_windows();
        let _front = Front::new();
        let desktop = Desktop::start(Box::new(|| {}));
        let before = asked(|| desktop.caps());
        for on in [!before, before] {
            assert!(send(&[
                input(VK_CAPITAL.0, 0x3a, KEYBD_EVENT_FLAGS(0), marks::TYPED),
                input(VK_CAPITAL.0, 0x3a, KEYEVENTF_KEYUP, marks::TYPED),
            ]));
            pump(Duration::from_millis(200), || false);
            assert_eq!(asked(|| desktop.caps()), on);
        }
    }

    #[test]
    fn a_look_takes_no_time_from_the_hook() {
        const LOOKS: u32 = 1000;
        let _turn = real_windows();
        let _front = Front::new();
        let desktop = Desktop::start(Box::new(|| {}));
        let (each_key, caps) = asked(|| {
            let start = Instant::now();
            for _ in 0..LOOKS {
                let _ = (desktop.front(), desktop.keyboard(), desktop.full_screen());
            }
            let each_key = start.elapsed() / LOOKS;
            let start = Instant::now();
            for _ in 0..LOOKS {
                desktop.caps();
            }
            (each_key, start.elapsed() / LOOKS)
        });
        println!("front, keyboard and full_screen: {each_key:?}; caps: {caps:?}");
        let most = Duration::from_micros(200);
        assert!(each_key < most && caps < most, "{each_key:?}, {caps:?}");
    }
}
