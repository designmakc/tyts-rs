mod access;
mod hook;
mod paste;
#[cfg(test)]
mod testing;

pub use access::{access, ask_for_microphone, open_access_settings};
pub use hook::{Running, start};
pub use paste::{Pasting, front_window};
