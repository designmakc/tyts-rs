//! Keys through SendInput, all in one call: nothing the person types gets in between.

use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, VK_CAPITAL,
};

use super::hook::{EMPTY_KEY, input, send};
use crate::{Stroke, TypeError, marks};

pub fn press(keys: &[Stroke]) -> Result<(), TypeError> {
    if send(&inputs(keys)) {
        return Ok(());
    }
    let error = windows::core::Error::from_thread().code();
    Err(if error == E_ACCESSDENIED {
        TypeError::NotAllowed
    } else {
        TypeError::System(error.0)
    })
}

fn inputs(keys: &[Stroke]) -> Vec<INPUT> {
    let mut inputs = vec![];
    for key in keys {
        match key {
            Stroke::Key(vk) => inputs.extend(tap(*vk, marks::TYPED)),
            Stroke::Text(text) => {
                // Outside the BMP a character goes as two units, each a key of its own.
                for unit in text.encode_utf16() {
                    let up = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
                    inputs.push(input(0, unit, KEYEVENTF_UNICODE, marks::TYPED));
                    inputs.push(input(0, unit, up, marks::TYPED));
                }
            }
            Stroke::Again { vk, down } => inputs.push(half(*vk, *down, marks::AGAIN)),
            Stroke::CapsLock => inputs.extend(tap(VK_CAPITAL.0, marks::TYPED)),
        }
    }
    // A key let go types nothing, and leaves alone an accent or a character still being composed.
    inputs.push(input(EMPTY_KEY, 0, KEYEVENTF_KEYUP, marks::END));
    inputs
}

pub fn tap(vk: u16, mark: u32) -> [INPUT; 2] {
    [half(vk, true, mark), half(vk, false, mark)]
}

/// With its scan code, as from a keyboard: some programs look at nothing else.
pub fn half(vk: u16, down: bool, mark: u32) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if is_extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    // SAFETY: only asks the system.
    let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) };
    input(vk, scan as u16, flags, mark)
}

/// Not said, Windows takes the key for its twin: an arrow for the number pad's, the right Alt for
/// the left one.
fn is_extended(vk: u16) -> bool {
    // Page Up to Down, Print Screen, Insert, Delete, Win, Menu, the pad's /, Num Lock, right Ctrl
    // and Alt.
    matches!(
        vk,
        0x21..=0x28 | 0x2c..=0x2e | 0x5b..=0x5d | 0x6f | 0x90 | 0xa3 | 0xa5
    )
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_BACK};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    use windows::core::w;

    use super::super::testing::{Front, pump, real_windows};
    use super::*;
    use crate::{Hook, HookEvent, Input, Verdict};

    const UP: KEYBD_EVENT_FLAGS = KEYEVENTF_KEYUP;
    const DOWN: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0);

    fn sent(keys: &[Stroke]) -> Vec<(u16, u16, KEYBD_EVENT_FLAGS, u32)> {
        let read = |i: &INPUT| {
            // SAFETY: made as keys by `input`.
            let key = unsafe { i.Anonymous.ki };
            (key.wVk.0, key.wScan, key.dwFlags, key.dwExtraInfo as u32)
        };
        let mut sent: Vec<_> = inputs(keys).iter().map(read).collect();
        assert_eq!(sent.pop(), Some((EMPTY_KEY, 0, UP, marks::END)));
        sent
    }

    #[test]
    fn nothing_to_press_still_has_an_end() {
        assert_eq!(sent(&[]), []);
    }

    #[test]
    fn keys_text_and_caps_lock_go_in_their_order() {
        let keys = [
            Stroke::CapsLock,
            Stroke::Key(VK_BACK.0),
            Stroke::Text("п😀".into()),
        ];
        let key = |vk, scan, flags| (vk, scan, flags, marks::TYPED);
        let unit = |unit| {
            [
                key(0, unit, KEYEVENTF_UNICODE),
                key(0, unit, KEYEVENTF_UNICODE | UP),
            ]
        };
        let mut expected = vec![
            key(0x14, 0x3a, DOWN),
            key(0x14, 0x3a, UP),
            key(0x08, 0x0e, DOWN),
            key(0x08, 0x0e, UP),
        ];
        expected.extend([unit(0x43f), unit(0xd83d), unit(0xde00)].concat());
        assert_eq!(sent(&keys), expected);
    }

    #[test]
    fn a_key_again_has_its_own_mark_and_says_when_it_is_extended() {
        let again = |vk, down| Stroke::Again { vk, down };
        let key = |vk, scan, flags| (vk, scan, flags, marks::AGAIN);
        assert_eq!(
            sent(&[again(0x41, true), again(0xa5, false), again(0x25, true)]),
            [
                key(0x41, 0x1e, DOWN),
                key(0xa5, 0x38, UP | KEYEVENTF_EXTENDEDKEY),
                key(0x25, 0x4b, KEYEVENTF_EXTENDEDKEY),
            ]
        );
    }

    // With the real keyboard, in a field of the test's own. In CI alone.

    fn field(front: &Front) -> String {
        let mut text = [0; 64];
        // SAFETY: a window of ours, on this thread.
        let len = unsafe { GetWindowTextW(front.window, &mut text) };
        String::from_utf16_lossy(&text[..len as usize])
    }

    fn hook() -> (Hook, Receiver<HookEvent>) {
        let (tell, told) = channel();
        let hook = Hook::start(move |event| {
            let _ = tell.send(event);
            Verdict::Pass
        });
        (hook.unwrap(), told)
    }

    /// Until the hook tells that all is past it. What it told before that.
    fn typed(told: &Receiver<HookEvent>) -> Vec<HookEvent> {
        let mut heard = vec![];
        let mut ended = false;
        pump(Duration::from_secs(5), || {
            for event in told.try_iter() {
                match event {
                    HookEvent::Typed { .. } => ended = true,
                    other => heard.push(other),
                }
            }
            ended
        });
        assert!(ended, "the end was not told");
        // The field gets its keys a moment later.
        pump(Duration::from_millis(100), || false);
        heard
    }

    #[test]
    fn a_word_is_erased_typed_anew_and_the_keys_after_it_are_pressed_again() {
        let _turn = real_windows();
        let front = Front::of(w!("EDIT"));
        let (_hook, told) = hook();
        press(&[Stroke::Text("ghbdtn".into())]).unwrap();
        assert_eq!(typed(&told), []);
        assert_eq!(field(&front), "ghbdtn");

        assert!(front.is_in_front());
        let mut keys = vec![Stroke::Key(VK_BACK.0); 6];
        keys.push(Stroke::Text("привет".into()));
        for vk in [0x31, 0x32] {
            keys.extend([true, false].map(|down| Stroke::Again { vk, down }));
        }
        let began = Instant::now();
        press(&keys).unwrap();
        let pressed = began.elapsed();
        let heard = typed(&told);
        println!(
            "pressed in {pressed:?}, all told and typed in {:?}",
            began.elapsed()
        );
        assert_eq!(field(&front), "привет12");
        let again: Vec<_> = heard
            .iter()
            .map(|event| match *event {
                HookEvent::Replayed {
                    input: Input::Key { vk, down, .. },
                    ..
                } => (vk, down),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            again,
            [(0x31, true), (0x31, false), (0x32, true), (0x32, false)]
        );
    }

    #[test]
    fn without_a_hook_the_end_types_nothing() {
        let _turn = real_windows();
        let front = Front::of(w!("EDIT"));
        press(&[Stroke::Text("a".into())]).unwrap();
        for _ in 0..3 {
            press(&[]).unwrap();
        }
        press(&[Stroke::Text("b😀".into())]).unwrap();
        pump(Duration::from_millis(300), || false);
        assert_eq!(field(&front), "ab😀");
    }

    #[test]
    fn caps_lock_is_turned_over_and_back() {
        let _turn = real_windows();
        let _front = Front::of(w!("EDIT"));
        let (_hook, told) = hook();
        // SAFETY: only asks the system.
        let is_on = || unsafe { GetKeyState(VK_CAPITAL.0.into()) & 1 != 0 };
        let before = is_on();
        press(&[Stroke::CapsLock]).unwrap();
        assert_eq!(typed(&told), []);
        let turned = is_on();
        press(&[Stroke::CapsLock]).unwrap();
        typed(&told);
        assert_eq!((turned, is_on()), (!before, before));
    }
}
