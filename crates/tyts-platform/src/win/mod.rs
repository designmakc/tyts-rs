mod access;
mod field;
mod hook;
mod keyboards;
mod ocr;
mod paste;
mod screens;
mod snip;
#[cfg(test)]
mod testing;
mod typing;

pub use access::{access, ask_for_microphone, ask_for_screen_recording, open_access_settings};
pub use field::{field_kind, selected_text};
pub use hook::{Running, Waker, start};
pub use keyboards::{Desktop, keyboards};
pub use ocr::{read_picture_if_asked, recognize};
pub use paste::{Pasting, front_window};
pub use screens::{float_over, screens};
pub use typing::press;
