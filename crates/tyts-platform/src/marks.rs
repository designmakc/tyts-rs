//! What every key sent by Tyts carries, so that its own hook knows it. Not the marks of old Tyts
//! (0x2a7a to 0x2a7c), which may run beside: its keys are another program's.

/// Typed by Tyts.
pub const TYPED: u32 = 0x2b7a;
/// A key of the person's, kept for a moment and pressed again: theirs, not Tyts's.
pub const AGAIN: u32 = 0x2b7b;
/// The press that pastes.
pub const PASTE: u32 = 0x2b7c;
/// Comes last, and types nothing: all that was sent before it has passed the hook.
pub const END: u32 = 0x2b7d;
