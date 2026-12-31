//! Keeping the computer from falling asleep by itself.

use crate::sys;

/// While it lives, the computer does not fall asleep for want of something to do. The screen may
/// go dark, and the person may still put it to sleep, or close the lid.
pub struct Awake {
    _kept: sys::Awake,
}

impl Awake {
    /// None when the system refuses.
    pub fn keep() -> Option<Awake> {
        Some(Awake {
            _kept: sys::Awake::keep()?,
        })
    }
}
