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

/// Presses the keys, in their order. Even with none of them the last to go is an event that types
/// nothing: once the hook has it, it tells `Typed`. Without a hook nobody makes anything of it.
///
/// Not for the hook's thread: the keys come to it. A key with no place on a Mac's keyboard is left
/// out. After an error `Typed` may never come.
pub fn press(keys: &[Stroke]) -> Result<(), TypeError> {
    sys::press(keys)
}
