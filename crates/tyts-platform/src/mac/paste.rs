//! ⌘V with a text that is only promised to the pasteboard: the system asks for it when a program
//! reads it, and that tells Tyts that the paste has landed.
//!
//! The system asks on the main thread, whatever thread promised. Refusing the reader is no use:
//! the next one is then told that there is nothing. And a Mac does not say who reads.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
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
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGEvent, CGEventField,
    CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGGetActiveDisplayList,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSData, NSString};

use super::access::access;
use crate::clipguard::{
    AFTER_READ_MS, Clipboard, Guard, Marks, To, Took, Trouble, any_data, can_go_back, written,
};
use crate::paste::{ANSWERED_BY, COPIED_BY, Call, LAST_WAIT, LET_GO, PASTES, PRESSED_BY};
use crate::{Access, Landed, PasteError, Permission, Rect, marks};

/// The V key, by its place: ⌘V then works in a layout without Latin letters too.
const V: u16 = 9;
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
        call: Call,
        answer: Sender<Result<Landed, PasteError>>,
    },
    Copy {
        text: String,
        call: Call,
        answer: Sender<Result<(), PasteError>>,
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
}

impl Pasting {
    pub fn start() -> Result<Pasting, PasteError> {
        Pasting::with(|tell| {
            let board = Board::new(NSPasteboard::generalPasteboard(), tell, main_answers);
            let keys = Keys {
                allowed: Box::new(allowed),
                let_go: Box::new(let_go),
                press: Box::new(press),
            };
            (board, keys)
        })
    }

    /// `build` runs on the new thread.
    fn with(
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
                };
                worker.run();
            })
            .map_err(|e| PasteError::System(e.raw_os_error().unwrap_or(0)))?;
        Ok(Pasting {
            tell: Mutex::new(tell),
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
    /// Waits until the person lets go of the modifiers, or until then.
    let_go: Box<dyn FnMut(Instant)>,
    press: Box<dyn FnMut() -> Result<(), PasteError>>,
}

struct Worker {
    guard: Guard<Board>,
    events: Receiver<Event>,
    began: Instant,
    keys: Keys,
}

impl Worker {
    fn run(mut self) {
        loop {
            let event = match self.guard.due() {
                Some(due) => self.events.recv_timeout(self.until(due)).ok(),
                None => self.events.recv().ok(),
            };
            let goes_on = autoreleasepool(|_| self.take(event));
            if !goes_on {
                return;
            }
        }
    }

    fn take(&mut self, event: Option<Event>) -> bool {
        match event {
            Some(Event::Paste { text, call, answer }) => {
                let _ = answer.send(self.paste(&text, &call)); // no one waits any more
            }
            Some(Event::Copy { text, call, answer }) => {
                let _ = answer.send(self.copy(&text, &call)); // no one waits any more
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

    fn copy(&mut self, text: &str, call: &Call) -> Result<(), PasteError> {
        // The program that has just read a pasted text finishes its paste first.
        if let Some(due) = self.guard.due() {
            thread::sleep(self.until(due).min(Duration::from_millis(AFTER_READ_MS)));
        }
        Ok(self.guard.copy(text, || call.is_wanted(COPIED_BY))?)
    }

    fn paste(&mut self, text: &str, call: &Call) -> Result<Landed, PasteError> {
        (self.keys.allowed)()?;
        match self.borrow_and_press(text, call) {
            Ok(pressed) => Ok(self.wait_for_the_read(pressed)),
            Err(e) => {
                // Kept for later when it cannot go back now.
                self.guard.release(Some(0), self.now());
                self.put_back_in_time();
                Err(e)
            }
        }
    }

    /// Gives when ⌘V was pressed.
    fn borrow_and_press(&mut self, text: &str, call: &Call) -> Result<Instant, PasteError> {
        let by = call.at + PRESSED_BY;
        let in_time = || {
            if call.is_wanted(PRESSED_BY) {
                Ok(())
            } else {
                Err(PasteError::Busy)
            }
        };
        for _ in 0..PASTES {
            self.guard.hold()?;
            in_time()?;
            self.guard.write(text, true)?;
            in_time()?;
            // Right before the press: a key that went down while the clipboard was being read
            // counts too. One held longer does not stop the paste, or the phrase would not be
            // typed: Tyts's own events say that ⌘ alone is down.
            (self.keys.let_go)(by.min(Instant::now() + LET_GO));
            in_time()?;
            // Else the program in front would get what the person has just copied. As with a
            // write, a copy made between this look and the press cannot be seen.
            if self.guard.is_ours() {
                let pressed = Instant::now();
                (self.keys.press)()?;
                self.guard.pasted();
                return Ok(pressed);
            }
        }
        Err(PasteError::Busy)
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

fn let_go(by: Instant) {
    let held = || CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState) & MODIFIERS;
    while !held().is_empty() && Instant::now() < by {
        thread::sleep(Duration::from_millis(15));
    }
}

fn press() -> Result<(), PasteError> {
    for key in command_v().ok_or(PasteError::System(0))? {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&key));
    }
    Ok(())
}

fn command_v() -> Option<[CFRetained<CGEvent>; 2]> {
    let key = |down| {
        let key = CGEvent::new_keyboard_event(None, V, down)?;
        CGEvent::set_flags(Some(&key), CGEventFlags::MaskCommand);
        CGEvent::set_integer_value_field(
            Some(&key),
            CGEventField::EventSourceUserData,
            marks::PASTE.into(),
        );
        Some(key)
    };
    Some([key(true)?, key(false)?])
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
    pub pid: i64,
    pub layer: i64,
    pub alpha: f64,
    /// In points, from the top left of the main screen.
    pub bounds: CGRect,
}

pub fn front_window() -> Option<Rect> {
    let bounds = in_front(&windows(), std::process::id().into())?;
    Some(pixels(bounds, scale_of(bounds, &screens())))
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
    let (pid, layer, alpha, place) = unsafe {
        (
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
        pid: number(pid)?.as_i64()?,
        layer: number(layer)?.as_i64()?,
        alpha: number(alpha)?.as_f64()?,
        bounds,
    })
}

/// Layer 0 is that of plain windows. Some programs keep helper windows there, a few points in
/// size or transparent.
fn in_front(windows: &[Seen], own: i64) -> Option<CGRect> {
    let plain = |w: &&Seen| {
        let size = w.bounds.size;
        w.layer == 0 && w.pid != own && w.alpha > 0.0 && size.width >= 40.0 && size.height >= 40.0
    };
    windows.iter().find(plain).map(|w| w.bounds)
}

/// The screens, the main one first: their places in points, and the pixels in a point.
pub fn screens() -> Vec<(CGRect, f64)> {
    let mut ids = [0; 16];
    let mut found = 0;
    // SAFETY: room for as many screens as said, and for the count; both outlive the call.
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut found) };
    if error != CGError::Success {
        return vec![];
    }
    let screen = |&id: &u32| {
        let mode = CGDisplayCopyDisplayMode(id);
        let points = CGDisplayMode::width(mode.as_deref());
        let pixels = CGDisplayMode::pixel_width(mode.as_deref());
        let scale = if points == 0 {
            1.0
        } else {
            pixels as f64 / points as f64
        };
        (CGDisplayBounds(id), scale)
    };
    ids.iter().take(found as usize).map(screen).collect()
}

/// That of the screen that shows most of the window; of the main one when none shows it.
fn scale_of(window: CGRect, screens: &[(CGRect, f64)]) -> f64 {
    let shared = |from: f64, size: f64, other: f64, other_size: f64| {
        ((from + size).min(other + other_size) - from.max(other)).max(0.0)
    };
    let shown = |screen: &CGRect| {
        let (w, s) = (window, screen);
        shared(w.origin.x, w.size.width, s.origin.x, s.size.width)
            * shared(w.origin.y, w.size.height, s.origin.y, s.size.height)
    };
    let mut best = (0.0, screens.first().map_or(1.0, |s| s.1));
    for (screen, scale) in screens {
        if shown(screen) > best.0 {
            best = (shown(screen), *scale);
        }
    }
    best.1
}

fn pixels(bounds: CGRect, scale: f64) -> Rect {
    let whole = |x: f64| (x * scale).round() as i32;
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
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicU32, Ordering};

    use objc2_core_foundation::{CGPoint, CGSize};
    use objc2_core_graphics::CGEventType;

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

    #[test]
    fn command_v_is_pressed_by_its_place_with_the_mark_of_tyts() {
        let keys = command_v().unwrap();
        for (key, kind) in keys.iter().zip([CGEventType::KeyDown, CGEventType::KeyUp]) {
            let field = |f| CGEvent::integer_value_field(Some(key), f);
            assert_eq!(CGEvent::r#type(Some(key)), kind);
            assert_eq!(field(CGEventField::KeyboardEventKeycode), 9);
            assert_eq!(
                field(CGEventField::EventSourceUserData),
                i64::from(marks::PASTE)
            );
            let held = CGEvent::flags(Some(key)) & MODIFIERS;
            assert_eq!(held, CGEventFlags::MaskCommand);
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
        let own = Own::new();
        own.put(&[&[(TEXT, b"mine")]]);
        let name = own.0.name().to_string();
        let pasting = Pasting::with(move |tell| {
            let board = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
            let (waiting, pressed) = (board.clone(), board.clone());
            let keys = Keys {
                allowed: Box::new(|| Ok(())),
                let_go: Box::new(move |by| let_go(&waiting, by)),
                press: Box::new(move || press(&pressed)),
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

    fn seen(pid: i64, layer: i64, x: f64, width: f64) -> Seen {
        let origin = CGPoint { x, y: 25.0 };
        let size = CGSize {
            width,
            height: 400.0,
        };
        let bounds = CGRect { origin, size };
        Seen {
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
    fn a_place_is_told_in_pixels_of_its_screen() {
        let window = seen(1, 0, -1440.5, 800.0).bounds;
        let place = |scale| pixels(window, scale);
        assert_eq!(
            place(1.0),
            Rect {
                x: -1441,
                y: 25,
                width: 800,
                height: 400
            }
        );
        assert_eq!(
            place(2.0),
            Rect {
                x: -2881,
                y: 50,
                width: 1600,
                height: 800
            }
        );
    }

    #[test]
    fn the_screen_of_a_window_is_the_one_that_shows_most_of_it() {
        let rect = |x, y, width, height| CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        };
        let main = (rect(0.0, 0.0, 1280.0, 800.0), 2.0);
        let left = (rect(-1920.0, 0.0, 1920.0, 1080.0), 1.0);
        // A click on the desktop moves windows aside: 12 points of this one are left.
        let aside = rect(-1183.0, 42.0, 1195.0, 778.0);
        assert_eq!(scale_of(aside, &[main]), 2.0);
        assert_eq!(scale_of(aside, &[main, left]), 1.0);
        assert_eq!(
            scale_of(rect(-100.0, 0.0, 500.0, 400.0), &[main, left]),
            2.0
        );
        // On none of them: the main one's.
        assert_eq!(
            scale_of(rect(5000.0, 0.0, 500.0, 400.0), &[main, left]),
            2.0
        );
        assert_eq!(scale_of(aside, &[]), 1.0);
    }

    #[test]
    fn asking_for_the_window_in_front_works() {
        if let Some(window) = front_window() {
            assert!(window.width > 0 && window.height > 0);
        }
    }
}
