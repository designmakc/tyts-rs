//! Ctrl+V with a text that is only promised to the clipboard (Windows' delayed rendering): Windows
//! asks the window that owns it when a program reads it, and that tells Tyts that the paste has
//! landed.
//!
//! The window lives on the thread of `Pasting`, and the program that reads hangs until it answers:
//! so that thread never waits without looking at its messages.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::sync::{Mutex, PoisonError};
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
use windows::Win32::System::Ole::{CF_DIB, CF_LOCALE, CF_UNICODETEXT};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, VIRTUAL_KEY, VK_CONTROL, VK_LEFT, VK_LWIN, VK_MENU, VK_RIGHT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassW, WINDOW_EX_STYLE, WM_APP, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSW,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::hook::{pressed, send};
use super::snip::{self, Taken};
use super::typing::{half, tap};
use crate::clipguard::{
    AFTER_READ_MS, Clipboard, Guard, Marks, To, Took, Trouble, any_data, can_go_back, next_format,
    written,
};
use crate::field::ask_selection;
use crate::ocr::size_of_png;
use crate::paste::{
    ANSWERED_BY, Answerer, BEFORE_ARROWS, COPIED_BY, Call, Copied, Copying, GOES_ON_MS, LAST_WAIT,
    LATE_COPY_MS, LET_GO, LOOK, LOOKS, Late, PASTES, PRESSED_BY, Place, SHORT, Shortcut, arrows,
};
use crate::snip::{SNIP_WAIT, bmp_of};
use crate::{InFront, Landed, PasteError, Rect, Replaced, Selection, Snip, SnipError, marks};

const V: u16 = 0x56;
const C: u16 = 0x43;
/// A field that has not answered Ctrl+C by then is asked through UI Automation: the question box
/// of Claude in VS Code never does.
const ASK_FIELD: Duration = Duration::from_millis(600);
const TEXT: u32 = CF_UNICODETEXT.0 as u32;
const DIB: u32 = CF_DIB.0 as u32;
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
        /// Only there.
        place: Option<Place>,
        call: Call,
        answer: Sender<Result<Landed, PasteError>>,
    },
    Copy {
        text: String,
        call: Call,
        answer: Sender<Result<(), PasteError>>,
    },
    Selection {
        /// `None`: whatever is in front.
        place: Option<Place>,
        call: Call,
        answer: Sender<Result<Option<Selection>, PasteError>>,
    },
    Replace {
        text: String,
        was: Selection,
        call: Call,
        answer: Sender<Result<Replaced, PasteError>>,
    },
    Snip {
        call: Call,
        answer: Sender<SnipAnswer>,
    },
    Stop,
}

/// None: cancelled.
type SnipAnswer = Result<Option<Taken>, SnipError>;

pub struct Pasting {
    /// One paste at a time.
    tell: Mutex<Sender<Event>>,
    /// Past that turn: a snip lasts, and a paste must not wait for it.
    tell_of_snip: Sender<Event>,
    /// The latest, which may be over.
    snip: Mutex<Option<(Call, Sender<SnipAnswer>)>>,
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
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(|| pressed(VK_CONTROL.0)),
            now: Box::new(Instant::now),
            select: Box::new(snip::open),
            unselect: Box::new(|| snip::close(|| let_go(Instant::now() + LET_GO), rest)),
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
                        late: None,
                        snip: None,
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
            tell_of_snip: tell.clone(),
            tell: Mutex::new(tell),
            snip: Mutex::default(),
            window,
            ended: Mutex::new(ended),
        })
    }

    pub fn paste(&self, text: &str) -> Result<Landed, PasteError> {
        self.paste_at(text, None)
    }

    pub fn paste_into(&self, text: &str, place: Place) -> Result<Landed, PasteError> {
        self.paste_at(text, Some(place))
    }

    fn paste_at(&self, text: &str, place: Option<Place>) -> Result<Landed, PasteError> {
        let text = text.into();
        self.ask(|call, answer| Event::Paste {
            text,
            place,
            call,
            answer,
        })
    }

    pub fn copy(&self, text: &str) -> Result<(), PasteError> {
        let text = text.into();
        self.ask(|call, answer| Event::Copy { text, call, answer })
    }

    pub fn selected(&self) -> Result<Option<Selection>, PasteError> {
        self.selection_of(None)
    }

    pub fn selected_in(&self, place: Place) -> Result<Option<Selection>, PasteError> {
        self.selection_of(Some(place))
    }

    fn selection_of(&self, place: Option<Place>) -> Result<Option<Selection>, PasteError> {
        self.ask(|call, answer| Event::Selection {
            place,
            call,
            answer,
        })
    }

    pub fn replace(&self, text: &str, was: &Selection) -> Result<Replaced, PasteError> {
        let (text, was) = (text.into(), was.clone());
        self.ask(|call, answer| Event::Replace {
            text,
            was,
            call,
            answer,
        })
    }

    pub fn snip(&self) -> Result<Snip, SnipError> {
        let call = Call::now();
        let (answer, answered) = channel();
        self.cancel(Some((call.clone(), answer.clone())));
        let event = Event::Snip {
            call: call.clone(),
            answer,
        };
        self.tell_of_snip
            .send(event)
            .map_err(|_| SnipError::System(0))?;
        wake(self.window).map_err(|e| {
            call.give_up();
            SnipError::System(e.code().0)
        })?;
        // No answer: the clipboard's thread waits for a program that has promised something.
        let taken = answered
            .recv_timeout(SNIP_WAIT + ANSWERED_BY)
            .unwrap_or_else(|_| {
                call.give_up();
                Err(SnipError::Busy)
            })?;
        match taken {
            Some(taken) => Ok(Snip::Picture(taken.into_png()?)),
            None => Ok(Snip::Cancelled),
        }
    }

    pub fn cancel_snip(&self) {
        self.cancel(None);
        let _ = wake(self.window); // else it looks by itself a moment later
    }

    /// Answers at once, whatever the clipboard's thread is busy with.
    fn cancel(&self, next: Option<(Call, Sender<SnipAnswer>)>) {
        let mut snip = self.snip.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((call, answer)) = std::mem::replace(&mut *snip, next) {
            call.give_up();
            let _ = answer.send(Ok(None)); // it is over already
        }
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
    /// Waits until the person lets go of the modifiers, or until then. Whether they have.
    let_go: Box<dyn FnMut(Instant) -> bool>,
    press: Box<dyn FnMut(Shortcut) -> Result<(), PasteError>>,
    /// The window in front, as a number.
    front: Box<dyn FnMut() -> isize>,
    /// The same, to remember.
    place: Box<dyn FnMut() -> Option<Place>>,
    /// The person holds Ctrl: a copy made now is theirs.
    copies: Box<dyn FnMut() -> bool>,
    now: Box<dyn FnMut() -> Instant>,
    /// Shows Windows' own selection of a piece of the screen.
    select: Box<dyn FnMut() -> Result<(), SnipError>>,
    /// Closes it, if it is still there.
    unselect: Box<dyn FnMut()>,
}

/// A piece of the screen being selected.
struct Selecting {
    call: Call,
    answer: Sender<SnipAnswer>,
    /// The clipboard's number before.
    before: i64,
    /// Of Ctrl alone: the selection itself changes what is in front.
    answerer: Answerer<()>,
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
    late: Option<Late<isize>>,
    snip: Option<Selecting>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let event = self.events.try_recv();
            self.take_back_a_late_copy();
            self.look_for_the_snip();
            if event.is_ok() {
                self.end_the_snip();
            }
            match event {
                Ok(Event::Paste {
                    text,
                    place,
                    call,
                    answer,
                }) => {
                    let _ = answer.send(self.paste(&text, &call, place.as_ref(), None)); // no one waits any more
                }
                Ok(Event::Copy { text, call, answer }) => {
                    let _ = answer.send(self.copy(&text, &call)); // the same
                }
                Ok(Event::Selection {
                    place,
                    call,
                    answer,
                }) => {
                    let _ = answer.send(self.selection(&call, place.as_ref())); // the same
                }
                Ok(Event::Replace {
                    text,
                    was,
                    call,
                    answer,
                }) => {
                    let _ = answer.send(self.replace(&text, &was, &call)); // the same
                }
                Ok(Event::Snip { call, answer }) => self.snip(call, answer),
                Ok(Event::Stop) | Err(TryRecvError::Disconnected) => {
                    guard(Guard::flush);
                    return;
                }
                Err(TryRecvError::Empty) => {
                    self.put_back_in_time();
                    let looks = self.late.is_some() || self.snip.is_some();
                    let look = looks.then(|| Instant::now() + LOOK);
                    listen(self.due().into_iter().chain(look).min());
                }
            }
        }
    }

    /// The guard tries again later when it cannot.
    fn put_back_in_time(&self) {
        let _ = guard(|g| g.tick(self.now()));
    }

    /// A copy that comes after Tyts has given it up. One made with Ctrl, or after
    /// they have been in another window, is the person's.
    fn take_back_a_late_copy(&mut self) {
        let Some(mut late) = self.late.take() else {
            return;
        };
        // The number first: a copy made after it is another number.
        let mut number = sequence();
        late.answerer
            .look((self.keys.front)(), (self.keys.copies)());
        if number == late.sequence {
            if !late.answerer.is_left() && Instant::now() < late.until {
                self.late = Some(late);
            }
            return;
        }
        // The program may still be writing it.
        let mut copying = Copying::new(late.sequence, Instant::now());
        while copying.look(number, Instant::now()) == Copied::NotYet {
            rest(LOOK);
            number = sequence();
            late.answerer
                .look((self.keys.front)(), (self.keys.copies)());
        }
        if late.answerer.answers() {
            guard(|g| {
                g.claim(number);
                g.release(Some(0), self.now());
            });
            self.put_back_in_time();
        }
    }

    fn snip(&mut self, call: Call, answer: Sender<SnipAnswer>) {
        self.late = None;
        match self.borrow_and_select(&call) {
            Ok((before, answerer)) => {
                self.snip = Some(Selecting {
                    call,
                    answer,
                    before,
                    answerer,
                });
            }
            Err(e) => self.answer_the_snip(&answer, Err(e)),
        }
    }

    fn borrow_and_select(&mut self, call: &Call) -> Result<(i64, Answerer<()>), SnipError> {
        let busy = |_| SnipError::Busy;
        // What the person had before a paste goes back first: they may use it in these minutes.
        if let Some(due) = self.due() {
            let most = Duration::from_millis(AFTER_READ_MS);
            rest(due.saturating_duration_since(Instant::now()).min(most));
            guard(Guard::put_back).map_err(busy)?;
        }
        let mut tries = 0..PASTES;
        let (holds, before) = loop {
            tries.next().ok_or(SnipError::Busy)?;
            guard(Guard::hold).map_err(busy)?;
            let holds = (self.keys.copies)();
            if let Some(before) = guard(|g| g.replaceable()) {
                break (holds, before);
            }
        };
        if call.is_wanted(SNIP_WAIT) {
            (self.keys.select)()?;
        }
        Ok((before, Answerer::new((), holds)))
    }

    /// The picture, or a sign that it is not coming: a copy of the person's, or the end of the
    /// time.
    fn look_for_the_snip(&mut self) {
        let Some(mut snip) = self.snip.take() else {
            return;
        };
        // The number first: a copy made after it is another number.
        let mut number = sequence();
        snip.answerer.look((), (self.keys.copies)());
        if number == snip.before {
            self.snip = Some(snip);
            if !self.snip_is_wanted() {
                self.end_the_snip();
            }
            return;
        }
        // The program may still be writing it.
        let mut copying = Copying::new(snip.before, Instant::now());
        let taken = loop {
            let copied = copying.look(number, Instant::now());
            let over = copying.is_over(Instant::now());
            if copied != Copied::NotYet {
                // The person's own copy: left alone.
                if !snip.answerer.answers() {
                    break Ok(None);
                }
                match guard(|g| g.clipboard().picture(number)) {
                    Ok((None, _)) => break Ok(None),
                    Ok((taken, number)) => {
                        guard(|g| g.claim(number));
                        break Ok(taken);
                    }
                    // Whose it is cannot be known: it stays.
                    Err(Trouble::Held) if over => break Err(SnipError::Busy),
                    Err(_) if over => break Ok(None),
                    Err(_) => {}
                }
            }
            rest(LOOK);
            number = sequence();
            snip.answerer.look((), (self.keys.copies)());
        };
        self.answer_the_snip(&snip.answer, taken);
    }

    fn snip_is_wanted(&self) -> bool {
        let snip = self.snip.as_ref();
        snip.is_some_and(|snip| snip.call.is_wanted(SNIP_WAIT))
    }

    /// Something else comes first, or no one waits any more.
    fn end_the_snip(&mut self) {
        if let Some(snip) = self.snip.take() {
            (self.keys.unselect)();
            self.answer_the_snip(&snip.answer, Ok(None));
        }
    }

    fn answer_the_snip(&self, answer: &Sender<SnipAnswer>, taken: SnipAnswer) {
        guard(|g| g.release(Some(0), self.now()));
        self.put_back_in_time();
        let _ = answer.send(taken); // no one waits any more
    }

    fn selection(
        &mut self,
        call: &Call,
        place: Option<&Place>,
    ) -> Result<Option<Selection>, PasteError> {
        self.late = None;
        let copied = self.borrow_and_copy(call, place, Place::may_be_read);
        let back_in = match copied {
            // First: a text read by UI Automation may still be copied too.
            _ if self.late.is_some() => LATE_COPY_MS,
            Ok(Some(_)) => GOES_ON_MS,
            _ => 0,
        };
        guard(|g| g.release(Some(back_in), self.now()));
        self.put_back_in_time();
        copied
    }

    /// `only`: nothing is pressed anywhere else, as `is_there` tells.
    fn borrow_and_copy(
        &mut self,
        call: &Call,
        only: Option<&Place>,
        is_there: fn(&Place) -> bool,
    ) -> Result<Option<Selection>, PasteError> {
        guard(Guard::hold)?;
        let by = (call.at + PRESSED_BY).min(Instant::now() + LET_GO);
        (self.keys.let_go)(by);
        // Something the person has copied meanwhile is what goes back: held anew, until what is
        // there is what is kept.
        let mut tries = 0..PASTES;
        let (place, front, holds, before) = loop {
            tries.next().ok_or(PasteError::Busy)?;
            guard(Guard::hold)?;
            // These may take a while, so first.
            let place = match only {
                Some(only) if !is_there(only) => return Err(PasteError::Moved),
                Some(only) => Some(only.clone()),
                None => (self.keys.place)(),
            };
            let (front, holds) = ((self.keys.front)(), (self.keys.copies)());
            if let Some(before) = guard(|g| g.replaceable()) {
                break (place, front, holds, before);
            }
        };
        if !call.is_wanted(PRESSED_BY) {
            return Err(PasteError::Busy);
        }
        let mut answerer = Answerer::new(front, holds);
        let pressed = Instant::now();
        let mut copying = Copying::new(before, pressed);
        (self.keys.press)(Shortcut::Copy)?;
        let mut asked = None;
        loop {
            rest(LOOK);
            // The number first: a copy made after it is another number, looked at anew.
            let sequence = sequence();
            let copied = copying.look(sequence, Instant::now());
            answerer.look((self.keys.front)(), (self.keys.copies)());
            // The person's own copy: left alone, and what was there before it is not needed.
            if answerer.is_left() && only.is_some() {
                return Err(PasteError::Moved);
            }
            if answerer.is_left() || copying.has_begun() && !answerer.answers() {
                return Ok(None);
            }
            if copied == Copied::Yes {
                let over = copying.is_over(Instant::now());
                match guard(|g| g.clipboard().text(sequence)) {
                    Ok((text, sequence)) => {
                        guard(|g| g.claim(sequence));
                        return Ok(text.map(|text| Selection { text, place }));
                    }
                    // Clipboard programs look at a new copy too, and hold it for a moment.
                    Err(Trouble::Held) if over => {
                        guard(|g| g.claim(sequence));
                        return Err(PasteError::Busy);
                    }
                    Err(_) if over => return Ok(None),
                    Err(_) => continue,
                }
            }
            if asked.is_none() && !copying.has_begun() && pressed.elapsed() >= ASK_FIELD {
                asked = place.clone().map(ask_selection);
            }
            let told = asked.as_ref().and_then(|told| told.try_recv().ok());
            let told = match told {
                Some(Err(e)) if only.is_some() => return Err(e),
                Some(Ok(text)) => text.filter(|_| !copying.has_begun()),
                _ => None,
            };
            if told.is_some() || copied == Copied::Never {
                let until = Instant::now() + Duration::from_millis(LATE_COPY_MS);
                self.late = Some(Late {
                    sequence,
                    until,
                    answerer,
                });
                return Ok(told.map(|text| Selection { text, place }));
            }
        }
    }

    fn replace(
        &mut self,
        text: &str,
        was: &Selection,
        call: &Call,
    ) -> Result<Replaced, PasteError> {
        let place = was.place.as_ref().ok_or(PasteError::Moved)?;
        match self.paste(text, call, Some(place), Some(&was.text)) {
            Ok(Landed::Read) => {}
            Ok(Landed::NotRead) => return Ok(Replaced::NotRead),
            // There was no time to look.
            Err(PasteError::Busy) if !call.is_wanted(PRESSED_BY) => return Err(PasteError::Moved),
            Err(e) => return Err(e),
        }
        let Some(steps) = arrows(text) else {
            return Ok(Replaced::NotSelected);
        };
        rest(BEFORE_ARROWS);
        // The text is there by now: what stops the arrows is no error.
        let selected = (self.keys.let_go)(Instant::now() + LET_GO)
            && place.is_there()
            && call.is_wanted(ANSWERED_BY)
            && (self.keys.press)(Shortcut::SelectBack(steps)).is_ok();
        Ok(if selected {
            Replaced::Selected
        } else {
            Replaced::NotSelected
        })
    }

    /// Copies what is selected in `place` once more: whether it is still `was`.
    fn look_at_the_selection(
        &mut self,
        was: &str,
        place: Option<&Place>,
        call: &Call,
    ) -> Result<(), PasteError> {
        let selected = self.borrow_and_copy(call, place, Place::is_there)?;
        if selected.is_none_or(|selected| selected.text != was) {
            return Err(PasteError::Moved);
        }
        // One told by UI Automation may still be copied: what comes next is not to be taken for it.
        self.late = None;
        Ok(())
    }

    fn copy(&mut self, text: &str, call: &Call) -> Result<(), PasteError> {
        self.late = None;
        // The program that has just read a pasted text finishes its paste first.
        if let Some(due) = self.due() {
            let most = Duration::from_millis(AFTER_READ_MS);
            rest(due.saturating_duration_since(Instant::now()).min(most));
        }
        Ok(guard(|g| g.copy(text, || call.is_wanted(COPIED_BY)))?)
    }

    /// Only in `place`, and only over the text `was`, if they are given.
    fn paste(
        &mut self,
        text: &str,
        call: &Call,
        place: Option<&Place>,
        was: Option<&str>,
    ) -> Result<Landed, PasteError> {
        self.late = None;
        match self.borrow_and_press(text, call, place, was) {
            Ok(()) => Ok(self.wait_for_the_read()),
            Err(e) => {
                // Kept for later when it cannot go back now, or a copy may still come over it.
                let back_in = if self.late.is_some() { LATE_COPY_MS } else { 0 };
                guard(|g| g.release(Some(back_in), self.now()));
                self.put_back_in_time();
                Err(e)
            }
        }
    }

    fn borrow_and_press(
        &mut self,
        text: &str,
        call: &Call,
        place: Option<&Place>,
        was: Option<&str>,
    ) -> Result<(), PasteError> {
        let by = call.at + PRESSED_BY;
        let in_time = || {
            if call.is_wanted(PRESSED_BY) {
                Ok(())
            } else {
                Err(PasteError::Busy)
            }
        };
        let tries = if was.is_some() { LOOKS } else { PASTES };
        for _ in 0..tries {
            guard(Guard::hold)?;
            in_time()?;
            if let Some(was) = was {
                self.look_at_the_selection(was, place, call)?;
            }
            let looked = (self.keys.now)();
            MISSED.take();
            let written = guard(|g| {
                if was.is_some() {
                    g.write_over_the_same(text, true)
                } else {
                    g.write(text, true)
                }
            });
            // The person did something: what is selected may be another thing by now.
            if was.is_some() && written == Err(Trouble::Changed) {
                continue;
            }
            written?;
            in_time()?;
            // Right before the press: a key that went down while the clipboard was being read
            // counts too. One held longer does not stop the paste, or the phrase would not be
            // typed.
            (self.keys.let_go)(by.min(Instant::now() + LET_GO));
            in_time()?;
            // After all the waiting. It may take a while itself.
            if place.is_some_and(|place| !place.is_there()) {
                return Err(PasteError::Moved);
            }
            in_time()?;
            // Else the program in front would get what the person has just copied. A copy made
            // between this look and the press cannot be seen.
            let is_ours = guard(|g| g.is_ours());
            // After all that is asked: any of it may take long.
            if was.is_some() && (self.keys.now)() - looked > SHORT {
                continue;
            }
            if is_ours {
                (self.keys.press)(Shortcut::Paste)?;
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
        Err(if was.is_some() {
            PasteError::Moved
        } else {
            PasteError::Busy
        })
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

fn sequence() -> i64 {
    guard(|g| g.clipboard().sequence())
}

fn front() -> isize {
    // SAFETY: only asks the system.
    unsafe { GetForegroundWindow() }.0 as isize
}

fn place() -> Option<Place> {
    InFront::first().map(Place::Window)
}

fn let_go(by: Instant) -> bool {
    let held = || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].map(|vk| pressed(vk.0));
    while held().contains(&true) && Instant::now() < by {
        rest(Duration::from_millis(15));
    }
    !held().contains(&true)
}

/// Windows does not say when it keeps the keys from a program run as administrator: the text is
/// then not read.
fn press(shortcut: Shortcut) -> Result<(), PasteError> {
    let keys = keys_of(shortcut);
    if send(&keys) {
        return Ok(());
    }
    let error = windows::core::Error::from_thread();
    // Some of them may have gone: none stays down.
    send(&[VK_CONTROL, VK_SHIFT].map(|vk| half(vk.0, false, marks::PASTE)));
    Err(system(&error))
}

fn keys_of(shortcut: Shortcut) -> Vec<INPUT> {
    let mark = marks::PASTE;
    let with = |held: VIRTUAL_KEY, taps: Vec<INPUT>| {
        let (down, up) = (half(held.0, true, mark), half(held.0, false, mark));
        [vec![down], taps, vec![up]].concat()
    };
    match shortcut {
        Shortcut::Copy => with(VK_CONTROL, tap(C, mark).into()),
        Shortcut::Paste => with(VK_CONTROL, tap(V, mark).into()),
        Shortcut::SelectBack(steps) => {
            let taps = |vk: VIRTUAL_KEY| tap(vk.0, mark).repeat(steps);
            [taps(VK_LEFT), with(VK_SHIFT, taps(VK_RIGHT))].concat()
        }
    }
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

pub fn process_of(window: HWND) -> Option<u32> {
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
    /// The format of whole PNG files.
    png: u32,
    most_bytes: usize,
    promised: Option<Vec<u8>>,
    /// The number of Tyts's latest change.
    wrote: Option<i64>,
}

impl Board {
    fn new(window: HWND) -> windows::core::Result<Board> {
        let [a, b, c] = MARKS.map(format_named);
        let marks = [a?, b?, c?];
        Ok(Board {
            window,
            began: Instant::now(),
            marks,
            png: format_named(w!("PNG"))?,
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

    /// The text of the change `of` alone; None when there is nothing in it. And the clipboard's
    /// number after: a text that was only promised makes another one as it is handed over. The
    /// clipboard is open meanwhile, so nobody else can have changed it.
    fn text(&self, of: i64) -> Result<(Option<String>, i64), Trouble> {
        let _open = Open::new(self.window).ok_or(Trouble::Held)?;
        if self.sequence() != of {
            return Err(Trouble::Changed);
        }
        Ok((self.text_in_open(), self.sequence()))
    }

    /// The same for a picture.
    fn picture(&self, of: i64) -> Result<(Option<Taken>, i64), Trouble> {
        let _open = Open::new(self.window).ok_or(Trouble::Held)?;
        if self.sequence() != of {
            return Err(Trouble::Changed);
        }
        let png = data_in_open(self.png, self.most_bytes);
        let taken = match png.filter(|png| size_of_png(png).is_some()) {
            Some(png) => Some(Taken::Png(png)),
            // Windows makes it of any other picture.
            None => data_in_open(DIB, self.most_bytes)
                .and_then(|dib| bmp_of(&dib))
                .map(Taken::Bmp),
        };
        Ok((taken, self.sequence()))
    }

    fn text_in_open(&self) -> Option<String> {
        let data = data_in_open(TEXT, usize::MAX)?;
        let units = data.as_chunks().0.iter();
        let units: Vec<_> = units.map(|&two| u16::from_le_bytes(two)).collect();
        let len = units.iter().position(|&unit| unit == 0);
        let text = String::from_utf16_lossy(&units[..len.unwrap_or(units.len())]);
        Some(text).filter(|text| !text.is_empty())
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

fn format_named(name: PCWSTR) -> windows::core::Result<u32> {
    // SAFETY: a constant string.
    match unsafe { RegisterClipboardFormatW(name) } {
        0 => Err(windows::core::Error::from_thread()),
        format => Ok(format),
    }
}

/// What the open clipboard has in a format of plain memory. None when there is nothing, or more
/// than `most`.
fn data_in_open(format: u32, most: usize) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open, and stays so while the memory is read: it is the clipboard's,
    // of this size, and locked while it is copied.
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(memory);
        if size == 0 || size > most {
            return None;
        }
        let at = GlobalLock(memory).cast::<u8>();
        if at.is_null() {
            return None;
        }
        let data = std::slice::from_raw_parts(at, size).to_vec();
        let _ = GlobalUnlock(memory); // says "not locked any more" as an error
        Some(data)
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
        #[cfg(test)]
        tests::while_counting();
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
            if is_memory(format)
                && let Some(data) = data_in_open(format, self.most_bytes)
            {
                kept.push((format, data));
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
    use windows::Win32::System::Ole::{CF_BITMAP, CF_HDROP};
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextW, SendMessageW, SetWindowTextW};

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

    use crate::snip::tests::two_pixels;

    use super::super::testing::{Front, pump, real_windows};
    use super::*;

    const EM_GETSEL: u32 = 0xb0;
    const EM_SETSEL: u32 = 0xb1;
    const EM_SETPASSWORDCHAR: u32 = 0xcc;

    #[test]
    fn handles_and_private_formats_are_no_memory() {
        for format in [2, 3, 9, 14, 0x80, 0x82, 0x8e, 0x200, 0x2ff, 0x300, 0x3ff] {
            assert!(!is_memory(format), "{format:x}");
        }
        for format in [1, 7, 8, 13, 15, 16, 17, 0xc000, 0xffff] {
            assert!(is_memory(format), "{format:x}");
        }
    }

    fn keys(shortcut: Shortcut) -> Vec<(u16, bool, bool)> {
        let read = |key: INPUT| {
            // SAFETY: made as keys by `input`.
            let key = unsafe { key.Anonymous.ki };
            assert_eq!(key.dwExtraInfo, marks::PASTE as usize);
            let has = |flag| key.dwFlags & flag == flag;
            let extended = has(KEYEVENTF_EXTENDEDKEY);
            (key.wVk.0, !has(KEYEVENTF_KEYUP), extended)
        };
        keys_of(shortcut).into_iter().map(read).collect()
    }

    #[test]
    fn the_shortcuts_are_pressed_with_the_mark_of_tyts() {
        for (shortcut, key) in [(Shortcut::Paste, V), (Shortcut::Copy, C)] {
            let (down, up) = ((key, true, false), (key, false, false));
            let expected = [(0x11, true, false), down, up, (0x11, false, false)];
            assert_eq!(keys(shortcut), expected);
        }
    }

    /// Not extended, an arrow is the number pad's: Windows lets Shift go around it.
    #[test]
    fn a_text_is_selected_again_from_its_start_to_its_end() {
        let (left, right) = (
            [(0x25, true, true), (0x25, false, true)],
            [(0x27, true, true), (0x27, false, true)],
        );
        let mut expected = [left, left].concat();
        expected.push((0x10, true, false));
        expected.extend([right, right].concat());
        expected.push((0x10, false, false));
        assert_eq!(keys(Shortcut::SelectBack(2)), expected);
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

        /// Waits for it, marks and all. How long that takes is not told: the computer may be busy.
        fn gets_back(&mut self, before: &Formats) {
            let by = Instant::now() + Duration::from_secs(20);
            loop {
                let (marks, has): (Formats, Formats) = self
                    .has()
                    .into_iter()
                    .partition(|(format, _)| self.board.marks.contains(format));
                if marks.len() == self.board.marks.len() && has == *before {
                    return;
                }
                assert!(Instant::now() < by, "the clipboard has not gone back");
                pump(Duration::from_millis(50), || false);
            }
        }

        fn field(&self) -> String {
            let mut text = [0; 64];
            // SAFETY: a window of ours, on this thread.
            let len = unsafe { GetWindowTextW(self.front.window, &mut text) };
            String::from_utf16_lossy(&text[..len as usize])
        }

        fn pastes(&self, pasting: &Pasting) -> Result<Landed, PasteError> {
            self.lives_while(|| pasting.paste("проба"))
        }

        /// This thread's windows live meanwhile.
        fn lives_while<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T {
            assert!(self.front.is_in_front(), "the test's window lost its place");
            thread::scope(|scope| {
                let work = scope.spawn(work);
                pump(Duration::from_secs(12), || work.is_finished());
                work.join().unwrap()
            })
        }

        fn selects(&self, pasting: &Pasting) -> Selection {
            self.lives_while(|| pasting.selected()).unwrap().unwrap()
        }

        /// The field's text, and what is selected in it, in units.
        fn writes_and_selects(&self, text: &str, from: usize, to: usize) {
            let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
            // SAFETY: a window of ours, on this thread; the text outlives the call.
            unsafe {
                SetWindowTextW(self.front.window, PCWSTR(text.as_ptr())).unwrap();
                SendMessageW(
                    self.front.window,
                    EM_SETSEL,
                    Some(WPARAM(from)),
                    Some(LPARAM(to as isize)),
                );
            }
        }

        fn selected(&self) -> (u32, u32) {
            // SAFETY: a window of ours, on this thread; the answer is a number.
            let both = unsafe { SendMessageW(self.front.window, EM_GETSEL, None, None) }.0 as u32;
            (both & 0xffff, both >> 16)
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
        put_elsewhere(TEXT, utf16(text));
    }

    fn put_elsewhere(format: u32, data: Vec<u8>) {
        let copying = thread::spawn(move || {
            let window = Window::new().unwrap();
            let mut board = Board::new(window.0).unwrap();
            patiently(|| {
                let over = board.sequence();
                board
                    .replace(&[(format, &data)], None, Marks::Without, over)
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

    impl Pasting {
        fn selection(&self) -> Result<Option<String>, PasteError> {
            Ok(self.selected()?.map(|selected| selected.text))
        }
    }

    /// With something that happens while the modifiers are waited for.
    fn with_let_go(let_go: impl Fn() + Send + 'static) -> Pasting {
        Pasting::with(|| Keys {
            let_go: Box::new(move |_| {
                let_go();
                true
            }),
            press: Box::new(press),
            now: Box::new(Instant::now),
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(|| false),
            select: Box::new(|| Ok(())),
            unselect: Box::new(|| {}),
        })
        .unwrap()
    }

    #[test]
    fn a_selection_is_replaced_and_selected_again() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("a ghbdtn b", 2, 8);
        let pasting = Pasting::start().unwrap();
        for (had, new) in [("ghbdtn", "привет"), ("привет", "ghbdtn")] {
            let was = person.selects(&pasting);
            assert_eq!(was.text(), had);
            let again = person.lives_while(|| pasting.replace(new, &was));
            assert_eq!(again, Ok(Replaced::Selected));
            pump(Duration::from_millis(100), || false);
            assert_eq!(person.field(), format!("a {new} b"));
            assert_eq!(person.selected(), (2, 8));
        }
        person.gets_back(&before);
    }

    #[test]
    fn a_selection_alone_is_read_and_the_clipboard_goes_back() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        let pasting = Pasting::start().unwrap();
        let selection = person.lives_while(|| pasting.selection());
        assert_eq!(selection, Ok(Some("one".into())));
        person.gets_back(&before);
        assert_eq!(person.selected(), (0, 3));
    }

    #[test]
    fn with_nothing_selected_there_is_no_text() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 3, 3);
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
        assert_eq!(person.has(), before);
    }

    #[test]
    fn only_what_was_selected_is_replaced_and_with_another_paster_too() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        let mut pasting = Pasting::start().unwrap();
        let first = person.selects(&pasting);
        person.writes_and_selects("one two", 4, 7);
        assert_eq!(person.selects(&pasting).text(), "two");
        for (from, to) in [(4, 7), (0, 7), (3, 3)] {
            person.writes_and_selects("one two", from, to);
            let replaced = person.lives_while(|| pasting.replace("x", &first));
            assert_eq!(replaced, Err(PasteError::Moved), "{from} to {to}");
            assert_eq!(person.field(), "one two");
            person.gets_back(&before);
        }
        person.writes_and_selects("one two", 0, 3);
        pasting = Pasting::start().unwrap();
        let replaced = person.lives_while(|| pasting.replace("x", &first));
        assert_eq!(replaced, Ok(Replaced::Selected));
        pump(Duration::from_millis(100), || false);
        assert_eq!(person.field(), "x two");
        person.gets_back(&before);
    }

    #[test]
    fn a_selection_is_not_replaced_in_another_window() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        let pasting = Pasting::start().unwrap();
        let was = person.selects(&pasting);
        let other = Front::of(w!("EDIT"));
        let replaced = thread::scope(|scope| {
            let work = scope.spawn(|| pasting.replace("x", &was));
            pump(Duration::from_secs(12), || work.is_finished());
            work.join().unwrap()
        });
        assert_eq!(replaced, Err(PasteError::Moved));
        drop(other);
        assert_eq!(person.field(), "one two");
        person.gets_back(&before);
    }

    /// What happens as the modifier keys are waited for: before Ctrl+C, before Ctrl+V, and so on.
    fn with_waits(waits: Vec<Box<dyn FnOnce() + Send>>) -> Pasting {
        let waits = Mutex::new(waits.into_iter());
        with_let_go(move || {
            let wait = waits.lock().unwrap().next();
            if let Some(wait) = wait {
                wait();
            }
        })
    }

    #[test]
    fn a_selection_looked_at_too_long_ago_is_looked_at_again() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        let was = person.selects(&with_let_go(|| {}));
        let window = person.front.window.0 as isize;
        let began = Instant::now();
        let late = Arc::new(AtomicBool::new(false));
        let clock = Arc::clone(&late);
        let mut waits = 0;
        let pasting = Pasting::with(move || Keys {
            let_go: Box::new(move |_| {
                waits += 1;
                // Right before Ctrl+V.
                if waits == 2 {
                    late.store(true, Relaxed);
                    // SAFETY: passes numbers to a window of the test's thread, which looks at its
                    // messages.
                    unsafe {
                        let (from, to) = (Some(WPARAM(4)), Some(LPARAM(7)));
                        SendMessageW(HWND(window as _), EM_SETSEL, from, to);
                    }
                }
                true
            }),
            press: Box::new(press),
            now: Box::new(move || {
                began
                    + if clock.load(Relaxed) {
                        SHORT * 2
                    } else {
                        SHORT / 2
                    }
            }),
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(|| false),
            select: Box::new(|| Ok(())),
            unselect: Box::new(|| {}),
        })
        .unwrap();
        let replaced = person.lives_while(|| pasting.replace("x", &was));
        assert_eq!(replaced, Err(PasteError::Moved));
        assert_eq!(person.field(), "one two");
        person.gets_back(&before);
    }

    thread_local! {
        /// On the worker's thread.
        static WHILE_COUNTING: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    }

    /// As a board looks at the number of the latest change.
    pub fn while_counting() {
        WHILE_COUNTING.with_borrow(|act| {
            if let Some(act) = act {
                act();
            }
        });
    }

    /// The last thing that is asked before the press.
    #[test]
    fn a_system_that_always_tells_of_the_clipboard_late_is_left_alone() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        let began = Instant::now();
        let time = Arc::new(Mutex::new(Duration::ZERO));
        let window_told = Arc::new(AtomicBool::new(false));
        let pressed = Arc::new(Mutex::new(vec![]));
        let (clock, told, keys) = (time.clone(), window_told.clone(), pressed.clone());
        let pasting = Pasting::with(move || {
            let (its_time, its_told) = (clock.clone(), told.clone());
            WHILE_COUNTING.set(Some(Box::new(move || {
                if its_told.swap(false, Relaxed) {
                    *its_time.lock().unwrap() += SHORT * 2;
                }
            })));
            Keys {
                let_go: Box::new(|_| true),
                press: Box::new(move |shortcut| {
                    keys.lock().unwrap().push(shortcut);
                    press(shortcut)
                }),
                now: Box::new(move || began + *clock.lock().unwrap()),
                front: Box::new(front),
                place: Box::new(move || {
                    let told = told.clone();
                    Some(Place::Made(Arc::new(move || {
                        told.store(true, Relaxed);
                        true
                    })))
                }),
                copies: Box::new(|| false),
                select: Box::new(|| Ok(())),
                unselect: Box::new(|| {}),
            }
        })
        .unwrap();
        let was = person.selects(&pasting);
        let replaced = person.lives_while(|| pasting.replace("x", &was));
        assert_eq!(replaced, Err(PasteError::Moved));
        assert_eq!(
            *pressed.lock().unwrap(),
            [Shortcut::Copy; 1 + LOOKS as usize]
        );
        assert_eq!(person.field(), "one two");
        person.gets_back(&before);
    }

    #[test]
    fn a_dictated_text_is_pasted_however_slow_the_computer_is() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let mut time = Instant::now();
        let pasting = Pasting::with(move || Keys {
            let_go: Box::new(|_| true),
            press: Box::new(press),
            now: Box::new(move || {
                time += SHORT * 20;
                time
            }),
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(|| false),
            select: Box::new(|| Ok(())),
            unselect: Box::new(|| {}),
        })
        .unwrap();
        let pasted = person.lives_while(|| pasting.paste("проба"));
        assert_eq!(pasted, Ok(Landed::Read));
        assert_eq!(person.field(), "проба");
        person.gets_back(&before);
    }

    #[test]
    fn a_selection_is_read_only_in_its_window() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 0, 3);
        for is_there in [true, false] {
            let pressed = Arc::new(AtomicBool::new(false));
            let keys = Arc::clone(&pressed);
            let pasting = Pasting::with(move || Keys {
                let_go: Box::new(|_| true),
                press: Box::new(move |shortcut| {
                    keys.store(true, Relaxed);
                    press(shortcut)
                }),
                now: Box::new(Instant::now),
                front: Box::new(front),
                place: Box::new(place),
                copies: Box::new(|| false),
                select: Box::new(|| Ok(())),
                unselect: Box::new(|| {}),
            })
            .unwrap();
            let place = Place::Made(Arc::new(move || is_there));
            let read = person.lives_while(|| pasting.selected_in(place));
            assert_eq!(pressed.load(Relaxed), is_there);
            if is_there {
                assert_eq!(read.unwrap().unwrap().text(), "one");
            } else {
                assert_eq!(read.err(), Some(PasteError::Moved));
            }
            person.gets_back(&before);
        }
    }

    #[test]
    fn a_selection_is_looked_at_anew_on_every_try() {
        let mut person = Person::in_a_field();
        person.writes_and_selects("one two", 0, 3);
        let window = person.front.window.0 as isize;
        let selects_another = move || {
            // SAFETY: passes numbers to a window of the test's thread, which looks at its messages.
            unsafe {
                let (from, to) = (Some(WPARAM(4)), Some(LPARAM(7)));
                SendMessageW(HWND(window as _), EM_SETSEL, from, to);
            }
        };
        let was = person.selects(&with_let_go(|| {}));
        // The person copies something right before Ctrl+V, and it is tried again.
        let pasting = with_waits(vec![
            Box::new(|| {}),
            Box::new(|| copy_elsewhere("theirs")),
            Box::new(selects_another),
        ]);
        let replaced = person.lives_while(|| pasting.replace("x", &was));
        assert_eq!(replaced, Err(PasteError::Moved));
        settle();
        assert_eq!(person.field(), "one two");
        assert_eq!(text_of(&person.has()).as_deref(), Some("theirs"));
    }

    #[test]
    fn a_copy_that_comes_late_is_taken_back() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let pasting = Pasting::start().unwrap();
        assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
        copy_elsewhere("late");
        person.gets_back(&before);
    }

    /// What the person does while a selection is waited for: whether the test's window is in front,
    /// and whether they hold Ctrl.
    #[derive(Default)]
    struct Does {
        elsewhere: AtomicBool,
        holds: AtomicBool,
        /// Each after so many more looks of the worker, on its thread: a busy computer looks
        /// seldom, and in time alone an act could pass unseen. That look still tells of what was
        /// before.
        acts: Mutex<Vec<(u32, Act)>>,
    }

    type Act = Box<dyn FnOnce(&Does) + Send>;

    impl Does {
        fn after(&self, looks: u32, act: impl FnOnce(&Does) + Send + 'static) {
            self.acts.lock().unwrap().push((looks, Box::new(act)));
        }

        fn look(&self) {
            let due: Vec<_> = {
                let mut acts = self.acts.lock().unwrap();
                let (due, left) = std::mem::take(&mut *acts)
                    .into_iter()
                    .partition(|(looks, _)| *looks == 0);
                *acts = left;
                for (looks, _) in &mut *acts {
                    *looks -= 1;
                }
                due
            };
            for (_, act) in due {
                act(self);
            }
        }

        /// Waits until all is done, while this thread's windows live.
        fn acts(&self) {
            let done = || self.acts.lock().unwrap().is_empty();
            pump(Duration::from_secs(20), done);
            assert!(done(), "the worker does not look");
        }
    }

    /// Ctrl+C is pressed for nobody: what comes is only the person's copy.
    fn with_a_person(does: &Arc<Does>) -> Pasting {
        let (its, holds) = (does.clone(), does.clone());
        Pasting::with(|| Keys {
            let_go: Box::new(|_| true),
            press: Box::new(|_| Ok(())),
            now: Box::new(Instant::now),
            front: Box::new(move || {
                let elsewhere = its.elsewhere.load(Relaxed);
                its.look();
                if elsewhere { -1 } else { front() }
            }),
            place: Box::new(place),
            copies: Box::new(move || holds.holds.load(Relaxed)),
            select: Box::new(|| Ok(())),
            unselect: Box::new(|| {}),
        })
        .unwrap()
    }

    /// From before Ctrl+C.
    fn does(holds: bool) -> Arc<Does> {
        Arc::new(Does {
            holds: holds.into(),
            ..Does::default()
        })
    }

    /// What is on the clipboard is the person's: not given for the selection, and it stays.
    fn leaves_theirs(person: &mut Person, case: &str) {
        pump(Duration::from_millis(LATE_COPY_MS + 300), || false);
        let has = person.has();
        assert_eq!(text_of(&has).as_deref(), Some("theirs"), "{case}");
    }

    #[test]
    fn a_copy_of_the_persons_meanwhile_is_not_the_selection_and_stays() {
        let mut person = Person::in_a_field();
        type Set = fn(&Does);
        let elsewhere: Set = |does| does.elsewhere.store(true, Relaxed);
        let ctrl: Set = |does| does.holds.store(true, Relaxed);
        let no_ctrl: Set = |does| does.holds.store(false, Relaxed);
        let copy: Set = |_| copy_elsewhere("theirs");
        // Before the copy, and right after it. In the second the program puts the text there when
        // the keys are up already.
        for (case, acts) in [
            ("ctrl", &[(1, ctrl), (2, copy)][..]),
            ("tapped", &[(1, ctrl), (2, no_ctrl), (3, copy)]),
            ("ctrl after", &[(1, copy), (2, ctrl)]),
            ("elsewhere after", &[(1, copy), (2, elsewhere)]),
        ] {
            for late in [false, true] {
                person.copies(&[(TEXT, &utf16("mine"))]);
                let does = does(false);
                let pasting = with_a_person(&does);
                if late {
                    assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
                }
                for &(looks, act) in acts {
                    does.after(looks, act);
                }
                if !late {
                    assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
                }
                does.acts();
                leaves_theirs(&mut person, &format!("{case}, late: {late}"));
            }
        }
    }

    /// Whether they are back by then or not.
    #[test]
    fn a_copy_made_after_a_visit_to_another_window_is_the_persons() {
        let mut person = Person::in_a_field();
        for (back, late) in [(false, false), (false, true), (true, false), (true, true)] {
            person.copies(&[(TEXT, &utf16("mine"))]);
            let does = does(false);
            let pasting = with_a_person(&does);
            if late {
                assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
            }
            does.after(1, |does| does.elsewhere.store(true, Relaxed));
            if late {
                does.after(2, |_| {}); // the look that tells of it
                does.acts();
            } else {
                assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
            }
            does.elsewhere.store(!back, Relaxed);
            copy_elsewhere("theirs");
            leaves_theirs(&mut person, &format!("back: {back}, late: {late}"));
        }
    }

    /// Holds the clipboard open after it, as clipboard programs do, until told.
    fn copy_elsewhere_and_hold(text: &'static str, release: Receiver<()>) {
        let (ready, holds) = channel();
        thread::spawn(move || {
            let window = Window::new().unwrap();
            let mut board = Board::new(window.0).unwrap();
            let text = utf16(text);
            patiently(|| {
                let over = board.sequence();
                let formats = [(TEXT, &text[..])];
                board.replace(&formats, None, Marks::Without, over).ok()
            });
            let _open = patiently(|| Open::new(window.0));
            ready.send(()).unwrap();
            let _ = release.recv_timeout(Duration::from_secs(10)); // the test is over
        });
        while holds.try_recv() == Err(TryRecvError::Empty) {
            rest(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_copy_others_hold_is_waited_for() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let does = does(false);
        let pasting = with_a_person(&does);
        let (release, released) = channel();
        does.after(1, |_| copy_elsewhere_and_hold("text", released));
        does.after(10, move |_| release.send(()).unwrap());
        let selection = person.lives_while(|| pasting.selection());
        assert_eq!(selection, Ok(Some("text".into())));
        person.gets_back(&before);
    }

    #[test]
    fn who_goes_elsewhere_while_others_hold_the_clipboard_keeps_their_copy() {
        let mut person = Person::in_a_field();
        let does = does(false);
        let pasting = with_a_person(&does);
        let (release, released) = channel();
        does.after(1, |_| copy_elsewhere_and_hold("theirs", released));
        does.after(10, |does| does.elsewhere.store(true, Relaxed));
        assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
        release.send(()).unwrap();
        pump(Duration::from_millis(500), || false);
        assert_eq!(text_of(&person.has()).as_deref(), Some("theirs"));
    }

    #[test]
    fn a_change_that_was_not_looked_at_is_not_read() {
        let person = Person::in_a_field();
        let before = person.board.sequence();
        copy_elsewhere("theirs");
        let read = patiently(|| match person.board.text(before) {
            Err(Trouble::Held) => None,
            read => Some(read.is_err()),
        });
        assert!(read);
    }

    /// The reading makes another number of it.
    #[test]
    fn a_promised_selection_is_read_and_the_clipboard_goes_back() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let does = does(false);
        let pasting = with_a_person(&does);
        let (go, goes) = channel();
        does.after(1, move |_| go.send(()).unwrap());
        let (ends, ended) = channel::<()>();
        let program = thread::spawn(move || {
            goes.recv().unwrap();
            let window = Window::new().unwrap();
            let mut board = Board::new(window.0).unwrap();
            patiently(|| {
                let over = board.sequence();
                let promise = Some(utf16("promised"));
                board.replace(&[], promise, Marks::Without, over).ok()
            });
            GUARD.set(Some(Guard::new(board)));
            while ended.try_recv() == Err(TryRecvError::Empty) {
                rest(Duration::from_millis(10));
            }
            drop(window);
            GUARD.set(None);
        });
        let selection = person.lives_while(|| pasting.selection());
        assert_eq!(selection, Ok(Some("promised".into())));
        person.gets_back(&before);
        ends.send(()).unwrap();
        program.join().unwrap();
    }

    /// The key of the action may have Ctrl in it, and the person be slow to let it go.
    #[test]
    fn ctrl_held_since_before_the_press_is_no_copy_of_the_persons() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let does = does(true);
        let pasting = with_a_person(&does);
        does.after(1, |_| copy_elsewhere("text"));
        let selection = person.lives_while(|| pasting.selection());
        assert_eq!(selection, Ok(Some("text".into())));
        person.gets_back(&before);
    }

    /// A plain field answers UI Automation. Its Ctrl+C is not pressed here.
    #[test]
    fn a_field_that_does_not_answer_ctrl_c_is_asked_for_its_selection() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 4, 7);
        let start = || {
            Pasting::with(|| Keys {
                let_go: Box::new(let_go),
                press: Box::new(|_| Ok(())),
                now: Box::new(Instant::now),
                front: Box::new(front),
                place: Box::new(place),
                copies: Box::new(|| false),
                select: Box::new(|| Ok(())),
                unselect: Box::new(|| {}),
            })
            .unwrap()
        };
        // The first question also loads UI Automation: that may take longer than an answer may.
        let selection = (0..3)
            .map(|_| person.lives_while(|| start().selection()))
            .find(|s| *s != Ok(None));
        assert_eq!(selection, Some(Ok(Some("two".into()))));
        assert_eq!(person.has(), before);

        // SAFETY: a number for our own window.
        unsafe {
            let star = Some(WPARAM('*' as usize));
            SendMessageW(
                person.front.window,
                EM_SETPASSWORDCHAR,
                star,
                Some(LPARAM(0)),
            );
        }
        assert_eq!(person.lives_while(|| start().selection()), Ok(None));
    }

    /// The field is in the same window still, so only `place` can tell.
    #[test]
    fn a_field_is_not_asked_for_its_selection_once_the_person_has_left() {
        let mut person = Person::in_a_field();
        let before = person.has();
        person.writes_and_selects("one two", 4, 7);
        let there = Arc::new(AtomicBool::new(true));
        let place = {
            let there = Arc::clone(&there);
            move || Some(Place::Made(Arc::new(move || there.load(Relaxed))))
        };
        let (leaves, places) = (Arc::clone(&there), place.clone());
        let pasting = Pasting::with(move || Keys {
            let_go: Box::new(let_go),
            press: Box::new(move |_| {
                leaves.store(false, Relaxed);
                Ok(())
            }),
            now: Box::new(Instant::now),
            front: Box::new(front),
            place: Box::new(move || places.clone()()),
            copies: Box::new(|| false),
            select: Box::new(|| Ok(())),
            unselect: Box::new(|| {}),
        })
        .unwrap();
        let read = person.lives_while(|| pasting.selected_in(place().unwrap()));
        assert_eq!(read.err(), Some(PasteError::Moved));
        there.store(true, Relaxed);
        assert_eq!(person.lives_while(|| pasting.selection()), Ok(None));
        assert_eq!(person.has(), before);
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
            let found = formats.into_iter().find(|(f, _)| *f == DIB);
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
    fn a_text_for_a_window_goes_only_there() {
        for stays in [true, false] {
            let mut person = Person::in_a_field();
            let before = person.has();
            let left = Arc::new(AtomicBool::new(false));
            let leaves = Arc::clone(&left);
            let pasting = with_let_go(move || leaves.store(!stays, Relaxed));
            let place = Place::Made(Arc::new(move || !left.load(Relaxed)));
            let landed = person.lives_while(|| pasting.paste_into("проба", place));
            let (told, field) = if stays {
                (Ok(Landed::Read), "проба")
            } else {
                (Err(PasteError::Moved), "")
            };
            assert_eq!(landed, told);
            settle();
            assert_eq!(person.field(), field);
            person.gets_back(&before);
        }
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

    /// Windows' selection, and the person.
    #[derive(Default)]
    struct Screen {
        selects: AtomicBool,
        /// How many times it was shown.
        shown: AtomicU32,
        does: Does,
    }

    impl Screen {
        fn waits_for_the_selection(&self, number: u32) {
            let by = Instant::now() + Duration::from_secs(20);
            while self.shown.load(Relaxed) < number {
                assert!(Instant::now() < by, "the selection was not shown");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// The selection is only told of, and the keys are real, but none goes to it. The person acts
    /// by the looks at Ctrl, the first of which is before the selection.
    fn with_a_screen() -> (Arc<Screen>, Arc<Pasting>) {
        let screen = Arc::new(Screen::default());
        let [shown, closed, seen, held] = [(); 4].map(|()| screen.clone());
        let pasting = Pasting::with(move || Keys {
            let_go: Box::new(let_go),
            press: Box::new(move |shortcut| {
                assert!(!seen.selects.load(Relaxed), "the selection takes the keys");
                press(shortcut)
            }),
            now: Box::new(Instant::now),
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(move || {
                let holds = held.does.holds.load(Relaxed);
                held.does.look();
                holds
            }),
            select: Box::new(move || {
                shown.selects.store(true, Relaxed);
                shown.shown.fetch_add(1, Relaxed);
                Ok(())
            }),
            unselect: Box::new(move || closed.selects.store(false, Relaxed)),
        });
        (screen, Arc::new(pasting.unwrap()))
    }

    /// None: cancelled.
    fn picture(snip: Result<Snip, SnipError>) -> Option<Vec<u8>> {
        match snip.unwrap() {
            Snip::Picture(png) => Some(png),
            Snip::Cancelled => None,
        }
    }

    #[test]
    fn a_piece_of_the_screen_is_taken_and_the_clipboard_goes_back() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        let png = Taken::Bmp(bmp_of(&two_pixels()).unwrap()).into_png();
        let (png, format) = (png.unwrap(), person.board.png);
        for (format, data) in [(format, png.clone()), (DIB, two_pixels())] {
            screen.does.after(3, move |_| put_elsewhere(format, data));
            let taken = person.lives_while(|| picture(pasting.snip())).unwrap();
            assert_eq!(size_of_png(&taken), Some((2, 1)));
            assert!(format == DIB || taken.starts_with(&png));
            person.gets_back(&before);
        }
    }

    /// The last one is a picture they copy with Ctrl+C.
    #[test]
    fn a_copy_of_the_persons_ends_the_selection_and_stays() {
        let mut person = Person::in_a_field();
        let (screen, pasting) = with_a_screen();
        screen.does.after(1, |_| copy_elsewhere("theirs"));
        assert!(person.lives_while(|| picture(pasting.snip())).is_none());
        settle();
        assert_eq!(text_of(&person.has()).as_deref(), Some("theirs"));

        let does = &screen.does;
        does.after(2, |does| does.holds.store(true, Relaxed));
        does.after(4, |does| does.holds.store(false, Relaxed));
        does.after(5, |_| put_elsewhere(DIB, two_pixels()));
        assert!(person.lives_while(|| picture(pasting.snip())).is_none());
        settle();
        assert!(person.has().contains(&(DIB, two_pixels())));
    }

    #[test]
    fn a_text_dictated_during_a_selection_ends_it_and_lands() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        let selecting = pasting.clone();
        let snip = thread::spawn(move || picture(selecting.snip()).is_none());
        screen.waits_for_the_selection(1);
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        assert!(snip.join().unwrap());
        person.gets_back(&before);
        assert_eq!(person.field(), "проба");
    }

    #[test]
    fn a_new_selection_comes_in_place_of_the_old_one() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        let selecting = pasting.clone();
        let first = thread::spawn(move || picture(selecting.snip()).is_none());
        screen.waits_for_the_selection(1);
        thread::spawn(move || {
            screen.waits_for_the_selection(2);
            put_elsewhere(DIB, two_pixels());
        });
        assert!(person.lives_while(|| picture(pasting.snip())).is_some());
        assert!(first.join().unwrap());
        person.gets_back(&before);
    }

    /// The one who selects holds the `Pasting`: it is dropped after that.
    #[test]
    fn quitting_ends_a_selection() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        let selecting = pasting.clone();
        let snip = thread::spawn(move || picture(selecting.snip()).is_none());
        screen.waits_for_the_selection(1);
        let began = Instant::now();
        pasting.cancel_snip();
        assert!(snip.join().unwrap());
        drop(pasting);
        assert!(began.elapsed() < LAST_WAIT);
        assert!(!screen.selects.load(Relaxed));
        assert_eq!(person.has(), before);
    }

    #[test]
    fn a_selection_no_one_ends_is_closed_in_time() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        let (answer, answered) = channel();
        let mut call = Call::now();
        call.at -= SNIP_WAIT - Duration::from_millis(400);
        let snip = Event::Snip { call, answer };
        pasting.tell_of_snip.send(snip).unwrap();
        wake(pasting.window).unwrap();
        screen.waits_for_the_selection(1);
        let told = answered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(told, Ok(None)));
        assert!(!screen.selects.load(Relaxed));
        assert_eq!(person.has(), before);
    }

    #[test]
    fn a_selection_that_is_not_shown_is_an_error() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let pasting = Pasting::with(|| Keys {
            let_go: Box::new(let_go),
            press: Box::new(press),
            now: Box::new(Instant::now),
            front: Box::new(front),
            place: Box::new(place),
            copies: Box::new(|| false),
            select: Box::new(|| Err(SnipError::System(2))),
            unselect: Box::new(|| {}),
        });
        let told = pasting.unwrap().snip().err();
        assert_eq!(told, Some(SnipError::System(2)));
        assert_eq!(person.has(), before);
    }

    #[test]
    fn what_a_paste_borrowed_goes_back_before_the_selection() {
        let mut person = Person::in_a_field();
        let before = person.has();
        let (screen, pasting) = with_a_screen();
        assert_eq!(person.pastes(&pasting), Ok(Landed::Read));
        let selecting = pasting.clone();
        let snip = thread::spawn(move || picture(selecting.snip()).is_none());
        screen.waits_for_the_selection(1);
        assert_eq!(person.has_back(), before);
        assert_eq!(person.field(), "проба");
        pasting.cancel_snip();
        assert!(snip.join().unwrap());
    }
}
