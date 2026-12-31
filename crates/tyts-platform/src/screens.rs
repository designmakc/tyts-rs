//! The screens, and a window that stays over the other programs.

use raw_window_handle::HasWindowHandle;

use crate::{Rect, sys};

/// In the system's own units, as `front_window` tells a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub bounds: Rect,
    /// Without the taskbar, or the menu bar and the Dock.
    pub work: Rect,
    /// How many of these units are in a point: always 1 on a Mac, whatever the screen.
    pub scale: f64,
}

/// The main one first.
///
/// For the main thread: on another one a Mac does not tell of the menu bar and the Dock, and
/// `work` is the whole screen.
pub fn screens() -> Vec<Screen> {
    sys::screens()
}

/// Makes a window one that says something over the others: on a Mac over a program on the full
/// screen, on every Space and after ⌘H, on Windows without a button on the taskbar. Its corners
/// are rounded as the system can (Windows 10 cannot). A click does not bring it forward; to let
/// clicks through and to show it without the keyboard is the caller's part.
///
/// Once, before it is shown, on the thread that made it. Nothing is done to a window of another
/// thread or system.
pub fn float_over(window: &impl HasWindowHandle) {
    if let Ok(window) = window.window_handle() {
        sys::float_over(window);
    }
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{HandleError, RawWindowHandle, WebWindowHandle, WindowHandle};

    use super::*;

    struct Handle(Result<RawWindowHandle, HandleError>);

    impl HasWindowHandle for Handle {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: the tests give only a number of a web page's, which points at nothing.
            self.0
                .clone()
                .map(|raw| unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    #[test]
    fn what_is_no_window_of_this_system_is_left_alone() {
        float_over(&Handle(Err(HandleError::Unavailable)));
        float_over(&Handle(Ok(WebWindowHandle::new(1).into())));
    }

    #[test]
    fn the_free_part_is_inside_its_screen() {
        for screen in screens() {
            let (all, work) = (screen.bounds, screen.work);
            assert!(screen.scale >= 1.0 && work.width > 0 && work.height > 0);
            assert!(work.x >= all.x && work.x + work.width <= all.x + all.width);
            assert!(work.y >= all.y && work.y + work.height <= all.y + all.height);
        }
    }
}
