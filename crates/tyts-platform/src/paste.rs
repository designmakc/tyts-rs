//! Typing a phrase into the program in front, through the clipboard.

use crate::sys;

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

/// In pixels, from the top left of the main screen, as winit counts them.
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
