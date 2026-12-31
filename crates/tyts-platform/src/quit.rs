//! ⌘Q and "Quit" in the menu of a Mac, which end the program past Tyts's own way out.

use crate::sys;

/// From now on ⌘Q and "Quit" in the menu call `asked`, on the main thread, and end nothing: that is
/// left to Tyts. A computer that is turned off, a logout and another program that asks Tyts to quit
/// end it at once, as before, and `asked` is not called.
///
/// Whether it is so. `false` when the program has no delegate, or one that decides by itself: ⌘Q
/// then ends it at once. Windows has nothing of the kind, and it is always `true` there.
///
/// Call it on the main thread, after the event loop is made. The last `asked` counts.
pub fn on_quit(asked: impl Fn() + 'static) -> bool {
    sys::on_quit(asked)
}
