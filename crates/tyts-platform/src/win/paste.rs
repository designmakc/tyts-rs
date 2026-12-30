//! Not here yet: task 2.4.

use crate::{Landed, PasteError, Rect};

pub struct Pasting;

impl Pasting {
    pub fn start() -> Result<Pasting, PasteError> {
        Err(PasteError::System(0))
    }

    pub fn paste(&self, _text: &str) -> Result<Landed, PasteError> {
        Err(PasteError::System(0))
    }
}

pub fn front_window() -> Option<Rect> {
    None
}
