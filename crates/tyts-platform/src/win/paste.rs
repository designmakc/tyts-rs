//! Ctrl+V with a text that is only promised to the clipboard (Windows' delayed rendering): Windows
//! asks the window that owns it when a program reads it, and that tells Tyts that the paste has
//! landed.
//!
//! The window lives on the thread of `Pasting`, and the program that reads hangs until it answers:
//! so that thread never waits without looking at its messages.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, RECT,
    SetLastError, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, GetOpenClipboardWindow, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_LOCALE, CF_UNICODETEXT};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassW, WINDOW_EX_STYLE, WM_APP, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSW,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::hook::{input, pressed, send};
use crate::clipguard::{
    AFTER_READ_MS, Clipboard, Guard, Marks, To, Took, Trouble, any_data, can_go_back, next_format,
    written,
};
use crate::paste::{ANSWERED_BY, COPIED_BY, Call, LAST_WAIT, LET_GO, PASTES, PRESSED_BY};
use crate::{Landed, PasteError, Rect, marks};

const V: u16 = 0x56;
const TEXT: u32 = CF_UNICODETEXT.0 as u32;
const LOCALE: u32 = CF_LOCALE.0 as u32;
/// A format with more data than this is not kept, and is lost.
const MOST_BYTES: usize = 128 * 1024 * 1024;
/// Windows' clipboard history and its cloud clipboard leave out what carries these, with a zero:
/// https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats
const MARKS: [PCWSTR; 3] = [
    w!("ExcludeClipboardContentFromMonitorProcessing"),
    w!("CanIncludeInClipboardHistory"),
    w!("CanUploadToCloudClipboard"),
];
const WINDOW_CLASS: PCWSTR = w!("Tyts paste");
/// To the thread: there is an event for it.
const WAKE: u32 = WM_APP;

enum Event {
    Paste {
        text: String,
        call: Call,
        answer: Sender<Result<Landed, PasteError>>,
    },
    Copy {
        text: String,
        call: Call,
        answer: Sender<Result<(), PasteError>>,
    },
    Stop,
}

pub struct Pasting {
    /// One paste at a time.
    tell: Mutex<Sender<Event>>,
    /// The thread's window: a number, as another thread only posts to it.
    window: isize,
    /// Ends when the thread does.
    ended: Mutex<Receiver<()>>,
}

impl Pasting {
    pub fn start() -> Result<Pasting, PasteError> {
        Pasting::with(|| Keys {
            let_go: Box::new(let_go),
            press: Box::new(press),
        })
    }

    /// `keys` runs on the new thread.
    fn with(keys: impl FnOnce() -> Keys + Send + 'static) -> Result<Pasting, PasteError> {
        let (tell, events) = channel();
        let (ends, ended) = channel::<()>();
        let (ready, started) = sync_channel(1);
        thread::Builder::new()
            .name("tyts-paste".into())
            .spawn(move || {
                let _ends = ends;
                let made = Window::new().and_then(|w| Ok((Board::new(w.0)?, w)));
                let (board, window) = match made {
                    Ok(made) => made,
                    Err(e) => {
                        let _ = ready.send(Err(system(&e)));
                        return;
                    }
                };
                GUARD.set(Some(Guard::new(board)));
                if ready.send(Ok(window.0.0 as isize)).is_ok() {
                    let began = guard(|g| g.clipboard().began);
                    let keys = keys();
                    Worker {
                        events,
                        began,
                        keys,
                    }
                    .run();
                }
                // Windows may ask it for the text once more.
                drop(window);
                GUARD.set(None);
            })
            .map_err(|e| PasteError::System(e.raw_os_error().unwrap_or(0)))?;
        // The thread is gone without a word only if it panicked.
        let window = started.recv().unwrap_or(Err(PasteError::System(0)))?;
        Ok(Pasting {
            tell: Mutex::new(tell),
            window,
            ended: Mutex::new(ended),
        })
    }

    pub fn paste(&self, text: &str) -> Result<Landed, PasteError> {
        let text = text.into();
        self.ask(|call, answer| Event::Paste { text, call, answer })
    }

    pub fn copy(&self, text: &str) -> Result<(), PasteError> {
        let text = text.into();
        self.ask(|call, answer| Event::Copy { text, call, answer })
    }

    fn ask<T>(
        &self,
        event: impl FnOnce(Call, Sender<Result<T, PasteError>>) -> Event,
    ) -> Result<T, PasteError> {
        let call = Call::now();
        let tell = self.tell.lock().unwrap_or_else(|e| e.into_inner());
        let (answer, answered) = channel();
        tell.send(event(call.clone(), answer))
            .map_err(|_| PasteError::System(0))?;
        wake(self.window).map_err(|e| {
            call.give_up();
            system(&e)
        })?;
        // No answer: the clipboard's thread waits for a program that has promised something.
        answered.recv_timeout(ANSWERED_BY).unwrap_or_else(|_| {
            call.give_up();
            Err(PasteError::Busy)
        })
    }
}

impl Drop for Pasting {
    fn drop(&mut self) {
        let tell = self.tell.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = tell.send(Event::Stop); // the thread has ended already
        let ended = self.ended.get_mut().unwrap_or_else(|e| e.into_inner());
        let by = Instant::now() + LAST_WAIT;
        // Again until it ends: Windows may refuse a message, to a full queue for one.
        while Instant::now() < by {
            let _ = wake(self.window);
            let ended = ended.recv_timeout(Duration::from_millis(20));
            if ended != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    }
}

fn wake(window: isize) -> windows::core::Result<()> {
    // SAFETY: passes numbers only; a window that is gone is an error.
    unsafe { PostMessageW(Some(HWND(window as _)), WAKE, WPARAM(0), LPARAM(0)) }
}

fn system(error: &windows::core::Error) -> PasteError {
    PasteError::System(error.code().0)
}

/// The person's keys and Tyts's own.
struct Keys {
    /// Waits until the person lets go of the modifiers, or until then.
    let_go: Box<dyn FnMut(Instant)>,
    press: Box<dyn FnMut() -> Result<(), PasteError>>,
}

thread_local! {
    /// Windows gives a window procedure no place for data of its own.
    static GUARD: RefCell<Option<Guard<Board>>> = const { RefCell::new(None) };
    /// The processes that asked for the text while the guard was at work.
    static MISSED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// On the thread of `Pasting` alone, where it is set for as long as the worker runs.
fn guard<R>(work: impl FnOnce(&mut Guard<Board>) -> R) -> R {
    GUARD.with_borrow_mut(|guard| work(guard.as_mut().expect("set before the worker")))
}

struct Worker {
    events: Receiver<Event>,
    began: Instant,
    keys: Keys,
}

impl Worker {
    fn run(mut self) {
        loop {
            match self.events.try_recv() {
                Ok(Event::Paste { text, call, answer }) => {
                    let _ = answer.send(self.paste(&text, &call)); // no one waits any more
                }
                Ok(Event::Copy { text, call, answer }) => {
                    let _ = answer.send(self.copy(&text, &call)); // the same
                }
                Ok(Event::Stop) | Err(TryRecvError::Disconnected) => {
                    guard(Guard::flush);
                    return;
                }
                Err(TryRecvError::Empty) => {
                    self.put_back_in_time();
                    listen(self.due());
                }
            }
        }
    }

    /// The guard tries again later when it cannot.
    fn put_back_in_time(&self) {
        let _ = guard(|g| g.tick(self.now()));
    }

    fn copy(&self, text: &str, call: &Call) -> Result<(), PasteError> {
        // The program that has just read a pasted text finishes its paste first.
        if let Some(due) = self.due() {
            let most = Duration::from_millis(AFTER_READ_MS);
            rest(due.saturating_duration_since(Instant::now()).min(most));
        }
        Ok(guard(|g| g.copy(text, || call.is_wanted(COPIED_BY)))?)
    }

    fn paste(&mut self, text: &str, call: &Call) -> Result<Landed, PasteError> {
        match self.borrow_and_press(text, call) {
            Ok(()) => Ok(self.wait_for_the_read()),
            Err(e) => {
                // Kept for later when it cannot go back now.
                guard(|g| g.release(Some(0), self.now()));
                self.put_back_in_time();
                Err(e)
            }
        }
    }

    fn borrow_and_press(&mut self, text: &str, call: &Call) -> Result<(), PasteError> {
        let by = call.at + PRESSED_BY;
        let in_time = || {
            if call.is_wanted(PRESSED_BY) {
                Ok(())
            } else {
                Err(PasteError::Busy)
            }
        };
        for _ in 0..PASTES {
            guard(Guard::hold)?;
            in_time()?;
            MISSED.take();
            guard(|g| g.write(text, true))?;
            in_time()?;
            // Right before the press: a key that went down while the clipboard was being read
            // counts too. One held longer does not stop the paste, or the phrase would not be
            // typed.
            (self.keys.let_go)(by.min(Instant::now() + LET_GO));
            in_time()?;
            // Else the program in front would get what the person has just copied. A copy made
            // between this look and the press cannot be seen.
            if guard(|g| g.is_ours()) {
                (self.keys.press)()?;
                // No program has been answered since the press: this thread has not looked at its
                // messages.
                guard(|g| {
                    for reader in MISSED.take() {
                        g.lets_read(Some(reader), None);
                    }
                    g.pasted();
                    g.release(None, self.now());
                });
                return Ok(());
            }
        }
        Err(PasteError::Busy)
    }

    /// The window procedure tells the guard of the read.
    fn wait_for_the_read(&self) -> Landed {
        loop {
            if guard(|g| g.is_read()) {
                return Landed::Read;
            }
            match self.due() {
                Some(due) if Instant::now() < due => listen(Some(due)),
                _ => {
                    self.put_back_in_time();
                    return Landed::NotRead;
                }
            }
        }
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn due(&self) -> Option<Instant> {
        guard(|g| g.due()).map(|ms| self.began + Duration::from_millis(ms))
    }
}

/// Waits for a message, or until then, and answers what has come.
fn listen(until: Option<Instant>) {
    let ms = until.map_or(INFINITE, |until| {
        let left = until.saturating_duration_since(Instant::now());
        left.as_micros().div_ceil(1000) as u32
    });
    let mut msg = MSG::default();
    // SAFETY: `msg` is ours and alive for the calls.
    unsafe {
        MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

/// Sleeps, and answers the programs that read the clipboard.
fn rest(time: Duration) {
    let by = Instant::now() + time;
    while Instant::now() < by {
        listen(Some(by));
    }
}

fn let_go(by: Instant) {
    let held = || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].map(|vk| pressed(vk.0));
    while held().contains(&true) && Instant::now() < by {
        rest(Duration::from_millis(15));
    }
}

/// Windows does not say when it keeps the keys from a program run as administrator: the text is
/// then not read.
fn press() -> Result<(), PasteError> {
    let keys = ctrl_v();
    if send(&keys) {
        return Ok(());
    }
    let error = windows::core::Error::from_thread();
    // Some of them may have gone: none stays down.
    send(&keys[2..]);
    Err(system(&error))
}

fn ctrl_v() -> [INPUT; 4] {
    let (down, up) = (KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP);
    [
        input(VK_CONTROL.0, 0, down, marks::PASTE),
        input(V, 0, down, marks::PASTE),
        input(V, 0, up, marks::PASTE),
        input(VK_CONTROL.0, 0, up, marks::PASTE),
    ]
}

/// Never shown: owns the clipboard while Tyts has it.
struct Window(HWND);

impl Window {
    fn new() -> windows::core::Result<Window> {
        // SAFETY: `on_window` is a window procedure and lives as long as the program; the strings
        // are constants.
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            // The second one finds the class there already; were it not, the window would not be
            // made.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_window),
                hInstance: module,
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            });
            let (none, module) = (PCWSTR::null(), Some(module));
            let ex = WINDOW_EX_STYLE(0);
            CreateWindowExW(
                ex,
                WINDOW_CLASS,
                none,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                module,
                None,
            )
            .map(Window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: made by `new` on this thread, dropped once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn on_window(
    window: HWND,
    message: u32,
    what: WPARAM,
    more: LPARAM,
) -> LRESULT {
    match message {
        WM_RENDERFORMAT => hand_over(),
        WM_RENDERALLFORMATS => hand_over_for_good(window),
        // SAFETY: what Windows gave us, passed on.
        _ => return unsafe { DefWindowProcW(window, message, what, more) },
    }
    LRESULT(0)
}

/// A program reads the promised text, and has the clipboard open. Not given, it gets nothing and
/// Windows asks again at the next read. Asked for another format of text, Windows makes it of
/// this one.
fn hand_over() {
    // SAFETY: only asks the system.
    let reader = process_of(unsafe { GetOpenClipboardWindow() }.unwrap_or_default());
    GUARD.with(|guard| {
        // At work, it is before Ctrl+V or after the paste: no one gets the text.
        let Ok(mut guard) = guard.try_borrow_mut() else {
            MISSED.with_borrow_mut(|missed| missed.extend(reader));
            return;
        };
        let Some(guard) = guard.as_mut() else { return };
        // SAFETY: only asks the system.
        let front = process_of(unsafe { GetForegroundWindow() });
        if !guard.lets_read(reader, front) {
            return;
        }
        let board = guard.clipboard();
        let now = board.began.elapsed().as_millis() as u64;
        let given = board.promised.as_deref().is_some_and(|text| {
            Memory::of(text).is_some_and(|text| text.give(TEXT)) // else the reader gets nothing
        });
        if given {
            guard.was_read(now);
        }
    });
}

/// The window is going, with its text still only promised.
fn hand_over_for_good(window: HWND) {
    GUARD.with(|guard| {
        let Ok(guard) = guard.try_borrow() else {
            return;
        };
        let text = guard.as_ref().and_then(|g| g.clipboard().promised.as_ref());
        let (Some(text), Some(_open)) = (text, Open::new(window)) else {
            return;
        };
        if owned_by(window)
            && let Some(text) = Memory::of(text)
        {
            text.give(TEXT);
        }
    });
}

fn process_of(window: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: `process` is ours and alive for the call; no window is an error.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (process != 0).then_some(process)
}

fn owned_by(window: HWND) -> bool {
    // SAFETY: only asks the system.
    unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == window)
}

/// The clipboard, open: no other program can use it until this is dropped.
struct Open;

impl Open {
    fn new(window: HWND) -> Option<Open> {
        // SAFETY: a window of this thread.
        unsafe { OpenClipboard(Some(window)) }.ok().map(|()| Open)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by `new` on this thread, closed once.
        let _ = unsafe { CloseClipboard() };
    }
}

/// A piece of memory as the clipboard takes it.
struct Memory(HGLOBAL);

impl Memory {
    fn of(data: &[u8]) -> Option<Memory> {
        // SAFETY: the memory is as long as `data`, ours alone, and locked while it is written.
        unsafe {
            let memory = Memory(GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)).ok()?);
            let at = GlobalLock(memory.0).cast::<u8>();
            if at.is_null() {
                return None;
            }
            at.copy_from_nonoverlapping(data.as_ptr(), data.len());
            let _ = GlobalUnlock(memory.0); // says "not locked any more" as an error
            Some(memory)
        }
    }

    /// To the open clipboard. Whether it was taken.
    fn give(self, format: u32) -> bool {
        // SAFETY: memory from GlobalAlloc, not locked.
        let taken = unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }.is_ok();
        if taken {
            std::mem::forget(self); // the clipboard's now
        }
        taken
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: from GlobalAlloc, and no one else has it.
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

/// Each format on the clipboard with its data, in their order.
type Formats = Vec<(u32, Vec<u8>)>;

/// Whether the data is plain memory. The rest are handles of GDI's (a bitmap, a palette, metafiles,
/// what they are shown by) and what means something to its own program alone. Windows makes the
/// bitmap again of the CF_DIB kept.
fn is_memory(format: u32) -> bool {
    !matches!(
        format,
        2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8e | 0x200..=0x3ff
    )
}

struct Board {
    window: HWND,
    /// The clock of the guard starts here.
    began: Instant,
    marks: [u32; 3],
    most_bytes: usize,
    promised: Option<Vec<u8>>,
    /// The number of Tyts's latest change.
    wrote: Option<i64>,
}

impl Board {
    fn new(window: HWND) -> windows::core::Result<Board> {
        let mut marks = [0; 3];
        for (mark, name) in marks.iter_mut().zip(MARKS) {
            // SAFETY: a constant string.
            *mark = unsafe { RegisterClipboardFormatW(name) };
            if *mark == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(Board {
            window,
            began: Instant::now(),
            marks,
            most_bytes: MOST_BYTES,
            promised: None,
            wrote: None,
        })
    }

    /// Nothing by themselves. Windows adds the language of a text by itself.
    fn extras(&self) -> [u32; 4] {
        let [a, b, c] = self.marks;
        [LOCALE, a, b, c]
    }

    /// In place of the change `over` alone: looked at while the clipboard is open, so no one can
    /// change it in between.
    fn replace(
        &mut self,
        formats: &[(u32, &[u8])],
        promise: Option<Vec<u8>>,
        marks: Marks,
        over: i64,
    ) -> Result<i64, Trouble> {
        let own = match marks {
            Marks::Without => &[],
            Marks::Wanted | Marks::Needed => &self.marks[..],
        };
        // Before the clipboard is emptied: there may be no memory for it.
        let ready = |(format, data): (u32, &[u8])| Some((format, Memory::of(data)?));
        let formats = formats.iter().filter(|(f, _)| !own.contains(f)).copied();
        let formats: Option<Vec<_>> = formats.map(ready).collect();
        let own: Option<Vec<_>> = own.iter().map(|&mark| ready((mark, &[0; 4]))).collect();
        let (formats, own) = (formats.ok_or(Trouble::Held)?, own.ok_or(Trouble::Held)?);
        let _open = Open::new(self.window).ok_or(Trouble::Held)?;
        if self.sequence() != over {
            return Err(Trouble::Changed);
        }
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() }.map_err(|_| Trouble::Held)?;
        let mut took = Took {
            asked: !formats.is_empty() || promise.is_some(),
            data: false,
            marks: true,
        };
        self.promised = promise.filter(|_| promise_text());
        let taken: Vec<_> = formats
            .into_iter()
            .filter_map(|(format, memory)| memory.give(format).then_some(format))
            .collect();
        took.data = self.promised.is_some() || any_data(taken, &self.extras());
        for (mark, memory) in own {
            took.marks &= memory.give(mark);
        }
        // SAFETY: only asks the system.
        let sequence = i64::from(unsafe { GetClipboardSequenceNumber() });
        self.wrote = Some(sequence);
        written(took, marks, sequence)
    }
}

/// On the open clipboard.
fn promise_text() -> bool {
    // SAFETY: no data is a promise of it. Windows answers with none too, so its error tells.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let _ = SetClipboardData(TEXT, None);
        GetLastError() == ERROR_SUCCESS
    }
}

/// On the open clipboard; 0 gives the first one.
fn format_after(last: u32) -> Result<Option<u32>, Trouble> {
    // SAFETY: only asks the system. The error of an earlier call must not pass for this one's.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let format = EnumClipboardFormats(last);
        next_format(format, GetLastError().0)
    }
}

impl Clipboard for Board {
    type Saved = Formats;

    /// Windows counts more than the changes: a promised text handed over, a format it makes itself.
    /// While Tyts owns the clipboard, it is all one change.
    fn sequence(&self) -> i64 {
        // SAFETY: only asks the system.
        let latest = i64::from(unsafe { GetClipboardSequenceNumber() });
        match self.wrote {
            Some(ours) if owned_by(self.window) => ours,
            _ => latest,
        }
    }

    fn snapshot(&mut self) -> Result<(Formats, i64), Trouble> {
        let _open = Open::new(self.window).ok_or(Trouble::Held)?;
        let mut kept = Formats::new();
        let mut there = false;
        let mut last = 0;
        while let Some(format) = format_after(last)? {
            last = format;
            there = true;
            if !is_memory(format) {
                continue;
            }
            // SAFETY: the clipboard is open, and stays so while the memory is read.
            let Ok(memory) = (unsafe { GetClipboardData(format) }) else {
                continue;
            };
            let memory = HGLOBAL(memory.0);
            // SAFETY: the clipboard's memory, of this size, locked while it is copied.
            unsafe {
                let size = GlobalSize(memory);
                if size == 0 || size > self.most_bytes {
                    continue;
                }
                let at = GlobalLock(memory).cast::<u8>();
                if !at.is_null() {
                    kept.push((format, std::slice::from_raw_parts(at, size).to_vec()));
                    let _ = GlobalUnlock(memory); // says "not locked any more" as an error
                }
            }
        }
        can_go_back(there, any_data(kept.iter().map(|k| k.0), &self.extras()))?;
        // After the reading, which may have changed the count, and still open.
        Ok((kept, self.sequence()))
    }

    fn restore(&mut self, saved: &Formats, over: i64) -> Result<i64, Trouble> {
        let formats: Vec<_> = saved.iter().map(|(f, data)| (*f, &data[..])).collect();
        // Marked too: the clipboard history has it already. Nothing at all needs no marks.
        let marks = if formats.is_empty() {
            Marks::Without
        } else {
            Marks::Wanted
        };
        self.replace(&formats, None, marks, over)
    }

    fn write_text(&mut self, text: &str, to: To, over: i64) -> Result<i64, Trouble> {
        let units = text.encode_utf16().chain([0]);
        let text: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
        match to {
            To::Paste => self.replace(&[], Some(text), Marks::Needed, over),
            To::Pass => self.replace(&[(TEXT, &text)], None, Marks::Needed, over),
            To::Stay => self.replace(&[(TEXT, &text)], None, Marks::Without, over),
        }
    }

    fn wait(&mut self, time: Duration) {
        rest(time);
    }
}

/// None when it is a window of Tyts's.
pub fn front_window() -> Option<Rect> {
    // SAFETY: only asks the system.
    let window = unsafe { GetForegroundWindow() };
    if process_of(window)? == std::process::id() {
        return None;
    }
    place_of(window)
}

fn place_of(window: HWND) -> Option<Rect> {
    let mut place = RECT::default();
    // SAFETY: `place` is ours, of the size said, and alive for the calls; no window is an error.
    unsafe {
        if IsIconic(window).as_bool() {
            return None;
        }
        // What is seen, in pixels whatever the scale; the other counts invisible edges in.
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut place).cast(),
            size_of::<RECT>() as u32,
        )
        .or_else(|_| GetWindowRect(window, &mut place))
        .ok()?;
    }
    Some(Rect {
        x: place.left,
        y: place.top,
        width: place.right - place.left,
        height: place.bottom - place.top,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::MutexGuard;

    use windows::Win32::Graphics::Gdi::CreateBitmap;
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows::Win32::System::Ole::{CF_BITMAP, CF_DIB, CF_HDROP};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    use super::super::testing::{Front, pump, real_windows};
    use super::*;

    #[test]
    fn handles_and_private_formats_are_no_memory() {
        for format in [2, 3, 9, 14, 0x80, 0x82, 0x8e, 0x200, 0x2ff, 0x300, 0x3ff] {
            assert!(!is_memory(format), "{format:x}");
        }
        for format in [1, 7, 8, 13, 15, 16, 17, 0xc000, 0xffff] {
            assert!(is_memory(format), "{format:x}");
        }
    }

    #[test]
    fn ctrl_v_is_pressed_with_the_mark_of_tyts() {
        let keys = ctrl_v().map(|key| {
            // SAFETY: made as keys by `input`.
            let key = unsafe { key.Anonymous.ki };
            assert_eq!(key.dwExtraInfo, marks::PASTE as usize);
            (key.wVk.0, key.dwFlags != KEYEVENTF_KEYUP)
        });
        assert_eq!(keys, [(0x11, true), (V, true), (V, false), (0x11, false)]);
    }

    /// The person: a window in front, and what they copy.
    struct Person {
        front: Front,
        board: Board,
        _window: Window,
        _turn: MutexGuard<'static, ()>,
    }

    impl Person {
        fn at(class: PCWSTR) -> Person {
            let turn = real_windows();
            let window = Window::new().unwrap();
            let mut person = Person {
                front: Front::of(class),
                board: Board::new(window.0).unwrap(),
                _window: window,
                _turn: turn,
            };
            person.copies(&[(TEXT, &utf16("mine"))]);
            person
        }

        fn in_a_field() -> Person {
            Person::at(w!("EDIT"))
        }

        fn copies(&mut self, formats: &[(u32, &[u8])]) {
            patiently(|| {
                let over = self.board.sequence();
                self.board.replace(formats, None, Marks::Without, over).ok()
            });
        }

        fn has(&mut self) -> Formats {
            patiently(|| self.board.snapshot().ok()).0
        }

        /// Without the marks, which must be there.
        fn has_back(&mut self) -> Formats {
            let mut has = self.has();
            for mark in self.board.marks {
                assert!(has.contains(&(mark, vec![0; 4])), "a mark is missing");
            }
            has.retain(|(format, _)| !self.board.marks.contains(format));
            has
        }

        fn field(&self) -> String {
            let mut text = [0; 64];
            // SAFETY: a window of ours, on this thread.
            let len = unsafe { GetWindowTextW(self.front.window, &mut text) };
            String::from_utf16_lossy(&text[..len as usize])
        }

        /// This thread's windows live meanwhile.
        fn pastes(&self, pasting: &Pasting) -> Result<Landed, PasteError> {
            assert!(self.front.is_in_front(), "the test's window lost its place");
            thread::scope(|scope| {
                let paste = scope.spawn(|| pasting.paste("проба"));
                pump(Duration::from_secs(12), || paste.is_finished());
                paste.join().unwrap()
            })
        }
    }

    /// Windows' own programs look at each copy too.
    fn patiently<T>(mut work: impl FnMut() -> Option<T>) -> T {
        let by = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(done) = work() {
                return done;
            }
            assert!(Instant::now() < by, "the clipboard was not free in 3 s");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn utf16(text: &str) -> Vec<u8> {
        let units = text.encode_utf16().chain([0]);
        units.flat_map(u16::to_le_bytes).collect()
    }

    fn text_of(formats: &Formats) -> Option<String> {
        let (_, data) = formats.iter().find(|(format, _)| *format == TEXT)?;
        let units = data
            .as_chunks()
            .0
            .iter()
            .map(|&two| u16::from_le_bytes(two));
        let units: Vec<_> = units.take_while(|&unit| unit != 0).collect();
        Some(String::from_utf16_lossy(&units))
    }

    /// From another thread. This one answers its messages meanwhile, as it may be the worker's:
    /// Windows tells the clipboard's owner that it is being emptied, and waits for the answer.
    fn copy_elsewhere(text: &'static str) {
        let copying = thread::spawn(move || {
            let window = Window::new().unwrap();
            let mut board = Board::new(window.0).unwrap();
            patiently(|| {
                let over = board.sequence();
                let text = utf16(text);
                board
                    .replace(&[(TEXT, &text)], None, Marks::Without, over)
                    .ok()
            });
        });
        while !copying.is_finished() {
            rest(Duration::from_millis(10));
        }
        copying.join().unwrap();
    }

    /// Until what the person had is back.
    fn settle() {
        pump(Duration::from_millis(AFTER_READ_MS + 350), || false);
    }

    /// With something that happens while the modifiers are waited for.
    fn with_let_go(let_go: impl Fn() + Send + 'static) -> Pasting {
        Pasting::with(|| Keys {
            let_go: Box::new(move |_| let_go()),
            press: Box::new(press),
        })
        .unwrap()
    }

    #[test]
    fn a_text_is_typed_and_everything_goes_back_as_it_was() {
        let mut person = Person::in_a_field();
        // DROPFILES: the names begin at 20, and are wide.
        let mut files = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        files.extend(utf16("C:\\one.txt"));
        files.extend([0, 0]);
        // SAFETY: a constant string.
        let own = unsafe { RegisterClipboardFormatW(w!("Tyts test format")) };
        person.copies(&[
            (own, &[0, 255, 7]),
            (CF_HDROP.0.into(), &files),
            (TEXT, &utf16("mine")),
        ]);
        let before = person.has();
        assert!(before.len() >= 3);
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(person.field(), "проба");
        assert_eq!(person.has_back(), before);

        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(person.field(), "пробапроба");
        assert_eq!(person.has_back(), before);
    }

    /// Print Screen puts a bitmap there, which is a handle.
    #[test]
    fn a_picture_goes_back() {
        let mut person = Person::in_a_field();
        patiently(|| {
            let _open = Open::new(person.board.window)?;
            let pixels = [0x00ff_0000_u32, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff];
            // SAFETY: the clipboard is open; the pixels are as many as said; the bitmap is the
            // clipboard's after.
            unsafe {
                EmptyClipboard().ok()?;
                let bitmap = CreateBitmap(2, 2, 1, 32, Some(pixels.as_ptr().cast()));
                SetClipboardData(CF_BITMAP.0.into(), Some(HANDLE(bitmap.0))).unwrap();
            }
            Some(())
        });
        let dib = |formats: Formats| {
            let found = formats.into_iter().find(|(f, _)| *f == u32::from(CF_DIB.0));
            found.expect("no CF_DIB").1
        };
        let before = dib(person.has());
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(dib(person.has()), before);
        // SAFETY: only asks the system.
        unsafe { IsClipboardFormatAvailable(CF_BITMAP.0.into()) }.unwrap();
    }

    #[test]
    fn where_nothing_takes_the_text_it_says_so_and_the_clipboard_is_back() {
        let mut person = Person::at(super::super::testing::CLASS);
        let before = person.has();
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::NotRead));
        assert_eq!(person.has_back(), before);
    }

    #[test]
    fn a_copy_made_during_the_paste_stays() {
        let mut person = Person::at(super::super::testing::CLASS);
        let pasting = Pasting::start().unwrap();
        let landed = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(800));
                copy_elsewhere("their new copy");
            });
            person.pastes(&pasting)
        });
        assert_eq!(landed, Ok(Landed::NotRead));
        assert_eq!(text_of(&person.has()).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_copy_made_between_two_pastes_goes_back() {
        let mut person = Person::in_a_field();
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        person.copies(&[(TEXT, &utf16("their new copy"))]);
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(text_of(&person.has()).as_deref(), Some("their new copy"));
        assert_eq!(person.field(), "пробапроба");
    }

    #[test]
    fn a_copy_made_right_before_ctrl_v_is_not_pasted_and_goes_back() {
        let mut person = Person::in_a_field();
        let first = Mutex::new(true);
        let pasting = with_let_go(move || {
            if std::mem::take(&mut *first.lock().unwrap()) {
                copy_elsewhere("their new copy");
            }
        });
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(person.field(), "проба");
        assert_eq!(text_of(&person.has()).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_program_that_reads_before_ctrl_v_gets_nothing() {
        let person = Person::in_a_field();
        let (tell, told) = channel();
        let pasting = with_let_go(move || {
            let reader = thread::spawn(|| {
                let window = Window::new().unwrap();
                let _open = patiently(|| Open::new(window.0));
                // SAFETY: the clipboard is open.
                unsafe { GetClipboardData(TEXT) }.is_ok()
            });
            while !reader.is_finished() {
                rest(Duration::from_millis(10));
            }
            tell.send(reader.join().unwrap()).unwrap();
        });
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        assert_eq!(told.try_iter().collect::<Vec<_>>(), [false]);
        assert_eq!(person.field(), "проба");
    }

    /// Another program has the clipboard open for this long.
    fn hold_it(time: Duration) -> thread::JoinHandle<()> {
        let (ready, holds) = sync_channel(1);
        let holder = thread::spawn(move || {
            let window = Window::new().unwrap();
            let _open = patiently(|| Open::new(window.0));
            ready.send(()).unwrap();
            thread::sleep(time);
        });
        holds.recv().unwrap();
        holder
    }

    #[test]
    fn a_clipboard_held_for_a_moment_is_waited_for() {
        let person = Person::in_a_field();
        let pasting = Pasting::start().unwrap();
        let holder = hold_it(Duration::from_millis(200));
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        holder.join().unwrap();
        assert_eq!(person.field(), "проба");
    }

    #[test]
    fn a_clipboard_held_for_long_is_left_alone() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let pasting = Pasting::start().unwrap();
        let holder = hold_it(Duration::from_millis(2000));
        assert_eq!(person.pastes(&pasting), Err(PasteError::Busy));
        holder.join().unwrap();
        assert_eq!(person.field(), "");
        assert_eq!(person.has(), before);
    }

    #[test]
    fn a_copy_is_a_plain_one_and_stays() {
        let mut person = Person::in_a_field();
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        pasting.copy("фраза").unwrap();
        settle();
        let has = person.has();
        assert_eq!(text_of(&has).as_deref(), Some("фраза"));
        let marked = |(format, _): &(u32, _)| person.board.marks.contains(format);
        assert!(!has.iter().any(marked));
    }

    #[test]
    fn what_was_copied_through_tyts_goes_back() {
        let mut person = Person::in_a_field();
        let pasting = Pasting::start().unwrap();
        pasting.copy("фраза").unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(text_of(&person.has()).as_deref(), Some("фраза"));
        assert_eq!(person.field(), "проба");
    }

    #[test]
    fn an_empty_clipboard_goes_back_empty() {
        let mut person = Person::in_a_field();
        person.copies(&[]);
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        settle();
        assert_eq!(person.has(), []);
    }

    #[test]
    fn what_could_not_go_back_is_not_borrowed() {
        let mut person = Person::in_a_field();
        let mark = person.board.marks[0];
        patiently(|| {
            let _open = Open::new(person.board.window)?;
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() }.ok()?;
            Memory::of(&[0; 4])?.give(mark).then_some(())
        });
        let refused = |person: &mut Person| {
            patiently(|| match person.board.snapshot() {
                Err(Trouble::Held) => None,
                told => Some(told.err()),
            })
        };
        assert_eq!(refused(&mut person), Some(Trouble::Unreadable));
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Err(PasteError::Busy));
        assert_eq!(person.field(), "");

        // Too big, and alone; then beside another.
        // SAFETY: a constant string.
        let own = unsafe { RegisterClipboardFormatW(w!("Tyts test format")) };
        person.board.most_bytes = 99;
        person.copies(&[(own, &[1; 200])]);
        assert_eq!(refused(&mut person), Some(Trouble::Unreadable));
        person.copies(&[(TEXT, &[1; 400])]);
        assert_eq!(refused(&mut person), Some(Trouble::Unreadable));
        person.copies(&[(own, &[1; 200]), (TEXT, &utf16("mine"))]);
        let has = person.has();
        assert_eq!(text_of(&has).as_deref(), Some("mine"));
        assert!(has.iter().all(|(format, _)| *format != own));
    }

    #[test]
    fn a_copy_no_one_waits_for_leaves_the_newer_one() {
        let mut person = Person::in_a_field();
        let pasting = Pasting::start().unwrap();
        let given_up = Call::now();
        given_up.give_up();
        let mut late = Call::now();
        late.at -= COPIED_BY;
        for call in [given_up, late] {
            let (answer, answered) = channel();
            let copy = Event::Copy {
                text: "фраза".into(),
                call,
                answer,
            };
            pasting.tell.lock().unwrap().send(copy).unwrap();
            wake(pasting.window).unwrap();
            let answer = answered.recv_timeout(Duration::from_secs(5));
            assert_eq!(answer, Ok(Err(PasteError::Busy)));
        }
        assert_eq!(text_of(&person.has()).as_deref(), Some("mine"));
    }

    #[test]
    fn a_window_that_goes_leaves_the_text_it_promised() {
        let mut person = Person::in_a_field();
        let window = Window::new().unwrap();
        GUARD.set(Some(Guard::new(Board::new(window.0).unwrap())));
        guard(Guard::hold).unwrap();
        guard(|g| g.write("проба", true)).unwrap();
        drop(window);
        GUARD.set(None);
        assert_eq!(text_of(&person.has()).as_deref(), Some("проба"));
    }

    #[test]
    fn dropping_gives_the_clipboard_back_at_once() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        let began = Instant::now();
        drop(pasting);
        assert!(began.elapsed() < LAST_WAIT);
        assert_eq!(person.has_back(), before);
    }

    #[test]
    fn a_window_is_where_it_is_seen_and_the_own_one_is_not_told() {
        let person = Person::in_a_field();
        let mut place = RECT::default();
        // SAFETY: a window of ours; `place` is alive for the call.
        unsafe { GetWindowRect(person.front.window, &mut place) }.unwrap();
        let told = place_of(person.front.window).unwrap();
        assert_eq!((told.x, told.y), (place.left, place.top));
        assert_eq!((told.width, told.height), (200, 200));
        assert_eq!(front_window(), None);
    }
}
