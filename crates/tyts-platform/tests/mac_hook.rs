//! The hook with the real system. Needs the Accessibility permission for the program that runs it.
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFMachPort, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use tyts_platform::{Hook, HookEvent, Input, Verdict};

const F8: (u16, u16) = (100, 0x77);
const F19: (u16, u16) = (80, 0x82);

/// One hook at a time: each test hears what the other sends.
static ALONE: Mutex<()> = Mutex::new(());

/// Told apart by its mark, a key is this very press, not another test's, a person's or a program's.
static NEXT_MARK: AtomicI64 = AtomicI64::new(0x7e57_0000);

/// Sends a key as if from the keyboard, and returns its mark. Only F8 and F19: they type nothing.
fn press(code: u16) -> i64 {
    let mark = NEXT_MARK.fetch_add(1, Ordering::Relaxed);
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).unwrap();
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(Some(&source), code, down).unwrap();
        CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, mark);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    mark
}

/// An F8 or F19 that got past the hook. No other key of the person's is looked at.
struct Seen {
    mark: i64,
    what: String,
}

unsafe extern "C-unwind" fn see(
    _proxy: CGEventTapProxy,
    _kind: CGEventType,
    event: NonNull<CGEvent>,
    seen: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: the event lives for the call; `seen` is the sender given below, alive while the loop runs.
    let (e, seen) = unsafe { (event.as_ref(), &*seen.cast::<Sender<Seen>>()) };
    let field = |f| CGEvent::integer_value_field(Some(e), f);
    let code = field(CGEventField::KeyboardEventKeycode);
    if [F8.0, F19.0].map(i64::from).contains(&code) {
        let mark = field(CGEventField::EventSourceUserData);
        // 0 is the keyboard itself.
        let pid = field(CGEventField::EventSourceUnixProcessID);
        let what = format!("key {code}, mark {mark:x}, from process {pid}");
        let _ = seen.send(Seen { mark, what });
    }
    event.as_ptr()
}

#[test]
#[ignore = "needs the Accessibility permission"]
fn f8_is_kept_f19_goes_on_and_the_hook_stops_at_once() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (heard, hears) = channel();
    let hook = Hook::start(move |e| {
        let HookEvent::Input { input, at_ms } = e else {
            return Verdict::Pass;
        };
        let Input::Key { vk, down } = input else {
            return Verdict::Pass;
        };
        let _ = heard.send((vk, down, at_ms));
        if vk == F8.1 {
            Verdict::Take
        } else {
            Verdict::Pass
        }
    })
    .unwrap();

    // What is left for the programs: a tap that only listens, behind the hook.
    let (seen, sees) = channel::<Seen>();
    // SAFETY: `see` reads the sender, which outlives the tap: both end with this function.
    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::TailAppendEventTap,
            CGEventTapOptions::ListenOnly,
            1 << CGEventType::KeyDown.0,
            Some(see),
            (&raw const seen).cast_mut().cast(),
        )
    }
    .unwrap();
    let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0).unwrap();
    // SAFETY: a constant of the system's.
    let mode = unsafe { kCFRunLoopDefaultMode };
    CFRunLoop::current()
        .unwrap()
        .add_source(Some(&source), mode);

    let taken = press(F8.0);
    sleep(Duration::from_millis(300));
    let passed = press(F19.0);
    CFRunLoop::run_in_mode(mode, 1.0, false);
    tap.invalidate();

    let heard: Vec<_> = hears
        .try_iter()
        .filter(|k| [F8.1, F19.1].contains(&k.0))
        .collect();
    let keys: Vec<_> = heard.iter().map(|k| (k.0, k.1)).collect();
    assert_eq!(
        keys,
        [(F8.1, true), (F8.1, false), (F19.1, true), (F19.1, false)]
    );
    let apart = heard[2].2 - heard[0].2;
    assert!(
        (250..1000).contains(&apart),
        "300 ms apart, told as {apart}"
    );
    let seen: Vec<_> = sees.try_iter().collect();
    let what: Vec<_> = seen.iter().map(|k| &k.what).collect();
    assert!(seen.iter().any(|k| k.mark == passed), "{what:?}");
    assert!(!seen.iter().any(|k| k.mark == taken), "{what:?}");

    let since = Instant::now();
    drop(hook);
    assert!(since.elapsed() < Duration::from_secs(1));
}

/// Holds all typing up for as long as macOS waits for an answer: about a second.
#[test]
#[ignore = "needs the Accessibility permission"]
fn a_hook_turned_off_for_a_late_answer_comes_back() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (heard, hears) = channel();
    let mut late = false;
    let _hook = Hook::start(move |e| {
        let _ = heard.send(e);
        let f19 = matches!(e, HookEvent::Input { input: Input::Key { vk, down: true }, .. } if vk == F19.1);
        if f19 && !late {
            late = true;
            sleep(Duration::from_secs(2));
        }
        Verdict::Pass
    })
    .unwrap();
    press(F19.0);
    let until = Instant::now() + Duration::from_secs(6);
    while hears
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .expect("no Restarted")
        != HookEvent::Restarted
    {}
    press(F8.0);
    // Until it is let go: what is still on its way would reach the next test.
    let f8_up = |e: &HookEvent| matches!(e, HookEvent::Input { input: Input::Key { vk, down: false }, .. } if *vk == F8.1);
    while !f8_up(
        &hears
            .recv_timeout(Duration::from_secs(2))
            .expect("deaf after Restarted"),
    ) {}
}

/// F19 sent by Tyts and by a program, and by the keyboard, all on one clock.
#[test]
#[ignore = "needs the Accessibility permission"]
fn keys_that_were_sent_are_told_apart() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (heard, hears) = channel();
    let _hook = Hook::start(move |e| {
        let _ = heard.send(e);
        Verdict::Pass
    })
    .unwrap();
    let send = |mark: i64| {
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        let event = CGEvent::new_keyboard_event(Some(&source), F19.0, false).unwrap();
        CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, mark);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    };
    press(F19.0);
    // Typed, pasted, pressed again, another program's, the end of typing.
    for mark in [0x2b7a, 0x2b7c, 0x2b7b, 0, 0x2b7d] {
        send(mark);
    }
    let f19 = |e: &HookEvent| match *e {
        HookEvent::Input {
            input: Input::Key { vk, down },
            at_ms,
        } if vk == F19.1 => Some((if down { "down" } else { "up" }, at_ms)),
        HookEvent::Replayed {
            input: Input::Key { vk, .. },
            at_ms,
        } if vk == F19.1 => Some(("again", at_ms)),
        HookEvent::Foreign { vk, at_ms, .. } if vk == F19.1 => Some(("foreign", at_ms)),
        HookEvent::Typed { at_ms } => Some(("typed", at_ms)),
        _ => None,
    };
    let mut told = vec![];
    while told.last().is_none_or(|t: &(&str, u64)| t.0 != "typed") {
        let event = hears
            .recv_timeout(Duration::from_secs(2))
            .expect("not told");
        told.extend(f19(&event));
    }
    let what: Vec<_> = told.iter().map(|t| t.0).collect();
    assert_eq!(what, ["down", "up", "again", "foreign", "typed"]);
    let times: Vec<_> = told.iter().map(|t| t.1).collect();
    assert!(times[4] - times[0] < 500, "{times:?}");
}

#[test]
#[ignore = "needs the Accessibility permission"]
fn a_waker_calls_the_handler_of_a_real_hook() {
    let _alone = ALONE.lock();
    let (told, tells) = channel();
    let hook = Hook::start(move |event| {
        if matches!(event, HookEvent::Woken { .. }) {
            let _ = told.send(());
        }
        Verdict::Pass
    })
    .unwrap();
    let waker = hook.waker();
    for _ in 0..3 {
        waker.wake();
        tells
            .recv_timeout(Duration::from_secs(2))
            .expect("not woken");
    }
    let since = Instant::now();
    drop(hook);
    assert!(since.elapsed() < Duration::from_secs(1));
    waker.wake();
}
