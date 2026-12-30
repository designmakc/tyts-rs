//! What the person holds down, the same for both systems: the handler hears every press end,
//! even when the system hid its release (the lock screen, a password field, another program's
//! rights), and its panic never costs a key.

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::{HookEvent, Input, Verdict};

/// A key held down repeats within a second at the slowest setting of Windows; twice that to be sure.
const SILENCE_MS: u64 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// The system's own code, which tells apart keys with one `vk` (both Enters).
    pub code: u16,
    pub vk: u16,
    /// Kept from the program: the handler answered `Take` to its press.
    pub taken: bool,
    /// When it was last told as down, a repeat included.
    heard_ms: u64,
    /// No other key went down since: only such a key repeats.
    last: bool,
}

// For Windows, which does not mark a repeat and takes a kept key for one that is up.
#[cfg_attr(all(target_os = "macos", not(test)), expect(dead_code))]
impl Key {
    /// Whether a kept key is held still. Its release may have gone to a program Tyts may not
    /// hear (one run as administrator): held, the last key repeats, so its silence tells.
    pub fn still_kept(self, at_ms: u64) -> bool {
        self.taken && !(self.last && at_ms.saturating_sub(self.heard_ms) > SILENCE_MS)
    }
}

fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0xa0..=0xa5 | 0x5b | 0x5c)
}

/// Kept from the program, a modifier would stay held for it.
fn never_a_modifier(vk: u16, verdict: Verdict) -> Verdict {
    if is_modifier(vk) && verdict == Verdict::Take {
        Verdict::Pass
    } else {
        verdict
    }
}

pub struct Held<F> {
    handler: F,
    keys: Vec<Key>,
}

impl<F: FnMut(HookEvent) -> Verdict> Held<F> {
    pub fn new(handler: F) -> Held<F> {
        Held {
            handler,
            keys: Vec::new(),
        }
    }

    pub fn restarted(&mut self) {
        self.keys.clear();
        self.tell(HookEvent::Restarted);
    }

    /// A key went down or up. `repeat`: the system repeats a key held down. `is_down` says
    /// whether a key told as held still is.
    pub fn key(
        &mut self,
        code: u16,
        vk: u16,
        down: bool,
        repeat: bool,
        at_ms: u64,
        is_down: impl Fn(Key) -> bool,
    ) -> Verdict {
        self.settle(at_ms, |k| {
            if k.code == code {
                !down || repeat
            } else {
                is_down(k)
            }
        });
        let verdict = self.input(Input::Key { vk, down }, at_ms);
        if down {
            let taken = verdict == Verdict::Take && !is_modifier(vk);
            self.went_down(code, vk, taken, at_ms);
        } else {
            self.keys.retain(|k| k.code != code);
        }
        never_a_modifier(vk, verdict)
    }

    /// A key of the person's that Tyts presses again. It is not held: the person has let go of it
    /// since, or holds the first press still.
    pub fn replayed(&mut self, vk: u16, down: bool, at_ms: u64) -> Verdict {
        let input = Input::Key { vk, down };
        let verdict = self.tell(HookEvent::Replayed { input, at_ms });
        never_a_modifier(vk, verdict)
    }

    fn went_down(&mut self, code: u16, vk: u16, taken: bool, at_ms: u64) {
        for k in &mut self.keys {
            k.last = false;
        }
        match self.keys.iter_mut().find(|k| k.code == code) {
            Some(k) => {
                k.heard_ms = at_ms;
                k.last = true;
            }
            None => self.keys.push(Key {
                code,
                vk,
                taken,
                heard_ms: at_ms,
                last: true,
            }),
        }
    }

    /// Whether a press of a kept key is its repeat, not a new press after a release missed.
    #[cfg_attr(all(target_os = "macos", not(test)), expect(dead_code))]
    pub fn repeats(&self, code: u16, at_ms: u64) -> bool {
        self.keys
            .iter()
            .any(|k| k.code == code && k.last && k.still_kept(at_ms))
    }

    /// A mouse button or the wheel.
    pub fn mouse(&mut self, input: Input, at_ms: u64, is_down: impl Fn(Key) -> bool) -> Verdict {
        self.settle(at_ms, is_down);
        self.input(input, at_ms)
    }

    /// Tells of the releases missed. A key's own comes as if now; after a modifier's all is
    /// forgotten, or it would pass for a tap.
    fn settle(&mut self, at_ms: u64, is_down: impl Fn(Key) -> bool) {
        let (down, lost): (Vec<Key>, Vec<Key>) = self.keys.iter().partition(|&&k| is_down(k));
        if lost.iter().any(|k| is_modifier(k.vk)) {
            return self.restarted();
        }
        self.keys = down;
        for Key { vk, .. } in lost {
            self.input(Input::Key { vk, down: false }, at_ms);
        }
    }

    fn input(&mut self, input: Input, at_ms: u64) -> Verdict {
        self.tell(HookEvent::Input { input, at_ms })
    }

    /// Also what is told as it comes: a key of a program is not held by the person.
    pub fn tell(&mut self, event: HookEvent) -> Verdict {
        catch_unwind(AssertUnwindSafe(|| (self.handler)(event))).unwrap_or(Verdict::Pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tyts_core::{Binding, Edge, Hotkey, Matcher, Side};

    const LCTRL: u16 = 0xa2;
    const TAB: u16 = 0x09;
    const T: u16 = 0x54;
    const V: u16 = 0x56;

    /// The hook over the real matcher; an action is its hotkey's text. A key's code is its vk.
    struct Bench {
        held: Held<Box<dyn FnMut(HookEvent) -> Verdict>>,
        acted: Rc<RefCell<Vec<(&'static str, Edge)>>>,
        restarts: Rc<RefCell<usize>>,
        now: u64,
    }

    impl Bench {
        fn new(hotkeys: &[&'static str]) -> Bench {
            let mut matcher = Matcher::new(
                hotkeys
                    .iter()
                    .map(|&h| Binding {
                        action: h,
                        hotkey: Hotkey::parse(h).unwrap(),
                        hold: false,
                    })
                    .collect(),
            );
            let acted = Rc::new(RefCell::new(Vec::new()));
            let restarts = Rc::new(RefCell::new(0));
            let (a, r) = (acted.clone(), restarts.clone());
            let handler = move |e| match e {
                HookEvent::Input { input, at_ms } => {
                    let (verdict, edges) = matcher.feed(input, at_ms);
                    a.borrow_mut().extend(edges);
                    verdict
                }
                HookEvent::Restarted => {
                    matcher.reset();
                    *r.borrow_mut() += 1;
                    Verdict::Pass
                }
                _ => Verdict::Pass,
            };
            Bench {
                held: Held::new(Box::new(handler)),
                acted,
                restarts,
                now: 0,
            }
        }

        /// `really`: the keys the system says are down at that moment.
        fn key(&mut self, vk: u16, down: bool, really: &[u16]) -> Verdict {
            self.now += 10;
            self.held
                .key(vk, vk, down, false, self.now, |k| really.contains(&k.vk))
        }

        fn acted(&self) -> Vec<(&'static str, Edge)> {
            self.acted.borrow().clone()
        }
    }

    #[test]
    fn a_tap_works_after_tab_was_let_go_in_a_password_field() {
        let mut b = Bench::new(&["LeftControl"]);
        b.key(TAB, true, &[TAB]);
        b.key(LCTRL, true, &[LCTRL]);
        b.key(LCTRL, false, &[]);
        assert_eq!(b.acted(), [("LeftControl", Edge::Pressed)]);
        assert_eq!(*b.restarts.borrow(), 0);
    }

    #[test]
    fn a_key_still_held_spoils_the_tap() {
        let mut b = Bench::new(&["LeftControl"]);
        b.key(TAB, true, &[TAB]);
        b.key(LCTRL, true, &[TAB, LCTRL]);
        b.key(LCTRL, false, &[TAB]);
        assert_eq!(b.acted(), []);
    }

    /// The system may know of a release before its event comes: typing fast must not lose Ctrl.
    #[test]
    fn overlapping_keys_keep_the_modifier() {
        let mut b = Bench::new(&["Control+T", "Control+V"]);
        b.key(LCTRL, true, &[LCTRL]);
        b.key(T, true, &[LCTRL, T]);
        assert_eq!(b.key(V, true, &[LCTRL, V]), Verdict::Take);
        b.key(T, false, &[LCTRL, V]);
        b.key(V, false, &[LCTRL]);
        assert_eq!(
            b.acted(),
            [
                ("Control+T", Edge::Pressed),
                ("Control+T", Edge::Released),
                ("Control+V", Edge::Pressed),
                ("Control+V", Edge::Released),
            ]
        );
        assert_eq!(*b.restarts.borrow(), 0);
    }

    #[test]
    fn a_key_pressed_again_after_a_lost_release_acts_again() {
        let mut b = Bench::new(&["F9"]);
        b.key(0x78, true, &[0x78]);
        b.key(0x78, true, &[0x78]);
        let pressed = ("F9", Edge::Pressed);
        assert_eq!(b.acted(), [pressed, ("F9", Edge::Released), pressed]);
    }

    #[test]
    fn a_repeated_key_is_no_new_press() {
        let mut b = Bench::new(&["F9"]);
        for repeat in [false, true, true] {
            b.held.key(0x78, 0x78, true, repeat, 0, |_| true);
        }
        assert_eq!(b.acted(), [("F9", Edge::Pressed)]);
    }

    #[test]
    fn a_lost_modifier_does_not_join_a_side_button_or_a_key() {
        let mut b = Bench::new(&["Control+MouseBack", "Control+T"]);
        let back = Input::Mouse {
            button: Side::Back,
            down: true,
        };
        b.key(LCTRL, true, &[LCTRL]);
        assert_eq!(b.held.mouse(back, 0, |_| false), Verdict::Pass);
        assert_eq!(*b.restarts.borrow(), 1);
        b.key(LCTRL, true, &[LCTRL]);
        assert_eq!(b.key(T, true, &[T]), Verdict::Pass);
        assert_eq!(b.acted(), []);
    }

    /// Windows as the hook sees it: `down` lists the keys it says are down, never a kept one.
    fn windows(b: &mut Bench, vk: u16, went_down: bool, down: &[u16], at: u64) -> Verdict {
        let repeat = b.held.repeats(vk, at) || down.contains(&vk);
        b.held.key(vk, vk, went_down, repeat, at, |k| {
            k.still_kept(at) || down.contains(&k.vk)
        })
    }

    const F9: u16 = 0x78;
    const PRESSED: (&str, Edge) = ("F9", Edge::Pressed);
    const RELEASED: (&str, Edge) = ("F9", Edge::Released);

    #[test]
    fn a_kept_key_repeats_however_long_it_is_held() {
        let mut b = Bench::new(&["F9"]);
        // The longest wait before the first repeat, then half a minute.
        for at in [0].into_iter().chain((1000..30_000).step_by(30)) {
            assert_eq!(windows(&mut b, F9, true, &[], at), Verdict::Take);
        }
        assert_eq!(b.acted(), [PRESSED]);
        assert_eq!(windows(&mut b, F9, false, &[], 30_010), Verdict::Take);
        assert_eq!(b.acted(), [PRESSED, RELEASED]);
    }

    /// Ctrl+T is Tyts's, and brings a window of an administrator to the front: T is let go there.
    #[test]
    fn a_kept_key_let_go_unheard_spoils_no_tap_and_no_new_press() {
        let lose_t = || {
            let mut b = Bench::new(&["Control+T", "LeftControl"]);
            windows(&mut b, LCTRL, true, &[], 0);
            assert_eq!(windows(&mut b, T, true, &[LCTRL], 100), Verdict::Take);
            windows(&mut b, LCTRL, false, &[LCTRL], 200);
            b.acted.borrow_mut().clear();
            b
        };
        let t_released = ("Control+T", Edge::Released);

        let mut b = lose_t();
        windows(&mut b, LCTRL, true, &[], 5000);
        windows(&mut b, LCTRL, false, &[LCTRL], 5100);
        assert_eq!(b.acted(), [t_released, ("LeftControl", Edge::Pressed)]);

        let mut b = lose_t();
        assert_eq!(windows(&mut b, T, true, &[], 5000), Verdict::Pass);
        assert_eq!(b.acted(), [t_released]);
    }

    /// Another key, a modifier too, ends the repeats: silence means nothing then.
    #[test]
    fn a_kept_key_held_silent_under_another_key_stays_held() {
        for other in [T, LCTRL] {
            let mut b = Bench::new(&["F9"]);
            windows(&mut b, F9, true, &[], 0);
            windows(&mut b, other, true, &[], 500);
            windows(&mut b, other, false, &[other], 600);
            b.held
                .mouse(Input::OtherMouse, 60_000, |k| k.still_kept(60_000));
            assert_eq!(b.acted(), [PRESSED]);
            windows(&mut b, F9, false, &[], 60_100);
            assert_eq!(b.acted(), [PRESSED, RELEASED]);
        }
    }

    #[test]
    fn a_kept_key_pressed_after_another_key_is_a_new_press() {
        let mut b = Bench::new(&["F9"]);
        windows(&mut b, F9, true, &[], 0);
        windows(&mut b, T, true, &[], 100);
        windows(&mut b, F9, true, &[T], 300);
        assert_eq!(b.acted(), [PRESSED, RELEASED, PRESSED]);
    }

    #[test]
    fn a_modifier_is_never_kept() {
        let mut held = Held::new(|_| Verdict::Take);
        for down in [true, false] {
            let verdict = held.key(LCTRL, LCTRL, down, false, 0, |_| true);
            assert_eq!(verdict, Verdict::Pass);
        }
    }

    #[test]
    fn a_panic_lets_the_key_through_and_the_next_one_is_heard() {
        let mut calls = 0;
        let mut held = Held::new(move |_| {
            calls += 1;
            if calls == 1 {
                panic!("a test's own panic")
            }
            Verdict::Take
        });
        assert_eq!(held.key(T, T, true, false, 0, |_| true), Verdict::Pass);
        assert_eq!(held.key(V, V, true, false, 0, |_| true), Verdict::Take);
    }
}
