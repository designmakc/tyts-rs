//! Tells Tyts's keys in the stream of everything pressed.

use crate::hotkey::{DOUBLE_MS, Together, VK_C, masks, mod_of, mods_of};
use crate::{Hotkey, Mod, Side};

/// A modifier held longer than this was not tapped.
const TAP_MS: u64 = 600;

/// Something pressed or let go by the person: neither Tyts's own keys nor another program's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Key {
        vk: u16,
        down: bool,
    },
    Mouse {
        button: Side,
        down: bool,
    },
    /// Another button went down, or the wheel turned; never a mere move.
    OtherMouse,
}

/// What becomes of the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Goes on to the program in front.
    Pass,
    /// Tyts's: the program never sees it.
    Take,
    /// An Alt or Win going up: goes on behind a key that types nothing, or it would open a menu.
    Mask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Pressed,
    Released,
    /// The modifier held for its action turned out to be part of a combination.
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binding<A> {
    pub action: A,
    pub hotkey: Hotkey,
    /// The action lasts while the key is held: a tap then acts as it goes down, not up.
    /// Keys and buttons tell both edges anyway; a chord, a double and Ctrl+C twice only `Pressed`.
    pub hold: bool,
}

pub struct Matcher<A> {
    keys: Vec<Binding<A>>,
    pressed: Pressed<A>,
}

/// What is held, and what it may yet become.
struct Pressed<A> {
    held: Vec<u16>,
    /// Keys and buttons kept from the program: their release is kept too, and ends their action.
    taken: Vec<(u16, A)>,
    taken_buttons: Vec<(Side, A)>,
    /// A modifier held alone so far, and when it went down.
    alone: Option<(u16, u64)>,
    /// None once anything else is pressed, or when a key was held before.
    together: Option<Together>,
    /// A modifier whose action lasts while it is held.
    lasting: Option<(u16, A)>,
    /// The modifier last tapped, and when it was let go.
    last_tap: Option<(u16, u64)>,
    last_copy: Option<u64>,
    /// The program saw Alt or Win go down but not the key taken with it.
    menu: bool,
}

impl<A> Default for Pressed<A> {
    fn default() -> Pressed<A> {
        Pressed {
            held: Vec::new(),
            taken: Vec::new(),
            taken_buttons: Vec::new(),
            alone: None,
            together: None,
            lasting: None,
            last_tap: None,
            last_copy: None,
            menu: false,
        }
    }
}

impl<A> Pressed<A> {
    /// Something else was pressed: no tap, no double, no chord.
    fn spoil(&mut self) {
        self.alone = None;
        self.together = None;
        self.last_tap = None;
    }

    /// Tapped alone, Alt and Win open a menu. With Ctrl they do not.
    fn mind_menu(&mut self, mods: &[Mod]) {
        self.menu |= mods.iter().any(|&m| opens_menu(m)) && !mods.contains(&Mod::Control);
    }
}

fn opens_menu(m: Mod) -> bool {
    matches!(m, Mod::Alt | Mod::Super)
}

impl<A: Copy + PartialEq> Matcher<A> {
    /// The first of two bindings with the same hotkey wins.
    pub fn new(keys: Vec<Binding<A>>) -> Matcher<A> {
        Matcher {
            keys,
            pressed: Pressed::default(),
        }
    }

    pub fn feed(&mut self, input: Input, at_ms: u64) -> (Verdict, Vec<(A, Edge)>) {
        let mut edges = Vec::new();
        let verdict = match input {
            Input::Key { vk, .. } if masks(vk) => Verdict::Pass,
            Input::Key { vk, down: true } => self.key_down(vk, at_ms, &mut edges),
            Input::Key { vk, down: false } => self.key_up(vk, at_ms, &mut edges),
            Input::Mouse { button, down: true } => self.button_down(button, &mut edges),
            Input::Mouse {
                button,
                down: false,
            } => release(&mut self.pressed.taken_buttons, button, &mut edges),
            Input::OtherMouse => {
                self.pressed.spoil();
                self.pressed.last_copy = None;
                Verdict::Pass
            }
        };
        // An action the keys were taken from while it was held.
        edges.retain(|(action, _)| self.keys.iter().any(|b| b.action == *action));
        (verdict, edges)
    }

    /// Forgets what is held, after sleep or a lost hook: key-ups may have been missed.
    /// No `Released` follows, so the caller ends an action still held.
    pub fn reset(&mut self) {
        self.pressed = Pressed::default();
    }

    /// Other keys from now on, while some may be held. A key taken stays taken until it is let go, and its action still
    /// ends. Not told of an action no longer among the keys, so the caller ends that itself. A tap, a double or a
    /// chord begun goes on only if none of those keys changed: a modifier held is no tap of a key it was not when pressed.
    pub fn rebind(&mut self, keys: Vec<Binding<A>>) {
        let begun = |keys: &[Binding<A>]| -> Vec<Binding<A>> {
            let whole =
                |b: &&Binding<A>| matches!(b.hotkey, Hotkey::Key { .. } | Hotkey::Mouse { .. });
            keys.iter().filter(|b| !whole(b)).cloned().collect()
        };
        if begun(&self.keys) != begun(&keys) {
            self.pressed.spoil();
        }
        self.keys = keys;
    }

    fn find(&self, is: impl Fn(&Hotkey) -> bool) -> Option<&Binding<A>> {
        self.keys.iter().find(|b| is(&b.hotkey))
    }

    fn key_down(&mut self, vk: u16, at: u64, edges: &mut Vec<(A, Edge)>) -> Verdict {
        if self.pressed.held.contains(&vk) {
            // Held down, the system repeats it.
            let taken = self.pressed.taken.iter().any(|t| t.0 == vk);
            return if taken { Verdict::Take } else { Verdict::Pass };
        }
        self.pressed.held.push(vk);
        if let Some((_, action)) = self.pressed.lasting.take() {
            edges.push((action, Edge::Cancelled));
        }
        if mod_of(vk).is_some() {
            self.modifier_down(vk, at, edges);
            return Verdict::Pass;
        }
        self.pressed.spoil();
        let last_copy = self.pressed.last_copy.take();
        let mods = mods_of(&self.pressed.held);
        let hit =
            self.find(|h| matches!(h, Hotkey::Key { mods: m, vk: k } if *k == vk && *m == mods));
        if let Some(&Binding { action, .. }) = hit {
            edges.push((action, Edge::Pressed));
            self.pressed.taken.push((vk, action));
            self.pressed.mind_menu(&mods);
            return Verdict::Take;
        }
        if vk == VK_C && mods == [Mod::Control] {
            if last_copy.is_some_and(|last| at.saturating_sub(last) <= DOUBLE_MS) {
                let twice = self.find(|h| *h == Hotkey::CopyTwice);
                edges.extend(twice.map(|b| (b.action, Edge::Pressed)));
            } else {
                self.pressed.last_copy = Some(at);
            }
        }
        Verdict::Pass
    }

    fn modifier_down(&mut self, vk: u16, at: u64, edges: &mut Vec<(A, Edge)>) {
        if self.pressed.held == [vk] {
            self.pressed.alone = Some((vk, at));
            self.pressed.together = Some(Together::default());
            let tap = self.find(|h| *h == Hotkey::Tap(vk)).filter(|b| b.hold);
            if let Some(&Binding { action, .. }) = tap {
                edges.push((action, Edge::Pressed));
                self.pressed.lasting = Some((vk, action));
            }
        } else {
            self.pressed.alone = None;
        }
        if let Some(together) = &mut self.pressed.together {
            together.press(&self.pressed.held);
        }
    }

    fn key_up(&mut self, vk: u16, at: u64, edges: &mut Vec<(A, Edge)>) -> Verdict {
        self.pressed.held.retain(|&k| k != vk);
        let Some(m) = mod_of(vk) else {
            return release(&mut self.pressed.taken, vk, edges);
        };
        let alone = self.pressed.alone.take();
        let last_tap = self.pressed.last_tap.take();
        let mut acted = false;
        if let Some((_, action)) = self.pressed.lasting.take_if(|l| l.0 == vk) {
            edges.push((action, Edge::Released));
            acted = true;
        } else if let Some((_, since)) =
            alone.filter(|a| a.0 == vk && at.saturating_sub(a.1) <= TAP_MS)
        {
            acted = self.tapped(vk, since, at, last_tap, edges);
        }
        let mut mask = acted && opens_menu(m);
        if opens_menu(m) && self.pressed.menu {
            mask = true;
            self.pressed.menu = mods_of(&self.pressed.held).into_iter().any(opens_menu);
        }
        if mods_of(&self.pressed.held).is_empty() {
            let chord = self.pressed.together.take().and_then(Together::chord);
            if let Some(chord) = chord.map(Hotkey::Chord) {
                let bound = self.find(|h| *h == chord);
                edges.extend(bound.map(|b| (b.action, Edge::Pressed)));
            }
        }
        if mask { Verdict::Mask } else { Verdict::Pass }
    }

    /// A tap acts at once, though a second may make it a double. False: it is no key of Tyts's.
    fn tapped(
        &mut self,
        vk: u16,
        since: u64,
        at: u64,
        last_tap: Option<(u16, u64)>,
        edges: &mut Vec<(A, Edge)>,
    ) -> bool {
        let double = self.find(|h| *h == Hotkey::Double(vk)).map(|b| b.action);
        let tap = self.find(|h| *h == Hotkey::Tap(vk)).map(|b| b.action);
        let second =
            last_tap.is_some_and(|(k, up)| k == vk && since.saturating_sub(up) <= DOUBLE_MS);
        if let (Some(action), true) = (double, second) {
            edges.push((action, Edge::Pressed));
            return true;
        }
        self.pressed.last_tap = Some((vk, at));
        edges.extend(tap.map(|action| (action, Edge::Pressed)));
        tap.or(double).is_some()
    }

    fn button_down(&mut self, button: Side, edges: &mut Vec<(A, Edge)>) -> Verdict {
        self.pressed.spoil();
        self.pressed.last_copy = None;
        let mods = mods_of(&self.pressed.held);
        let hit = self.find(
            |h| matches!(h, Hotkey::Mouse { mods: m, button: b } if *b == button && *m == mods),
        );
        let Some(&Binding { action, .. }) = hit else {
            return Verdict::Pass;
        };
        edges.push((action, Edge::Pressed));
        self.pressed.taken_buttons.push((button, action));
        self.pressed.mind_menu(&mods);
        Verdict::Take
    }
}

/// A key or button let go: kept from the program when its press was.
fn release<K: PartialEq, A>(
    taken: &mut Vec<(K, A)>,
    key: K,
    edges: &mut Vec<(A, Edge)>,
) -> Verdict {
    let Some(i) = taken.iter().position(|t| t.0 == key) else {
        return Verdict::Pass;
    };
    edges.push((taken.swap_remove(i).1, Edge::Released));
    Verdict::Take
}

#[cfg(test)]
mod tests {
    use super::*;
    use Edge::*;
    use Verdict::*;

    const LCTRL: u16 = 0xa2;
    const RCTRL: u16 = 0xa3;
    const LSHIFT: u16 = 0xa0;
    const LALT: u16 = 0xa4;
    const RALT: u16 = 0xa5;
    const LWIN: u16 = 0x5b;
    const T: u16 = 0x54;
    const F9: u16 = 0x78;
    const ESC: u16 = 0x1b;

    /// A keyboard and a clock over a matcher; an action is its hotkey's text.
    struct Desk {
        matcher: Matcher<&'static str>,
        now: u64,
    }

    impl Desk {
        fn new(tapped: &[&'static str]) -> Desk {
            Desk::with(tapped, &[])
        }

        fn with(tapped: &[&'static str], held: &[&'static str]) -> Desk {
            let bind = |keys: &[&'static str], hold| -> Vec<Binding<&'static str>> {
                keys.iter()
                    .map(|&action| Binding {
                        action,
                        hotkey: Hotkey::parse(action).unwrap(),
                        hold,
                    })
                    .collect()
            };
            let keys = [bind(tapped, false), bind(held, true)].concat();
            Desk {
                matcher: Matcher::new(keys),
                now: 1000,
            }
        }

        fn feed(&mut self, input: Input) -> (Verdict, Vec<(&'static str, Edge)>) {
            self.now += 20;
            self.matcher.feed(input, self.now)
        }

        fn down(&mut self, vk: u16) -> (Verdict, Vec<(&'static str, Edge)>) {
            self.feed(Input::Key { vk, down: true })
        }

        fn up(&mut self, vk: u16) -> (Verdict, Vec<(&'static str, Edge)>) {
            self.feed(Input::Key { vk, down: false })
        }

        fn button(&mut self, button: Side, down: bool) -> (Verdict, Vec<(&'static str, Edge)>) {
            self.feed(Input::Mouse { button, down })
        }

        /// Pressed and let go: what happened, both events together.
        fn tap(&mut self, vk: u16) -> Vec<(&'static str, Edge)> {
            [self.down(vk).1, self.up(vk).1].concat()
        }
    }

    const NOTHING: (Verdict, Vec<(&str, Edge)>) = (Pass, vec![]);

    #[test]
    fn a_key_with_modifiers_is_kept_from_the_program() {
        let k = "Control+Alt+T";
        for hold in [false, true] {
            let mut desk = if hold {
                Desk::with(&[], &[k])
            } else {
                Desk::new(&[k])
            };
            assert_eq!(desk.down(LCTRL), NOTHING);
            assert_eq!(desk.down(LALT), NOTHING);
            assert_eq!(desk.down(T), (Take, vec![(k, Pressed)]));
            assert_eq!(desk.down(T), (Take, vec![]));
            assert_eq!(desk.up(T), (Take, vec![(k, Released)]));
            assert_eq!(desk.up(LALT), NOTHING);
            assert_eq!(desk.up(LCTRL), NOTHING);
        }
    }

    #[test]
    fn the_modifiers_match_exactly_on_either_side() {
        let mut desk = Desk::new(&["Control+T"]);
        assert_eq!(desk.down(T), NOTHING);
        assert_eq!(desk.up(T), NOTHING);
        desk.down(RCTRL);
        assert_eq!(desk.down(T).0, Take);
        // Ctrl let go first: the key is still Tyts's.
        assert_eq!(desk.up(RCTRL), NOTHING);
        assert_eq!(desk.up(T), (Take, vec![("Control+T", Released)]));
        desk.down(LCTRL);
        desk.down(LSHIFT);
        assert_eq!(desk.down(T), NOTHING);
    }

    #[test]
    fn a_tap_is_a_modifier_with_nothing_else() {
        let k = "LeftControl";
        let mut desk = Desk::new(&[k]);
        assert_eq!(desk.down(LCTRL), NOTHING);
        assert_eq!(desk.down(LCTRL), NOTHING);
        assert_eq!(desk.up(LCTRL), (Pass, vec![(k, Pressed)]));
        // With a key.
        assert_eq!(desk.down(LCTRL), NOTHING);
        assert_eq!(desk.down(VK_C), NOTHING);
        assert_eq!(desk.up(VK_C), NOTHING);
        assert_eq!(desk.up(LCTRL), NOTHING);
        // With the wheel, a click, a side button.
        for mouse in [
            Input::OtherMouse,
            Input::Mouse {
                button: Side::Back,
                down: true,
            },
        ] {
            desk.down(LCTRL);
            assert_eq!(desk.feed(mouse), NOTHING);
            assert_eq!(desk.up(LCTRL), NOTHING);
        }
        // With another modifier.
        desk.down(LCTRL);
        desk.tap(LSHIFT);
        assert_eq!(desk.up(LCTRL), NOTHING);
        // While a letter typed just before is still down.
        desk.down(T);
        desk.down(LCTRL);
        desk.up(T);
        assert_eq!(desk.up(LCTRL), NOTHING);
        // Held too long.
        desk.down(LCTRL);
        desk.now += 700;
        assert_eq!(desk.up(LCTRL), NOTHING);
        // The other side.
        assert!(desk.tap(RCTRL).is_empty());
        assert_eq!(desk.tap(LCTRL), [(k, Pressed)]);
    }

    #[test]
    fn a_modifier_held_to_talk_acts_as_it_goes_down() {
        let k = "RightAlt";
        let mut desk = Desk::with(&[], &[k]);
        assert_eq!(desk.down(RALT), (Pass, vec![(k, Pressed)]));
        assert_eq!(desk.down(RALT), NOTHING);
        desk.now += 1500;
        assert_eq!(desk.up(RALT), (Mask, vec![(k, Released)]));
        // Part of a combination after all.
        assert_eq!(desk.down(RALT), (Pass, vec![(k, Pressed)]));
        assert_eq!(desk.down(VK_C), (Pass, vec![(k, Cancelled)]));
        assert_eq!(desk.up(VK_C), NOTHING);
        assert_eq!(desk.up(RALT), NOTHING);
        desk.down(RALT);
        assert_eq!(desk.down(LSHIFT), (Pass, vec![(k, Cancelled)]));
        assert_eq!(desk.up(LSHIFT), NOTHING);
        assert_eq!(desk.up(RALT), NOTHING);
        // Pressed after another modifier it holds nothing.
        desk.down(LSHIFT);
        assert_eq!(desk.down(RALT), NOTHING);
    }

    #[test]
    fn the_mouse_does_not_end_a_phrase() {
        let k = "RightControl";
        let mut desk = Desk::with(&[], &[k]);
        desk.down(RCTRL);
        assert_eq!(desk.feed(Input::OtherMouse), NOTHING);
        assert_eq!(desk.button(Side::Back, true), NOTHING);
        assert_eq!(desk.up(RCTRL), (Pass, vec![(k, Released)]));
    }

    #[test]
    fn one_press_may_end_a_hold_and_be_a_key() {
        let mut desk = Desk::with(&["Alt+T"], &["RightAlt"]);
        desk.down(RALT);
        assert_eq!(
            desk.down(T),
            (Take, vec![("RightAlt", Cancelled), ("Alt+T", Pressed)])
        );
        assert_eq!(desk.up(T), (Take, vec![("Alt+T", Released)]));
        assert_eq!(desk.up(RALT), (Mask, vec![]));
    }

    #[test]
    fn a_tapped_alt_or_win_opens_no_menu() {
        for (k, vk) in [("LeftAlt", LALT), ("LeftSuper", LWIN)] {
            let mut desk = Desk::new(&[k]);
            assert_eq!(desk.down(vk), NOTHING);
            assert_eq!(desk.up(vk), (Mask, vec![(k, Pressed)]));
            // As a modifier, and one that is no key, it is left alone.
            desk.down(vk);
            desk.tap(T);
            assert_eq!(desk.up(vk), NOTHING);
            desk.down(RALT);
            assert_eq!(desk.up(RALT), NOTHING);
        }
    }

    #[test]
    fn alt_or_win_whose_key_was_taken_opens_no_menu() {
        // The program saw Alt or Win go down and up with nothing between.
        for (k, vk) in [("Alt+T", LALT), ("Super+T", LWIN)] {
            let mut desk = Desk::new(&[k]);
            desk.down(vk);
            assert_eq!(desk.tap(T), [(k, Pressed), (k, Released)]);
            assert_eq!(desk.up(vk), (Mask, vec![]));
            // Only this once.
            desk.down(vk);
            assert_eq!(desk.up(vk), NOTHING);
        }
        let mut desk = Desk::new(&["Alt+MouseBack"]);
        desk.down(LALT);
        desk.button(Side::Back, true);
        desk.button(Side::Back, false);
        assert_eq!(desk.up(LALT), (Mask, vec![]));
    }

    #[test]
    fn two_taps_within_a_moment_are_a_double() {
        let k = "LeftControl*2";
        let mut desk = Desk::new(&[k]);
        assert!(desk.tap(LCTRL).is_empty());
        desk.now += 280;
        assert_eq!(desk.tap(LCTRL), [(k, Pressed)]);
        // A third is the first of the next.
        assert!(desk.tap(LCTRL).is_empty());
        desk.now += 480;
        assert!(desk.tap(LCTRL).is_empty());
        // Another key, a click or the other side between them.
        desk.tap(T);
        assert!(desk.tap(LCTRL).is_empty());
        desk.feed(Input::OtherMouse);
        assert!(desk.tap(LCTRL).is_empty());
        desk.tap(RCTRL);
        assert!(desk.tap(LCTRL).is_empty());
        assert_eq!(desk.tap(LCTRL), [(k, Pressed)]);
    }

    #[test]
    fn a_tap_acts_at_once_though_a_double_may_come() {
        let mut desk = Desk::new(&["LeftControl", "LeftControl*2"]);
        assert_eq!(desk.tap(LCTRL), [("LeftControl", Pressed)]);
        assert_eq!(desk.tap(LCTRL), [("LeftControl*2", Pressed)]);
        desk.now += 600;
        assert_eq!(desk.tap(LCTRL), [("LeftControl", Pressed)]);
        desk.now += 600;
        assert_eq!(desk.tap(LCTRL), [("LeftControl", Pressed)]);
    }

    #[test]
    fn shift_for_capitals_is_no_tap() {
        let mut desk = Desk::new(&["LeftShift*2"]);
        for _ in 0..2 {
            desk.down(LSHIFT);
            assert!(desk.tap(T).is_empty());
            assert_eq!(desk.up(LSHIFT), NOTHING);
        }
        desk.tap(LSHIFT);
        assert_eq!(desk.tap(LSHIFT), [("LeftShift*2", Pressed)]);
    }

    #[test]
    fn both_taps_of_alt_twice_are_masked_and_a_mask_key_between_them_is_no_key() {
        let k = "LeftAlt*2";
        let mut desk = Desk::new(&[k]);
        desk.down(LALT);
        assert_eq!(desk.up(LALT), (Mask, vec![]));
        // AutoHotkey's, PowerToys' and others' key that keeps a menu shut.
        for vk in [0x07, 0xe8, 0xff] {
            assert_eq!(desk.down(vk), NOTHING);
            assert_eq!(desk.up(vk), NOTHING);
        }
        desk.down(LALT);
        assert_eq!(desk.up(LALT), (Mask, vec![(k, Pressed)]));
    }

    #[test]
    fn modifiers_together_act_once_all_are_let_go() {
        let k = "Control+Shift";
        let mut desk = Desk::new(&[k]);
        desk.down(LCTRL);
        desk.down(LSHIFT);
        assert_eq!(desk.up(LCTRL), NOTHING);
        assert_eq!(desk.up(LSHIFT), (Pass, vec![(k, Pressed)]));
        // With a key, or a third modifier, it is another combination.
        desk.down(LCTRL);
        desk.down(LSHIFT);
        desk.tap(T);
        desk.up(LCTRL);
        assert_eq!(desk.up(LSHIFT), NOTHING);
        desk.down(LCTRL);
        desk.down(LSHIFT);
        desk.tap(LALT);
        desk.up(LCTRL);
        assert_eq!(desk.up(LSHIFT), NOTHING);
    }

    /// One table for the two, so that a chord recorded is the chord matched.
    #[test]
    fn modifiers_together_are_recorded_as_they_are_matched() {
        const CHORDS: [&str; 5] = [
            "Control+Alt",
            "Control+Shift",
            "Control+Alt+Shift",
            "Alt+Shift",
            "Shift+Super",
        ];
        // A key goes down when it is named first, up when it is named again.
        let table: [(&[u16], &[&str]); 9] = [
            (&[LCTRL, LSHIFT, LSHIFT, LCTRL], &["Control+Shift"]),
            (&[LCTRL, LSHIFT, LCTRL, LSHIFT], &["Control+Shift"]),
            (
                &[LCTRL, LSHIFT, LALT, LSHIFT, LALT, LCTRL],
                &["Control+Alt+Shift"],
            ),
            // All three pressed, never together: neither they nor any two of them.
            (&[LCTRL, LSHIFT, LSHIFT, LALT, LALT, LCTRL], &[]),
            (&[LCTRL, LSHIFT, LCTRL, LALT, LALT, LSHIFT], &[]),
            // Together in the end.
            (
                &[LCTRL, LSHIFT, LSHIFT, LALT, LSHIFT, LSHIFT, LALT, LCTRL],
                &["Control+Alt+Shift"],
            ),
            // Shift twice while Ctrl is held.
            (
                &[LCTRL, LSHIFT, LSHIFT, LSHIFT, LSHIFT, LCTRL],
                &["Control+Shift"],
            ),
            // Both sides of one modifier are no pair, and do not stand in the way of one.
            (&[LCTRL, RCTRL, RCTRL, LCTRL], &[]),
            (
                &[LCTRL, RCTRL, RCTRL, LSHIFT, LSHIFT, LCTRL],
                &["Control+Shift"],
            ),
        ];
        for (keys, expected) in table {
            let mut desk = Desk::new(&CHORDS);
            let mut recorder = crate::Recorder::default();
            let mut held = Vec::new();
            let (mut matched, mut recorded) = (Vec::new(), Vec::new());
            for &vk in keys {
                let down = !held.contains(&vk);
                if down {
                    held.push(vk);
                } else {
                    held.retain(|&k| k != vk);
                }
                let input = Input::Key { vk, down };
                matched.extend(desk.feed(input).1.into_iter().map(|(k, _)| k.to_owned()));
                recorded.extend(recorder.feed(input, desk.now).map(|h| h.to_string()));
            }
            assert!(held.is_empty());
            assert_eq!(matched, expected, "matched {keys:x?}");
            assert_eq!(recorded, expected, "recorded {keys:x?}");
        }
    }

    #[test]
    fn copying_twice_acts_and_still_copies() {
        let k = "Control+C*2";
        let mut desk = Desk::new(&[k]);
        desk.down(LCTRL);
        assert_eq!(desk.down(VK_C), NOTHING);
        // Held down, it is still one press.
        assert_eq!(desk.down(VK_C), NOTHING);
        assert_eq!(desk.up(VK_C), NOTHING);
        desk.now += 280;
        assert_eq!(desk.down(VK_C), (Pass, vec![(k, Pressed)]));
        assert_eq!(desk.up(VK_C), NOTHING);
        // A third is the first of the next; too late is no second.
        assert!(desk.tap(VK_C).is_empty());
        desk.now += 480;
        assert!(desk.tap(VK_C).is_empty());
        // Another key between them; Shift makes it another key.
        desk.tap(T);
        assert!(desk.tap(VK_C).is_empty());
        desk.down(LSHIFT);
        assert!(desk.tap(VK_C).is_empty());
        desk.up(LSHIFT);
        assert!(desk.tap(VK_C).is_empty());
        // Ctrl let go between the two.
        desk.up(LCTRL);
        desk.down(LCTRL);
        assert_eq!(desk.tap(VK_C), [(k, Pressed)]);
    }

    #[test]
    fn a_side_button_with_or_without_a_modifier_is_kept_from_the_program() {
        let mut desk = Desk::new(&["MouseForward", "Control+MouseBack"]);
        assert_eq!(
            desk.button(Side::Forward, true),
            (Take, vec![("MouseForward", Pressed)])
        );
        assert_eq!(
            desk.button(Side::Forward, false),
            (Take, vec![("MouseForward", Released)])
        );
        assert_eq!(desk.button(Side::Back, true), NOTHING);
        assert_eq!(desk.button(Side::Back, false), NOTHING);
        desk.down(LCTRL);
        assert_eq!(
            desk.button(Side::Back, true),
            (Take, vec![("Control+MouseBack", Pressed)])
        );
        assert_eq!(desk.up(LCTRL), NOTHING);
        assert_eq!(
            desk.button(Side::Back, false),
            (Take, vec![("Control+MouseBack", Released)])
        );
    }

    #[test]
    fn keys_the_system_would_take() {
        let mut desk = Desk::new(&["Control+Escape", "Shift+CapsLock", "F9"]);
        desk.down(LCTRL);
        assert_eq!(desk.down(0x1b).0, Take);
        assert_eq!(desk.up(0x1b).0, Take);
        desk.up(LCTRL);
        assert_eq!(desk.down(0x1b), NOTHING);
        assert_eq!(desk.up(0x1b), NOTHING);
        desk.down(LSHIFT);
        assert_eq!(desk.down(0x14).0, Take);
        assert_eq!(desk.up(0x14).0, Take);
        desk.up(LSHIFT);
        assert_eq!(desk.down(0x14), NOTHING);
        assert_eq!(desk.up(0x14), NOTHING);
        assert_eq!(desk.tap(F9), [("F9", Pressed), ("F9", Released)]);
        let mut alone = Desk::new(&["CapsLock"]);
        assert_eq!(alone.down(0x14), (Take, vec![("CapsLock", Pressed)]));
    }

    #[test]
    fn after_a_reset_no_modifier_seems_held() {
        let mut desk = Desk::with(&["Control+T", "LeftControl*2"], &["RightAlt"]);
        desk.down(LCTRL);
        desk.matcher.reset();
        assert_eq!(desk.down(T), NOTHING);
        assert_eq!(desk.up(T), NOTHING);
        assert_eq!(desk.up(LCTRL), NOTHING);
        // An action held then is forgotten too.
        desk.down(RALT);
        desk.matcher.reset();
        assert_eq!(desk.up(RALT), NOTHING);
        assert_eq!(desk.down(RALT), (Pass, vec![("RightAlt", Pressed)]));
    }

    fn held(key: &'static str) -> Binding<&'static str> {
        Binding {
            action: key,
            // No key a person may choose, so not one that is parsed.
            hotkey: match key {
                "Escape" => Hotkey::Key {
                    mods: vec![],
                    vk: ESC,
                },
                key => Hotkey::parse(key).unwrap(),
            },
            hold: true,
        }
    }

    #[test]
    fn an_action_held_ends_though_the_keys_changed_under_it() {
        let mut desk = Desk::with(&[], &["F9", "MouseBack", "RightAlt"]);
        let more = || ["Escape", "F9", "MouseBack", "RightAlt"].map(held).to_vec();
        assert_eq!(desk.down(F9), (Take, vec![("F9", Pressed)]));
        desk.matcher.rebind(more());
        assert_eq!(desk.down(F9), (Take, vec![]), "repeated by the system");
        assert_eq!(desk.up(F9), (Take, vec![("F9", Released)]));

        desk.button(Side::Back, true);
        desk.matcher.rebind(more());
        assert_eq!(
            desk.button(Side::Back, false),
            (Take, vec![("MouseBack", Released)])
        );

        desk.down(RALT);
        desk.matcher.rebind(more());
        assert_eq!(desk.up(RALT), (Mask, vec![("RightAlt", Released)]));

        desk.down(RALT);
        desk.matcher.rebind(more());
        assert_eq!(desk.down(T), (Pass, vec![("RightAlt", Cancelled)]));
        assert_eq!(desk.up(T), NOTHING);
        assert_eq!(desk.up(RALT), NOTHING);
    }

    #[test]
    fn a_key_no_longer_bound_is_kept_to_its_end_and_nothing_is_told() {
        let mut desk = Desk::with(&[], &["F9"]);
        desk.down(F9);
        desk.matcher.rebind(vec![held("Escape")]);
        assert_eq!(desk.up(F9), (Take, vec![]));
        assert_eq!(desk.down(F9), NOTHING);
        assert_eq!(desk.up(F9), NOTHING);

        assert_eq!(desk.down(ESC), (Take, vec![("Escape", Pressed)]));
        desk.matcher.rebind(vec![held("RightAlt")]);
        assert_eq!(desk.up(ESC), (Take, vec![]));
        assert_eq!(desk.down(ESC), NOTHING);
        assert_eq!(desk.up(ESC), NOTHING);

        desk.down(RALT);
        desk.matcher.rebind(Vec::new());
        assert_eq!(desk.down(T), NOTHING);
        desk.up(T);
        desk.up(RALT);
    }

    #[test]
    fn a_modifier_held_while_the_keys_change_is_no_tap_but_still_counts() {
        let mut desk = Desk::new(&[]);
        desk.down(LCTRL);
        desk.matcher
            .rebind(vec![held("LeftControl"), held("Control+T")]);
        assert_eq!(desk.down(T), (Take, vec![("Control+T", Pressed)]));
        desk.up(T);
        desk.up(LCTRL);
        let tapped = || Desk::new(&["LeftControl"]).matcher.keys;
        desk.matcher.rebind(Vec::new());
        desk.down(LCTRL);
        desk.matcher.rebind(tapped());
        assert_eq!(desk.up(LCTRL), NOTHING);
    }

    #[test]
    fn what_is_begun_goes_on_when_only_other_keys_change() {
        let keys = |esc: bool| {
            let mut keys = Desk::with(&["Alt+Shift", "LeftControl*2"], &["RightAlt"])
                .matcher
                .keys;
            if esc {
                keys.insert(0, held("Escape"));
            }
            keys
        };
        let mut desk = Desk::new(&[]);
        desk.matcher.rebind(keys(false));
        assert_eq!(desk.down(RALT).1, [("RightAlt", Pressed)]);
        desk.matcher.rebind(keys(true));
        assert_eq!(desk.down(LSHIFT).1, [("RightAlt", Cancelled)]);
        desk.matcher.rebind(keys(false));
        assert_eq!(desk.up(LSHIFT), NOTHING);
        assert_eq!(desk.up(RALT).1, [("Alt+Shift", Pressed)]);

        desk.tap(LCTRL);
        desk.matcher.rebind(keys(true));
        assert_eq!(desk.tap(LCTRL), [("LeftControl*2", Pressed)]);
    }
}
