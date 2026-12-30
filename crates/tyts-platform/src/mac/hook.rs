//! A CGEventTap on a thread of its own.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use tyts_core::Side;

use super::access::access;
use super::keycodes::vk_of;
use crate::held::{Held, Key};
use crate::{Access, HookError, HookEvent, Input, Permission, Verdict};

/// Marks of what Tyts itself types, as on Windows: its own keys, the person's pressed again, a paste.
const OWN: [i64; 3] = [0x2a7a, 0x2a7b, PASTE];
pub const PASTE: i64 = 0x2a7c;
/// A key with no Windows code. The matcher must hear of it (the modifier held with it was not
/// tapped alone), and no hotkey can name it.
const UNKNOWN: u16 = 0;
const CAPS_LOCK: u16 = 57;
/// How often the tap is looked at when nothing happens to it.
const LOOK_SECS: f64 = 2.0;

const HEARD: [CGEventType; 8] = [
    CGEventType::KeyDown,
    CGEventType::KeyUp,
    CGEventType::FlagsChanged,
    CGEventType::LeftMouseDown,
    CGEventType::RightMouseDown,
    CGEventType::OtherMouseDown,
    CGEventType::OtherMouseUp,
    CGEventType::ScrollWheel,
];

/// A modifier key: its own bit in an event's flags (NX_DEVICE…KEYMASK), which tells left from
/// right, and the flag both sides share.
const MODIFIERS: [(u16, u64, CGEventFlags); 8] = [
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
    run_loop: RunLoop,
    thread: Option<JoinHandle<()>>,
}

struct RunLoop(CFRetained<CFRunLoop>);

// SAFETY: another thread only stops the loop and releases it, both of which CFRunLoop allows
// from any thread.
unsafe impl Send for RunLoop {}
// SAFETY: as above; `stop` is the only method called through a shared reference.
unsafe impl Sync for RunLoop {}

impl Running {
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Should this fall between two runs of the loop, the thread sees `stop` at its next look.
        self.run_loop.0.stop();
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
    let run_loop = started.recv().unwrap_or(Err(HookError::System(0)))?;
    Ok(Running {
        stop,
        run_loop,
        thread: Some(thread),
    })
}

fn run<F: FnMut(HookEvent) -> Verdict>(
    handler: F,
    stop: &AtomicBool,
    ready: &SyncSender<Result<RunLoop, HookError>>,
) {
    let keys = Box::into_raw(Box::new(Keys::new(handler)));
    match listen(keys) {
        Some((tap, run_loop)) => {
            if ready.send(Ok(RunLoop(run_loop))).is_ok() {
                watch(&tap, keys, stop);
            }
            CGEvent::tap_enable(&tap, false);
            tap.invalidate();
        }
        None => {
            let _ = ready.send(Err(HookError::System(0)));
        }
    }
    // SAFETY: made by `Box::into_raw` above and freed once. The tap, the only other holder, was
    // never made or is invalid by now, and it called back on this very thread.
    drop(unsafe { Box::from_raw(keys) });
}

/// Puts the tap on this thread's run loop. `keys` must outlive the tap.
fn listen<F: FnMut(HookEvent) -> Verdict>(
    keys: *mut Keys<F>,
) -> Option<(CFRetained<CFMachPort>, CFRetained<CFRunLoop>)> {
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
    Some((tap, run_loop))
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
        if !from_the_person || OWN.contains(&field(CGEventField::EventSourceUserData)) {
            return false;
        }
        let at_ms = CGEvent::timestamp(Some(event)) / 1_000_000;
        let flags = CGEvent::flags(Some(event));
        // An event's own flags are of its moment; `pressed` may run ahead of the queue.
        let is_down = |k: Key| match modifier(k.code) {
            Some((_, _, flag)) => flags.contains(flag),
            None => pressed(k.code),
        };
        let code = u16::try_from(field(CGEventField::KeyboardEventKeycode)).unwrap_or(u16::MAX);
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

fn modifier(code: u16) -> Option<(u16, u64, CGEventFlags)> {
    MODIFIERS.into_iter().find(|m| m.0 == code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CFRetained, CGPoint};
    use objc2_core_graphics::{CGMouseButton, CGScrollEventUnit};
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
            run_loop: RunLoop(CFRunLoop::current().unwrap()),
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
                told.lock().unwrap().push(match e {
                    HookEvent::Input { input, .. } => HookEvent::Input { input, at_ms: 0 },
                    HookEvent::Restarted => HookEvent::Restarted,
                });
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
        assert_eq!(heard, [told(Input::OtherMouse); 4]);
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
    fn keys_of_tyts_and_of_other_programs_go_past() {
        for mark in [0x2a7a, 0x2a7b, 0x2a7c] {
            let own = key(A, true, 0);
            CGEvent::set_integer_value_field(Some(&own), CGEventField::EventSourceUserData, mark);
            assert_eq!(hear(Verdict::Take, &[own]), (vec![], vec![false]));
        }
        let foreign = key(A, true, 0);
        CGEvent::set_integer_value_field(Some(&foreign), CGEventField::EventSourceStateID, 0);
        assert_eq!(hear(Verdict::Take, &[foreign]), (vec![], vec![false]));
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
