//! Typing a fix of the layout into the program in front.

use crate::sys;

/// Something to press. No `Debug`: it holds what the person typed.
#[derive(Clone, PartialEq, Eq)]
pub enum Stroke {
    /// A key, down and up, with no modifier.
    Key(u16),
    /// Typed as it is, whatever the layout.
    Text(String),
    /// One half of a press of the person's that was kept: the hook hears it as `Replayed`.
    Again { vk: u16, down: bool },
    /// Caps Lock turned over.
    CapsLock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeError {
    /// See `Permission::Accessibility`. On Windows also when it keeps keys from the program in
    /// front and says so; about one run as administrator it says nothing.
    NotAllowed,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

/// Not all of the keys went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotPressed {
    pub why: TypeError,
    /// So many of the first strokes went, and one that was only begun is among them: `keys[sent..]`
    /// is what may be pressed again. Of a `Text` that was begun the rest is lost: typed again, its
    /// beginning would be there twice.
    ///
    /// Whoever sends `Again` must see the rest off. When one went down and its other half is in
    /// the rest, that key stays held for all programs until the half is sent or the person presses
    /// the key themselves. It is not let go here: the rest would then be typed without it.
    ///
    /// All of them, and still an error: only the end is missing, or Caps Lock did not turn.
    pub sent: usize,
}

/// Presses the keys, in their order. Even with none of them the last to go is an event that types
/// nothing: once the hook has it, it tells `Typed`. Without a hook nobody makes anything of it.
///
/// Not for the hook's thread: the keys come to it. A key with no place on a Mac's keyboard is left
/// out. After an error `Typed` may never come.
pub fn press(keys: &[Stroke]) -> Result<(), NotPressed> {
    sys::press(keys)
}

/// Where the keys stopped, when only `gone` of their events went. `events`: how many each stroke
/// has. The strokes that went, and whether the key of the last one is down: its next event would
/// let it go.
#[cfg(any(windows, test))]
pub(crate) fn stopped(events: &[usize], gone: usize) -> (usize, bool) {
    let mut left = gone;
    for (i, of_this) in events.iter().enumerate() {
        if left == 0 {
            return (i, false);
        }
        if left < *of_this {
            return (i + 1, left % 2 == 1);
        }
        left -= of_this;
    }
    (events.len(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_that_was_begun_counts_and_its_key_is_let_go() {
        // Ctrl down again, C down and up, Ctrl up; a key; two letters; Caps Lock.
        let events = [1, 1, 1, 1, 2, 4, 2];
        let stops = [
            (0, false),
            (1, false),
            (2, false),
            (3, false),
            (4, false),
            (5, true),
            (5, false),
            (6, true),
            (6, false),
            (6, true),
            (6, false),
            (7, true),
            (7, false),
        ];
        for (gone, stop) in stops.into_iter().enumerate() {
            assert_eq!(stopped(&events, gone), stop, "{gone} went");
        }
        // The end is an event of no stroke.
        assert_eq!(stopped(&events, 13), (7, false));
        assert_eq!(stopped(&[], 0), (0, false));
    }
}
