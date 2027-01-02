//! Low-level keyboard and mouse hooks on a thread of their own.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tyts_core::Side;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, KillTimer, LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED,
    MSG, MSLLHOOKSTRUCT, PBT_APMRESUMEAUTOMATIC, PostThreadMessageW, RegisterClassW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WM_APP,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
    WM_POWERBROADCAST, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_TIMER, WM_WTSSESSION_CHANGE,
    WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_POPUP, WTS_SESSION_UNLOCK,
};
use windows::core::{PCWSTR, w};

use crate::held::{Held, Key};
use crate::{HookError, HookEvent, Input, Pointer, Verdict, marks};

/// A key a test sends in the person's place.
#[cfg(test)]
const TEST: u32 = 0x7e57;
/// Types nothing; AutoHotkey's choice too.
pub const EMPTY_KEY: u16 = 0xe8;
/// Ctrl and Shift that nobody pressed: Windows makes up a left Ctrl for AltGr, and lets Shift go
/// around a key of the number pad.
const MADE_UP: [u32; 3] = [0x21d, 0x22a, 0x236];
/// To this thread: the hooks may have been lost.
const RESTART: u32 = WM_APP;
/// To this thread: a `Waker` was called.
const WAKE: u32 = WM_APP + 1;
/// The timer that asks to be told of unlocking until Windows agrees.
const ASK_AGAIN: usize = 1;
const ASK_AGAIN_MS: u32 = 5000;
const WINDOW_CLASS: PCWSTR = w!("Tyts keys");

type Handler = Box<dyn FnMut(HookEvent) -> Verdict>;

thread_local! {
    /// Windows gives a hook no place for data of its own.
    static KEYS: RefCell<Option<Keys<Handler>>> = const { RefCell::new(None) };
}

pub struct Running {
    thread_id: u32,
    waker: Waker,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, Default)]
pub struct Waker(Arc<Waking>);

#[derive(Default)]
struct Waking {
    /// Called, and the handler not told yet.
    called: AtomicBool,
    /// While the thread lives: Windows gives its number to another one later.
    thread: Mutex<Option<u32>>,
    /// The same number, for that thread itself; 0 when it has ended.
    own: AtomicU32,
}

impl Waker {
    pub fn wake(&self) {
        // Called already: the thread is yet to take that back, and then sees what came before
        // this call too.
        if self.0.called.swap(true, Ordering::AcqRel) {
            return;
        }
        // Refused, to a full queue for one, it is no loss: `called` is looked at after every
        // message.
        let post = |thread| {
            // SAFETY: passes numbers only.
            let _ = unsafe { PostThreadMessageW(thread, WAKE, WPARAM(0), LPARAM(0)) };
        };
        // SAFETY: only asks the system.
        let this = unsafe { GetCurrentThreadId() };
        // The hook's own thread must wait for no one, and while it asks it has not ended.
        if self.0.own.load(Ordering::Acquire) == this {
            post(this);
        } else if let Some(thread) = *self.0.lock() {
            post(thread);
        }
    }
}

impl Waking {
    /// The hook's thread waits for it only as it begins and ends.
    fn lock(&self) -> MutexGuard<'_, Option<u32>> {
        self.thread.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Running {
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Again until it ends: Windows may refuse a message, to a full queue for one.
        while !thread.is_finished() {
            // SAFETY: passes numbers only.
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            thread::sleep(Duration::from_millis(5));
        }
        let _ = thread.join();
    }
}

pub fn start(
    handler: impl FnMut(HookEvent) -> Verdict + Send + 'static,
) -> Result<Running, HookError> {
    let (ready, started) = sync_channel(1);
    let waker = Waker::default();
    let its = waker.clone();
    let thread = thread::Builder::new()
        .name("keys".into())
        .spawn(move || run(Box::new(handler), &its.0, &ready))
        .map_err(|e| HookError::System(e.raw_os_error().unwrap_or(0)))?;
    // The thread is gone without a word only if it panicked.
    let thread_id = started.recv().unwrap_or(Err(HookError::System(0)))?;
    Ok(Running {
        thread_id,
        waker,
        thread: Some(thread),
    })
}

fn run(handler: Handler, waking: &Waking, ready: &SyncSender<Result<u32, HookError>>) {
    KEYS.set(Some(Keys::new(handler)));
    let started = Window::new().and_then(|window| Ok((window, Hooks::set()?)));
    match started {
        Ok((_window, hooks)) => {
            // SAFETY: only asks the system. The window has given this thread its message queue.
            let this = unsafe { GetCurrentThreadId() };
            waking.own.store(this, Ordering::Release);
            *waking.lock() = Some(this);
            if ready.send(Ok(this)).is_ok() {
                listen(hooks, waking);
            }
            waking.own.store(0, Ordering::Release);
            *waking.lock() = None;
        }
        Err(e) => {
            let _ = ready.send(Err(HookError::System(e.code().0)));
        }
    }
    KEYS.set(None);
}

/// Runs until WM_QUIT. Windows calls the hooks while this thread waits for a message.
fn listen(mut hooks: Hooks, waking: &Waking) {
    let mut msg = MSG::default();
    // SAFETY: `msg` is ours and alive for the call.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            // The new ones come first: if Windows refuses them, the old ones may still work. Both
            // never hear one key, as nothing is heard until the next message is waited for.
            RESTART => {
                if let Ok(new) = Hooks::set() {
                    hooks = new;
                }
                with_keys(|k| k.held.restarted());
            }
            WAKE => {}
            // SAFETY: a message just received.
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
        // Taken back before the handler is told: a call meanwhile tells it once more.
        if waking.called.swap(false, Ordering::AcqRel) {
            with_keys(Keys::woken);
        }
    }
    drop(hooks);
}

struct Hooks {
    keyboard: HHOOK,
    mouse: HHOOK,
}

impl Hooks {
    fn set() -> windows::core::Result<Hooks> {
        // SAFETY: both procedures are of the kind their hook calls and live as long as the program.
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module), 0)?;
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(module), 0)
                .inspect_err(|_| {
                    let _ = UnhookWindowsHookEx(keyboard);
                })?;
            Ok(Hooks { keyboard, mouse })
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        // SAFETY: handles from `set`, dropped once. Windows may have removed the hooks itself: the
        // calls then fail and change nothing.
        unsafe {
            let _ = UnhookWindowsHookEx(self.keyboard);
            let _ = UnhookWindowsHookEx(self.mouse);
        }
    }
}

/// Never shown; hears that the computer woke or was unlocked. A window of the top level, as one
/// made for messages only gets no broadcasts:
/// https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#message-only-windows
struct Window(HWND);

impl Window {
    fn new() -> windows::core::Result<Window> {
        // SAFETY: `on_window` is a window procedure and lives as long as the program; the strings
        // are constants.
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            // The second hook of the program finds the class there already; were it not, the
            // window would not be made.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_window),
                hInstance: module,
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            });
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WINDOW_CLASS,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module),
                None,
            )?;
            let window = Window(window);
            // Early in the start of Windows it may refuse to tell of unlocking: asked again then.
            if WTSRegisterSessionNotification(window.0, NOTIFY_FOR_THIS_SESSION).is_err()
                && SetTimer(Some(window.0), ASK_AGAIN, ASK_AGAIN_MS, None) == 0
            {
                return Err(windows::core::Error::from_thread());
            }
            Ok(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window of `new`, on the thread that made it.
        unsafe {
            let _ = WTSUnRegisterSessionNotification(self.0);
            let _ = DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn on_window(
    window: HWND,
    message: u32,
    what: WPARAM,
    more: LPARAM,
) -> LRESULT {
    let back = match message {
        WM_POWERBROADCAST => what.0 == PBT_APMRESUMEAUTOMATIC as usize,
        WM_WTSSESSION_CHANGE => what.0 == WTS_SESSION_UNLOCK as usize,
        _ => false,
    };
    // SAFETY: the calls pass numbers and this very window; the last gets what Windows gave us.
    unsafe {
        if message == WM_TIMER
            && what.0 == ASK_AGAIN
            && WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION).is_ok()
        {
            let _ = KillTimer(Some(window), ASK_AGAIN);
        }
        if back {
            let _ = PostThreadMessageW(GetCurrentThreadId(), RESTART, WPARAM(0), LPARAM(0));
        }
        DefWindowProcW(window, message, what, more)
    }
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, info: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code Windows passes a KBDLLHOOKSTRUCT, alive for the call.
        let key = unsafe { &*(info.0 as *const KBDLLHOOKSTRUCT) };
        match with_keys(|k| k.key(message.0 as u32, key, pressed)).unwrap_or(Verdict::Pass) {
            Verdict::Pass => {}
            Verdict::Take => return LRESULT(1),
            Verdict::Mask => {
                if send(&release_behind_an_empty_key(key)) {
                    return LRESULT(1);
                }
                // Windows did not take it all: the person's own release goes on. The menu may
                // open, but Alt is not left held.
            }
        }
    }
    // SAFETY: what Windows gave us, passed on.
    unsafe { CallNextHookEx(None, code, message, info) }
}

unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, info: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code Windows passes an MSLLHOOKSTRUCT, alive for the call.
        let event = unsafe { &*(info.0 as *const MSLLHOOKSTRUCT) };
        if with_keys(|k| k.mouse(message.0 as u32, event, pressed)) == Some(Verdict::Take) {
            return LRESULT(1);
        }
    }
    // SAFETY: what Windows gave us, passed on.
    unsafe { CallNextHookEx(None, code, message, info) }
}

/// None when the hook is called from inside itself, or as the thread ends: the input goes on.
fn with_keys<R>(f: impl FnOnce(&mut Keys<Handler>) -> R) -> Option<R> {
    KEYS.try_with(|keys| keys.try_borrow_mut().ok()?.as_mut().map(f))
        .ok()?
}

/// Whether a key is down, as of the last event: Windows notes this one only after the hook.
/// https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc
pub fn pressed(vk: u16) -> bool {
    // SAFETY: only asks the system.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

/// Alt or Win let go after another key opens no menu.
fn release_behind_an_empty_key(key: &KBDLLHOOKSTRUCT) -> [INPUT; 3] {
    // An extended key says so, or Windows takes the right Alt for the left one.
    let extended = if key.flags.contains(LLKHF_EXTENDED) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    [
        input(EMPTY_KEY, 0, KEYBD_EVENT_FLAGS(0), marks::TYPED),
        input(EMPTY_KEY, 0, KEYEVENTF_KEYUP, marks::TYPED),
        input(
            key.vkCode as u16,
            key.scanCode as u16,
            KEYEVENTF_KEYUP | extended,
            marks::TYPED,
        ),
    ]
}

pub fn input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS, mark: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: mark as usize,
            },
        },
    }
}

/// Whether Windows took them all.
pub fn send(inputs: &[INPUT]) -> bool {
    sent(inputs) == inputs.len()
}

/// How many of the first ones Windows took.
pub fn sent(inputs: &[INPUT]) -> usize {
    // SAFETY: a slice of INPUTs with the size of one.
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) as usize }
}

/// An event may come out of turn, this much older than the last one at most.
const OUT_OF_TURN_MS: u32 = 60_000;

/// Windows' own clock wraps around after 49 days; this one goes on.
#[derive(Default)]
struct Clock {
    now: u64,
    last: Option<u32>,
}

impl Clock {
    fn at(&mut self, time: u32) -> u64 {
        let passed = time.wrapping_sub(self.last.unwrap_or(time));
        // Almost the whole circle: an event a little older than the last one. Anything less is
        // time without input, asleep for weeks for one.
        if passed < u32::MAX - OUT_OF_TURN_MS {
            self.now += u64::from(passed);
            self.last = Some(time);
        }
        self.now
    }
}

/// Windows' clock. A program may put any time on what it sends: theirs is not looked at.
fn now() -> u32 {
    // SAFETY: takes nothing, gives a number.
    unsafe { GetTickCount() }
}

/// Reads Windows' events for the handler.
struct Keys<F> {
    held: Held<F>,
    clock: Clock,
}

impl<F: FnMut(HookEvent) -> Verdict> Keys<F> {
    fn new(handler: F) -> Keys<F> {
        Keys {
            held: Held::new(handler),
            clock: Clock::default(),
        }
    }

    /// `pressed`: whether a key is down for Windows. One kept from the programs never is.
    fn key(
        &mut self,
        message: u32,
        info: &KBDLLHOOKSTRUCT,
        pressed: impl Fn(u16) -> bool,
    ) -> Verdict {
        let Ok(vk) = u16::try_from(info.vkCode) else {
            return Verdict::Pass;
        };
        let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
        if info.flags.contains(LLKHF_INJECTED) && !by_a_test(info.dwExtraInfo) {
            return self.sent(vk, down, info.dwExtraInfo);
        }
        if MADE_UP.contains(&info.scanCode) {
            return Verdict::Pass;
        }
        let at_ms = self.clock.at(info.time);
        let repeat = self.held.repeats(vk, at_ms) || pressed(vk);
        let is_down = |k: Key| k.still_kept(at_ms) || pressed(k.code);
        self.held.key(vk, vk, down, repeat, at_ms, is_down)
    }

    fn woken(&mut self) {
        let at_ms = self.clock.at(now());
        self.held.tell(HookEvent::Woken { at_ms });
    }

    /// A key some program sent.
    fn sent(&mut self, vk: u16, down: bool, mark: usize) -> Verdict {
        let at_ms = self.clock.at(now());
        match u32::try_from(mark) {
            Ok(marks::TYPED | marks::PASTE) => {}
            Ok(marks::AGAIN) => return self.held.replayed(vk, down, at_ms),
            Ok(marks::END) => {
                self.held.tell(HookEvent::Typed { at_ms });
                return Verdict::Take;
            }
            _ => {
                self.held.tell(HookEvent::Foreign { vk, down, at_ms });
            }
        }
        Verdict::Pass
    }

    fn mouse(
        &mut self,
        message: u32,
        info: &MSLLHOOKSTRUCT,
        pressed: impl Fn(u16) -> bool,
    ) -> Verdict {
        let kind = match message {
            WM_LBUTTONDOWN => Some(Pointer::LeftDown),
            WM_LBUTTONUP => Some(Pointer::LeftUp),
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => Some(Pointer::Other),
            WM_XBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => None,
            // A mere move among them: nothing more is done for it.
            _ => return Verdict::Pass,
        };
        let sent = info.flags & LLMHF_INJECTED != 0 && !by_a_test(info.dwExtraInfo);
        let at_ms = self.clock.at(if sent { now() } else { info.time });
        let verdict = if sent {
            Verdict::Pass
        } else {
            self.by_the_person(message, info, at_ms, pressed)
        };
        if let Some(kind) = kind
            && verdict != Verdict::Take
        {
            let POINT { x, y } = info.pt;
            self.held.tell(HookEvent::Pointer { kind, x, y, at_ms });
        }
        verdict
    }

    fn by_the_person(
        &mut self,
        message: u32,
        info: &MSLLHOOKSTRUCT,
        at_ms: u64,
        pressed: impl Fn(u16) -> bool,
    ) -> Verdict {
        let input = match message {
            WM_XBUTTONDOWN | WM_XBUTTONUP => Input::Mouse {
                // The high word names the button.
                button: match info.mouseData >> 16 {
                    1 => Side::Back,
                    2 => Side::Forward,
                    _ => return Verdict::Pass,
                },
                down: message == WM_XBUTTONDOWN,
            },
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                Input::OtherMouse
            }
            _ => return Verdict::Pass,
        };
        let is_down = |k: Key| k.still_kept(at_ms) || pressed(k.code);
        let verdict = self.held.mouse(input, at_ms, is_down);
        if input == Input::OtherMouse {
            Verdict::Pass
        } else {
            verdict
        }
    }
}

#[cfg(test)]
fn by_a_test(mark: usize) -> bool {
    mark == TEST as usize
}

#[cfg(not(test))]
fn by_a_test(_mark: usize) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, PostMessageW, WM_KEYUP, WM_MOUSEMOVE, WM_SYSKEYUP,
    };

    use super::super::testing::{Front, pump, real_windows};

    const A: u32 = 0x41;
    const LCTRL: u32 = 0xa2;
    const RALT: u32 = 0xa5;
    const F24: u16 = 0x87;

    fn key(vk: u32) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            vkCode: vk,
            ..Default::default()
        }
    }

    fn sent(vk: u32, mark: u32) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            flags: LLKHF_INJECTED,
            dwExtraInfo: mark as usize,
            ..key(vk)
        }
    }

    fn button(number: u32) -> MSLLHOOKSTRUCT {
        MSLLHOOKSTRUCT {
            mouseData: number << 16,
            ..Default::default()
        }
    }

    /// Keys with a handler that gives one answer and tells what it heard.
    fn keys(answer: Verdict) -> (Keys<impl FnMut(HookEvent) -> Verdict>, Receiver<HookEvent>) {
        let (heard, hears) = channel();
        let handler = move |e| {
            let _ = heard.send(e);
            answer
        };
        (Keys::new(handler), hears)
    }

    fn timeless(event: HookEvent) -> HookEvent {
        let at_ms = 0;
        match event {
            HookEvent::Input { input, .. } => HookEvent::Input { input, at_ms },
            HookEvent::Restarted => HookEvent::Restarted,
            HookEvent::Replayed { input, .. } => HookEvent::Replayed { input, at_ms },
            HookEvent::Foreign { vk, down, .. } => HookEvent::Foreign { vk, down, at_ms },
            HookEvent::Pointer { kind, x, y, .. } => HookEvent::Pointer { kind, x, y, at_ms },
            HookEvent::Typed { .. } => HookEvent::Typed { at_ms },
            HookEvent::Woken { .. } => HookEvent::Woken { at_ms },
        }
    }

    fn pointer(kind: Pointer) -> HookEvent {
        let (x, y, at_ms) = (0, 0, 0);
        HookEvent::Pointer { kind, x, y, at_ms }
    }

    fn told(input: Input) -> HookEvent {
        HookEvent::Input { input, at_ms: 0 }
    }

    fn vk(vk: u32, down: bool) -> HookEvent {
        let vk = vk as u16;
        told(Input::Key { vk, down })
    }

    #[test]
    fn keys_with_alt_are_keys_too() {
        let (mut keys, hears) = keys(Verdict::Pass);
        for message in [WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP] {
            assert_eq!(keys.key(message, &key(A), |_| false), Verdict::Pass);
        }
        let press = [vk(A, true), vk(A, false)];
        assert_eq!(
            hears.try_iter().collect::<Vec<_>>(),
            [press, press].concat()
        );
    }

    #[test]
    fn a_key_is_taken_and_a_modifier_never() {
        let (mut keys, _hears) = keys(Verdict::Take);
        assert_eq!(keys.key(WM_KEYDOWN, &key(A), |_| false), Verdict::Take);
        assert_eq!(keys.key(WM_KEYDOWN, &key(LCTRL), |_| false), Verdict::Pass);
    }

    #[test]
    fn what_tyts_types_and_pastes_and_made_up_keys_go_past() {
        let (mut keys, hears) = keys(Verdict::Take);
        for mark in [marks::TYPED, marks::PASTE] {
            let sent = sent(A, mark);
            assert_eq!(keys.key(WM_KEYDOWN, &sent, |_| false), Verdict::Pass);
        }
        for scan in MADE_UP {
            let made_up = KBDLLHOOKSTRUCT {
                scanCode: scan,
                ..key(LCTRL)
            };
            assert_eq!(keys.key(WM_KEYDOWN, &made_up, |_| false), Verdict::Pass);
        }
        assert_eq!(hears.try_iter().count(), 0);
    }

    #[test]
    fn a_masked_release_follows_an_empty_key() {
        let right_alt = KBDLLHOOKSTRUCT {
            scanCode: 0x38,
            flags: LLKHF_EXTENDED,
            ..key(RALT)
        };
        let left_alt = KBDLLHOOKSTRUCT {
            scanCode: 0x38,
            ..key(0xa4)
        };
        for (alt, up) in [
            (right_alt, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
            (left_alt, KEYEVENTF_KEYUP),
        ] {
            let sent = release_behind_an_empty_key(&alt).map(|i| {
                // SAFETY: made as a keyboard's.
                let k = unsafe { i.Anonymous.ki };
                assert_eq!(i.r#type, INPUT_KEYBOARD);
                assert_eq!(k.dwExtraInfo, marks::TYPED as usize);
                (k.wVk.0, k.wScan, k.dwFlags)
            });
            let empty = |flags| (EMPTY_KEY, 0, flags);
            assert_eq!(
                sent,
                [
                    empty(KEYBD_EVENT_FLAGS(0)),
                    empty(KEYEVENTF_KEYUP),
                    (alt.vkCode as u16, 0x38, up),
                ]
            );
        }
    }

    #[test]
    fn altgr_is_right_alt_alone() {
        let (mut keys, hears) = keys(Verdict::Pass);
        let made_up = KBDLLHOOKSTRUCT {
            scanCode: 0x21d,
            ..key(LCTRL)
        };
        keys.key(WM_KEYDOWN, &made_up, |_| false);
        keys.key(WM_SYSKEYDOWN, &key(RALT), |_| false);
        assert_eq!(hears.try_iter().collect::<Vec<_>>(), [vk(RALT, true)]);
    }

    /// A key kept from the programs is up for Windows, yet still held.
    #[test]
    fn a_taken_key_held_down_only_repeats() {
        let (mut keys, hears) = keys(Verdict::Take);
        for _ in 0..3 {
            assert_eq!(keys.key(WM_KEYDOWN, &key(A), |_| false), Verdict::Take);
        }
        keys.mouse(WM_LBUTTONDOWN, &button(0), |_| false);
        let heard: Vec<_> = hears.try_iter().collect();
        let down = vk(A, true);
        let click = [told(Input::OtherMouse), pointer(Pointer::LeftDown)];
        assert_eq!(heard, [&[down; 3][..], &click].concat());
    }

    #[test]
    fn a_key_let_go_unheard_is_let_go() {
        let (mut keys, hears) = keys(Verdict::Pass);
        keys.key(WM_KEYDOWN, &key(A), |_| false);
        keys.key(WM_KEYDOWN, &key(LCTRL), |_| false);
        keys.mouse(WM_LBUTTONDOWN, &button(0), |_| false);
        assert_eq!(
            hears.try_iter().collect::<Vec<_>>(),
            [
                vk(A, true),
                vk(A, false),
                vk(LCTRL, true),
                HookEvent::Restarted,
                told(Input::OtherMouse),
                pointer(Pointer::LeftDown),
            ]
        );
    }

    #[test]
    fn only_side_buttons_can_be_taken() {
        let (mut keys, hears) = keys(Verdict::Take);
        let mut mouse = |message, number| keys.mouse(message, &button(number), |_| false);
        assert_eq!(mouse(WM_XBUTTONDOWN, 1), Verdict::Take);
        assert_eq!(mouse(WM_XBUTTONUP, 2), Verdict::Take);
        for message in [
            WM_LBUTTONDOWN,
            WM_RBUTTONDOWN,
            WM_MBUTTONDOWN,
            WM_MOUSEWHEEL,
            WM_MOUSEHWHEEL,
            WM_MOUSEMOVE,
            WM_LBUTTONUP,
        ] {
            assert_eq!(mouse(message, 0), Verdict::Pass);
        }
        let side = |button, down| told(Input::Mouse { button, down });
        let other = told(Input::OtherMouse);
        let expected = [
            side(Side::Back, true),
            side(Side::Forward, false),
            other,
            pointer(Pointer::LeftDown),
            other,
            pointer(Pointer::Other),
            other,
            pointer(Pointer::Other),
            other,
            other,
            pointer(Pointer::LeftUp),
        ];
        assert_eq!(hears.try_iter().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_side_button_that_is_not_kept_is_a_click_too() {
        let (mut keys, hears) = keys(Verdict::Pass);
        keys.mouse(WM_XBUTTONDOWN, &button(1), |_| false);
        keys.mouse(WM_XBUTTONUP, &button(1), |_| false);
        let heard: Vec<_> = hears.try_iter().collect();
        assert_eq!(heard[1], pointer(Pointer::Other));
        assert_eq!(heard.len(), 3);
    }

    #[test]
    fn a_click_a_program_made_is_told_with_its_place() {
        let (mut keys, hears) = keys(Verdict::Take);
        let click = MSLLHOOKSTRUCT {
            pt: POINT { x: 12, y: -40 },
            flags: LLMHF_INJECTED,
            ..Default::default()
        };
        assert_eq!(keys.mouse(WM_LBUTTONDOWN, &click, |_| false), Verdict::Pass);
        let heard: Vec<_> = hears.try_iter().map(timeless).collect();
        let (kind, x, y, at_ms) = (Pointer::LeftDown, 12, -40, 0);
        assert_eq!(heard, [HookEvent::Pointer { kind, x, y, at_ms }]);
    }

    #[test]
    fn a_key_pressed_again_is_told_as_such_and_can_be_kept_again() {
        for answer in [Verdict::Take, Verdict::Pass] {
            let (mut keys, hears) = keys(answer);
            let again = |vk| sent(vk, marks::AGAIN);
            assert_eq!(keys.key(WM_KEYDOWN, &again(A), |_| false), answer);
            assert_eq!(keys.key(WM_KEYUP, &again(A), |_| false), answer);
            // A modifier would stay held for the program.
            let ctrl = keys.key(WM_KEYDOWN, &again(LCTRL), |_| false);
            assert_eq!(ctrl, Verdict::Pass);
            let told = |vk: u32, down| HookEvent::Replayed {
                input: Input::Key {
                    vk: vk as u16,
                    down,
                },
                at_ms: 0,
            };
            let heard: Vec<_> = hears.try_iter().map(timeless).collect();
            assert_eq!(heard, [told(A, true), told(A, false), told(LCTRL, true)]);
        }
    }

    #[test]
    fn the_end_of_typing_is_kept_and_told() {
        let (mut keys, hears) = keys(Verdict::Pass);
        let end = sent(EMPTY_KEY.into(), marks::END);
        assert_eq!(keys.key(WM_KEYUP, &end, |_| false), Verdict::Take);
        let heard: Vec<_> = hears.try_iter().map(timeless).collect();
        assert_eq!(heard, [HookEvent::Typed { at_ms: 0 }]);
    }

    #[test]
    fn keys_of_other_programs_are_told_and_never_kept() {
        let (mut keys, hears) = keys(Verdict::Take);
        // Old Tyts's marks among them.
        for mark in [0, 0x2a7a, 0x2a7b, 0x2a7c] {
            let foreign = KBDLLHOOKSTRUCT {
                // Its own word, and not to be trusted.
                time: 0x7000_0000,
                ..sent(A, mark)
            };
            assert_eq!(keys.key(WM_KEYDOWN, &foreign, |_| false), Verdict::Pass);
        }
        let heard: Vec<_> = hears.try_iter().collect();
        let (vk, down, at_ms) = (A as u16, true, 0);
        let foreign = HookEvent::Foreign { vk, down, at_ms };
        assert_eq!(
            heard.iter().copied().map(timeless).collect::<Vec<_>>(),
            [foreign; 4]
        );
        for event in heard {
            let HookEvent::Foreign { at_ms, .. } = event else {
                panic!("{event:?}");
            };
            assert!(at_ms < 1000, "{at_ms}");
        }
    }

    #[test]
    fn the_clock_goes_on_when_windows_wraps_around() {
        let mut clock = Clock::default();
        assert_eq!(clock.at(u32::MAX - 9), 0);
        assert_eq!(clock.at(10), 20);
        assert_eq!(clock.at(5), 20);
        assert_eq!(clock.at(30), 40);
    }

    #[test]
    fn the_clock_goes_on_after_a_long_silence() {
        const DAY: u32 = 24 * 60 * 60 * 1000;
        for (start, days) in [(0, 24), (0, 25), (u32::MAX - DAY, 25), (7, 49)] {
            let mut clock = Clock::default();
            clock.at(start);
            let woke = start.wrapping_add(days * DAY);
            let at = u64::from(days * DAY);
            assert_eq!(clock.at(woke), at, "{days} days");
            // And it goes on from there, an event out of turn included.
            assert_eq!(clock.at(woke.wrapping_add(500)), at + 500);
            assert_eq!(clock.at(woke.wrapping_add(490)), at + 500);
            assert_eq!(clock.at(woke.wrapping_add(900)), at + 900);
        }
    }

    #[test]
    fn a_thread_that_ended_by_itself_is_told() {
        let _turn = real_windows();
        let hook = start(|_| Verdict::Pass).unwrap();
        assert!(!hook.is_finished());
        // SAFETY: passes numbers only.
        unsafe { PostThreadMessageW(hook.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        let by = Instant::now() + Duration::from_secs(2);
        while !hook.is_finished() && Instant::now() < by {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(hook.is_finished());
    }

    fn wait_for(hears: &Receiver<HookEvent>, what: impl Fn(HookEvent) -> bool) {
        let end = Instant::now() + Duration::from_secs(2);
        while !what(
            hears
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("not heard in 2 s"),
        ) {}
    }

    fn is_f24(event: HookEvent, went_down: bool) -> bool {
        matches!(event, HookEvent::Input { input: Input::Key { vk: F24, down }, .. } if down == went_down)
    }

    /// With the real Windows. F24 is on no keyboard and types nothing.
    #[test]
    fn f24_is_heard_also_after_waking_and_the_hook_stops_at_once() {
        let _turn = real_windows();
        let (heard, hears) = channel();
        let hook = start(move |e| {
            let _ = heard.send(e);
            Verdict::Pass
        })
        .unwrap();
        let press = || {
            assert!(send(&[
                input(F24, 0, KEYBD_EVENT_FLAGS(0), TEST),
                input(F24, 0, KEYEVENTF_KEYUP, TEST),
            ]));
            wait_for(&hears, |e| is_f24(e, true));
            wait_for(&hears, |e| is_f24(e, false));
        };
        press();

        // SAFETY: a constant name; the message carries numbers only.
        unsafe {
            let window = FindWindowW(WINDOW_CLASS, None).unwrap();
            let resumed = WPARAM(PBT_APMRESUMEAUTOMATIC as usize);
            PostMessageW(Some(window), WM_POWERBROADCAST, resumed, LPARAM(0)).unwrap();
        }
        wait_for(&hears, |e| e == HookEvent::Restarted);
        press();

        let since = Instant::now();
        drop(hook);
        assert!(since.elapsed() < Duration::from_secs(1));
    }

    fn is_woken(event: HookEvent) -> bool {
        matches!(event, HookEvent::Woken { .. })
    }

    #[test]
    fn what_was_sent_before_a_wake_is_there_at_the_next_woken() {
        let _turn = real_windows();
        let (send, sent) = channel::<u32>();
        let (tell, told) = channel();
        let hook = start(move |event| {
            if is_woken(event) {
                sent.try_iter().for_each(|n| tell.send(n).unwrap());
            }
            Verdict::Pass
        })
        .unwrap();
        thread::scope(|scope| {
            for first in [0, 250, 500, 750] {
                let (send, waker) = (send.clone(), hook.waker());
                scope.spawn(move || {
                    for n in first..first + 250 {
                        send.send(n).unwrap();
                        waker.wake();
                    }
                });
            }
        });
        let mut heard: Vec<_> = (0..1000)
            .map(|_| told.recv_timeout(Duration::from_secs(5)).expect("lost"))
            .collect();
        heard.sort_unstable();
        assert!(heard.into_iter().eq(0..1000));
    }

    #[test]
    fn a_wake_from_the_handler_waits_for_no_other_thread() {
        let _turn = real_windows();
        let (heard, hears) = channel();
        let own = Arc::new(Mutex::new(None::<Waker>));
        let its = own.clone();
        let hook = start(move |event| {
            if is_woken(event)
                && let Some(waker) = its.lock().unwrap().take()
            {
                waker.wake();
            }
            let _ = heard.send(event);
            Verdict::Pass
        })
        .unwrap();
        *own.lock().unwrap() = Some(hook.waker());
        let waker = hook.waker();
        // Another thread is in the middle of its own `wake`, and stopped there.
        let stopped = waker.0.lock();
        waker.0.called.store(true, Ordering::Release);
        // SAFETY: passes numbers only.
        unsafe { PostThreadMessageW(hook.thread_id, WAKE, WPARAM(0), LPARAM(0)) }.unwrap();
        wait_for(&hears, is_woken);
        wait_for(&hears, is_woken);
        drop(stopped);
    }

    #[test]
    fn a_wake_from_the_handler_is_not_lost_and_a_restart_changes_nothing() {
        let _turn = real_windows();
        let (heard, hears) = channel();
        let own = Arc::new(Mutex::new(None::<Waker>));
        let its = own.clone();
        let hook = start(move |event| {
            if is_woken(event) {
                // Once: it is taken.
                if let Some(waker) = its.lock().unwrap().take() {
                    waker.wake();
                }
            }
            let _ = heard.send(event);
            Verdict::Pass
        })
        .unwrap();
        *own.lock().unwrap() = Some(hook.waker());
        let waker = hook.waker();
        waker.wake();
        wait_for(&hears, is_woken);
        wait_for(&hears, is_woken);
        // SAFETY: passes numbers only.
        unsafe { PostThreadMessageW(hook.thread_id, RESTART, WPARAM(0), LPARAM(0)) }.unwrap();
        wait_for(&hears, |event| event == HookEvent::Restarted);
        waker.wake();
        wait_for(&hears, is_woken);
    }

    #[test]
    fn a_wake_after_the_end_does_nothing() {
        let _turn = real_windows();
        let hook = start(|_| Verdict::Pass).unwrap();
        let waker = hook.waker();
        assert!(waker.0.lock().is_some());
        drop(hook);
        assert!(waker.0.lock().is_none());
        waker.wake();
    }

    /// With the real Windows, F24 again.
    #[test]
    fn keys_that_were_sent_are_told_apart() {
        let _turn = real_windows();
        let (heard, hears) = channel();
        let _hook = start(move |e| {
            let _ = heard.send(e);
            Verdict::Pass
        })
        .unwrap();
        let up = |vk, mark| input(vk, 0, KEYEVENTF_KEYUP, mark);
        assert!(send(&[
            up(F24, TEST),
            up(F24, marks::TYPED),
            up(F24, marks::PASTE),
            up(F24, marks::AGAIN),
            up(F24, 0),
            up(EMPTY_KEY, marks::END),
        ]));
        let mut told = vec![];
        while told.last() != Some(&"typed") {
            let event = hears.recv_timeout(Duration::from_secs(2));
            told.extend(match event.expect("not told") {
                e if is_f24(e, false) => Some("input"),
                HookEvent::Replayed { .. } => Some("again"),
                HookEvent::Foreign { vk: F24, .. } => Some("foreign"),
                HookEvent::Typed { .. } => Some("typed"),
                _ => None,
            });
        }
        assert_eq!(told, ["input", "again", "foreign", "typed"]);
    }

    fn side_button(flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: 1,
                    dwFlags: flags,
                    dwExtraInfo: TEST as usize,
                    ..Default::default()
                },
            },
        }
    }

    /// What a hook heard of F24 and of the side button.
    #[derive(Clone, Copy, Debug, Default)]
    struct Told {
        key_down: bool,
        key_up: bool,
        button_down: bool,
        button_up: bool,
    }

    impl Told {
        fn hear(&mut self, event: HookEvent) {
            let HookEvent::Input { input, .. } = event else {
                return;
            };
            match input {
                Input::Key {
                    vk: F24,
                    down: true,
                } => self.key_down = true,
                Input::Key {
                    vk: F24,
                    down: false,
                } => self.key_up = true,
                Input::Mouse { down: true, .. } => self.button_down = true,
                Input::Mouse { down: false, .. } => self.button_up = true,
                _ => {}
            }
        }

        fn key(self) -> (bool, bool) {
            (self.key_down, self.key_up)
        }

        fn all(self) -> bool {
            self.key_down && self.key_up && self.button_down && self.button_up
        }
    }

    /// Presses both once and tells what each hook heard of them.
    fn press_both<const N: usize>(front: &Front, hooks: [&Receiver<HookEvent>; N]) -> [Told; N] {
        assert!(front.is_in_front(), "the test's window lost its place");
        assert!(send(&[
            input(F24, 0, KEYBD_EVENT_FLAGS(0), TEST),
            input(F24, 0, KEYEVENTF_KEYUP, TEST),
            side_button(MOUSEEVENTF_XDOWN),
            side_button(MOUSEEVENTF_XUP),
        ]));
        let mut told = [Told::default(); N];
        pump(Duration::from_secs(1), || {
            for (told, hears) in told.iter_mut().zip(hooks) {
                hears.try_iter().for_each(|e| told.hear(e));
            }
            told.iter().all(|t| t.all())
        });
        assert!(front.is_in_front(), "the test's window lost its place");
        told
    }

    /// While a window of ours is in front and the process has raw input, as winit asks for it by
    /// default, Windows does not call our own hook: no key could be set in Tyts's window.
    #[test]
    fn raw_input_silences_the_hook_in_our_own_window() {
        let _turn = real_windows();
        let front = Front::new();
        let listen = |answer: fn(HookEvent) -> Verdict| {
            let (heard, hears) = channel();
            let hook = start(move |e| {
                let _ = heard.send(e);
                answer(e)
            });
            (hook.unwrap(), hears)
        };
        // The first hook is called last, so it is the one to keep the button.
        let (_early, early) = listen(|e| match e {
            HookEvent::Input {
                input: Input::Mouse { .. },
                ..
            } => Verdict::Take,
            _ => Verdict::Pass,
        });
        let [before] = press_both(&front, [&early]);
        front.raw_input(true);
        // As in Tyts: the window is there before the hook.
        let (_late, late) = listen(|_| Verdict::Pass);
        let during = press_both(&front, [&early, &late]);
        front.raw_input(false);
        let after = press_both(&front, [&early, &late]);

        // Not `eprintln!`: of a test that passed it shows nothing, and CI is the only one to see.
        let _ = writeln!(
            std::io::stderr(),
            "RAW INPUT, the hook set before it and the one set during it:\n\
             \x20 before: {before:?}\n  during: {during:?}\n  after:  {after:?}"
        );
        let keys = |told: [Told; 2]| told.map(Told::key);
        let (heard, silent) = ((true, true), (false, false));
        assert_eq!(
            (before.key(), keys(during), keys(after)),
            (heard, [silent; 2], [heard; 2])
        );
    }
}
