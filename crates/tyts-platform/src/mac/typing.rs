//! Keys as events of the system's; Caps Lock through IOKit, as a sent key does not turn it.

use std::ffi::{c_char, c_int, c_void};

use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};

use super::access::access;
use super::hook::MODIFIERS;
use super::keycodes::mac_of;
use crate::{Access, NotPressed, Permission, Stroke, TypeError, marks};

/// No key has this code. Not 127: the system keeps that one, and no hook hears it. A key let go
/// types nothing, whatever it is, and leaves alone an accent or a character still being composed.
const NO_KEY: u16 = 52;

/// What the keyboard says of an arrow, of a key of the number pad and the like, whoever presses it.
const OF_THE_KEY: CGEventFlags =
    CGEventFlags(CGEventFlags::MaskNumericPad.0 | CGEventFlags::MaskSecondaryFn.0);

pub fn press(keys: &[Stroke]) -> Result<(), NotPressed> {
    if access(Permission::Accessibility) != Access::Allowed {
        let why = TypeError::NotAllowed;
        return Err(NotPressed { why, sent: 0 });
    }
    let held = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
    // All is ready before the first goes: a word erased is typed again.
    let post = |event: &CGEvent| CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
    go(steps(keys, held), keys.len(), post, turn_caps_lock)
}

/// `count`: of the strokes. The system does not say that it took an event.
fn go(
    steps: Option<Vec<Step>>,
    count: usize,
    mut post: impl FnMut(&CGEvent),
    mut turn: impl FnMut() -> Result<(), i32>,
) -> Result<(), NotPressed> {
    let failed = |code, sent| {
        let why = TypeError::System(code);
        NotPressed { why, sent }
    };
    let mut done = Ok(());
    for step in steps.ok_or(failed(0, 0))? {
        match step {
            Step::Event(event) => post(&event),
            Step::CapsLock => done = done.and(turn().map_err(|code| failed(code, count))),
        }
    }
    done
}

enum Step {
    Event(CFRetained<CGEvent>),
    CapsLock,
}

/// `held`: the flags of the modifiers and locks as they are now. None when the system makes no
/// event.
fn steps(keys: &[Stroke], held: CGEventFlags) -> Option<Vec<Step>> {
    let source = CGEventSource::new(CGEventSourceStateID::Private);
    let event = |code, down, mark: u32, flags: CGEventFlags| {
        let event = CGEvent::new_keyboard_event(source.as_deref(), code, down)?;
        let field = CGEventField::EventSourceUserData;
        CGEvent::set_integer_value_field(Some(&event), field, mark.into());
        let of_the_key = CGEvent::flags(Some(&event)) & OF_THE_KEY;
        CGEvent::set_flags(Some(&event), flags | of_the_key);
        Some(event)
    };
    let own = |code, down| event(code, down, marks::TYPED, CGEventFlags(0));
    let mut flags = as_the_keys_began(keys, held);
    let mut steps = vec![];
    for key in keys {
        match key {
            Stroke::Key(vk) => {
                let Some(code) = mac_of(*vk) else { continue };
                steps.extend([
                    Step::Event(own(code, true)?),
                    Step::Event(own(code, false)?),
                ]);
            }
            // One at a time: a program may take the first of an event's characters alone.
            Stroke::Text(text) => {
                for char in text.chars() {
                    for down in [true, false] {
                        let event = own(0, down)?;
                        let mut units = [0; 2];
                        let units = char.encode_utf16(&mut units);
                        // SAFETY: as many units as said; the event copies them.
                        unsafe {
                            CGEvent::keyboard_set_unicode_string(
                                Some(&event),
                                units.len() as _,
                                units.as_ptr(),
                            );
                        }
                        steps.push(Step::Event(event));
                    }
                }
            }
            Stroke::Again { vk, down } => {
                let Some(code) = mac_of(*vk) else { continue };
                turn(&mut flags, code, *down);
                steps.push(Step::Event(event(code, *down, marks::AGAIN, flags)?));
            }
            Stroke::CapsLock => {
                flags.0 ^= CGEventFlags::MaskAlphaShift.0;
                steps.push(Step::CapsLock);
            }
        }
    }
    // The system takes what is held from the latest event: the keys before said nothing is.
    steps.push(Step::Event(event(NO_KEY, false, marks::END, flags)?));
    Some(steps)
}

/// A modifier that is among the keys was the other way before its first event there; `held` is of
/// this moment, when the person may have turned it already.
fn as_the_keys_began(keys: &[Stroke], held: CGEventFlags) -> CGEventFlags {
    // By the bits: `!` of the flags would drop those of the sides, which have no names.
    let mut flags = CGEventFlags(held.0 & !OF_THE_KEY.0);
    for (code, ..) in MODIFIERS {
        let first = keys.iter().find_map(|key| match key {
            Stroke::Again { vk, down } if mac_of(*vk) == Some(code) => Some(*down),
            _ => None,
        });
        if let Some(down) = first {
            turn(&mut flags, code, !down);
        }
    }
    flags
}

fn turn(flags: &mut CGEventFlags, code: u16, down: bool) {
    let Some((_, bit, shared)) = MODIFIERS.into_iter().find(|m| m.0 == code) else {
        return;
    };
    let sides = MODIFIERS.iter().filter(|m| m.2 == shared);
    let sides = sides.fold(0, |bits, m| bits | m.1);
    flags.0 = if down { flags.0 | bit } else { flags.0 & !bit };
    if flags.0 & sides != 0 {
        *flags |= shared;
    } else {
        flags.0 &= !shared.0;
    }
}

/// The lock itself, with its light. An error is the system's code.
fn turn_caps_lock() -> Result<(), i32> {
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(port: u32, matching: *mut c_void) -> u32;
        fn IOServiceOpen(service: u32, task: u32, kind: u32, connection: *mut u32) -> c_int;
        fn IOServiceClose(connection: u32) -> c_int;
        fn IOObjectRelease(object: u32) -> c_int;
        fn IOHIDGetModifierLockState(connection: u32, which: c_int, on: *mut bool) -> c_int;
        fn IOHIDSetModifierLockState(connection: u32, which: c_int, on: bool) -> c_int;
        static mach_task_self_: u32;
    }
    const PARAMETERS: u32 = 1; // kIOHIDParamConnectType
    const CAPS_LOCK: c_int = 1; // kIOHIDCapsLockState
    let done = |code| if code == 0 { Ok(()) } else { Err(code) };
    // SAFETY: the name is a constant; the matching is taken by the call it goes to; what is opened
    // is closed once, and the numbers and the flag outlive the calls.
    unsafe {
        let matching = IOServiceMatching(c"IOHIDSystem".as_ptr());
        let service = IOServiceGetMatchingService(0, matching);
        if service == 0 {
            return Err(0);
        }
        let mut connection = 0;
        let opened = done(IOServiceOpen(
            service,
            mach_task_self_,
            PARAMETERS,
            &mut connection,
        ));
        IOObjectRelease(service);
        opened?;
        let mut on = false;
        let turned = done(IOHIDGetModifierLockState(connection, CAPS_LOCK, &mut on))
            .and_then(|()| done(IOHIDSetModifierLockState(connection, CAPS_LOCK, !on)));
        IOServiceClose(connection);
        turned
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_graphics::CGEventType;

    use super::*;

    const SHIFT: u16 = 0xa0;
    const RIGHT_SHIFT: u16 = 0xa1;
    const CMD: u16 = 0xa2;
    const SHIFT_DOWN: u64 = 0x2_0002;
    const RIGHT_SHIFT_DOWN: u64 = 0x2_0004;
    const CMD_DOWN: u64 = 0x10_0008;
    const CAPS: u64 = 0x1_0000;

    #[derive(Debug, PartialEq)]
    enum Sent {
        Key {
            code: i64,
            down: bool,
            mark: u32,
            flags: u64,
            text: String,
        },
        Caps,
    }

    fn sent(keys: &[Stroke], held: u64) -> Vec<Sent> {
        let read = |step: Step| {
            let Step::Event(event) = step else {
                return Sent::Caps;
            };
            let field = |f| CGEvent::integer_value_field(Some(&event), f);
            let mut units = [0; 20];
            let mut len = 0;
            // SAFETY: the room is as long as said; both outlive the call.
            unsafe {
                CGEvent::keyboard_get_unicode_string(
                    Some(&event),
                    20,
                    &mut len,
                    units.as_mut_ptr(),
                );
            }
            let kind = CGEvent::r#type(Some(&event));
            let flags = CGEvent::flags(Some(&event));
            let code = field(CGEventField::KeyboardEventKeycode);
            Sent::Key {
                code,
                down: match kind {
                    CGEventType::KeyDown => true,
                    CGEventType::KeyUp => false,
                    // A modifier: as the hook reads it.
                    _ => {
                        let its = MODIFIERS.iter().find(|m| i64::from(m.0) == code).unwrap();
                        flags.0 & its.1 != 0
                    }
                },
                mark: field(CGEventField::EventSourceUserData) as u32,
                flags: flags.0,
                text: String::from_utf16_lossy(&units[..len as usize]),
            }
        };
        let steps = steps(keys, CGEventFlags(held)).unwrap();
        steps.into_iter().map(read).collect()
    }

    /// Without the last, which must be the end.
    fn before_the_end(keys: &[Stroke], held: u64) -> Vec<Sent> {
        parts(keys, held).0
    }

    /// And the flags of the end.
    fn parts(keys: &[Stroke], held: u64) -> (Vec<Sent>, u64) {
        let mut sent = sent(keys, held);
        let Some(Sent::Key {
            code: 52,
            down: false,
            mark: marks::END,
            flags,
            ..
        }) = sent.pop()
        else {
            panic!("the end is not the last");
        };
        (sent, flags)
    }

    fn codes(sent: &[Sent]) -> Vec<(i64, bool, u32, u64)> {
        let key = |s: &Sent| match *s {
            Sent::Key {
                code,
                down,
                mark,
                flags,
                ..
            } => (code, down, mark, flags),
            Sent::Caps => (-1, false, 0, 0),
        };
        sent.iter().map(key).collect()
    }

    fn again(vk: u16, down: bool) -> Stroke {
        Stroke::Again { vk, down }
    }

    #[test]
    fn nothing_to_press_still_has_an_end() {
        assert_eq!(before_the_end(&[], SHIFT_DOWN), []);
        assert_eq!(sent(&[], 0).len(), 1);
    }

    #[test]
    fn keys_text_and_caps_lock_go_in_their_order_with_no_modifier() {
        let keys = [
            Stroke::CapsLock,
            Stroke::Key(0x08),
            Stroke::Text("п😀".into()),
            Stroke::Key(0x20),
        ];
        let sent = before_the_end(&keys, SHIFT_DOWN);
        assert_eq!(sent[0], Sent::Caps);
        let own = |code, down| (code, down, marks::TYPED, 0);
        assert_eq!(
            codes(&sent[1..]),
            [
                own(51, true),
                own(51, false),
                own(0, true),
                own(0, false),
                own(0, true),
                own(0, false),
                own(49, true),
                own(49, false),
            ]
        );
        let texts: Vec<_> = sent[3..7]
            .iter()
            .map(|s| match s {
                Sent::Key { text, .. } => text.as_str(),
                Sent::Caps => "",
            })
            .collect();
        assert_eq!(texts, ["п", "п", "😀", "😀"]);
    }

    #[test]
    fn a_caps_lock_that_does_not_turn_stops_nothing_and_is_told() {
        let keys = [Stroke::CapsLock, Stroke::Key(0x08), Stroke::CapsLock];
        let mut turns = vec![Ok(()), Err(7)];
        let mut posted = 0;
        let steps = steps(&keys, CGEventFlags(0));
        let done = go(steps, 3, |_| posted += 1, || turns.pop().unwrap());
        let why = TypeError::System(7);
        assert_eq!(done, Err(NotPressed { why, sent: 3 }));
        assert_eq!(posted, 3); // the key and the end
    }

    #[test]
    fn with_an_event_the_system_does_not_make_nothing_goes() {
        let done = go(None, 3, |_| panic!("posted"), || panic!("turned"));
        let why = TypeError::System(0);
        assert_eq!(done, Err(NotPressed { why, sent: 0 }));
    }

    #[test]
    fn a_key_again_has_its_own_mark_and_the_modifiers_held() {
        let sent = before_the_end(&[again(0x41, true), again(0x41, false)], SHIFT_DOWN);
        let a = |down| (0, down, marks::AGAIN, SHIFT_DOWN);
        assert_eq!(codes(&sent), [a(true), a(false)]);
    }

    /// The person let go of Shift by now, or still holds it: the letters were typed with it.
    #[test]
    fn a_modifier_among_the_keys_counts_from_its_place() {
        let keys = [
            again(0x41, true),
            again(SHIFT, false),
            again(0x42, true),
            again(SHIFT, true),
            again(0x43, true),
        ];
        for now in [0, SHIFT_DOWN] {
            let flags: Vec<_> = codes(&before_the_end(&keys, now))
                .iter()
                .map(|k| k.3)
                .collect();
            assert_eq!(flags, [SHIFT_DOWN, 0, 0, SHIFT_DOWN, SHIFT_DOWN]);
        }
    }

    #[test]
    fn both_shifts_and_another_modifier_are_told_apart() {
        let keys = [
            again(SHIFT, true),
            again(RIGHT_SHIFT, true),
            again(SHIFT, false),
            again(RIGHT_SHIFT, false),
        ];
        let sent = codes(&before_the_end(&keys, CMD_DOWN));
        let of = |code, down, flags| (code, down, marks::AGAIN, flags | CMD_DOWN);
        assert_eq!(
            sent,
            [
                of(56, true, SHIFT_DOWN),
                of(60, true, SHIFT_DOWN | RIGHT_SHIFT_DOWN),
                of(56, false, RIGHT_SHIFT_DOWN),
                of(60, false, 0),
            ]
        );
        assert_eq!(
            codes(&before_the_end(&[again(CMD, false)], CMD_DOWN))[0].3,
            0
        );
    }

    #[test]
    fn a_letter_after_caps_lock_is_turned_with_it() {
        let keys = [again(0x41, true), Stroke::CapsLock, again(0x42, true)];
        for (before, after) in [(CAPS, 0), (0, CAPS)] {
            let sent = codes(&before_the_end(&keys, before));
            assert_eq!((sent[0].3, sent[2].3), (before, after));
        }
    }

    /// Programs know an arrow by these flags, not by its code alone.
    #[test]
    fn an_arrow_and_the_number_pad_keep_what_the_keyboard_says_of_them() {
        let pad = CGEventFlags::MaskNumericPad.0;
        let func = CGEventFlags::MaskSecondaryFn.0;
        let keys = [
            again(0x25, true),
            again(0x60, true),
            again(0x24, true),
            again(0x74, true),
            again(0x41, true),
        ];
        let flags: Vec<_> = codes(&before_the_end(&keys, 0))
            .iter()
            .map(|k| k.3)
            .collect();
        assert_eq!(flags, [pad | func, pad, func, func, 0]);
    }

    /// The system takes what is held from the latest event.
    #[test]
    fn the_end_tells_what_is_held_and_whether_caps_lock_is_on() {
        assert_eq!(parts(&[], SHIFT_DOWN).1, SHIFT_DOWN);
        assert_eq!(parts(&[Stroke::CapsLock], 0).1, CAPS);
        assert_eq!(parts(&[Stroke::CapsLock], CAPS).1, 0);
        assert_eq!(
            parts(&[Stroke::Text("a".into())], CAPS | CMD_DOWN).1,
            CAPS | CMD_DOWN
        );
    }

    #[test]
    fn a_key_a_mac_does_not_have_is_left_out() {
        assert_eq!(
            before_the_end(&[again(0xff, true), Stroke::Key(0xff)], 0),
            []
        );
    }
}
