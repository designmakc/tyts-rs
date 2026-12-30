//! Typing a phrase into the program in front, through the clipboard.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::clipguard::Trouble;
use crate::sys;

/// How long the modifier keys may stay held.
pub(crate) const LET_GO: Duration = Duration::from_millis(1500);
/// The person copied something right before Ctrl+V or ⌘V: the text is pasted anew so many times in
/// all.
pub(crate) const PASTES: u32 = 2;
/// From the call to the press at most, all tries and waits together: later the person is doing
/// something else. The clipboard may take long when its program does not give what it promised.
pub(crate) const PRESSED_BY: Duration = Duration::from_millis(3500);
/// From the call to the answer at most: the above, the wait for the read and the putting back.
pub(crate) const ANSWERED_BY: Duration = Duration::from_millis(8000);
/// From the call of `copy` to the last try to write at most: a paste before it may take most of
/// this. Sooner than `ANSWERED_BY`, so that no copy is made after the caller was told of none.
pub(crate) const COPIED_BY: Duration = Duration::from_millis(7000);
/// How long quitting waits for the clipboard to go back.
pub(crate) const LAST_WAIT: Duration = Duration::from_secs(1);

/// One call of `paste` or `copy`, as its thread knows it.
#[derive(Clone)]
pub(crate) struct Call {
    pub at: Instant,
    dropped: Arc<AtomicBool>,
}

impl Call {
    pub fn now() -> Call {
        Call {
            at: Instant::now(),
            dropped: Arc::default(),
        }
    }

    /// The caller has its answer: what is not done yet is not to be done.
    pub fn give_up(&self) {
        self.dropped.store(true, Ordering::Release);
    }

    pub fn is_wanted(&self, within: Duration) -> bool {
        !self.dropped.load(Ordering::Acquire) && self.at.elapsed() < within
    }
}

/// Pastes texts. It has a thread of its own, which owns the clipboard while that is borrowed.
/// Dropping it puts back at once what the person had there.
///
/// On a Mac the main thread must not block while `paste` runs: the program in front asks it for
/// the text, and until it answers that program hangs, for up to 2 minutes.
///
/// Nor may another thread of Tyts use a Mac's clipboard from the call of `paste` until what the
/// person had is back: AppKit has one object for it in a program, and may crash. That end is not
/// told, and no fixed time after `paste` is safe: the clipboard goes back 150 ms after the read at
/// the soonest, and later when it has to be tried again.
pub struct Paster(sys::Pasting);

impl Paster {
    pub fn start() -> Result<Paster, PasteError> {
        sys::Pasting::start().map(Paster)
    }

    /// Waits until the modifier keys are let go (up to 1.5 s), presses Ctrl+V or ⌘V and waits
    /// until the text is read. Keys held longer do not stop it.
    /// Not for the main thread, nor for the hook's.
    ///
    /// What the person had on the clipboard goes back by itself a moment later.
    pub fn paste(&self, text: &str) -> Result<Landed, PasteError> {
        self.0.paste(text)
    }

    /// Copies a text as the person would: without Tyts's marks, and to stay. A paste that has
    /// begun is finished first, and what was there before it does not go back over the copy.
    ///
    /// Not for the main thread: it waits for that paste, and on a Mac the paste may be waiting
    /// for the main thread.
    ///
    /// `Busy` after 8 s, and no copy is begun later than 7 s after the call: the person may have
    /// copied something else by then. One begun in time that the system holds up for longer than
    /// the second between may still be made after `Busy`: it cannot be called back.
    pub fn copy(&self, text: &str) -> Result<(), PasteError> {
        self.0.copy(text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landed {
    /// Some program took the text; it need not have put it anywhere. With the desktop in front
    /// on a Mac the text is read at once all the same, it seems by Finder.
    ///
    /// Also when Tyts cannot tell: another program had read the text before the paste, or the
    /// text could not be promised.
    Read,
    /// No one took the text in 2.5 s.
    NotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// Another program holds the clipboard, keeps changing it, or does not give what it promised
    /// there. What the person has there stays.
    Busy,
    /// See `Permission::Accessibility`. On a Mac also when it does not let Tyts read the
    /// clipboard: what the person had there would be lost.
    NotAllowed,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

impl From<Trouble> for PasteError {
    fn from(trouble: Trouble) -> PasteError {
        match trouble {
            Trouble::Held
            | Trouble::Emptied(_)
            | Trouble::Changed
            | Trouble::Unreadable
            | Trouble::Late => PasteError::Busy,
            Trouble::Refused => PasteError::NotAllowed,
        }
    }
}

/// From the top left of the main screen, in the units the system places windows by: points on a Mac,
/// where screens of different scales have no common pixels, and pixels on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The window in front that is not Tyts's own: where the text goes.
///
/// It may lie almost or wholly outside the screens: a click on a Mac's desktop moves the windows
/// aside, and the front one of them is still given, though the text does not go there.
pub fn front_window() -> Option<Rect> {
    sys::front_window()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_wanted_until_its_time_is_out_or_it_is_given_up() {
        let mut call = Call::now();
        assert!(call.is_wanted(COPIED_BY));
        call.clone().give_up();
        assert!(!call.is_wanted(COPIED_BY));

        call = Call::now();
        call.at -= COPIED_BY;
        assert!(!call.is_wanted(COPIED_BY));
    }

    const _: () = assert!(COPIED_BY.as_millis() < ANSWERED_BY.as_millis());
}
