//! Tyts's keys: how they are written ("Control+Alt+K"), shown, and recorded in the settings.
//!
//! Beyond a key with modifiers there are: a modifier tapped alone ("LeftControl") or twice
//! ("LeftControl*2"), modifiers pressed together and let go ("Control+Shift"), a key alone
//! ("Pause"), the mouse's side buttons ("Control+MouseBack"), and Ctrl+C twice ("Control+C*2").
//! Keys are Windows virtual-key codes on both systems. On a Mac, Control is Cmd and Super is Ctrl.

use std::borrow::Cow;
use std::fmt;

use crate::{Input, Lang, phrase};

/// The second tap, or the second Ctrl+C, comes within this of the first.
pub(crate) const DOUBLE_MS: u64 = 400;
pub(crate) const VK_C: u16 = 0x43;

/// In the order they are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mod {
    Control,
    Alt,
    Shift,
    Super,
}

/// A side button of the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Back,
    Forward,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hotkey {
    /// One modifier, its left or right key, pressed and let go with nothing else.
    Tap(u16),
    /// The same modifier tapped twice, quickly.
    Double(u16),
    /// Modifiers pressed together and let go with nothing else, either side of each.
    Chord(Vec<Mod>),
    Key {
        mods: Vec<Mod>,
        vk: u16,
    },
    Mouse {
        mods: Vec<Mod>,
        button: Side,
    },
    /// Ctrl+C pressed twice; the copying goes on.
    CopyTwice,
}

impl Mod {
    const ALL: [Mod; 4] = [Mod::Control, Mod::Alt, Mod::Shift, Mod::Super];

    fn name(self) -> &'static str {
        match self {
            Mod::Control => "Control",
            Mod::Alt => "Alt",
            Mod::Shift => "Shift",
            Mod::Super => "Super",
        }
    }

    fn label(self, mac: bool) -> &'static str {
        match (self, mac) {
            (Mod::Control, false) => "Ctrl",
            (Mod::Control, true) => "⌘",
            (Mod::Alt, false) => "Alt",
            (Mod::Alt, true) => "⌥",
            (Mod::Shift, _) => "Shift",
            (Mod::Super, false) => "Win",
            (Mod::Super, true) => "⌃",
        }
    }
}

/// The left and right modifier keys.
const SIDED: [(u16, &str, Mod); 8] = [
    (0xa2, "Left", Mod::Control),
    (0xa3, "Right", Mod::Control),
    (0xa0, "Left", Mod::Shift),
    (0xa1, "Right", Mod::Shift),
    (0xa4, "Left", Mod::Alt),
    (0xa5, "Right", Mod::Alt),
    (0x5b, "Left", Mod::Super),
    (0x5c, "Right", Mod::Super),
];

/// Keys that may stand alone, as F1–F24 may: pressing them types nothing.
const LONE: [(&str, u16); 4] = [
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("ScrollLock", 0x91),
    ("Insert", 0x2d),
];

/// Keys that need a modifier, as letters and digits do. Esc alone cancels everywhere.
const NAMED: [(&str, u16); 25] = [
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0d),
    ("Backspace", 0x08),
    ("Delete", 0x2e),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("Escape", 0x1b),
    ("`", 0xc0),
    ("-", 0xbd),
    ("=", 0xbb),
    ("[", 0xdb),
    ("]", 0xdd),
    ("\\", 0xdc),
    (";", 0xba),
    ("'", 0xde),
    (",", 0xbc),
    (".", 0xbe),
    ("/", 0xbf),
];

impl Side {
    const ALL: [Side; 2] = [Side::Back, Side::Forward];

    fn name(self) -> &'static str {
        match self {
            Side::Back => "MouseBack",
            Side::Forward => "MouseForward",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Side::Back => "Mouse Back",
            Side::Forward => "Mouse Forward",
        }
    }
}

const COPY_TWICE: &str = "Control+C*2";

impl Hotkey {
    pub fn parse(s: &str) -> Option<Hotkey> {
        if s == COPY_TWICE {
            return Some(Hotkey::CopyTwice);
        }
        let parts = || s.split('+').map(str::trim).filter(|p| !p.is_empty());
        let mods: Vec<Mod> = Mod::ALL
            .into_iter()
            .filter(|m| parts().any(|p| p == m.name()))
            .collect();
        let mut rest = parts().filter(|p| Mod::ALL.iter().all(|m| m.name() != *p));
        let Some(last) = rest.next() else {
            return (mods.len() >= 2).then_some(Hotkey::Chord(mods));
        };
        if rest.next().is_some() {
            return None;
        }
        if let Some(button) = Side::ALL.into_iter().find(|b| b.name() == last) {
            return Some(Hotkey::Mouse { mods, button });
        }
        if mods.is_empty() {
            let (name, twice) = match last.strip_suffix("*2") {
                Some(name) => (name, true),
                None => (last, false),
            };
            let tap = SIDED
                .iter()
                .find(|(_, side, m)| name.strip_prefix(side) == Some(m.name()));
            if let Some(&(vk, ..)) = tap {
                return Some(if twice {
                    Hotkey::Double(vk)
                } else {
                    Hotkey::Tap(vk)
                });
            }
        }
        key(mods, vk_of(last)?)
    }

    /// As the system writes its keys: "Ctrl+Shift", "Left Ctrl twice", "⌘+K".
    pub fn label(&self, mac: bool, lang: Lang) -> String {
        let tapped = |vk| match SIDED.iter().find(|k| k.0 == vk) {
            Some((_, side, m)) => format!("{side} {}", m.label(mac)),
            None => key_name(vk).into_owned(),
        };
        let with = |mods: &[Mod], last: Option<&str>| {
            let mods = mods.iter().map(|m| m.label(mac));
            mods.chain(last).collect::<Vec<_>>().join("+")
        };
        let twice = |key: String| {
            phrase("keys.twice", lang)
                .unwrap_or("{key}")
                .replace("{key}", &key)
        };
        match self {
            Hotkey::Tap(vk) => tapped(*vk),
            Hotkey::Double(vk) => twice(tapped(*vk)),
            Hotkey::Chord(mods) => with(mods, None),
            Hotkey::Key { mods, vk } => with(
                mods,
                Some(match &*key_name(*vk) {
                    "CapsLock" => "Caps Lock",
                    "ScrollLock" => "Scroll Lock",
                    "Escape" => "Esc",
                    name => name,
                }),
            ),
            Hotkey::Mouse { mods, button } => with(mods, Some(button.label())),
            Hotkey::CopyTwice => twice(with(&[Mod::Control], Some("C"))),
        }
    }
}

/// As `parse` reads it and the settings hold it.
impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut with = |mods: &[Mod], last: &str| {
            for m in mods {
                write!(f, "{}+", m.name())?;
            }
            f.write_str(last)
        };
        match self {
            Hotkey::Tap(vk) => with(&[], &key_name(*vk)),
            Hotkey::Double(vk) => with(&[], &format!("{}*2", key_name(*vk))),
            Hotkey::Chord(mods) => match mods.split_last() {
                Some((last, mods)) => with(mods, last.name()),
                None => Ok(()),
            },
            Hotkey::Key { mods, vk } => with(mods, &key_name(*vk)),
            Hotkey::Mouse { mods, button } => with(mods, button.name()),
            Hotkey::CopyTwice => f.write_str(COPY_TWICE),
        }
    }
}

/// The modifier a key is, if it is one.
pub(crate) fn mod_of(vk: u16) -> Option<Mod> {
    SIDED.iter().find(|k| k.0 == vk).map(|k| k.2)
}

/// The modifiers among the keys held, each once, in the order they are written.
pub(crate) fn mods_of(held: &[u16]) -> Vec<Mod> {
    Mod::ALL
        .into_iter()
        .filter(|m| held.iter().any(|&vk| mod_of(vk) == Some(*m)))
        .collect()
}

/// The modifiers pressed since none was held. Recording and matching both tell a chord by it.
#[derive(Default)]
pub(crate) struct Together {
    mods: Vec<Mod>,
    /// All of `mods` were held at one time.
    met: bool,
}

impl Together {
    /// A modifier went down and is among `held`.
    pub(crate) fn press(&mut self, held: &[u16]) {
        let now = mods_of(held);
        let before = self.mods.len();
        for &m in &now {
            if !self.mods.contains(&m) {
                self.mods.push(m);
            }
        }
        self.mods.sort();
        self.met = self.mods == now || self.met && self.mods.len() == before;
    }

    /// The chord they made, once all are let go.
    pub(crate) fn chord(self) -> Option<Vec<Mod>> {
        (self.met && self.mods.len() >= 2).then_some(self.mods)
    }
}

/// Keys that type nothing, which programs press to keep Alt or Win from opening a menu
/// (0xE8 is AutoHotkey's and Tyts's, 0xFF PowerToys'): to a hotkey they are no keys at all.
pub(crate) fn masks(vk: u16) -> bool {
    matches!(vk, 0x07 | 0xe8 | 0xff)
}

/// None for a key that no hotkey names, or that types when it stands alone.
fn key(mods: Vec<Mod>, vk: u16) -> Option<Hotkey> {
    let alone = is_f(vk) || LONE.iter().any(|k| k.1 == vk);
    let named = alone || is_alnum(vk) || NAMED.iter().any(|k| k.1 == vk);
    (alone || named && !mods.is_empty()).then_some(Hotkey::Key { mods, vk })
}

fn is_f(vk: u16) -> bool {
    (0x70..=0x87).contains(&vk)
}

fn is_alnum(vk: u16) -> bool {
    u8::try_from(vk).is_ok_and(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
}

fn key_name(vk: u16) -> Cow<'static, str> {
    if let Some((name, _)) = LONE.iter().chain(&NAMED).find(|k| k.1 == vk) {
        return Cow::Borrowed(name);
    }
    if let Some((_, side, m)) = SIDED.iter().find(|k| k.0 == vk) {
        return format!("{side}{}", m.name()).into();
    }
    if is_f(vk) {
        return format!("F{}", vk - 0x6f).into();
    }
    match u8::try_from(vk) {
        Ok(c) if is_alnum(vk) => char::from(c).to_string().into(),
        // Only from a `Hotkey` built by hand: `parse` and `Recorder` make none.
        _ => format!("VK{vk}").into(),
    }
}

/// The virtual-key code of a key that is no modifier.
fn vk_of(name: &str) -> Option<u16> {
    if let Some(&(_, vk)) = LONE.iter().chain(&NAMED).find(|k| k.0 == name) {
        return Some(vk);
    }
    if let &[c] = name.as_bytes() {
        return Some(u16::from(c)).filter(|&vk| is_alnum(vk));
    }
    (0x70..=0x87).find(|&vk| key_name(vk) == name)
}

/// Records a hotkey from the keys and buttons pressed while the settings wait for one.
///
/// A tap is told at once; when a second follows, the double is told too and replaces it.
/// Ctrl+C is copying, no key: only pressed twice it is told.
#[derive(Default)]
pub struct Recorder {
    /// Modifiers held.
    held: Vec<u16>,
    together: Together,
    /// The modifier held alone so far, and when it went down.
    alone: Option<(u16, u64)>,
    /// Other keys held: the system repeats their presses.
    keys: Vec<u16>,
    /// Something else was pressed since the first modifier went down.
    other: bool,
    /// The modifier last tapped, and when it was let go.
    last_tap: Option<(u16, u64)>,
    last_copy: Option<u64>,
}

impl Recorder {
    pub fn feed(&mut self, input: Input, at_ms: u64) -> Option<Hotkey> {
        match input {
            Input::Key { vk, .. } if masks(vk) => None,
            Input::Key { vk, down } => match (mod_of(vk), down) {
                (Some(_), true) => {
                    self.modifier_down(vk, at_ms);
                    None
                }
                (Some(_), false) => self.modifier_up(vk, at_ms),
                (None, true) => self.key_down(vk, at_ms),
                (None, false) => {
                    self.keys.retain(|&k| k != vk);
                    None
                }
            },
            Input::Mouse { button, down: true } => {
                self.mouse_down();
                let mods = mods_of(&self.held);
                Some(Hotkey::Mouse { mods, button })
            }
            Input::Mouse { down: false, .. } => None,
            Input::OtherMouse => {
                self.mouse_down();
                None
            }
        }
    }

    /// Whether a modifier is held: Esc without one gives up the recording, with one it is a key.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// When the first C of `Control+C*2` went down, while a second one may follow.
    pub fn copied_at(&self) -> Option<u64> {
        self.last_copy
    }

    fn modifier_down(&mut self, vk: u16, at: u64) {
        if self.held.contains(&vk) {
            return;
        }
        if self.held.is_empty() {
            self.alone = Some((vk, at));
            self.other = false;
        } else {
            self.alone = None;
        }
        self.held.push(vk);
        self.together.press(&self.held);
    }

    fn modifier_up(&mut self, vk: u16, at: u64) -> Option<Hotkey> {
        self.held.retain(|&k| k != vk);
        if !self.held.is_empty() {
            return None;
        }
        let together = std::mem::take(&mut self.together);
        let alone = self.alone.take();
        if self.other {
            return None;
        }
        let last_tap = self.last_tap.take();
        let Some((vk, since)) = alone else {
            return together.chord().map(Hotkey::Chord);
        };
        if last_tap.is_some_and(|(k, up)| k == vk && since.saturating_sub(up) <= DOUBLE_MS) {
            return Some(Hotkey::Double(vk));
        }
        self.last_tap = Some((vk, at));
        Some(Hotkey::Tap(vk))
    }

    fn key_down(&mut self, vk: u16, at: u64) -> Option<Hotkey> {
        if self.keys.contains(&vk) {
            return None;
        }
        self.keys.push(vk);
        self.other = true;
        self.last_tap = None;
        let mods = mods_of(&self.held);
        let last_copy = self.last_copy.take();
        if vk != VK_C || mods != [Mod::Control] {
            return key(mods, vk);
        }
        if last_copy.is_some_and(|last| at.saturating_sub(last) <= DOUBLE_MS) {
            return Some(Hotkey::CopyTwice);
        }
        self.last_copy = Some(at);
        None
    }

    fn mouse_down(&mut self) {
        self.other = true;
        self.last_tap = None;
        self.last_copy = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: u16 = 0xa2;
    const SHIFT: u16 = 0xa0;
    const ALT: u16 = 0xa4;
    const C: u16 = VK_C;

    enum Do {
        Down(u16),
        Up(u16),
        Press(Side),
        Click,
        Wait(u64),
    }
    use Do::*;

    /// What these events record, 50 ms apart.
    fn record(events: &[Do]) -> Vec<String> {
        let mut recorder = Recorder::default();
        let mut now = 0;
        let mut out = Vec::new();
        for e in events {
            let input = match *e {
                Wait(ms) => {
                    now += ms;
                    continue;
                }
                Down(vk) => Input::Key { vk, down: true },
                Up(vk) => Input::Key { vk, down: false },
                Press(button) => Input::Mouse { button, down: true },
                Click => Input::OtherMouse,
            };
            now += 50;
            out.extend(recorder.feed(input, now).map(|h| h.to_string()));
        }
        out
    }

    #[test]
    fn records_keys_with_modifiers() {
        assert_eq!(
            record(&[Down(CTRL), Down(ALT), Down(0x54)]),
            ["Control+Alt+T"]
        );
        assert_eq!(
            record(&[Down(CTRL), Down(SHIFT), Down(0x26)]),
            ["Control+Shift+Up"]
        );
        assert_eq!(record(&[Down(CTRL), Down(0xbf)]), ["Control+/"]);
        assert_eq!(record(&[Down(0x77)]), ["F8"]);
        assert_eq!(record(&[Down(SHIFT), Down(0x14)]), ["Shift+CapsLock"]);
        assert_eq!(record(&[Down(0x5b), Down(0x4b)]), ["Super+K"]);
    }

    #[test]
    fn records_a_modifier_tapped_once_twice_or_with_another() {
        let tap = || [Down(CTRL), Up(CTRL)];
        let events = |parts: Vec<Vec<Do>>| parts.into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(record(&tap()), ["LeftControl"]);
        assert_eq!(
            record(&events(vec![tap().into(), tap().into()])),
            ["LeftControl", "LeftControl*2"]
        );
        assert_eq!(
            record(&events(vec![tap().into(), vec![Wait(600)], tap().into()])),
            ["LeftControl", "LeftControl"]
        );
        // A click between them.
        assert_eq!(
            record(&events(vec![tap().into(), vec![Click], tap().into()])),
            ["LeftControl", "LeftControl"]
        );
        assert_eq!(
            record(&[Down(CTRL), Down(SHIFT), Up(SHIFT), Up(CTRL)]),
            ["Control+Shift"]
        );
        // Both sides of one modifier are no pair.
        assert!(record(&[Down(CTRL), Down(0xa3), Up(CTRL), Up(0xa3)]).is_empty());
        // Ctrl with a click or the wheel is no tap.
        assert!(record(&[Down(CTRL), Click, Up(CTRL)]).is_empty());
    }

    #[test]
    fn records_a_key_alone_and_a_side_button() {
        assert_eq!(record(&[Down(0x13)]), ["Pause"]);
        assert_eq!(record(&[Down(0x14)]), ["CapsLock"]);
        assert_eq!(record(&[Press(Side::Forward)]), ["MouseForward"]);
        assert_eq!(
            record(&[Down(CTRL), Press(Side::Back), Up(CTRL)]),
            ["Control+MouseBack"]
        );
    }

    #[test]
    fn a_typing_key_needs_a_modifier() {
        assert!(record(&[Down(0x51), Up(0x51)]).is_empty());
        assert!(record(&[Down(0x20)]).is_empty());
        // A key no hotkey names.
        assert!(record(&[Down(CTRL), Down(0x5d), Up(0x5d), Up(CTRL)]).is_empty());
        // The tap after it still counts.
        assert_eq!(
            record(&[Down(0x51), Up(0x51), Down(CTRL), Up(CTRL)]),
            ["LeftControl"]
        );
    }

    #[test]
    fn esc_is_a_key_only_with_a_modifier() {
        assert_eq!(record(&[Down(CTRL), Down(0x1b)]), ["Control+Escape"]);
        assert_eq!(
            record(&[Down(SHIFT), Down(ALT), Down(0x1b)]),
            ["Alt+Shift+Escape"]
        );
        assert!(record(&[Down(0x1b)]).is_empty());
        let mut recorder = Recorder::default();
        assert!(!recorder.holding());
        recorder.feed(
            Input::Key {
                vk: CTRL,
                down: true,
            },
            0,
        );
        assert!(recorder.holding());
        recorder.feed(
            Input::Key {
                vk: CTRL,
                down: false,
            },
            50,
        );
        assert!(!recorder.holding());
    }

    #[test]
    fn copying_is_no_key_until_it_comes_twice() {
        assert!(record(&[Down(CTRL), Down(C), Up(C), Up(CTRL)]).is_empty());
        assert_eq!(
            record(&[Down(CTRL), Down(C), Up(C), Down(C)]),
            ["Control+C*2"]
        );
        // Ctrl let go between the two presses: still twice.
        assert_eq!(
            record(&[Down(CTRL), Down(C), Up(C), Up(CTRL), Down(CTRL), Down(C)]),
            ["Control+C*2"]
        );
        // Too slow: two single copies.
        assert!(record(&[Down(CTRL), Down(C), Up(C), Wait(500), Down(C)]).is_empty());
        // Another key between them.
        assert_eq!(
            record(&[Down(CTRL), Down(C), Up(C), Down(0x56), Up(0x56), Down(C)]),
            ["Control+V"]
        );
        // Ctrl+Shift+C is a key of its own.
        assert_eq!(
            record(&[Down(CTRL), Down(SHIFT), Down(C)]),
            ["Control+Shift+C"]
        );
    }

    #[test]
    fn the_first_copy_is_told_while_a_second_may_follow() {
        let key = |vk, down| Input::Key { vk, down };
        let mut r = Recorder::default();
        r.feed(key(CTRL, true), 1000);
        assert_eq!(r.copied_at(), None);
        r.feed(key(C, true), 1100);
        assert_eq!(r.copied_at(), Some(1100));
        // Held down, it repeats.
        r.feed(key(C, true), 1300);
        r.feed(key(C, false), 1400);
        r.feed(key(CTRL, false), 1410);
        r.feed(key(CTRL, true), 1420);
        assert_eq!(r.copied_at(), Some(1100));
        // Too slow for the second: the first again.
        assert_eq!(r.feed(key(C, true), 1600), None);
        assert_eq!(r.copied_at(), Some(1600));
        r.feed(key(C, false), 1650);
        assert_eq!(r.feed(key(C, true), 1700), Some(Hotkey::CopyTwice));
        assert_eq!(r.copied_at(), None);

        for other in [key(0x56, true), key(0x1b, true), Input::OtherMouse] {
            let mut r = Recorder::default();
            r.feed(key(CTRL, true), 1000);
            r.feed(key(C, true), 1100);
            r.feed(other, 1200);
            assert_eq!(r.copied_at(), None, "{other:?}");
        }
    }

    #[test]
    fn a_key_held_down_is_one_press() {
        assert!(record(&[Down(CTRL), Down(CTRL), Down(C), Down(C), Down(C)]).is_empty());
        assert_eq!(record(&[Down(CTRL), Down(CTRL), Up(CTRL)]), ["LeftControl"]);
        assert_eq!(record(&[Down(0x77), Down(0x77)]), ["F8"]);
    }

    #[test]
    fn a_key_held_since_before_the_recording_goes_up_unnoticed() {
        assert_eq!(
            record(&[Up(0x0d), Up(ALT), Down(CTRL), Up(CTRL)]),
            ["LeftControl"]
        );
    }

    #[test]
    fn reads_what_is_written() {
        let key = |mods: &[Mod], vk| {
            Some(Hotkey::Key {
                mods: mods.into(),
                vk,
            })
        };
        assert_eq!(Hotkey::parse("LeftControl"), Some(Hotkey::Tap(0xa2)));
        assert_eq!(Hotkey::parse("LeftControl*2"), Some(Hotkey::Double(0xa2)));
        assert_eq!(
            Hotkey::parse("Shift+Control"),
            Some(Hotkey::Chord(vec![Mod::Control, Mod::Shift]))
        );
        assert_eq!(Hotkey::parse("Pause"), key(&[], 0x13));
        assert_eq!(
            Hotkey::parse("Control+MouseBack"),
            Some(Hotkey::Mouse {
                mods: vec![Mod::Control],
                button: Side::Back
            })
        );
        assert_eq!(Hotkey::parse("Control+Escape"), key(&[Mod::Control], 0x1b));
        assert_eq!(Hotkey::parse("Shift+CapsLock"), key(&[Mod::Shift], 0x14));
        assert_eq!(
            Hotkey::parse(" Alt + Control + K "),
            key(&[Mod::Control, Mod::Alt], 0x4b)
        );
        assert_eq!(Hotkey::parse("Control+C*2"), Some(Hotkey::CopyTwice));
        for wrong in [
            "Escape",
            "Q",
            "",
            "+",
            "Control",
            "Control+Control",
            "LeftControl*3",
            "LeftControl+T",
            "Control+A+B",
            "Control+V*2",
            "F0",
            "F25",
            "F08",
            "control+k",
            "Control+Щ",
            "Щ",
        ] {
            assert_eq!(Hotkey::parse(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn every_key_is_written_as_it_is_read() {
        let mut keys: Vec<String> = [
            "Control+Alt+Shift+Super",
            "Super+MouseForward",
            "MouseBack",
            "Control+C*2",
        ]
        .map(String::from)
        .into();
        for (_, side, m) in SIDED {
            keys.extend([
                format!("{side}{}", m.name()),
                format!("{side}{}*2", m.name()),
            ]);
        }
        for (name, _) in LONE {
            keys.extend([name.to_owned(), format!("Alt+{name}")]);
        }
        keys.extend(NAMED.map(|(name, _)| format!("Alt+{name}")));
        keys.extend(('A'..='Z').chain('0'..='9').map(|c| format!("Alt+{c}")));
        keys.extend((1..=24).map(|n| format!("F{n}")));
        for key in keys {
            assert_eq!(Hotkey::parse(&key).expect(&key).to_string(), key);
        }
    }

    #[test]
    fn shown_the_windows_way() {
        for (key, label) in [
            ("Control+Alt+S", "Ctrl+Alt+S"),
            ("LeftControl", "Left Ctrl"),
            ("LeftControl*2", "Left Ctrl twice"),
            ("Control+Shift", "Ctrl+Shift"),
            ("CapsLock", "Caps Lock"),
            ("ScrollLock", "Scroll Lock"),
            ("Control+MouseBack", "Ctrl+Mouse Back"),
            ("Control+Escape", "Ctrl+Esc"),
            ("RightSuper", "Right Win"),
            ("Control+C*2", "Ctrl+C twice"),
        ] {
            assert_eq!(Hotkey::parse(key).unwrap().label(false, Lang::En), label);
        }
    }

    #[test]
    fn shown_the_mac_way() {
        for (key, label) in [
            ("Control+Alt+S", "⌘+⌥+S"),
            ("RightAlt", "Right ⌥"),
            ("Shift+Super", "Shift+⌃"),
            ("Control+C*2", "⌘+C twice"),
        ] {
            assert_eq!(Hotkey::parse(key).unwrap().label(true, Lang::En), label);
        }
    }

    #[test]
    fn twice_is_said_in_the_persons_language() {
        assert_eq!(
            Hotkey::Double(CTRL).label(false, Lang::Ru),
            "Left Ctrl дважды"
        );
        assert_eq!(Hotkey::CopyTwice.label(false, Lang::Uk), "Ctrl+C двічі");
    }
}
