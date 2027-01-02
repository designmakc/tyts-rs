//! Where the pointer is, and the program the keyboard goes back to.

use crate::sys;

/// In the units of `screens`, and counted from the same corner. `None` when the system does not
/// say, as on the lock screen of Windows.
pub fn pointer() -> Option<(i32, i32)> {
    sys::pointer()
}

/// The window in front, before one of Tyts takes the keyboard from it.
///
/// `now` and `give_back` are for the main thread, while it runs its loop. A Mac asks the other
/// program, and waits for it up to half a second if it hangs.
#[derive(Clone)]
pub struct InFront(sys::InFront);

impl InFront {
    /// `None` when Tyts is in front, or no one.
    pub fn now() -> Option<InFront> {
        sys::InFront::now().map(InFront)
    }

    /// With a window of Tyts too: the tests have no other.
    #[cfg(all(test, windows))]
    pub(crate) fn first() -> Option<InFront> {
        sys::InFront::first().map(InFront)
    }

    /// Asks the system to give its program the keyboard; whether the system agreed. Call it before Tyts
    /// hides its window: only the program in front may give its place away on Windows, and once
    /// the window is hidden Windows chooses the next one itself, which may be ours.
    ///
    /// Nothing is done when the person is elsewhere already, or when the window is closed, not to
    /// be seen, or shut off by a dialog of its own: it is neither unfolded nor looked for on
    /// another desktop. The other windows of Tyts stay where they are.
    ///
    /// On a Mac a program may not say which its window is, or Tyts may not be allowed to ask. The
    /// keyboard then goes to the program, and `has_the_keyboard` stays `false`.
    ///
    /// It does not wait. What is to be typed there waits until `has_the_keyboard`, and goes by
    /// `Paster::paste_into`.
    pub fn give_back(&self) -> bool {
        self.0.give_back()
    }

    /// Whether the keyboard is in this very window now, not in another one of its program. `false`
    /// when the system does not say. To be asked from a timer, on any thread.
    pub fn has_the_keyboard(&self) -> bool {
        self.0.has_the_keyboard()
    }

    /// As `has_the_keyboard`, but when the program does not say which its window is, by the program
    /// and its first window on the screen.
    pub(crate) fn may_be_read(&self) -> bool {
        self.0.may_be_read()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::screens;

    #[test]
    fn the_pointer_is_on_one_of_the_screens() {
        let screens = screens();
        if screens.is_empty() {
            return; // they are asleep
        }
        let (x, y) = pointer().unwrap();
        let on = |s: &crate::Screen| {
            let b = s.bounds;
            (b.x..b.x + b.width).contains(&x) && (b.y..b.y + b.height).contains(&y)
        };
        assert!(screens.iter().any(on), "{x}, {y}");
    }
}
