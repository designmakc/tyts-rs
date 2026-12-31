//! A CGEventTap on a thread of its own.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext,
    kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use tyts_core::Side;

use super::access::access;
use super::keycodes::vk_of;
use crate::held::{Held, Key};
use crate::{Access, HookError, HookEvent, Input, Permission, Pointer, Verdict, marks};

/// A key with no Windows code. The matcher must hear of it (the modifier held with it was not
/// tapped alone), and no hotkey can name it.
const UNKNOWN: u16 = 0;
const CAPS_LOCK: u16 = 57;
/// How often the tap is looked at when nothing happens to it.
const LOOK_SECS: f64 = 2.0;

const HEARD: [CGEventType; 9] = [
    CGEventType::KeyDown,
    CGEventType::KeyUp,
    CGEventType::FlagsChanged,
    CGEventType::LeftMouseDown,
    CGEventType::LeftMouseUp,
    CGEventType::RightMouseDown,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::ScrollWheel,
];

/// A modifier key: its own bit in an event's flags (NX_DEVICE…KEYMASK), which tells left from
/// right, and the flag both sides share.
pub const MODIFIERS: [(u16, u64, CGEventFlags); 8] = [
    (55, 0x08, CGEventFlags::MaskCommand),
    (54, 0x10, CGEventFlags::MaskCommand),
    (56, 0x02, CGEventFlags::MaskShift),
    (60, 0x04, CGEventFlags::MaskShift),
    (58, 0x20, CGEventFlags::MaskAlternate),
    (61, 0x40, CGEventFlags::MaskAlternate),
    (59, 0x01, CGEventFlags::MaskControl),
    (62, 0x2000, CGEventFlags::MaskControl),
];

pub struct Running {
    stop: Arc<AtomicBool>,
    waker: Waker,
    thread: Option<JoinHandle<()>>,
}

/// The loop of the hook's thread, and what in it calls the handler.
#[derive(Clone)]
pub struct Waker {
    run_loop: CFRetained<CFRunLoop>,
    source: CFRetained<CFRunLoopSource>,
}

// SAFETY: another thread only stops the loop, wakes it, signals the source, and lets both go: all
// of that CFRunLoop allows from any thread.
unsafe impl Send for Waker {}
// SAFETY: as above, and nothing else is done through a shared reference.
unsafe impl Sync for Waker {}

impl Waker {
    /// The system lowers the signal before it calls the handler: one given meanwhile, or between
    /// two runs of the loop, calls it again. With the source invalid it does nothing.
    pub fn wake(&self) {
        self.source.signal();
        self.run_loop.wake_up();
    }
}

impl Running {
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Should this fall between two runs of the loop, the thread sees `stop` at its next look.
        self.waker.run_loop.stop();
        if let Some(thread) = self.thread.take() {
            // Its panics were caught and told already.
            let _ = thread.join();
        }
    }
}

pub fn start(
    handler: impl FnMut(HookEvent) -> Verdict + Send + 'static,
) -> Result<Running, HookError> {
    if access(Permission::Accessibility) != Access::Allowed {
        return Err(HookError::NotAllowed);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (ready, started) = sync_channel(1);
    let thread = thread::Builder::new()
        .name("keys".into())
        .spawn({
            let stop = stop.clone();
            move || run(handler, &stop, &ready)
        })
        .map_err(|e| HookError::System(e.raw_os_error().unwrap_or(0)))?;
    // The thread is gone without a word only if it panicked.
    let waker = started.recv().unwrap_or(Err(HookError::System(0)))?;
    Ok(Running {
        stop,
        waker,
        thread: Some(thread),
    })
}

fn run<F: FnMut(HookEvent) -> Verdict>(
    handler: F,
    stop: &AtomicBool,
    ready: &SyncSender<Result<Waker, HookError>>,
) {
    let keys = Box::into_raw(Box::new(Keys::new(handler)));
    // SAFETY: `keys` is freed below, after the source is invalid.
    let waker = unsafe { waker(keys) };
    match waker.as_ref().and_then(|_| listen(keys)) {
        Some(tap) => {
            if ready
                .send(waker.clone().ok_or(HookError::System(0)))
                .is_ok()
            {
                watch(&tap, keys, stop);
            }
            CGEvent::tap_enable(&tap, false);
            tap.invalidate();
        }
        None => {
            let _ = ready.send(Err(HookError::System(0)));
        }
    }
    if let Some(waker) = waker {
        waker.source.invalidate();
    }
    // SAFETY: made by `Box::into_raw` above and freed once. The tap and the source, the only other
    // holders, were never made or are invalid by now, and they called back on this very thread.
    drop(unsafe { Box::from_raw(keys) });
}

/// Puts on this thread's run loop what a `Waker` signals.
///
/// # Safety
///
/// `keys` must be alive until the source is invalidated, on this very thread.
unsafe fn waker<F: FnMut(HookEvent) -> Verdict>(keys: *mut Keys<F>) -> Option<Waker> {
    let mut context = CFRunLoopSourceContext {
        version: 0,
        info: keys.cast(),
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(on_wake::<F>),
    };
    // SAFETY: the system copies the context; `on_wake::<F>` reads `info` as the `Keys<F>` it is.
    let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }?;
    let run_loop = CFRunLoop::current()?;
    // SAFETY: a constant of the system's.
    run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
    Some(Waker { run_loop, source })
}

unsafe extern "C-unwind" fn on_wake<F: FnMut(HookEvent) -> Verdict>(keys: *mut c_void) {
    // SAFETY: the `Keys<F>` given to `waker`; nothing else uses it while the run loop runs, and
    // the loop does not call back into itself.
    let keys = unsafe { &mut *keys.cast::<Keys<F>>() };
    keys.0.tell(HookEvent::Woken { at_ms: now_ms() });
}

/// Puts the tap on this thread's run loop. `keys` must outlive the tap.
fn listen<F: FnMut(HookEvent) -> Verdict>(keys: *mut Keys<F>) -> Option<CFRetained<CFMachPort>> {
    let heard = HEARD.iter().fold(0, |mask: CGEventMask, t| mask | 1 << t.0);
    // SAFETY: `on_event::<F>` reads `user_info` as the `Keys<F>` it is given here, which `run`
    // frees only after the tap is invalid.
    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            heard,
            Some(on_event::<F>),
            keys.cast(),
        )
    }?;
    let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0)?;
    let run_loop = CFRunLoop::current()?;
    // SAFETY: a constant of the system's.
    run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
    CGEvent::tap_enable(&tap, true);
    Some(tap)
}

/// Runs until told to stop or no longer allowed.
fn watch<F: FnMut(HookEvent) -> Verdict>(tap: &CFMachPort, keys: *mut Keys<F>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        // SAFETY: a constant of the system's.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, LOOK_SECS, false);
        // A tap that keeps keys without the permission may freeze all input: it goes at once.
        if access(Permission::Accessibility) != Access::Allowed {
            return;
        }
        // macOS turns a tap off when an answer is late.
        if !CGEvent::tap_is_enabled(tap) && !stop.load(Ordering::Acquire) {
            CGEvent::tap_enable(tap, true);
            // SAFETY: the tap calls back only inside `run_in_mode`, on this thread: nothing else
            // holds `keys` now.
            unsafe { &mut *keys }.0.restarted();
        }
    }
}

unsafe extern "C-unwind" fn on_event<F: FnMut(HookEvent) -> Verdict>(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    keys: *mut c_void,
) -> *mut CGEvent {
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        // `watch` decides what to do about it.
        if let Some(run_loop) = CFRunLoop::current() {
            run_loop.stop();
        }
        return event.as_ptr();
    }
    // SAFETY: `keys` is the `Keys<F>` given to `tap_create`; nothing else uses it while the run
    // loop runs, and the loop does not call back into itself.
    let keys = unsafe { &mut *keys.cast::<Keys<F>>() };
    // SAFETY: the system's event, alive for the length of this call.
    let kept = keys.hear(kind, unsafe { event.as_ref() }, |code| {
        CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, code)
    });
    if kept { null_mut() } else { event.as_ptr() }
}

/// Reads the system's events for the handler.
struct Keys<F>(Held<F>);

impl<F: FnMut(HookEvent) -> Verdict> Keys<F> {
    fn new(handler: F) -> Keys<F> {
        Keys(Held::new(handler))
    }

    /// Whether the event is kept from the program. `pressed` says whether a key is down now.
    fn hear(&mut self, kind: CGEventType, event: &CGEvent, pressed: impl Fn(u16) -> bool) -> bool {
        let field = |f| CGEvent::integer_value_field(Some(event), f);
        let from_the_person = field(CGEventField::EventSourceStateID)
            == i64::from(CGEventSourceStateID::HIDSystemState.0);
        // A program may put any time on what it sends.
        let at_ms = if from_the_person {
            CGEvent::timestamp(Some(event)) / 1_000_000
        } else {
            now_ms()
        };
        let is_key = matches!(
            kind,
            CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged
        );
        if is_key {
            match u32::try_from(field(CGEventField::EventSourceUserData)) {
                Ok(marks::TYPED | marks::PASTE) => return false,
                Ok(marks::END) => {
                    self.0.tell(HookEvent::Typed { at_ms });
                    return true;
                }
                Ok(marks::AGAIN) => {
                    let mut kept = false;
                    for (vk, down) in sent(kind, event) {
                        kept |= self.0.replayed(vk, down, at_ms) == Verdict::Take;
                    }
                    return kept;
                }
                _ if !from_the_person => {
                    for (vk, down) in sent(kind, event) {
                        self.0.tell(HookEvent::Foreign { vk, down, at_ms });
                    }
                    return false;
                }
                _ => {}
            }
        }
        let kept = from_the_person && self.by_the_person(kind, event, at_ms, pressed);
        let pointer = match kind {
            CGEventType::LeftMouseDown => Pointer::LeftDown,
            CGEventType::LeftMouseUp => Pointer::LeftUp,
            CGEventType::RightMouseDown | CGEventType::OtherMouseDown if !kept => Pointer::Other,
            _ => return kept,
        };
        let at = CGEvent::location(Some(event));
        self.0.tell(HookEvent::Pointer {
            kind: pointer,
            x: at.x as i32,
            y: at.y as i32,
            at_ms,
        });
        kept
    }

    fn by_the_person(
        &mut self,
        kind: CGEventType,
        event: &CGEvent,
        at_ms: u64,
        pressed: impl Fn(u16) -> bool,
    ) -> bool {
        let field = |f| CGEvent::integer_value_field(Some(event), f);
        let flags = CGEvent::flags(Some(event));
        // An event's own flags are of its moment; `pressed` may run ahead of the queue.
        let is_down = |k: Key| match modifier(k.code) {
            Some((_, _, flag)) => flags.contains(flag),
            None => pressed(k.code),
        };
        let code = code_of(event);
        let verdict = match kind {
            CGEventType::KeyDown | CGEventType::KeyUp => {
                let down = kind == CGEventType::KeyDown;
                let repeat = field(CGEventField::KeyboardEventAutorepeat) != 0;
                let vk = vk_of(code).unwrap_or(UNKNOWN);
                self.0.key(code, vk, down, repeat, at_ms, is_down)
            }
            CGEventType::FlagsChanged => {
                let Some(vk) = vk_of(code) else { return false };
                if code == CAPS_LOCK {
                    // One event a press, whichever way the lock turns. Not kept: it has turned.
                    self.0.key(code, vk, true, false, at_ms, is_down);
                    self.0.key(code, vk, false, false, at_ms, is_down);
                    return false;
                }
                let Some((_, bit, _)) = modifier(code) else {
                    return false;
                };
                let down = flags.0 & bit != 0;
                self.0.key(code, vk, down, false, at_ms, is_down)
            }
            CGEventType::OtherMouseDown | CGEventType::OtherMouseUp => {
                let down = kind == CGEventType::OtherMouseDown;
                let input = match field(CGEventField::MouseEventButtonNumber) {
                    3 => Input::Mouse {
                        button: Side::Back,
                        down,
                    },
                    4 => Input::Mouse {
                        button: Side::Forward,
                        down,
                    },
                    _ if down => Input::OtherMouse,
                    _ => return false,
                };
                let verdict = self.0.mouse(input, at_ms, is_down);
                if input == Input::OtherMouse {
                    return false;
                }
                verdict
            }
            // The page glides on after the fingers left the trackpad: nobody turns anything.
            CGEventType::ScrollWheel if field(CGEventField::ScrollWheelEventMomentumPhase) != 0 => {
                return false;
            }
            CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::ScrollWheel => {
                self.0.mouse(Input::OtherMouse, at_ms, is_down);
                return false;
            }
            _ => return false,
        };
        verdict == Verdict::Take
    }
}

fn code_of(event: &CGEvent) -> u16 {
    let code = CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
    u16::try_from(code).unwrap_or(u16::MAX)
}

/// The keys of an event that a program made: down or up.
fn sent(kind: CGEventType, event: &CGEvent) -> impl Iterator<Item = (u16, bool)> {
    let code = code_of(event);
    let vk = vk_of(code).unwrap_or(UNKNOWN);
    let ways = match kind {
        CGEventType::KeyDown => [Some(true), None],
        CGEventType::KeyUp => [Some(false), None],
        _ if code == CAPS_LOCK => [Some(true), Some(false)],
        _ => {
            let flags = CGEvent::flags(Some(event));
            let down = modifier(code).map(|(_, bit, flag)| {
                // A program may tell of the modifier, but not of its side.
                let sides = MODIFIERS.iter().filter(|m| m.2 == flag);
                let any = sides.fold(0, |bits, m| bits | m.1);
                flags.contains(flag) && (flags.0 & bit != 0 || flags.0 & any == 0)
            });
            [down, None]
        }
    };
    ways.into_iter().flatten().map(move |down| (vk, down))
}

/// The clock of the events' own times.
fn now_ms() -> u64 {
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    const CLOCK_UPTIME_RAW: u32 = 8;
    // SAFETY: a function of the system's C library; takes and gives numbers.
    unsafe { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1_000_000 }
}

fn modifier(code: u16) -> Option<(u16, u64, CGEventFlags)> {
    MODIFIERS.into_iter().find(|m| m.0 == code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CFRetained, CGPoint};
    use objc2_core_graphics::{CGMouseButton, CGScrollEventUnit};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tyts_core::{Binding, Hotkey, Matcher};

    const A: u16 = 0;
    const LCMD: u16 = 55;
    const RCMD: u16 = 54;
    const LCMD_DOWN: u64 = 0x10_0008;
    const RCMD_DOWN: u64 = 0x10_0010;
    const NUMPAD_5: u16 = 87;
    const NO_SUCH_KEY: u16 = 200;

    #[test]
    fn a_thread_that_ended_by_itself_is_told() {
        let (end, ends) = sync_channel::<()>(0);
        let running = Running {
            stop: Arc::default(),
            // SAFETY: never signalled.
            waker: unsafe { waker(null_mut::<Keys<fn(HookEvent) -> Verdict>>()) }.unwrap(),
            thread: Some(thread::spawn(move || ends.recv().unwrap())),
        };
        assert!(!running.is_finished());
        end.send(()).unwrap();
        let by = Instant::now() + Duration::from_secs(2);
        while !running.is_finished() && Instant::now() < by {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(running.is_finished());
    }

    /// The hook's thread without its tap, which needs the permission. `held`: before it begins to
    /// run its loop.
    fn without_a_tap(
        handler: impl FnMut(HookEvent) -> Verdict + Send + 'static,
        held: impl FnOnce(&Waker) + Send + 'static,
    ) -> Running {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = sync_channel(1);
        let its = stop.clone();
        let thread = thread::spawn(move || {
            let keys = Box::into_raw(Box::new(Keys::new(handler)));
            // SAFETY: freed below, after the source is invalid.
            let waker = unsafe { waker(keys) }.unwrap();
            held(&waker);
            ready.send(waker.clone()).unwrap();
            while !its.load(Ordering::Acquire) {
                // As short as may be: a signal between two runs is not to be lost.
                // SAFETY: a constant of the system's.
                CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.001, false);
            }
            waker.source.invalidate();
            // SAFETY: made above, freed once, and no one has it any more.
            drop(unsafe { Box::from_raw(keys) });
        });
        Running {
            stop,
            waker: started.recv().unwrap(),
            thread: Some(thread),
        }
    }

    #[test]
    fn what_was_sent_before_a_wake_is_there_at_the_next_woken() {
        let (send, sent) = channel::<u32>();
        let (tell, told) = channel();
        let hook = without_a_tap(
            move |event| {
                assert!(matches!(event, HookEvent::Woken { at_ms } if at_ms <= now_ms()));
                sent.try_iter().for_each(|n| tell.send(n).unwrap());
                Verdict::Pass
            },
            |_| {},
        );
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
    fn a_wake_before_the_loop_runs_or_from_the_handler_is_not_lost() {
        let (tell, told) = channel();
        let own = Arc::new(Mutex::new(None::<Waker>));
        let its = own.clone();
        let mut again = true;
        let _hook = without_a_tap(
            move |event| {
                tell.send(event).unwrap();
                if std::mem::take(&mut again) {
                    its.lock().unwrap().as_ref().unwrap().wake();
                }
                Verdict::Pass
            },
            move |waker| {
                *own.lock().unwrap() = Some(waker.clone());
                waker.wake();
            },
        );
        for _ in 0..2 {
            let event = told.recv_timeout(Duration::from_secs(5));
            assert!(matches!(event, Ok(HookEvent::Woken { .. })));
        }
        assert!(told.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_wake_after_the_end_does_nothing() {
        let (tell, told) = channel();
        let hook = without_a_tap(
            move |event| {
                let _ = tell.send(event);
                Verdict::Pass
            },
            |_| {},
        );
        let waker = hook.waker();
        drop(hook);
        waker.wake();
        assert!(told.recv().is_err());
    }

    /// Real events, never posted: making them needs no permission.
    fn key(code: u16, down: bool, flags: u64) -> CFRetained<CGEvent> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).unwrap();
        let event = CGEvent::new_keyboard_event(Some(&source), code, down).unwrap();
        CGEvent::set_flags(Some(&event), CGEventFlags(flags));
        event
    }

    fn modifier(code: u16, flags: u64) -> CFRetained<CGEvent> {
        let event = key(code, true, flags);
        CGEvent::set_type(Some(&event), CGEventType::FlagsChanged);
        event
    }

    fn click(kind: CGEventType, button: u32) -> CFRetained<CGEvent> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).unwrap();
        let at = CGPoint { x: 0.0, y: 0.0 };
        CGEvent::new_mouse_event(Some(&source), kind, at, CGMouseButton(button)).unwrap()
    }

    fn wheel() -> CFRetained<CGEvent> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).unwrap();
        CGEvent::new_scroll_wheel_event2(Some(&source), CGScrollEventUnit::Line, 1, 1, 0, 0)
            .unwrap()
    }

    /// What the handler was told of these events, and which were kept from the program.
    fn hear(answer: Verdict, events: &[CFRetained<CGEvent>]) -> (Vec<HookEvent>, Vec<bool>) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let mut keys = Keys::new({
            let told = told.clone();
            move |e| {
                told.lock().unwrap().push(timeless(e));
                answer
            }
        });
        let kept = events
            .iter()
            .map(|e| keys.hear(CGEvent::r#type(Some(e)), e, |_| true))
            .collect();
        let told = told.lock().unwrap().clone();
        (told, kept)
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

    fn marked(event: CFRetained<CGEvent>, mark: u32) -> CFRetained<CGEvent> {
        let field = CGEventField::EventSourceUserData;
        CGEvent::set_integer_value_field(Some(&event), field, mark.into());
        // Not from the keyboard, as everything Tyts sends.
        CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceStateID, -1);
        event
    }

    fn told(input: Input) -> HookEvent {
        HookEvent::Input { input, at_ms: 0 }
    }

    fn vk(vk: u16, down: bool) -> HookEvent {
        told(Input::Key { vk, down })
    }

    #[test]
    fn a_key_is_told_down_and_up_and_goes_on() {
        let (told, kept) = hear(Verdict::Pass, &[key(A, true, 0), key(A, false, 0)]);
        assert_eq!(told, [vk(0x41, true), vk(0x41, false)]);
        assert_eq!(kept, [false, false]);
    }

    #[test]
    fn a_taken_key_is_kept_a_masked_one_is_not() {
        assert_eq!(hear(Verdict::Take, &[key(A, true, 0)]).1, [true]);
        assert_eq!(hear(Verdict::Mask, &[key(A, true, 0)]).1, [false]);
    }

    #[test]
    fn modifiers_know_their_side_and_are_never_kept() {
        let (told, kept) = hear(
            Verdict::Take,
            &[
                modifier(LCMD, LCMD_DOWN),
                modifier(RCMD, LCMD_DOWN | RCMD_DOWN),
                modifier(LCMD, RCMD_DOWN),
                modifier(RCMD, 0),
            ],
        );
        assert_eq!(
            told,
            [
                vk(0xa2, true),
                vk(0xa3, true),
                vk(0xa2, false),
                vk(0xa3, false)
            ]
        );
        assert_eq!(kept, [false; 4]);
    }

    #[test]
    fn caps_lock_is_pressed_and_let_go_at_once() {
        let (told, kept) = hear(Verdict::Take, &[modifier(57, 0x1_0000)]);
        assert_eq!(told, [vk(0x14, true), vk(0x14, false)]);
        assert_eq!(kept, [false]);
    }

    #[test]
    fn fn_is_no_key() {
        assert_eq!(hear(Verdict::Pass, &[modifier(63, 0x80_0000)]).0, []);
    }

    #[test]
    fn side_buttons_have_names_and_can_be_kept() {
        let (heard, kept) = hear(
            Verdict::Take,
            &[
                click(CGEventType::OtherMouseDown, 3),
                click(CGEventType::OtherMouseUp, 3),
                click(CGEventType::OtherMouseDown, 4),
            ],
        );
        let button = |button, down| told(Input::Mouse { button, down });
        assert_eq!(
            heard,
            [
                button(Side::Back, true),
                button(Side::Back, false),
                button(Side::Forward, true)
            ]
        );
        assert_eq!(kept, [true; 3]);
    }

    #[test]
    fn other_buttons_and_the_wheel_are_told_but_never_kept() {
        let (heard, kept) = hear(
            Verdict::Take,
            &[
                click(CGEventType::LeftMouseDown, 0),
                click(CGEventType::RightMouseDown, 1),
                click(CGEventType::OtherMouseDown, 2),
                click(CGEventType::OtherMouseUp, 2),
                wheel(),
            ],
        );
        let other = told(Input::OtherMouse);
        assert_eq!(
            heard,
            [
                other,
                pointer(Pointer::LeftDown),
                other,
                pointer(Pointer::Other),
                other,
                pointer(Pointer::Other),
                other,
            ]
        );
        assert_eq!(kept, [false; 5]);
    }

    /// A page still gliding after the fingers left would spoil every tap meanwhile.
    #[test]
    fn a_gliding_page_is_not_the_wheel() {
        let glide = wheel();
        CGEvent::set_integer_value_field(
            Some(&glide),
            CGEventField::ScrollWheelEventMomentumPhase,
            2,
        );
        assert_eq!(hear(Verdict::Pass, &[glide]).0, []);
    }

    #[test]
    fn a_side_button_that_is_not_kept_is_a_click_too() {
        let side = || click(CGEventType::OtherMouseDown, 3);
        let up = click(CGEventType::OtherMouseUp, 3);
        let (heard, _) = hear(Verdict::Pass, &[side(), up]);
        assert_eq!(heard[1], pointer(Pointer::Other));
        assert_eq!(heard.len(), 3);
        assert_eq!(hear(Verdict::Take, &[side()]).0.len(), 1);
    }

    #[test]
    fn a_click_is_told_with_its_place_and_its_end() {
        let at = CGPoint { x: 12.6, y: -40.0 };
        let click = |kind| {
            let event = click(kind, 0);
            CGEvent::set_location(Some(&event), at);
            // From a program: the next key goes somewhere else all the same.
            CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceStateID, 0);
            event
        };
        let events = [CGEventType::LeftMouseDown, CGEventType::LeftMouseUp].map(click);
        let there = |kind| HookEvent::Pointer {
            kind,
            x: 12,
            y: -40,
            at_ms: 0,
        };
        let expected = [there(Pointer::LeftDown), there(Pointer::LeftUp)];
        assert_eq!(
            hear(Verdict::Take, &events),
            (expected.to_vec(), vec![false; 2])
        );
        assert!(HEARD.contains(&CGEventType::LeftMouseUp));
    }

    #[test]
    fn what_tyts_types_and_pastes_goes_past_unheard() {
        for mark in [marks::TYPED, marks::PASTE] {
            let own = marked(key(A, true, 0), mark);
            assert_eq!(hear(Verdict::Take, &[own]), (vec![], vec![false]));
        }
    }

    #[test]
    fn a_key_pressed_again_is_told_as_such_and_can_be_kept_again() {
        let again = |down| marked(key(A, down, 0), marks::AGAIN);
        let replayed = |vk, down| HookEvent::Replayed {
            input: Input::Key { vk, down },
            at_ms: 0,
        };
        let expected = vec![replayed(0x41, true), replayed(0x41, false)];
        let events = [again(true), again(false)];
        assert_eq!(
            hear(Verdict::Take, &events),
            (expected.clone(), vec![true; 2])
        );
        assert_eq!(hear(Verdict::Pass, &events), (expected, vec![false; 2]));
        // A modifier would stay held for the program.
        let shift = marked(modifier(56, 0x2_0002), marks::AGAIN);
        assert_eq!(
            hear(Verdict::Take, &[shift]),
            (vec![replayed(0xa0, true)], vec![false])
        );
    }

    /// Those pressed again are not held: the person let go of them long ago, or still holds them.
    #[test]
    fn keys_sent_by_programs_change_nothing_in_what_is_held() {
        let sent = |mark| marked(key(A, true, 0), mark);
        let (told, _) = hear(
            Verdict::Pass,
            &[
                modifier(LCMD, LCMD_DOWN),
                sent(marks::AGAIN),
                sent(0),
                key(A, true, LCMD_DOWN),
            ],
        );
        assert_eq!(told.len(), 4);
        assert_eq!([told[0], told[3]], [vk(0xa2, true), vk(0x41, true)]);
    }

    #[test]
    fn a_program_may_not_tell_the_side_of_a_modifier() {
        let shift = |flags| marked(modifier(60, flags), 0);
        let down = |flags| sent(CGEventType::FlagsChanged, &shift(flags)).collect::<Vec<_>>();
        assert_eq!(down(0x2_0000), [(0xa1, true)]);
        assert_eq!(down(0x2_0004), [(0xa1, true)]);
        assert_eq!(down(0x2_0002), [(0xa1, false)], "the left one is held");
        assert_eq!(down(0), [(0xa1, false)]);
    }

    #[test]
    fn the_end_of_typing_is_kept_and_told() {
        let end = marked(key(A, false, 0), marks::END);
        let typed = vec![HookEvent::Typed { at_ms: 0 }];
        assert_eq!(hear(Verdict::Pass, &[end]), (typed, vec![true]));
    }

    #[test]
    fn keys_of_other_programs_are_told_and_never_kept() {
        let foreign = |vk, down| HookEvent::Foreign { vk, down, at_ms: 0 };
        // Old Tyts's marks among them.
        for mark in [0, 0x2a7a, 0x2a7b, 0x2a7c] {
            let events = [true, false].map(|down| marked(key(A, down, 0), mark));
            let expected = vec![foreign(0x41, true), foreign(0x41, false)];
            assert_eq!(hear(Verdict::Take, &events), (expected, vec![false; 2]));
        }
        let cmd = marked(modifier(LCMD, LCMD_DOWN), 0);
        assert_eq!(hear(Verdict::Take, &[cmd]).0, [foreign(0xa2, true)]);
        let unknown = marked(key(NO_SUCH_KEY, true, 0), 0);
        assert_eq!(hear(Verdict::Take, &[unknown]).0, [foreign(UNKNOWN, true)]);
    }

    /// Any program may put any time on its events: later ones would then come before it.
    #[test]
    fn an_event_of_a_program_does_not_set_the_clock() {
        let sent = marked(key(A, true, 0), 0);
        CGEvent::set_timestamp(Some(&sent), u64::MAX);
        let mut at = 0;
        let mut keys = Keys::new(|e| {
            if let HookEvent::Foreign { at_ms, .. } = e {
                at = at_ms;
            }
            Verdict::Pass
        });
        keys.hear(CGEventType::KeyDown, &sent, |_| true);
        drop(keys);
        let now = now_ms();
        assert!(at <= now && at + 1000 > now, "{at} {now}");
    }

    #[test]
    fn a_lost_release_is_noticed_by_the_next_key() {
        let (told, _) = hear(Verdict::Pass, &[modifier(LCMD, LCMD_DOWN), key(A, true, 0)]);
        assert_eq!(told, [vk(0xa2, true), HookEvent::Restarted, vk(0x41, true)]);
    }

    #[test]
    fn a_lost_release_is_noticed_by_the_same_key_pressed_again() {
        let down = || modifier(LCMD, LCMD_DOWN);
        let (told, _) = hear(Verdict::Pass, &[down(), down()]);
        assert_eq!(told, [vk(0xa2, true), HookEvent::Restarted, vk(0xa2, true)]);
    }

    #[test]
    fn a_held_modifier_is_no_lost_release() {
        let (told, _) = hear(
            Verdict::Pass,
            &[
                modifier(LCMD, LCMD_DOWN),
                key(A, true, LCMD_DOWN),
                key(A, false, LCMD_DOWN),
            ],
        );
        assert_eq!(told, [vk(0xa2, true), vk(0x41, true), vk(0x41, false)]);
    }

    /// Without Cmd's flag Cmd is up, whatever kind of event says so.
    #[test]
    fn a_lost_release_is_noticed_by_every_event() {
        let events = [
            click(CGEventType::OtherMouseDown, 3),
            click(CGEventType::LeftMouseDown, 0),
            click(CGEventType::RightMouseDown, 1),
            wheel(),
            modifier(57, 0x1_0000),
        ];
        for event in events {
            CGEvent::set_flags(Some(&event), CGEventFlags(0));
            let kind = CGEvent::r#type(Some(&event));
            let (told, _) = hear(Verdict::Pass, &[modifier(LCMD, LCMD_DOWN), event]);
            assert_eq!(told[1], HookEvent::Restarted, "{kind:?}");
        }
    }

    /// Cmd with a key no hotkey can name is a combination of the program's, not a tap of Cmd.
    #[test]
    fn no_tap_with_a_number_pad_key_or_an_unknown_one() {
        let acts = |code: Option<u16>| {
            let mut matcher = Matcher::new(vec![Binding {
                action: (),
                hotkey: Hotkey::parse("LeftControl").unwrap(),
                hold: false,
            }]);
            let acted = Arc::new(Mutex::new(0));
            let mut keys = Keys::new({
                let acted = acted.clone();
                move |e| {
                    let HookEvent::Input { input, .. } = e else {
                        return Verdict::Pass;
                    };
                    let (verdict, edges) = matcher.feed(input, 0);
                    *acted.lock().unwrap() += edges.len();
                    verdict
                }
            });
            let mut events = vec![modifier(LCMD, LCMD_DOWN)];
            events.extend(code.map(|c| key(c, true, LCMD_DOWN)));
            events.extend(code.map(|c| key(c, false, LCMD_DOWN)));
            events.push(modifier(LCMD, 0));
            for e in &events {
                keys.hear(CGEvent::r#type(Some(e)), e, |_| true);
            }
            *acted.lock().unwrap()
        };
        assert_eq!(acts(None), 1);
        assert_eq!(acts(Some(NUMPAD_5)), 0);
        assert_eq!(acts(Some(NO_SUCH_KEY)), 0);
    }
}
