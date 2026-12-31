//! ⌘V with a text that is only promised to the pasteboard: the system asks for it when a program
//! reads it, and that tells Tyts that the paste has landed.
//!
//! The system asks on the main thread, whatever thread promised. Refusing the reader is no use:
//! the next one is then told that there is nothing. And a Mac does not say who reads.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardAccessBehavior, NSPasteboardContentsOptions, NSPasteboardItem,
    NSPasteboardItemDataProvider, NSPasteboardType, NSPasteboardTypeString,
};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGError, CGEvent, CGEventField, CGEventFlags, CGEventSource,
    CGEventSourceStateID, CGEventTapLocation, CGGetActiveDisplayList,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber,
    kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSData, NSString};

use super::access::access;
use super::snip::Snips;
use crate::clipguard::{
    AFTER_READ_MS, Clipboard, Guard, Marks, To, Took, Trouble, any_data, can_go_back, written,
};
use crate::paste::{
    ANSWERED_BY, Answerer, BEFORE_ARROWS, COPIED_BY, Call, Copied, Copying, GOES_ON_MS, LAST_WAIT,
    LATE_COPY_MS, LET_GO, LOOK, LOOKS, Late, PASTES, PRESSED_BY, Place, SHORT, Shortcut, arrows,
};
use crate::{
    Access, InFront, Landed, PasteError, Permission, Rect, Replaced, Selection, Snip, SnipError,
    marks,
};

/// The keys, by their places: ⌘V then works in a layout without Latin letters too.
const V: u16 = 9;
const C: u16 = 8;
const CMD: u16 = 55;
const SHIFT: u16 = 56;
const LEFT: u16 = 123;
const RIGHT: u16 = 124;
/// The left one of them is held, besides the flag both sides share.
const LEFT_CMD: u64 = 0x08;
const LEFT_SHIFT: u64 = 0x02;
/// What the keyboard says of every arrow.
const ARROW: CGEventFlags =
    CGEventFlags(CGEventFlags::MaskNumericPad.0 | CGEventFlags::MaskSecondaryFn.0);
const MODIFIERS: CGEventFlags = CGEventFlags(
    CGEventFlags::MaskCommand.0
        | CGEventFlags::MaskShift.0
        | CGEventFlags::MaskAlternate.0
        | CGEventFlags::MaskControl.0,
);
/// Tyts cannot see the read: the paste is given this long, ms.
const BLIND_MS: u64 = 500;
/// How long the main thread may take to answer before it is taken for a hung one.
const MAIN_ANSWERS: Duration = Duration::from_millis(200);
/// A type with more data than this is not kept, and is lost.
const MOST_BYTES: usize = 128 * 1024 * 1024;
/// nspasteboard.org: clipboard programs leave such a text out of their history.
const MARKS: [&str; 2] = [
    "org.nspasteboard.TransientType",
    "org.nspasteboard.ConcealedType",
];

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
    /// A program has read the promised text with this number.
    Read {
        promise: u64,
        at: Instant,
    },
    Stop,
}

pub struct Pasting {
    /// One paste at a time.
    tell: Mutex<Sender<Event>>,
    /// Ends when the thread does.
    ended: Mutex<Receiver<()>>,
    snips: Snips,
}

impl Pasting {
    pub fn start() -> Result<Pasting, PasteError> {
        Pasting::with(Snips::new(), |tell| {
            let board = Board::new(NSPasteboard::generalPasteboard(), tell, main_answers);
            let keys = Keys {
                allowed: Box::new(allowed),
                let_go: Box::new(let_go),
                press: Box::new(press),
                front: Box::new(front_program),
                place: Box::new(|| InFront::first().map(Place::Window)),
                copies: Box::new(copies),
                now: Box::new(Instant::now),
            };
            (board, keys)
        })
    }

    /// `build` runs on the new thread.
    fn with(
        snips: Snips,
        build: impl FnOnce(Sender<Event>) -> (Board, Keys) + Send + 'static,
    ) -> Result<Pasting, PasteError> {
        let (tell, events) = channel();
        let (ends, ended) = channel::<()>();
        let told = tell.clone();
        thread::Builder::new()
            .name("tyts-paste".into())
            .spawn(move || {
                let _ends = ends;
                let (board, keys) = build(told);
                let worker = Worker {
                    guard: Guard::new(board),
                    events,
                    began: Instant::now(),
                    keys,
                    late: None,
                };
                worker.run();
            })
            .map_err(|e| PasteError::System(e.raw_os_error().unwrap_or(0)))?;
        Ok(Pasting {
            tell: Mutex::new(tell),
            ended: Mutex::new(ended),
            snips,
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
        // A paste under way is finished first: the selection would take its ⌘V.
        self.snips.snip(self.turn())
    }

    pub fn cancel_snip(&self) {
        self.snips.end();
    }

    fn turn(&self) -> MutexGuard<'_, Sender<Event>> {
        self.tell.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask<T>(
        &self,
        event: impl FnOnce(Call, Sender<Result<T, PasteError>>) -> Event,
    ) -> Result<T, PasteError> {
        let call = Call::now();
        let tell = self.turn();
        self.snips.end();
        let (answer, answered) = channel();
        tell.send(event(call.clone(), answer))
            .map_err(|_| PasteError::System(0))?;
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
        let _ = ended.recv_timeout(LAST_WAIT); // an error is its end
    }
}

/// The person's keys and Tyts's own.
struct Keys {
    /// Whether Tyts may press any.
    allowed: Box<dyn FnMut() -> Result<(), PasteError>>,
    /// Waits until the person lets go of the modifiers, or until then. Whether they have.
    let_go: Box<dyn FnMut(Instant) -> bool>,
    press: Box<dyn FnMut(Shortcut) -> Result<(), PasteError>>,
    /// The process whose window is in front, Tyts's own too.
    front: Box<dyn FnMut() -> Option<i64>>,
    /// The window in front.
    place: Box<dyn FnMut() -> Option<Place>>,
    /// The person holds ⌘: a copy made now is theirs.
    copies: Box<dyn FnMut() -> bool>,
    now: Box<dyn FnMut() -> Instant>,
}

struct Worker {
    guard: Guard<Board>,
    events: Receiver<Event>,
    began: Instant,
    keys: Keys,
    late: Option<Late<Option<i64>>>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let due = self.guard.due().map(|due| self.until(due));
            let look = self.late.as_ref().map(|_| LOOK);
            let event = match due.into_iter().chain(look).min() {
                Some(wait) => self.events.recv_timeout(wait).ok(),
                None => self.events.recv().ok(),
            };
            let goes_on = autoreleasepool(|_| {
                self.take_back_a_late_copy();
                self.take(event)
            });
            if !goes_on {
                return;
            }
        }
    }

    fn take(&mut self, event: Option<Event>) -> bool {
        match event {
            Some(Event::Paste {
                text,
                place,
                call,
                answer,
            }) => {
                let _ = answer.send(self.paste(&text, &call, place.as_ref(), None)); // no one waits any more
            }
            Some(Event::Copy { text, call, answer }) => {
                let _ = answer.send(self.copy(&text, &call)); // no one waits any more
            }
            Some(Event::Selection {
                place,
                call,
                answer,
            }) => {
                let _ = answer.send(self.selection(&call, place.as_ref())); // no one waits any more
            }
            Some(Event::Replace {
                text,
                was,
                call,
                answer,
            }) => {
                let _ = answer.send(self.replace(&text, &was, &call)); // no one waits any more
            }
            Some(Event::Read { .. }) => {} // a second look at a text already pasted
            Some(Event::Stop) => {
                self.guard.flush();
                return false;
            }
            None => self.put_back_in_time(),
        }
        true
    }

    /// The guard tries again later when it cannot.
    fn put_back_in_time(&mut self) {
        let _ = self.guard.tick(self.now());
    }

    /// A copy that comes after Tyts has given it up. One made with ⌘, or after
    /// they have been in another program, is the person's.
    fn take_back_a_late_copy(&mut self) {
        let Some(mut late) = self.late.take() else {
            return;
        };
        // The number first: a copy made after it is another number.
        let mut sequence = self.guard.clipboard().sequence();
        late.answerer
            .look((self.keys.front)(), (self.keys.copies)());
        if sequence == late.sequence {
            if !late.answerer.is_left() && Instant::now() < late.until {
                self.late = Some(late);
            }
            return;
        }
        // The program may still be writing it.
        let mut copying = Copying::new(late.sequence, Instant::now());
        while copying.look(sequence, Instant::now()) == Copied::NotYet {
            thread::sleep(LOOK);
            sequence = self.guard.clipboard().sequence();
            late.answerer
                .look((self.keys.front)(), (self.keys.copies)());
        }
        if late.answerer.answers() {
            self.guard.claim(sequence);
            self.guard.release(Some(0), self.now());
            self.put_back_in_time();
        }
    }

    fn selection(
        &mut self,
        call: &Call,
        place: Option<&Place>,
    ) -> Result<Option<Selection>, PasteError> {
        self.late = None;
        (self.keys.allowed)()?;
        let copied = self.borrow_and_copy(call, place, Place::may_be_read);
        let back_in = match copied {
            Ok(Some(_)) => GOES_ON_MS,
            _ if self.late.is_some() => LATE_COPY_MS,
            _ => 0,
        };
        self.guard.release(Some(back_in), self.now());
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
        self.guard.hold()?;
        let by = (call.at + PRESSED_BY).min(Instant::now() + LET_GO);
        (self.keys.let_go)(by);
        // Something the person has copied meanwhile is what goes back: held anew, until what is
        // there is what is kept.
        let mut tries = 0..PASTES;
        let (place, front, holds, before) = loop {
            tries.next().ok_or(PasteError::Busy)?;
            self.guard.hold()?;
            // These may take a while, so first.
            let place = match only {
                Some(only) if !is_there(only) => return Err(PasteError::Moved),
                Some(only) => Some(only.clone()),
                None => (self.keys.place)(),
            };
            let (front, holds) = ((self.keys.front)(), (self.keys.copies)());
            if let Some(before) = self.guard.replaceable() {
                break (place, front, holds, before);
            }
        };
        if !call.is_wanted(PRESSED_BY) {
            return Err(PasteError::Busy);
        }
        let mut answerer = Answerer::new(front, holds);
        let mut copying = Copying::new(before, Instant::now());
        (self.keys.press)(Shortcut::Copy)?;
        loop {
            thread::sleep(LOOK);
            // The number first: a copy made after it is another number, looked at anew.
            let sequence = self.guard.clipboard().sequence();
            let copied = copying.look(sequence, Instant::now());
            answerer.look((self.keys.front)(), (self.keys.copies)());
            // The person's own copy: left alone, and what was there before it is not needed.
            if answerer.is_left() && only.is_some() {
                return Err(PasteError::Moved);
            }
            if answerer.is_left() || copying.has_begun() && !answerer.answers() {
                return Ok(None);
            }
            match copied {
                Copied::NotYet => {}
                Copied::Yes => match self.guard.clipboard().text(sequence) {
                    Ok(text) => {
                        self.guard.claim(sequence);
                        return Ok(text.map(|text| Selection { text, place }));
                    }
                    Err(_) if copying.is_over(Instant::now()) => return Ok(None),
                    Err(_) => {}
                },
                Copied::Never => {
                    let until = Instant::now() + Duration::from_millis(LATE_COPY_MS);
                    self.late = Some(Late {
                        sequence,
                        until,
                        answerer,
                    });
                    return Ok(None);
                }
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
        thread::sleep(BEFORE_ARROWS);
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
        Ok(())
    }

    fn copy(&mut self, text: &str, call: &Call) -> Result<(), PasteError> {
        self.late = None;
        // The program that has just read a pasted text finishes its paste first.
        if let Some(due) = self.guard.due() {
            thread::sleep(self.until(due).min(Duration::from_millis(AFTER_READ_MS)));
        }
        Ok(self.guard.copy(text, || call.is_wanted(COPIED_BY))?)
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
        (self.keys.allowed)()?;
        match self.borrow_and_press(text, call, place, was) {
            Ok(pressed) => Ok(self.wait_for_the_read(pressed)),
            Err(e) => {
                // Kept for later when it cannot go back now, or a copy may still come over it.
                let back_in = if self.late.is_some() { LATE_COPY_MS } else { 0 };
                self.guard.release(Some(back_in), self.now());
                self.put_back_in_time();
                Err(e)
            }
        }
    }

    /// Gives when ⌘V was pressed.
    fn borrow_and_press(
        &mut self,
        text: &str,
        call: &Call,
        place: Option<&Place>,
        was: Option<&str>,
    ) -> Result<Instant, PasteError> {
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
            self.guard.hold()?;
            in_time()?;
            if let Some(was) = was {
                self.look_at_the_selection(was, place, call)?;
            }
            let looked = (self.keys.now)();
            let written = if was.is_some() {
                self.guard.write_over_the_same(text, true)
            } else {
                self.guard.write(text, true)
            };
            // The person did something: what is selected may be another thing by now.
            if was.is_some() && written == Err(Trouble::Changed) {
                continue;
            }
            written?;
            in_time()?;
            // Right before the press: a key that went down while the clipboard was being read
            // counts too. One held longer does not stop the paste, or the phrase would not be
            // typed: Tyts's own events say that ⌘ alone is down.
            (self.keys.let_go)(by.min(Instant::now() + LET_GO));
            in_time()?;
            // After all the waiting. It may take a while itself.
            if place.is_some_and(|place| !place.is_there()) {
                return Err(PasteError::Moved);
            }
            in_time()?;
            // Else the program in front would get what the person has just copied. As with a
            // write, a copy made between this look and the press cannot be seen.
            let is_ours = self.guard.is_ours();
            // After all that is asked: any of it may take long.
            if was.is_some() && (self.keys.now)() - looked > SHORT {
                continue;
            }
            if is_ours {
                let pressed = Instant::now();
                (self.keys.press)(Shortcut::Paste)?;
                self.guard.pasted();
                return Ok(pressed);
            }
        }
        Err(if was.is_some() {
            PasteError::Moved
        } else {
            PasteError::Busy
        })
    }

    fn wait_for_the_read(&mut self, pressed: Instant) -> Landed {
        let promise = self.guard.clipboard().promise;
        let mut sees_read = self.guard.clipboard().promised;
        let wait = if sees_read { None } else { Some(BLIND_MS) };
        self.guard.release(wait, self.now());
        while let Some(due) = self.guard.due() {
            match self.events.recv_timeout(self.until(due)) {
                Ok(Event::Read { promise: p, at }) if p == promise && sees_read => {
                    if !early(at, pressed) {
                        self.guard.read(None, None, self.now());
                        return Landed::Read;
                    }
                    // The text is given and will not be asked for again.
                    sees_read = false;
                    self.guard.release(Some(BLIND_MS), self.now());
                }
                // An older promise. Nothing else comes: `Pasting` waits for the answer.
                Ok(_) => {}
                Err(_) => {
                    self.put_back_in_time();
                    break;
                }
            }
        }
        if sees_read {
            Landed::NotRead
        } else {
            Landed::Read
        }
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn until(&self, due: u64) -> Duration {
        Duration::from_millis(due.saturating_sub(self.now()))
    }
}

/// A clipboard program read the text before ⌘V was pressed for it.
fn early(read: Instant, pressed: Instant) -> bool {
    read < pressed
}

/// The main thread runs its loop: only then may a text be promised.
fn main_answers() -> bool {
    let (tell, told) = channel();
    DispatchQueue::main().exec_async(move || {
        let _ = tell.send(()); // too late
    });
    told.recv_timeout(MAIN_ANSWERS).is_ok()
}

fn allowed() -> Result<(), PasteError> {
    match access(Permission::Accessibility) {
        Access::Allowed => Ok(()),
        _ => Err(PasteError::NotAllowed),
    }
}

fn flags_now() -> CGEventFlags {
    CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState)
}

fn held() -> CGEventFlags {
    flags_now() & MODIFIERS
}

fn let_go(by: Instant) -> bool {
    while !held().is_empty() && Instant::now() < by {
        thread::sleep(Duration::from_millis(15));
    }
    held().is_empty()
}

fn copies() -> bool {
    held().contains(CGEventFlags::MaskCommand)
}

/// The process and the number of the first window on the screen.
pub fn first_window() -> Option<(i64, i64)> {
    first_plain(&windows(), None).map(|w| (w.pid, w.number))
}

/// Tyts too, when its window is the first.
pub fn front_program() -> Option<i64> {
    first_window().map(|(pid, _)| pid)
}

fn press(shortcut: Shortcut) -> Result<(), PasteError> {
    for key in keys_of(shortcut, flags_now()).ok_or(PasteError::System(0))? {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&key));
    }
    Ok(())
}

/// `held`: the flags as they are now. The system takes what is held from the latest event, so the
/// last one tells it that: else ⌘ would seem held until the person's next key.
fn keys_of(shortcut: Shortcut, held: CGEventFlags) -> Option<Vec<CFRetained<CGEvent>>> {
    let key = |code, down, flags| {
        let key = CGEvent::new_keyboard_event(None, code, down)?;
        CGEvent::set_flags(Some(&key), flags);
        CGEvent::set_integer_value_field(
            Some(&key),
            CGEventField::EventSourceUserData,
            marks::PASTE.into(),
        );
        Some(key)
    };
    let cmd = CGEventFlags(CGEventFlags::MaskCommand.0 | LEFT_CMD);
    let shift = CGEventFlags(CGEventFlags::MaskShift.0 | LEFT_SHIFT);
    let tap = &|code, flags| [key(code, true, flags), key(code, false, flags)];
    let with = |code, taps: Vec<_>| {
        let flags = if code == CMD { cmd } else { shift };
        let (down, up) = (key(code, true, flags), key(code, false, held));
        [down]
            .into_iter()
            .chain(taps)
            .chain([up])
            .collect::<Vec<_>>()
    };
    let keys = match shortcut {
        Shortcut::Copy => with(CMD, tap(C, cmd).into()),
        Shortcut::Paste => with(CMD, tap(V, cmd).into()),
        Shortcut::SelectBack(steps) => {
            let taps = |code, flags| (0..steps).flat_map(move |_| tap(code, flags));
            let left = taps(LEFT, ARROW).collect::<Vec<_>>();
            let right = taps(RIGHT, ARROW | shift).collect();
            left.into_iter().chain(with(SHIFT, right)).collect()
        }
    };
    keys.into_iter().collect()
}

/// Every type one thing on the clipboard is there in, in its order.
type Types = Vec<(Retained<NSPasteboardType>, Retained<NSData>)>;
type Items = Vec<Types>;

struct Board {
    board: Retained<NSPasteboard>,
    tell: Sender<Event>,
    main_answers: fn() -> bool,
    most_bytes: usize,
    /// The number of the latest promise.
    promise: u64,
    /// The text written last is only promised.
    promised: bool,
}

impl Board {
    fn new(board: Retained<NSPasteboard>, tell: Sender<Event>, main: fn() -> bool) -> Board {
        Board {
            board,
            tell,
            main_answers: main,
            most_bytes: MOST_BYTES,
            promise: 0,
            promised: false,
        }
    }

    /// The text of the change `of` alone. None when there is nothing in it.
    fn text(&self, of: i64) -> Result<Option<String>, Trouble> {
        // SAFETY: a constant of the framework's.
        let text = self.board.stringForType(unsafe { NSPasteboardTypeString });
        if self.sequence() != of {
            return Err(Trouble::Changed);
        }
        let text = text.map(|text| text.to_string());
        Ok(text.filter(|text| !text.is_empty()))
    }

    /// Whether the system may be keeping the clipboard from Tyts. macOS before 15.4 never does.
    fn may_be_refused(&self) -> bool {
        self.board.respondsToSelector(sel!(accessBehavior))
            && matches!(
                self.board.accessBehavior(),
                NSPasteboardAccessBehavior::Ask | NSPasteboardAccessBehavior::AlwaysDeny
            )
    }
}

impl Clipboard for Board {
    type Saved = Items;

    fn sequence(&self) -> i64 {
        #[cfg(test)]
        tests::while_counting();
        self.board.changeCount() as i64
    }

    fn snapshot(&mut self) -> Result<(Items, i64), Trouble> {
        let sequence = self.sequence();
        let (mut any_read, mut any_unreadable) = (false, false);
        let mut items = Items::new();
        for item in self.board.pasteboardItems().into_iter().flatten() {
            let mut kept = vec![];
            let mut read = false;
            for kind in item.types() {
                // The system tells of types it can make, and then does not always make them.
                let Some(data) = item.dataForType(&kind) else {
                    continue;
                };
                read = true;
                if data.len() <= self.most_bytes {
                    kept.push((kind, data));
                }
            }
            any_read |= read;
            any_unreadable |= !read;
            if !kept.is_empty() {
                items.push(kept);
            }
        }
        // A program may have promised something for a clipboard that is no more.
        if self.sequence() != sequence {
            return Err(Trouble::Changed);
        }
        // The types are told even when the data is not.
        let there = any_unreadable || self.board.types().is_some_and(|t| !t.is_empty());
        if there && !any_read && self.may_be_refused() {
            return Err(Trouble::Refused);
        }
        if any_unreadable {
            return Err(Trouble::Unreadable);
        }
        let kinds = items.iter().flatten().map(|(kind, _)| kind.to_string());
        can_go_back(there, any_data(kinds, &MARKS))?;
        Ok((items, sequence))
    }

    fn restore(&mut self, saved: &Items, over: i64) -> Result<i64, Trouble> {
        write(&self.board, saved, over)
    }

    fn write_text(&mut self, text: &str, to: To, over: i64) -> Result<i64, Trouble> {
        self.promised = to == To::Paste && (self.main_answers)();
        let text = NSString::from_str(text);
        // SAFETY: a constant of the framework's.
        let kind = unsafe { NSPasteboardTypeString };
        let item = NSPasteboardItem::new();
        let mut set = if self.promised {
            self.promise += 1;
            let promise = Promise::new(text, self.promise, self.tell.clone());
            let promise = ProtocolObject::from_ref(&*promise);
            item.setDataProvider_forTypes(promise, &NSArray::from_slice(&[kind]))
        } else {
            item.setString_forType(&text, kind)
        };
        // Not for the person's other devices: what they say stays on this Mac.
        let mut options = NSPasteboardContentsOptions::CurrentHostOnly;
        if to == To::Stay {
            options = NSPasteboardContentsOptions::empty();
        } else {
            let nothing = NSData::new();
            for mark in MARKS {
                set &= item.setData_forType(&nothing, &NSString::from_str(mark));
            }
        }
        // Without its marks the text would get into a history.
        if !set {
            return Err(Trouble::Held);
        }
        // Only now: the main thread may have taken its time.
        if self.sequence() != over {
            return Err(Trouble::Changed);
        }
        let sequence = self.board.prepareForNewContentsWithOptions(options) as i64;
        let item = ProtocolObject::from_retained(item);
        if self
            .board
            .writeObjects(&NSArray::from_retained_slice(&[item]))
        {
            Ok(sequence)
        } else {
            Err(Trouble::Emptied(sequence))
        }
    }

    fn wait(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

/// In place of the change `over` alone, which is looked at when all is ready to be written.
fn write(board: &NSPasteboard, items: &Items, over: i64) -> Result<i64, Trouble> {
    match &items[..] {
        [types] if !has_file(types) => {
            or_as_items(board, write_in_order(board, types, over), items)
        }
        _ => write_as_items(board, items, over),
    }
}

/// The second way, when the first has failed half-way.
fn or_as_items(
    board: &NSPasteboard,
    first: Result<i64, Trouble>,
    items: &Items,
) -> Result<i64, Trouble> {
    match first {
        Err(Trouble::Emptied(sequence)) => write_as_items(board, items, sequence),
        first => first,
    }
}

/// A type the system refuses is lost alone: it would refuse it the next time too.
fn write_as_items(board: &NSPasteboard, items: &Items, over: i64) -> Result<i64, Trouble> {
    let mut taken = vec![];
    let objects: Vec<_> = items
        .iter()
        .map(|types| {
            let item = NSPasteboardItem::new();
            for (kind, bytes) in types {
                if item.setData_forType(bytes, kind) {
                    taken.push(kind.to_string());
                }
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    let objects = NSArray::from_retained_slice(&objects);
    #[cfg(test)]
    tests::while_preparing();
    if board.changeCount() as i64 != over {
        return Err(Trouble::Changed);
    }
    let sequence = board.clearContents() as i64;
    let took = Took {
        asked: !items.is_empty(),
        data: any_data(taken, &MARKS) && board.writeObjects(&objects),
        marks: false,
    };
    written(took, Marks::Without, sequence)
}

/// The system makes plain text of RTF by itself, and in an `NSPasteboardItem` puts it right after
/// the RTF, ahead of HTML that stood there: a program that takes the first type it knows would
/// then lose the formatting. Types declared on the clipboard itself stay as they are told; only
/// one thing can be written so.
fn write_in_order(board: &NSPasteboard, types: &Types, over: i64) -> Result<i64, Trouble> {
    let kinds: Vec<_> = types.iter().map(|(kind, _)| &**kind).collect();
    let kinds = NSArray::from_slice(&kinds);
    if board.changeCount() as i64 != over {
        return Err(Trouble::Changed);
    }
    // SAFETY: there is no owner.
    let sequence = unsafe { board.declareTypes_owner(&kinds, None) } as i64;
    let mut set = true;
    for (kind, data) in types {
        set &= board.setData_forType(Some(data), kind);
    }
    if set {
        Ok(sequence)
    } else {
        Err(Trouble::Emptied(sequence))
    }
}

/// A file goes back as an `NSPasteboardItem`: with it the system hands over the right to open the
/// file, which a program in a sandbox needs. A declared type shows no sign of that.
fn has_file(types: &Types) -> bool {
    types
        .iter()
        .any(|(kind, _)| kind.to_string() == "public.file-url")
}

struct Promised {
    text: Retained<NSString>,
    number: u64,
    tell: Sender<Event>,
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and the class has no `Drop`.
    // It may be used and freed on any thread: an NSString never changes, a Sender is Sync.
    #[unsafe(super(NSObject))]
    #[name = "TytsPromisedText"]
    #[ivars = Promised]
    struct Promise;

    // SAFETY: NSObject does it all.
    unsafe impl NSObjectProtocol for Promise {}

    // SAFETY: the method has the protocol's signature.
    unsafe impl NSPasteboardItemDataProvider for Promise {
        #[unsafe(method(pasteboard:item:provideDataForType:))]
        fn provide(
            &self,
            _board: Option<&NSPasteboard>,
            item: &NSPasteboardItem,
            kind: &NSPasteboardType,
        ) {
            let promised = self.ivars();
            if !item.setString_forType(&promised.text, kind) {
                return; // the reader got nothing
            }
            let _ = promised.tell.send(Event::Read {
                promise: promised.number,
                at: Instant::now(),
            }); // Tyts is quitting
        }
    }
);

impl Promise {
    fn new(text: Retained<NSString>, number: u64, tell: Sender<Event>) -> Retained<Promise> {
        let this = Promise::alloc().set_ivars(Promised { text, number, tell });
        // SAFETY: NSObject's `init`, on an object just allocated with its ivars set.
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Seen {
    /// No other window has it.
    pub number: i64,
    pub pid: i64,
    pub layer: i64,
    pub alpha: f64,
    /// In points, from the top left of the main screen.
    pub bounds: CGRect,
}

impl Seen {
    /// Layer 0 is that of plain windows. Some programs keep helper windows there, a few points in
    /// size or transparent.
    pub fn is_plain(&self) -> bool {
        let size = self.bounds.size;
        self.layer == 0 && self.alpha > 0.0 && size.width >= 40.0 && size.height >= 40.0
    }
}

pub fn front_window() -> Option<Rect> {
    in_front(&windows(), std::process::id().into()).map(whole)
}

/// The windows on the screen, the front ones first. Their names are not asked for: that takes
/// a permission.
pub fn windows() -> Vec<Seen> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return vec![];
    };
    // SAFETY: documented as an array of dictionaries with these keys of strings.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    list.iter().filter_map(|window| seen_in(&window)).collect()
}

fn seen_in(window: &CFDictionary<CFString, CFType>) -> Option<Seen> {
    // SAFETY: constants of the framework's.
    let (id, pid, layer, alpha, place) = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowAlpha,
            kCGWindowBounds,
        )
    };
    let number = |key: &CFString| window.get(key)?.downcast::<CFNumber>().ok();
    let place = window.get(place)?.downcast::<CFDictionary>().ok()?;
    let mut bounds = CGRect::default();
    // SAFETY: the dictionary is the one the system made of a CGRect; `bounds` outlives the call.
    unsafe { CGRectMakeWithDictionaryRepresentation(Some(&place), &mut bounds) }.then_some(())?;
    Some(Seen {
        number: number(id)?.as_i64()?,
        pid: number(pid)?.as_i64()?,
        layer: number(layer)?.as_i64()?,
        alpha: number(alpha)?.as_f64()?,
        bounds,
    })
}

fn in_front(windows: &[Seen], own: i64) -> Option<CGRect> {
    first_plain(windows, Some(own)).map(|w| w.bounds)
}

/// The first one that is not of the process `but`.
fn first_plain(windows: &[Seen], but: Option<i64>) -> Option<&Seen> {
    windows.iter().find(|w| Some(w.pid) != but && w.is_plain())
}

/// The screens, the main one first, in points.
pub fn screens() -> Vec<CGRect> {
    let mut ids = [0; 16];
    let mut found = 0;
    // SAFETY: room for as many screens as said, and for the count; both outlive the call.
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut found) };
    if error != CGError::Success {
        return vec![];
    }
    let found = ids.iter().take(found as usize);
    found.map(|id| CGDisplayBounds(*id)).collect()
}

pub fn whole(bounds: CGRect) -> Rect {
    let whole = |points: f64| points.round() as i32;
    Rect {
        x: whole(bounds.origin.x),
        y: whole(bounds.origin.y),
        width: whole(bounds.size.width),
        height: whole(bounds.size.height),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use objc2_core_foundation::{CGPoint, CGSize};
    use objc2_core_graphics::CGEventType;

    use super::super::snip::tests::{Fake, WAITS};
    use super::*;
    use crate::clipguard::READ_WAIT_MS;

    /// A clipboard of the test's own: the person's is not touched.
    /// AppKit crashes when threads make and release clipboards, or use one, at the same time:
    /// the tests take turns, and look at the clipboard only when the worker is not using it.
    struct Own(
        Retained<NSPasteboard>,
        #[allow(dead_code)] MutexGuard<'static, ()>,
    );

    impl Own {
        fn new() -> Own {
            static TURN: Mutex<()> = Mutex::new(());
            let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
            // The name is not left to the system: two runs of the tests at once seem to get the same.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("com.tyts.rs.test.{}.{number}", std::process::id());
            let board = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
            Own(board, turn)
        }

        fn board(&self) -> Board {
            Board::new(self.0.clone(), channel().0, || true)
        }

        fn put(&self, items: &[&[(&str, &[u8])]]) {
            let items: Items = items
                .iter()
                .map(|types| {
                    types
                        .iter()
                        .map(|(kind, data)| (NSString::from_str(kind), NSData::with_bytes(data)))
                        .collect()
                })
                .collect();
            write(&self.0, &items, self.0.changeCount() as i64).unwrap();
        }

        fn has(&self) -> Vec<Vec<(String, Vec<u8>)>> {
            let Some(items) = self.0.pasteboardItems() else {
                return vec![];
            };
            let item = |item: Retained<NSPasteboardItem>| {
                let types = item.types();
                let data = |t: Retained<NSString>| {
                    let data = item.dataForType(&t).map(|d| d.to_vec());
                    (t.to_string(), data.unwrap_or_default())
                };
                types.iter().map(data).collect()
            };
            items.iter().map(item).collect()
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            self.0.clearContents();
            // SAFETY: the method takes and gives nothing; no one else uses this clipboard.
            let () = unsafe { msg_send![&self.0, releaseGlobally] };
        }
    }

    const TEXT: &str = "public.utf8-plain-text";
    const TWO_FILES: &[&[(&str, &[u8])]] = &[
        &[
            ("public.file-url", b"file:///tmp/one"),
            (TEXT, b"one"),
            ("com.example.bytes", &[0, 255, 7]),
        ],
        &[("public.file-url", b"file:///tmp/two")],
    ];

    #[test]
    fn everything_goes_back_as_it_was() {
        let own = Own::new();
        own.put(TWO_FILES);
        let before = own.has();
        assert_eq!(before.len(), 2);
        let mut guard = Guard::new(own.board());
        guard.hold().unwrap();
        guard.write("проба", false).unwrap();
        assert_ne!(own.has(), before);
        guard.put_back().unwrap();
        assert_eq!(own.has(), before);
    }

    #[test]
    fn types_go_back_in_their_order() {
        // As TextEdit and a browser copy. A program may take the first type it knows, and the
        // system makes plain text of RTF by itself: it must not get ahead of the HTML.
        let own = Own::new();
        let rtf: &[u8] = br"{\rtf1\ansi word}";
        let html: &[u8] = b"<b>word</b>";
        for types in [
            &[("public.rtf", rtf), (TEXT, b"word")][..],
            &[("public.rtf", rtf), ("public.html", html), (TEXT, b"word")],
            &[("public.html", html), ("public.rtf", rtf), (TEXT, b"word")],
        ] {
            let kinds: Vec<_> = types.iter().map(|t| NSString::from_str(t.0)).collect();
            // SAFETY: there is no owner.
            unsafe {
                own.0
                    .declareTypes_owner(&NSArray::from_retained_slice(&kinds), None)
            };
            for (kind, (_, data)) in kinds.iter().zip(types) {
                assert!(own.0.setData_forType(Some(&NSData::with_bytes(data)), kind));
            }
            let before = own.has();
            assert!(before[0].len() > types.len(), "the system adds its own");
            let mut guard = Guard::new(own.board());
            guard.hold().unwrap();
            guard.write("проба", false).unwrap();
            guard.put_back().unwrap();
            assert_eq!(own.has(), before);
        }
    }

    #[test]
    fn a_file_is_told_from_the_rest() {
        let types = |kinds: &[&str]| -> Types {
            let one = |kind: &&str| (NSString::from_str(kind), NSData::new());
            kinds.iter().map(one).collect()
        };
        assert!(has_file(&types(&["public.file-url", TEXT])));
        assert!(!has_file(&types(&["public.rtf", "public.url", TEXT])));
    }

    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and the class has no `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "TytsTestProvider"]
        #[ivars = fn(&NSPasteboardItem, &NSPasteboardType)]
        struct Provider;

        // SAFETY: NSObject does it all.
        unsafe impl NSObjectProtocol for Provider {}

        // SAFETY: the method has the protocol's signature.
        unsafe impl NSPasteboardItemDataProvider for Provider {
            #[unsafe(method(pasteboard:item:provideDataForType:))]
            fn provide(
                &self,
                _board: Option<&NSPasteboard>,
                item: &NSPasteboardItem,
                kind: &NSPasteboardType,
            ) {
                self.ivars()(item, kind);
            }
        }
    );

    /// A thing whose program is asked for the data only when it is read.
    fn provided(
        types: &[&str],
        give: fn(&NSPasteboardItem, &NSPasteboardType),
    ) -> Retained<NSPasteboardItem> {
        let provider = Provider::alloc().set_ivars(give);
        // SAFETY: NSObject's `init`, on an object just allocated with its ivars set.
        let provider: Retained<Provider> = unsafe { msg_send![super(provider), init] };
        let types: Vec<_> = types.iter().map(|t| NSString::from_str(t)).collect();
        let item = NSPasteboardItem::new();
        let provider = ProtocolObject::from_ref(&*provider);
        assert!(item.setDataProvider_forTypes(provider, &NSArray::from_retained_slice(&types)));
        item
    }

    fn put_provided(own: &Own, items: Vec<Retained<NSPasteboardItem>>) {
        own.0.clearContents();
        let items: Vec<_> = items
            .into_iter()
            .map(ProtocolObject::from_retained)
            .collect();
        assert!(own.0.writeObjects(&NSArray::from_retained_slice(&items)));
    }

    #[test]
    fn a_thing_that_cannot_be_read_keeps_the_clipboard_from_being_borrowed() {
        let own = Own::new();
        let text = NSString::from_str(TEXT);
        // SAFETY: there is no owner.
        unsafe {
            own.0
                .declareTypes_owner(&NSArray::from_slice(&[&*text]), None)
        };
        let before = own.board().sequence();
        assert_eq!(own.board().snapshot().err(), Some(Trouble::Unreadable));

        // One of two is enough.
        let good = NSPasteboardItem::new();
        assert!(good.setString_forType(&NSString::from_str("good"), &text));
        put_provided(&own, vec![good, provided(&["com.example.none"], |_, _| {})]);
        assert_eq!(own.board().snapshot().err(), Some(Trouble::Unreadable));
        assert_ne!(own.board().sequence(), before);

        // Not when a part of its types can be. One that is too big is lost only beside another.
        let part = provided(&[TEXT, "com.example.none"], |item, kind| {
            if kind.to_string() == TEXT {
                item.setString_forType(&NSString::from_str("a part"), kind);
            }
        });
        put_provided(&own, vec![part]);
        assert_eq!(own.board().snapshot().unwrap().0[0].len(), 1);
        own.put(&[&[("com.example.big", &[1; 100])]]);
        let mut board = own.board();
        board.most_bytes = 99;
        assert_eq!(board.snapshot().err(), Some(Trouble::Unreadable));
    }

    #[test]
    fn a_clipboard_with_marks_alone_is_not_borrowed() {
        let own = Own::new();
        own.put(&[&[(MARKS[0], b""), (MARKS[1], b"")]]);
        assert_eq!(own.board().snapshot().err(), Some(Trouble::Unreadable));
        own.put(&[&[(MARKS[0], b""), (TEXT, b"a secret")]]);
        assert_eq!(own.board().snapshot().unwrap().0[0].len(), 2);
    }

    #[test]
    fn what_the_system_refuses_whole_has_not_gone_back() {
        let own = Own::new();
        let over = own.0.clearContents() as i64;
        let types = |kinds: &[&str]| -> Types {
            let one = |kind: &&str| (NSString::from_str(kind), NSData::with_bytes(b"x"));
            kinds.iter().map(one).collect()
        };
        let mut over = over;
        // A mark that is taken brings nothing of the person's back.
        for items in [
            vec![types(&["not a type"])],
            vec![types(&["not a type", MARKS[0]])],
            vec![types(&["not a type"]), types(&[MARKS[1]])],
        ] {
            let Err(Trouble::Emptied(ours)) = write_as_items(&own.0, &items, over) else {
                panic!("a mark passed for data");
            };
            let second = or_as_items(&own.0, Err(Trouble::Emptied(ours)), &items);
            let Err(Trouble::Emptied(ours)) = second else {
                panic!("the second way: {second:?}");
            };
            over = ours;
        }
        assert!(write_as_items(&own.0, &vec![types(&[TEXT, MARKS[0]])], over).is_ok());
    }

    #[test]
    fn a_copy_made_while_the_clipboard_is_read_is_seen() {
        thread_local! {
            static BOARD: RefCell<Option<Retained<NSPasteboard>>> =
                const { RefCell::new(None) };
        }
        let own = Own::new();
        let slow = provided(&["com.example.slow"], |item, kind| {
            item.setString_forType(&NSString::from_str("slow"), kind);
            // Asked again while it is being replaced, it does nothing.
            if let Some(board) = BOARD.take() {
                copy(&board, "their new copy");
            }
        });
        put_provided(&own, vec![slow]);
        BOARD.set(Some(own.0.clone()));
        assert_eq!(own.board().snapshot().err(), Some(Trouble::Changed));
        let mut guard = Guard::new(own.board());
        guard.hold().unwrap();
        guard.write("проба", false).unwrap();
        guard.put_back().unwrap();
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_change_of_someone_else_is_not_written_over() {
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        let (saved, old) = own.board().snapshot().unwrap();
        copy(&own.0, "their new copy");
        for to in [To::Pass, To::Paste, To::Stay] {
            let written = own.board().write_text("проба", to, old);
            assert_eq!(written, Err(Trouble::Changed));
        }
        assert_eq!(own.board().restore(&saved, old), Err(Trouble::Changed));
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_copy_made_while_the_main_thread_is_asked_is_what_goes_back() {
        thread_local! {
            static BOARD: RefCell<Option<Retained<NSPasteboard>>> =
                const { RefCell::new(None) };
        }
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        BOARD.set(Some(own.0.clone()));
        let mut board = own.board();
        board.main_answers = || {
            if let Some(board) = BOARD.take() {
                copy(&board, "their new copy");
            }
            true
        };
        let mut guard = Guard::new(board);
        guard.hold().unwrap();
        guard.write("проба", true).unwrap();
        guard.put_back().unwrap();
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
    }

    thread_local! {
        static WHILE_PREPARING: RefCell<Option<Retained<NSPasteboard>>> =
            const { RefCell::new(None) };
    }

    /// The person copies something onto the clipboard a test has put here.
    pub fn while_preparing() {
        if let Some(board) = WHILE_PREPARING.take() {
            copy(&board, "their new copy");
        }
    }

    #[test]
    fn a_copy_made_while_a_file_is_prepared_to_go_back_stays() {
        let own = Own::new();
        own.put(&[&[("public.file-url", b"file:///tmp/one")]]);
        let mut guard = Guard::new(own.board());
        guard.hold().unwrap();
        guard.write("проба", false).unwrap();
        WHILE_PREPARING.set(Some(own.0.clone()));
        guard.put_back().unwrap();
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
        assert!(!guard.holding());
    }

    #[test]
    fn a_copy_made_while_the_second_way_is_prepared_stays() {
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        let (items, _) = own.board().snapshot().unwrap();
        // The first way has failed, on a clipboard that is still Tyts's.
        let sequence = own.0.clearContents() as i64;
        WHILE_PREPARING.set(Some(own.0.clone()));
        let written = or_as_items(&own.0, Err(Trouble::Emptied(sequence)), &items);
        assert_eq!(written, Err(Trouble::Changed));
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_type_the_system_refuses_is_lost_alone() {
        let own = Own::new();
        let types: Vec<_> = [("not a type", "x"), (TEXT, "mine")]
            .iter()
            .map(|(kind, data)| {
                let data = NSData::with_bytes(data.as_bytes());
                (NSString::from_str(kind), data)
            })
            .collect();
        // The first way has failed, on a clipboard that is still Tyts's.
        let sequence = own.0.clearContents() as i64;
        let items = vec![types];
        let failed = Err(Trouble::Emptied(sequence));
        assert!(or_as_items(&own.0, failed, &items).is_ok());
        assert_eq!(own.has(), [[(TEXT.to_string(), b"mine".to_vec())]]);

        // On one that is not, nothing is written.
        copy(&own.0, "their new copy");
        let written = or_as_items(&own.0, failed, &items);
        assert_eq!(written, Err(Trouble::Changed));
        assert_eq!(read(&own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_text_that_was_not_handed_over_is_not_read() {
        let (tell, told) = channel();
        let promise = Promise::new(NSString::from_str("проба"), 1, tell);
        let item = NSPasteboardItem::new();
        let give = |kind: &str| {
            let kind = NSString::from_str(kind);
            // SAFETY: the method takes these and gives nothing.
            let () = unsafe {
                msg_send![&promise, pasteboard: None::<&NSPasteboard>, item: &*item,
                    provideDataForType: &*kind]
            };
        };
        give("not a type");
        assert!(told.try_recv().is_err());
        give(TEXT);
        assert!(matches!(
            told.try_recv(),
            Ok(Event::Read { promise: 1, .. })
        ));
    }

    #[test]
    fn an_empty_clipboard_goes_back_empty() {
        let own = Own::new();
        own.0.clearContents();
        let mut guard = Guard::new(own.board());
        guard.hold().unwrap();
        guard.write("проба", false).unwrap();
        guard.put_back().unwrap();
        assert!(own.has().is_empty());
    }

    #[test]
    fn a_type_that_is_too_big_is_left_out_and_the_rest_is_kept() {
        let own = Own::new();
        own.put(&[&[(TEXT, b"small"), ("com.example.big", &[1; 100])]]);
        let mut board = own.board();
        board.most_bytes = 99;
        let (kept, _) = board.snapshot().unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].len(), 1);
        assert_eq!(kept[0][0].0.to_string(), TEXT);
    }

    #[test]
    fn the_text_of_tyts_is_marked_for_clipboard_programs_and_what_goes_back_is_not() {
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        for paste in [false, true] {
            let mut guard = Guard::new(own.board());
            guard.hold().unwrap();
            guard.write("проба", paste).unwrap();
            let types: Vec<_> = own
                .0
                .types()
                .unwrap()
                .iter()
                .map(|t| t.to_string())
                .collect();
            for mark in MARKS {
                assert!(types.iter().any(|t| t == mark), "{paste}: {types:?}");
            }
            guard.put_back().unwrap();
            assert_eq!(own.has(), [[(TEXT.to_string(), b"mine".to_vec())]]);
        }
    }

    #[test]
    fn a_copy_made_during_the_paste_stays() {
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        let mut guard = Guard::new(own.board());
        guard.hold().unwrap();
        guard.write("проба", true).unwrap();
        own.put(&[&[(TEXT, b"their new copy")]]);
        guard.put_back().unwrap();
        assert_eq!(
            own.has(),
            [[(TEXT.to_string(), b"their new copy".to_vec())]]
        );
    }

    #[test]
    fn a_main_thread_that_does_not_answer_is_asked_for_nothing() {
        let own = Own::new();
        let mut board = own.board();
        board.main_answers = || false;
        let over = board.sequence();
        board.write_text("проба", To::Paste, over).unwrap();
        assert!(!board.promised);
        // SAFETY: a constant of the framework's.
        let text = own.0.stringForType(unsafe { NSPasteboardTypeString });
        assert_eq!(text.unwrap().to_string(), "проба");
    }

    #[test]
    fn cargo_tests_have_no_main_thread_to_answer() {
        // Here the main thread waits for the tests and runs no loop.
        let began = Instant::now();
        assert!(!main_answers());
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    fn keys(shortcut: Shortcut, held: u64) -> Vec<(i64, bool, u64)> {
        let read = |key: CFRetained<CGEvent>| {
            let field = |f| CGEvent::integer_value_field(Some(&key), f);
            let mark = field(CGEventField::EventSourceUserData);
            assert_eq!(mark, i64::from(marks::PASTE));
            let flags = CGEvent::flags(Some(&key));
            let down = match CGEvent::r#type(Some(&key)) {
                CGEventType::KeyDown => true,
                CGEventType::KeyUp => false,
                _ => flags.0 & (LEFT_CMD | LEFT_SHIFT) != 0,
            };
            let code = field(CGEventField::KeyboardEventKeycode);
            (
                code,
                down,
                (flags & (MODIFIERS | CGEventFlags::MaskAlphaShift)).0,
            )
        };
        keys_of(shortcut, CGEventFlags(held))
            .unwrap()
            .into_iter()
            .map(read)
            .collect()
    }

    #[test]
    fn the_shortcuts_are_pressed_by_place_with_the_mark_of_tyts() {
        let cmd = CGEventFlags::MaskCommand.0;
        for (shortcut, key) in [(Shortcut::Paste, 9), (Shortcut::Copy, 8)] {
            let expected = [
                (55, true, cmd),
                (key, true, cmd),
                (key, false, cmd),
                (55, false, 0),
            ];
            assert_eq!(keys(shortcut, 0), expected);
        }
    }

    #[test]
    fn a_text_is_selected_again_from_its_start_to_its_end() {
        let shift = CGEventFlags::MaskShift.0;
        let (left, right) = (
            [(123, true, 0), (123, false, 0)],
            [(124, true, shift), (124, false, shift)],
        );
        let mut expected = [left, left].concat();
        expected.push((56, true, shift));
        expected.extend([right, right].concat());
        expected.push((56, false, 0));
        assert_eq!(keys(Shortcut::SelectBack(2), 0), expected);
    }

    /// The system takes what is held from the latest event: a click would come with ⌘ after it.
    #[test]
    fn the_last_event_of_a_shortcut_tells_what_the_person_holds() {
        let held = CGEventFlags::MaskAlphaShift.0 | CGEventFlags::MaskAlternate.0;
        for shortcut in [Shortcut::Copy, Shortcut::Paste, Shortcut::SelectBack(1)] {
            assert_eq!(keys(shortcut, held).last().unwrap().2, held);
        }
    }

    // The worker, with a press that is not the keyboard's.

    /// The worker ends before its clipboard is released.
    struct Desk {
        pasting: Pasting,
        own: Own,
    }

    /// What "the program in front" does when ⌘V is pressed.
    type Program = fn(&NSPasteboard) -> Result<(), PasteError>;

    fn desk(main: fn() -> bool, program: Program) -> Desk {
        desk_with(main, |_, _| {}, program)
    }

    /// `let_go`: what happens while the modifiers are waited for.
    fn desk_with(
        main: fn() -> bool,
        let_go: impl Fn(&NSPasteboard, Instant) + Send + 'static,
        press: impl Fn(&NSPasteboard) -> Result<(), PasteError> + Send + 'static,
    ) -> Desk {
        desk_with_snips(Fake::new("").snips, main, let_go, press)
    }

    fn desk_with_snips(
        snips: Snips,
        main: fn() -> bool,
        let_go: impl Fn(&NSPasteboard, Instant) + Send + 'static,
        press: impl Fn(&NSPasteboard) -> Result<(), PasteError> + Send + 'static,
    ) -> Desk {
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        let name = own.0.name().to_string();
        let pasting = Pasting::with(snips, move |tell| {
            let board = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
            let (waiting, pressed) = (board.clone(), board.clone());
            let keys = Keys {
                allowed: Box::new(|| Ok(())),
                let_go: Box::new(move |by| {
                    let_go(&waiting, by);
                    true
                }),
                press: Box::new(move |_| press(&pressed)),
                front: Box::new(|| Some(1)),
                place: Box::new(|| None),
                copies: Box::new(|| false),
                now: Box::new(Instant::now),
            };
            (Board::new(board, tell, main), keys)
        })
        .unwrap();
        Desk { own, pasting }
    }

    fn copy(board: &NSPasteboard, text: &str) {
        board.clearContents();
        // SAFETY: a constant of the framework's.
        let kind = unsafe { NSPasteboardTypeString };
        assert!(board.setString_forType(&NSString::from_str(text), kind));
    }

    fn read(board: &NSPasteboard) -> Option<String> {
        // SAFETY: a constant of the framework's.
        board
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|t| t.to_string())
    }

    fn mine(desk: &Desk) -> bool {
        desk.own.has() == [[(TEXT.to_string(), b"mine".to_vec())]]
    }

    /// When the clipboard has gone back after a read, and the worker is idle.
    fn settle() {
        thread::sleep(Duration::from_millis(AFTER_READ_MS + 250));
    }

    #[test]
    fn a_paste_that_is_read_says_so_and_the_clipboard_goes_back() {
        // Read in the same process, the promise is kept on the reading thread.
        let desk = desk(
            || true,
            |board| {
                assert_eq!(read(board).as_deref(), Some("проба"));
                Ok(())
            },
        );
        let began = Instant::now();
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        assert!(began.elapsed() < Duration::from_secs(2));
        settle();
        assert!(mine(&desk));
        // And again.
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        settle();
        assert!(mine(&desk));
    }

    #[test]
    fn a_paste_no_one_reads_says_so_and_the_clipboard_is_back_by_then() {
        let desk = desk(|| true, |_| Ok(()));
        let began = Instant::now();
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::NotRead));
        assert!(began.elapsed() >= Duration::from_millis(READ_WAIT_MS));
        assert!(mine(&desk));
    }

    #[test]
    fn without_a_promise_the_paste_is_given_half_a_second() {
        let desk = desk(|| false, |_| Ok(()));
        let began = Instant::now();
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        assert!(began.elapsed() >= Duration::from_millis(BLIND_MS));
        assert!(began.elapsed() < Duration::from_millis(READ_WAIT_MS));
        assert!(mine(&desk));
    }

    #[test]
    fn a_press_that_fails_gives_the_clipboard_back() {
        let desk = desk(|| true, |_| Err(PasteError::NotAllowed));
        assert_eq!(desk.pasting.paste("проба"), Err(PasteError::NotAllowed));
        assert!(mine(&desk));
    }

    #[test]
    fn a_copy_made_while_the_paste_is_awaited_stays() {
        let desk = desk(
            || true,
            |board| {
                copy(board, "their new copy");
                Ok(())
            },
        );
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::NotRead));
        assert_eq!(read(&desk.own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn the_modifiers_are_waited_for_when_the_text_is_there_right_before_the_press() {
        let (tell, told) = channel();
        let told_too = tell.clone();
        let desk = desk_with(
            || true,
            move |board, _| {
                let types = board.types().unwrap();
                let ours = types.iter().any(|t| t.to_string() == MARKS[0]);
                tell.send(if ours { "waits" } else { "waits too early" })
                    .unwrap();
            },
            move |board| {
                told_too.send("presses").unwrap();
                read(board);
                Ok(())
            },
        );
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        assert_eq!(told.try_iter().collect::<Vec<_>>(), ["waits", "presses"]);
    }

    #[test]
    fn a_copy_made_before_the_press_is_not_pasted_and_goes_back() {
        let copies = Mutex::new(vec!["their new copy"]);
        let desk = desk_with(
            || true,
            move |board, _| {
                if let Some(text) = copies.lock().unwrap().pop() {
                    copy(board, text);
                }
            },
            |board| {
                assert_eq!(read(board).as_deref(), Some("проба"));
                Ok(())
            },
        );
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        // Theirs, not what was there before it.
        settle();
        assert_eq!(read(&desk.own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn copies_made_before_both_presses_end_the_paste() {
        let copies = Mutex::new(vec!["second", "first"]);
        let (tell, told) = channel();
        let desk = desk_with(
            || true,
            move |board, _| {
                if let Some(text) = copies.lock().unwrap().pop() {
                    copy(board, text);
                }
            },
            move |_| {
                tell.send(()).unwrap();
                Ok(())
            },
        );
        assert_eq!(desk.pasting.paste("проба"), Err(PasteError::Busy));
        assert!(told.try_recv().is_err(), "nothing was pressed");
        assert_eq!(read(&desk.own.0).as_deref(), Some("second"));
    }

    /// A place that is right until `left` is set, and tells when it is asked about.
    fn place(left: &Arc<AtomicBool>, asked: &Sender<&'static str>) -> Place {
        let (left, asked) = (Arc::clone(left), asked.clone());
        Place::Made(Arc::new(move || {
            asked.send("looks").unwrap();
            !left.load(Ordering::SeqCst)
        }))
    }

    #[test]
    fn a_text_for_a_window_is_pasted_there_after_a_look_right_before_the_press() {
        let (tell, told) = channel();
        let (waits, presses) = (tell.clone(), tell.clone());
        let desk = desk_with(
            || true,
            move |_, _| waits.send("waits").unwrap(),
            move |board| {
                presses.send("presses").unwrap();
                assert_eq!(read(board).as_deref(), Some("проба"));
                Ok(())
            },
        );
        let place = place(&Arc::default(), &tell);
        assert_eq!(desk.pasting.paste_into("проба", place), Ok(Landed::Read));
        let told: Vec<_> = told.try_iter().collect();
        assert_eq!(told, ["waits", "looks", "presses"]);
        settle();
        assert!(mine(&desk));
    }

    #[test]
    fn who_goes_to_another_window_while_the_keys_are_waited_for_gets_no_text_there() {
        for tries in [1, 2] {
            let left = Arc::new(AtomicBool::new(false));
            let (tell, told) = channel();
            let (leaves, presses) = (Arc::clone(&left), tell.clone());
            let turn = AtomicU32::new(0);
            let desk = desk_with(
                || true,
                move |board, _| {
                    // At the first of two they copy something, and it is tried again.
                    if turn.fetch_add(1, Ordering::SeqCst) + 1 == tries {
                        leaves.store(true, Ordering::SeqCst);
                    } else {
                        copy(board, "their new copy");
                    }
                },
                move |_| {
                    presses.send("presses").unwrap();
                    Ok(())
                },
            );
            let pasted = desk.pasting.paste_into("проба", place(&left, &tell));
            assert_eq!(pasted, Err(PasteError::Moved));
            assert!(told.try_iter().all(|what| what == "looks"));
            if tries == 1 {
                assert!(mine(&desk));
            } else {
                assert_eq!(read(&desk.own.0).as_deref(), Some("their new copy"));
            }
        }
    }

    #[test]
    fn a_look_that_takes_too_long_ends_the_paste() {
        let (press, pressed) = channel();
        let desk = desk_with(
            || true,
            |_, _| {},
            move |_| {
                press.send(()).unwrap();
                Ok(())
            },
        );
        let mut call = Call::now();
        call.at -= PRESSED_BY - Duration::from_millis(300);
        let (answer, answered) = channel();
        let paste = Event::Paste {
            text: "проба".into(),
            place: Some(Place::Made(Arc::new(|| {
                thread::sleep(Duration::from_millis(400));
                true
            }))),
            call,
            answer,
        };
        desk.pasting.tell.lock().unwrap().send(paste).unwrap();
        let answer = answered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(answer, Err(PasteError::Busy));
        assert!(pressed.try_recv().is_err(), "nothing was pressed");
    }

    #[test]
    fn both_tries_and_the_waiting_for_keys_fit_into_one_time() {
        let (tell, told) = channel();
        let (press, pressed) = channel();
        let copies = Mutex::new(vec!["first"]);
        let desk = desk_with(
            || true,
            move |board, by| {
                tell.send(by).unwrap();
                match copies.lock().unwrap().pop() {
                    Some(text) => copy(board, text),
                    // Held to the end.
                    None => thread::sleep(by.saturating_duration_since(Instant::now())),
                }
            },
            move |_| {
                press.send(()).unwrap();
                Ok(())
            },
        );
        // Asked for a while ago: 300 ms are left.
        let mut call = Call::now();
        call.at -= PRESSED_BY - Duration::from_millis(300);
        let by = call.at + PRESSED_BY;
        let (answer, answered) = channel();
        let paste = Event::Paste {
            text: "проба".into(),
            place: None,
            call,
            answer,
        };
        desk.pasting.tell.lock().unwrap().send(paste).unwrap();
        let answer = answered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(answer, Err(PasteError::Busy));
        let waits: Vec<_> = told.try_iter().collect();
        assert_eq!(waits.len(), 2);
        assert!(waits.iter().all(|&until| until <= by));
        assert!(pressed.try_recv().is_err(), "nothing was pressed");
        settle();
        assert_eq!(read(&desk.own.0).as_deref(), Some("first"));
    }

    /// The phrase alone, with nothing of Tyts's.
    fn copied(desk: &Desk) -> bool {
        desk.own.has() == [[(TEXT.to_string(), "фраза".as_bytes().to_vec())]]
    }

    #[test]
    fn a_copy_is_a_plain_one_and_stays() {
        let desk = desk(
            || true,
            |board| {
                read(board);
                Ok(())
            },
        );
        assert_eq!(desk.pasting.copy("фраза"), Ok(()));
        assert!(copied(&desk));
        // It is what goes back after the next paste.
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        settle();
        assert!(copied(&desk));
    }

    #[test]
    fn a_copy_right_after_a_paste_waits_for_it_and_stays() {
        let desk = desk(
            || true,
            |board| {
                read(board);
                Ok(())
            },
        );
        assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
        let began = Instant::now();
        assert_eq!(desk.pasting.copy("фраза"), Ok(()));
        // The program that has read the text finishes its paste first.
        assert!(began.elapsed() > Duration::from_millis(AFTER_READ_MS / 2));
        settle();
        assert!(copied(&desk));
    }

    #[test]
    fn a_copy_asked_for_during_a_paste_comes_after_it() {
        let desk = desk(|| true, |_| Ok(()));
        thread::scope(|scope| {
            let paste = scope.spawn(|| desk.pasting.paste("проба"));
            thread::sleep(Duration::from_millis(300));
            assert_eq!(desk.pasting.copy("фраза"), Ok(()));
            assert_eq!(paste.join().unwrap(), Ok(Landed::NotRead));
        });
        assert!(copied(&desk));
    }

    /// A copy the worker comes to only now.
    fn copies(desk: &Desk, call: Call) -> Receiver<Result<(), PasteError>> {
        let (answer, answered) = channel();
        let copy = Event::Copy {
            text: "фраза".into(),
            call,
            answer,
        };
        desk.pasting.tell.lock().unwrap().send(copy).unwrap();
        answered
    }

    #[test]
    fn a_copy_that_had_to_wait_too_long_leaves_the_newer_one() {
        let desk = desk_with(
            || true,
            |board, _| {
                thread::sleep(Duration::from_millis(400));
                copy(board, "their new copy");
            },
            |_| Ok(()),
        );
        let (answer, _answered) = channel();
        let paste = Event::Paste {
            text: "проба".into(),
            place: None,
            call: Call::now(),
            answer,
        };
        desk.pasting.tell.lock().unwrap().send(paste).unwrap();
        // The worker is busy for longer than is left.
        let mut call = Call::now();
        call.at -= COPIED_BY - Duration::from_millis(200);
        let answer = copies(&desk, call).recv_timeout(Duration::from_secs(5));
        assert_eq!(answer, Ok(Err(PasteError::Busy)));
        assert_eq!(read(&desk.own.0).as_deref(), Some("their new copy"));
    }

    #[test]
    fn a_call_given_up_does_nothing() {
        let desk = desk(|| true, |_| panic!("pressed"));
        let call = Call::now();
        call.give_up();
        let answer = copies(&desk, call.clone()).recv_timeout(Duration::from_secs(5));
        assert_eq!(answer, Ok(Err(PasteError::Busy)));
        let (answer, answered) = channel();
        let paste = Event::Paste {
            text: "проба".into(),
            place: None,
            call,
            answer,
        };
        desk.pasting.tell.lock().unwrap().send(paste).unwrap();
        let answer = answered.recv_timeout(Duration::from_secs(5));
        assert_eq!(answer, Ok(Err(PasteError::Busy)));
        settle();
        assert!(mine(&desk));
    }

    #[test]
    fn dropping_gives_the_clipboard_back_at_once() {
        let Desk { own, pasting } = desk(
            || true,
            |board| {
                read(board);
                Ok(())
            },
        );
        assert_eq!(pasting.paste("проба"), Ok(Landed::Read));
        let began = Instant::now();
        drop(pasting);
        assert!(began.elapsed() < Duration::from_millis(AFTER_READ_MS));
        assert_eq!(own.has(), [[(TEXT.to_string(), b"mine".to_vec())]]);
    }

    #[test]
    fn a_text_read_before_the_paste_is_no_paste() {
        let pressed = Instant::now();
        let before = pressed - Duration::from_millis(1);
        assert!(early(before, pressed));
        assert!(!early(pressed + Duration::from_millis(1), pressed));
    }

    // The window in front.

    // The selection.

    /// What the person or a program does, on the worker's own thread.
    type Act = Box<dyn FnOnce(&mut There, &NSPasteboard) + Send>;

    /// The program in front, as the tests set it.
    #[derive(Default)]
    struct There {
        /// What ⌘C copies, and after how many looks; 0 is at once.
        selected: Option<(&'static str, u32)>,
        front: i64,
        /// Of the program in front, as it tells it.
        window: Option<u32>,
        /// The person holds ⌘.
        holds: bool,
        pressed: Vec<Shortcut>,
        pasted: Option<String>,
        /// The program does not read what is pasted.
        ignores: bool,
        /// Each as the modifiers are waited for once more.
        waits: VecDeque<Act>,
        /// Each as a text is being written to the clipboard once more.
        writes: VecDeque<Act>,
        /// The worker's clock goes only as the tests say.
        time: Duration,
        /// How long the program takes to tell its window.
        window_takes: Duration,
        /// How long the system then takes to tell whether the clipboard has changed.
        count_takes: Duration,
        window_told: bool,
        /// Each after so many more looks at what is in front: a busy computer looks seldom, and in
        /// time alone an act could pass unseen. That look still tells of what was before.
        acts: Vec<(u32, Act)>,
    }

    impl There {
        fn after(
            &mut self,
            looks: u32,
            act: impl FnOnce(&mut There, &NSPasteboard) + Send + 'static,
        ) {
            self.acts.push((looks, Box::new(act)));
        }

        fn look(&mut self, board: &NSPasteboard) -> i64 {
            let front = self.front;
            let (due, left) = std::mem::take(&mut self.acts)
                .into_iter()
                .partition(|(looks, _)| *looks == 0);
            self.acts = left;
            for (looks, _) in &mut self.acts {
                *looks -= 1;
            }
            for (_, act) in due {
                act(self, board);
            }
            front
        }
    }

    impl Pasting {
        fn selection(&self) -> Result<Option<String>, PasteError> {
            Ok(self.selected()?.map(|selected| selected.text))
        }
    }

    fn copies_theirs(_: &mut There, board: &NSPasteboard) {
        copy(board, "theirs");
    }

    struct Field {
        desk: Desk,
        there: Arc<Mutex<There>>,
    }

    thread_local! {
        /// On the worker's thread.
        static WHILE_WRITING: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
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

    const LONGER: Duration = SHORT.saturating_add(Duration::from_millis(1));

    impl Field {
        fn new(selected: Option<(&'static str, u32)>) -> Field {
            let there = Arc::new(Mutex::new(There {
                selected,
                front: 1,
                window: Some(10),
                ..There::default()
            }));
            let own = Own::new();
            own.put(&[&[(TEXT, b"mine")]]);
            let pasting = Field::start(&own, &there);
            Field {
                desk: Desk { own, pasting },
                there,
            }
        }

        fn start(own: &Own, there: &Arc<Mutex<There>>) -> Pasting {
            let name = own.0.name().to_string();
            let its = Arc::clone(there);
            Pasting::with(Fake::new("").snips, move |tell| {
                let board = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
                let (pressed, front, copies) = (its.clone(), its.clone(), its.clone());
                let (of_keys, looked, waited) = (board.clone(), board.clone(), board.clone());
                let (waits, writes) = (its.clone(), its.clone());
                let (clock, counts) = (its.clone(), its.clone());
                let (windows, began) = (its, Instant::now());
                WHILE_COUNTING.set(Some(Box::new(move || {
                    let mut there = counts.lock().unwrap();
                    if std::mem::take(&mut there.window_told) {
                        let takes = there.count_takes;
                        there.time += takes;
                    }
                })));
                let keys = Keys {
                    allowed: Box::new(|| Ok(())),
                    let_go: Box::new(move |_| {
                        let mut there = waits.lock().unwrap();
                        if let Some(act) = there.waits.pop_front() {
                            act(&mut there, &waited);
                        }
                        true
                    }),
                    press: Box::new(move |shortcut| {
                        let mut there = pressed.lock().unwrap();
                        there.pressed.push(shortcut);
                        match (shortcut, there.selected) {
                            (Shortcut::Copy, Some((text, 0))) => copy(&of_keys, text),
                            (Shortcut::Copy, Some((text, looks))) => {
                                there.after(looks, move |_, board| copy(board, text));
                            }
                            (Shortcut::Paste, _) if !there.ignores => {
                                there.pasted = read(&of_keys);
                            }
                            _ => {}
                        }
                        Ok(())
                    }),
                    front: Box::new(move || Some(front.lock().unwrap().look(&looked))),
                    place: Box::new(move || {
                        let was = windows.lock().unwrap().window;
                        let its = Arc::clone(&windows);
                        let is_there = move || {
                            let mut there = its.lock().unwrap();
                            let takes = there.window_takes;
                            there.time += takes;
                            there.window_told = true;
                            was.is_some() && there.window == was
                        };
                        Some(Place::Made(Arc::new(is_there)))
                    }),
                    copies: Box::new(move || copies.lock().unwrap().holds),
                    now: Box::new(move || began + clock.lock().unwrap().time),
                };
                let wrote = board.clone();
                WHILE_WRITING.set(Some(Box::new(move || {
                    let mut there = writes.lock().unwrap();
                    if let Some(act) = there.writes.pop_front() {
                        act(&mut there, &wrote);
                    }
                })));
                let main_answers = || {
                    WHILE_WRITING.with_borrow(|act| act.as_ref().unwrap()());
                    true
                };
                (Board::new(board, tell, main_answers), keys)
            })
            .unwrap()
        }

        fn selected(&self) -> Selection {
            self.desk.pasting.selected().unwrap().unwrap()
        }

        fn replace(&self, was: &Selection) -> Result<Replaced, PasteError> {
            self.desk.pasting.replace("привет", was)
        }

        /// What happens as the modifiers are waited for: before ⌘C, then before ⌘V.
        fn waits<const N: usize>(&self, acts: [Act; N]) {
            self.there().waits = acts.into();
        }

        /// Nothing was pasted, and what the person had is back.
        fn is_as_it_was(&self) {
            assert_eq!(self.there().pasted, None);
            assert!(!self.there().pressed.contains(&Shortcut::Paste));
            comes_back(&self.desk);
        }

        fn there(&self) -> MutexGuard<'_, There> {
            self.there.lock().unwrap()
        }
    }

    /// Waited for, but not for long. How long exactly is not told: the computer may be busy.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let by = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < by, "{what}");
            thread::sleep(LOOK);
        }
    }

    fn comes_back(desk: &Desk) {
        until("the clipboard has not gone back", || mine(desk));
    }

    #[test]
    fn a_selection_is_read_and_the_clipboard_goes_back() {
        for looks in [0, 1] {
            let field = Field::new(Some(("ghbdtn\r\n", looks)));
            let text = field.desk.pasting.selection();
            assert_eq!(text, Ok(Some("ghbdtn\r\n".into())));
            assert_eq!(field.there().pressed, [Shortcut::Copy]);
            comes_back(&field.desk);
        }
    }

    #[test]
    fn quitting_right_after_a_selection_gives_the_clipboard_back() {
        let field = Field::new(Some(("text", 0)));
        assert!(field.desk.pasting.selection().unwrap().is_some());
        let Desk { own, pasting } = field.desk;
        drop(pasting);
        assert_eq!(own.has(), [[(TEXT.to_string(), b"mine".to_vec())]]);
    }

    #[test]
    fn nothing_selected_is_none_and_a_copy_that_comes_late_is_taken_back() {
        let field = Field::new(None);
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        assert!(mine(&field.desk));
        field.after(1, |_, board| copy(board, "late"));
        field.acts();
        comes_back(&field.desk);
    }

    #[test]
    fn a_copy_of_the_persons_after_nothing_was_selected_stays() {
        let field = Field::new(None);
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.there().holds = true;
        copy(&field.desk.own.0, "theirs");
        thread::sleep(Duration::from_millis(LATE_COPY_MS + 200));
        assert_eq!(read(&field.desk.own.0).as_deref(), Some("theirs"));
    }

    #[test]
    fn a_copy_of_the_persons_right_after_a_selection_stays() {
        let field = Field::new(Some(("text", 0)));
        assert!(field.desk.pasting.selection().unwrap().is_some());
        copy(&field.desk.own.0, "theirs");
        thread::sleep(Duration::from_millis(GOES_ON_MS + 200));
        assert_eq!(read(&field.desk.own.0).as_deref(), Some("theirs"));
    }

    impl Field {
        /// See `There::acts`.
        fn after(&self, looks: u32, act: impl FnOnce(&mut There, &NSPasteboard) + Send + 'static) {
            self.there().after(looks, act);
        }

        /// Waits until all is done.
        fn acts(&self) {
            until("the worker does not look", || self.there().acts.is_empty());
        }

        /// The copy there is the person's: it is not given for the selection, and stays.
        fn leaves(&self, text: &str) {
            self.acts();
            thread::sleep(Duration::from_millis(LATE_COPY_MS + 200));
            assert_eq!(read(&self.desk.own.0).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_copy_made_in_another_program_meanwhile_is_the_persons() {
        let field = Field::new(None);
        field.after(2, |there, board| {
            there.front = 2;
            copy(board, "theirs");
        });
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.leaves("theirs");
    }

    #[test]
    fn a_copy_made_after_a_visit_to_another_program_is_the_persons() {
        let field = Field::new(None);
        field.after(1, |there, _| there.front = 2);
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.there().front = 1;
        copy(&field.desk.own.0, "theirs");
        field.leaves("theirs");
    }

    #[test]
    fn a_copy_made_with_cmd_meanwhile_is_the_persons() {
        let field = Field::new(None);
        field.after(2, |there, board| {
            there.holds = true;
            copy(board, "theirs");
        });
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.leaves("theirs");
    }

    /// The program puts the text there when the keys are up already.
    #[test]
    fn a_copy_that_comes_after_cmd_was_let_go_is_still_the_persons() {
        for late in [false, true] {
            let field = Field::new(None);
            let selection = || assert_eq!(field.desk.pasting.selection(), Ok(None));
            if late {
                selection();
            }
            field.after(1, |there, _| there.holds = true);
            field.after(2, |there, _| there.holds = false);
            field.after(3, copies_theirs);
            if !late {
                selection();
            }
            field.leaves("theirs");
        }
    }

    fn goes_and_copies(there: &mut There, board: &NSPasteboard) {
        there.front = 2;
        copy(board, "theirs");
    }

    /// Between any two looks of the worker, and right before it reads the text.
    #[test]
    fn a_copy_made_as_the_selection_is_read_is_the_persons() {
        let mut read_first = 0;
        for looks in 1..12 {
            let field = Field::new(Some(("text", 0)));
            field.after(looks, goes_and_copies);
            let selection = field.desk.pasting.selection().unwrap();
            let copied = field.there().acts.is_empty();
            let Desk { own, pasting } = field.desk;
            drop(pasting);
            if copied {
                assert_eq!(selection, None, "{looks}");
                assert_eq!(read(&own.0).as_deref(), Some("theirs"), "{looks}");
            } else {
                read_first += 1;
                assert_eq!(selection.as_deref(), Some("text"));
            }
        }
        assert!((1..10).contains(&read_first), "{read_first}");
    }

    #[test]
    fn a_copy_made_right_before_the_press_is_what_goes_back() {
        let field = Field::new(Some(("text", 0)));
        field.after(0, goes_and_copies);
        let selection = field.desk.pasting.selection();
        assert_eq!(selection, Ok(Some("text".into())));
        let Desk { own, pasting } = field.desk;
        drop(pasting);
        assert_eq!(read(&own.0).as_deref(), Some("theirs"));
    }

    #[test]
    fn what_the_person_does_right_after_a_copy_counts_too() {
        let does: [fn(&mut There); 2] = [|there| there.front = 2, |there| there.holds = true];
        for does in does {
            let field = Field::new(Some(("text", 1)));
            // The copy is counted from the press, which is after a look.
            field.after(3, move |there, _| does(there));
            assert_eq!(field.desk.pasting.selection(), Ok(None));
            field.leaves("text");
        }
    }

    /// The key of the action may have ⌘ in it, and the person be slow to let it go.
    #[test]
    fn cmd_held_since_before_the_press_is_no_copy_of_the_persons() {
        for looks in [0, 1] {
            let field = Field::new(Some(("text", looks)));
            field.there().holds = true;
            assert_eq!(field.desk.pasting.selection(), Ok(Some("text".into())));
            comes_back(&field.desk);
        }
        // Let go and pressed again, it is.
        let field = Field::new(None);
        field.there().holds = true;
        field.after(1, |there, _| there.holds = false);
        field.after(3, |there, board| {
            there.holds = true;
            copy(board, "theirs");
        });
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.leaves("theirs");
    }

    #[test]
    fn a_late_copy_from_another_program_is_the_persons() {
        let field = Field::new(None);
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.after(1, |there, _| there.front = 2);
        field.after(2, |_, _| {}); // the look that tells of it
        field.acts();
        // Back again, too.
        field.there().front = 1;
        copy(&field.desk.own.0, "theirs");
        field.leaves("theirs");
        drop(field); // the tests take turns

        let field = Field::new(None);
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        field.after(1, copies_theirs);
        field.after(2, |there, _| there.front = 2);
        field.leaves("theirs");
    }

    #[test]
    fn a_copied_picture_is_no_text_and_goes_away() {
        let field = Field::new(None);
        field.after(2, |_, board| {
            board.clearContents();
            let data = NSData::with_bytes(&[1, 2, 3]);
            board.setData_forType(Some(&data), &NSString::from_str("public.tiff"));
        });
        assert_eq!(field.desk.pasting.selection(), Ok(None));
        comes_back(&field.desk);
    }

    #[test]
    fn a_selection_is_replaced_and_selected_again() {
        let field = Field::new(Some(("ghbdtn", 0)));
        for _ in 0..2 {
            let was = field.selected();
            assert_eq!(field.replace(&was), Ok(Replaced::Selected));
            let mut there = field.there();
            assert_eq!(there.pasted.take().as_deref(), Some("привет"));
            let pressed = std::mem::take(&mut there.pressed);
            let copy = Shortcut::Copy;
            assert_eq!(
                pressed,
                [copy, copy, Shortcut::Paste, Shortcut::SelectBack(6)]
            );
        }
        comes_back(&field.desk);
    }

    #[test]
    fn a_text_that_arrows_may_miss_is_pasted_and_not_selected() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        let replaced = field.desk.pasting.replace("😀", &was);
        assert_eq!(replaced, Ok(Replaced::NotSelected));
        let there = field.there();
        assert_eq!(there.pasted.as_deref(), Some("😀"));
        assert_eq!(there.pressed.last(), Some(&Shortcut::Paste));
    }

    #[test]
    fn who_leaves_right_after_the_paste_gets_no_arrows() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.waits([
            Box::new(|_, _| {}),
            Box::new(|_, _| {}),
            Box::new(|there, _| there.window = Some(20)),
        ]);
        assert_eq!(field.replace(&was), Ok(Replaced::NotSelected));
        assert_eq!(field.there().pressed.last(), Some(&Shortcut::Paste));
    }

    #[test]
    fn a_program_that_takes_no_text_is_told() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().ignores = true;
        assert_eq!(field.replace(&was), Ok(Replaced::NotRead));
        assert_eq!(field.there().pressed.last(), Some(&Shortcut::Paste));
        comes_back(&field.desk);
    }

    #[test]
    fn another_selection_does_not_take_the_place_of_the_first() {
        let field = Field::new(Some(("first", 0)));
        let was = field.selected();
        {
            let mut there = field.there();
            (there.selected, there.window) = (Some(("second", 0)), Some(20));
        }
        assert_eq!(field.selected().text(), "second");
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.is_as_it_was();
        {
            let mut there = field.there();
            (there.selected, there.window) = (Some(("first", 0)), Some(10));
        }
        assert_eq!(field.replace(&was), Ok(Replaced::Selected));
    }

    #[test]
    fn a_selection_is_read_only_in_its_window() {
        let field = Field::new(Some(("x", 0)));
        let there = Arc::clone(&field.there);
        let place = move || {
            let there = Arc::clone(&there);
            Place::Made(Arc::new(move || there.lock().unwrap().window == Some(10)))
        };
        let read = field.desk.pasting.selected_in(place()).unwrap().unwrap();
        assert_eq!(read.text(), "x");
        assert_eq!(field.replace(&read), Ok(Replaced::Selected));
        comes_back(&field.desk);
        field.there().pressed.clear();
        // The person goes to another window while the modifiers are waited for.
        field.waits([Box::new(|there, _| there.window = Some(11))]);
        let read = field.desk.pasting.selected_in(place());
        assert_eq!(read.err(), Some(PasteError::Moved));
        assert!(field.there().pressed.is_empty());
        comes_back(&field.desk);
    }

    #[test]
    fn who_leaves_before_the_copy_comes_is_told_apart_from_nothing_selected() {
        for leaves in [true, false] {
            let field = Field::new(None);
            if leaves {
                field.after(1, |there, _| there.front = 2);
            }
            let place = Place::Made(Arc::new(|| true));
            let read = field.desk.pasting.selected_in(place);
            if leaves {
                assert_eq!(read.err(), Some(PasteError::Moved));
            } else {
                assert!(read.unwrap().is_none());
            }
            assert_eq!(field.there().pressed, [Shortcut::Copy]);
            field.is_as_it_was();
        }
    }

    #[test]
    fn a_text_of_a_program_that_does_not_tell_its_window_is_read_and_not_replaced() {
        let field = Field::new(Some(("x", 0)));
        for is_there in [true, false] {
            field.there().pressed.clear();
            let place = Place::Unnamed(Arc::new(move || is_there));
            let read = field.desk.pasting.selected_in(place);
            if is_there {
                let read = read.unwrap().unwrap();
                assert_eq!(read.text(), "x");
                assert_eq!(field.replace(&read), Err(PasteError::Moved));
                assert_eq!(field.there().pressed, [Shortcut::Copy]);
            } else {
                assert_eq!(read.err(), Some(PasteError::Moved));
                assert!(field.there().pressed.is_empty());
            }
            field.is_as_it_was();
        }
    }

    #[test]
    fn a_selection_outlives_its_paster() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        let Field {
            desk: Desk { own, pasting },
            there,
        } = field;
        drop(pasting);
        let pasting = Field::start(&own, &there);
        let desk = Desk { own, pasting };
        let field = Field { desk, there };
        assert_eq!(field.replace(&was), Ok(Replaced::Selected));
        comes_back(&field.desk);
    }

    #[test]
    fn who_goes_to_another_window_while_the_keys_are_waited_for_keeps_the_text_there() {
        let nothing = || -> Act { Box::new(|_, _| {}) };
        let leaves = || -> Act { Box::new(|there, _| there.window = Some(20)) };
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().pressed.clear();
        // Before the look at the selection nothing is pressed there, not even ⌘C.
        field.waits([leaves()]);
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        assert!(field.there().pressed.is_empty());
        field.is_as_it_was();
        field.there().window = Some(10);
        field.waits([nothing(), leaves()]);
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.is_as_it_was();
    }

    #[test]
    fn every_try_looks_at_the_window_and_at_the_selection_anew() {
        let changes: [fn(&mut There); 2] = [
            |there| there.window = Some(20),
            |there| there.selected = Some(("y", 0)),
        ];
        for change in changes {
            let field = Field::new(Some(("x", 0)));
            let was = field.selected();
            // The person copies something right before ⌘V, and it is tried again.
            field.waits([
                Box::new(|_, _| {}),
                Box::new(copies_theirs),
                Box::new(move |there, _| change(there)),
            ]);
            assert_eq!(field.replace(&was), Err(PasteError::Moved));
            assert_eq!(field.there().pasted, None);
            let back = || read(&field.desk.own.0).as_deref() == Some("theirs");
            until("their copy has not gone back", back);
        }
    }

    #[test]
    fn a_text_is_not_pasted_over_another_selection_of_the_same_window() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().selected = Some(("y", 1));
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.is_as_it_was();
    }

    #[test]
    fn a_selection_that_is_gone_is_not_replaced_and_a_late_copy_is_taken_back() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().selected = None;
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.after(1, |_, board| copy(board, "late"));
        field.acts();
        field.is_as_it_was();
    }

    #[test]
    fn keys_pressed_after_the_look_make_it_look_again() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        let selects = |there: &mut There, _: &NSPasteboard| {
            there.time += LONGER; // Shift is held, with an arrow
            there.selected = Some(("xy", 0));
        };
        field.waits([Box::new(|_, _| {}), Box::new(selects)]);
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.is_as_it_was();
    }

    #[test]
    fn a_clipboard_that_took_long_or_changed_makes_it_look_again() {
        let another = |there: &mut There| there.selected = Some(("y", 0));
        let slow = move |there: &mut There, _: &NSPasteboard| {
            another(there);
            there.time += LONGER;
        };
        let changed = move |there: &mut There, board: &NSPasteboard| {
            another(there);
            copy(board, "theirs");
        };
        let writes: [(Act, &str); 2] = [(Box::new(slow), "mine"), (Box::new(changed), "theirs")];
        for (write, has) in writes {
            let field = Field::new(Some(("x", 0)));
            let was = field.selected();
            field.there().writes = [write].into();
            assert_eq!(field.replace(&was), Err(PasteError::Moved));
            assert_eq!(field.there().pasted, None);
            let back = || read(&field.desk.own.0).as_deref() == Some(has);
            until("the clipboard has not gone back", back);
        }
    }

    /// Only the time is lost.
    #[test]
    fn a_clipboard_that_took_long_once_does_not_stop_it() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().writes = [Box::new(|there: &mut There, _: &NSPasteboard| {
            there.time += LONGER;
        }) as Act]
        .into();
        assert_eq!(field.replace(&was), Ok(Replaced::Selected));
        comes_back(&field.desk);
    }

    #[test]
    fn a_program_that_always_tells_its_window_late_is_left_alone() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().window_takes = LONGER;
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        // Each look is a ⌘C, and nothing else was pressed.
        assert_eq!(field.there().pressed, [Shortcut::Copy; 1 + LOOKS as usize]);
        field.is_as_it_was();
        // In time, if only just.
        field.there().window_takes = SHORT;
        assert_eq!(field.replace(&was), Ok(Replaced::Selected));
    }

    /// The last thing that is asked before the press.
    #[test]
    fn a_system_that_tells_of_the_clipboard_late_is_waited_for_in_the_same_time() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.there().window_takes = SHORT - Duration::from_millis(1);
        field.there().count_takes = Duration::from_millis(10);
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        assert_eq!(field.there().pressed, [Shortcut::Copy; 1 + LOOKS as usize]);
        field.is_as_it_was();
        field.there().count_takes = Duration::from_millis(1);
        assert_eq!(field.replace(&was), Ok(Replaced::Selected));
    }

    #[test]
    fn a_dictated_text_is_pasted_however_slow_the_computer_is() {
        let field = Field::new(None);
        let there = Arc::clone(&field.there);
        let place = Place::Made(Arc::new(move || {
            there.lock().unwrap().time += LONGER * 20;
            true
        }));
        let pasted = field.desk.pasting.paste_into("привет", place);
        assert!(pasted.is_ok(), "{pasted:?}");
        assert_eq!(field.there().time, LONGER * 20);
        assert_eq!(field.there().pressed, [Shortcut::Paste]);
        assert_eq!(field.there().pasted.as_deref(), Some("привет"));
        comes_back(&field.desk);
    }

    #[test]
    fn no_time_to_look_is_no_paste() {
        let field = Field::new(Some(("x", 0)));
        let was = field.selected();
        field.waits([Box::new(|_, _| thread::sleep(PRESSED_BY))]);
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        field.is_as_it_was();
    }

    #[test]
    fn a_text_from_an_unknown_window_is_told_and_not_replaced() {
        let field = Field::new(Some(("x", 0)));
        field.there().window = None;
        let was = field.selected();
        assert_eq!(was.text(), "x");
        assert_eq!(field.replace(&was), Err(PasteError::Moved));
        assert_eq!(field.there().pressed, [Shortcut::Copy]);
        field.is_as_it_was();
    }

    fn seen(pid: i64, layer: i64, x: f64, width: f64) -> Seen {
        let origin = CGPoint { x, y: 25.0 };
        let size = CGSize {
            width,
            height: 400.0,
        };
        let bounds = CGRect { origin, size };
        Seen {
            number: 1,
            pid,
            layer,
            alpha: 1.0,
            bounds,
        }
    }

    #[test]
    fn the_window_in_front_is_the_first_plain_one_of_another_program() {
        let windows = [
            seen(5, 25, 0.0, 30.0),  // the menu bar's
            seen(1, 0, 10.0, 500.0), // Tyts's own
            Seen {
                alpha: 0.0,
                ..seen(6, 0, 20.0, 500.0)
            },
            seen(7, 0, 30.0, 1.0), // a helper's, one point wide
            seen(8, 0, 40.0, 500.0),
            seen(9, 0, 50.0, 500.0),
        ];
        assert_eq!(in_front(&windows, 1), Some(windows[4].bounds));
        assert_eq!(in_front(&windows[..4], 1), None);
    }

    #[test]
    fn a_place_is_told_in_whole_points() {
        assert_eq!(
            whole(seen(1, 0, -1440.5, 800.0).bounds),
            Rect {
                x: -1441,
                y: 25,
                width: 800,
                height: 400
            }
        );
    }

    #[test]
    fn asking_for_the_window_in_front_works() {
        if let Some(window) = front_window() {
            assert!(window.width > 0 && window.height > 0);
        }
    }

    fn is_cancelled(snip: Result<Snip, SnipError>) -> bool {
        matches!(snip, Ok(Snip::Cancelled))
    }

    /// The system's selection lies over all windows, and would take ⌘V.
    #[test]
    fn a_text_dictated_during_a_selection_ends_it_and_lands() {
        let Fake { snips, folder } = Fake::new(WAITS);
        let folder = Arc::new(folder);
        let seen = folder.clone();
        let desk = desk_with_snips(
            snips,
            || true,
            |_, _| {},
            move |board| {
                assert_eq!(seen.left(), 0, "the selection is still there");
                assert_eq!(read(board).as_deref(), Some("проба"));
                Ok(())
            },
        );
        thread::scope(|scope| {
            let snip = scope.spawn(|| is_cancelled(desk.pasting.snip()));
            folder.waits_for("started");
            assert_eq!(desk.pasting.paste("проба"), Ok(Landed::Read));
            assert!(snip.join().unwrap());
        });
        comes_back(&desk);
    }

    /// The one who selects holds the `Pasting`: it is dropped after that.
    #[test]
    fn quitting_ends_a_selection() {
        let Fake { snips, folder } = Fake::new(WAITS);
        let desk = desk_with_snips(snips, || true, |_, _| {}, |_| Ok(()));
        let pasting = Arc::new(desk.pasting);
        let selecting = pasting.clone();
        let snip = thread::spawn(move || is_cancelled(selecting.snip()));
        folder.waits_for("started");
        let began = Instant::now();
        pasting.cancel_snip();
        assert!(snip.join().unwrap());
        assert_eq!(folder.left(), 0);
        drop(pasting);
        assert!(began.elapsed() < LAST_WAIT);
    }

    #[test]
    fn a_selection_asked_for_during_a_paste_begins_after_it() {
        let Fake { snips, folder } = Fake::new("printf picture > \"$3\"");
        let folder = Arc::new(folder);
        let seen = folder.clone();
        let (began, begun) = channel();
        let desk = desk_with_snips(
            snips,
            || true,
            move |_, _| {
                began.send(()).unwrap();
                thread::sleep(Duration::from_millis(400));
            },
            move |board| {
                assert_eq!(seen.left(), 0, "the selection has begun");
                read(board);
                Ok(())
            },
        );
        thread::scope(|scope| {
            let paste = scope.spawn(|| desk.pasting.paste("проба"));
            begun.recv().unwrap();
            assert!(matches!(desk.pasting.snip(), Ok(Snip::Picture(_))));
            assert_eq!(paste.join().unwrap(), Ok(Landed::Read));
        });
    }
}
