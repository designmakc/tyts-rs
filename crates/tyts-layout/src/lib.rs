//! What Tyts decides about text typed in the wrong keyboard layout. No system calls: the
//! layouts, the word lists and the keys pressed are given by the caller. The one file is that of
//! the words learned (`Learning`).

mod fix;
#[cfg(test)]
mod fixture;
mod learning;
mod lexicon;
mod table;
mod typist;

pub use fix::{
    CaseSlip, Reading, Slip, best_layout, case_slip, choose_fix, learnable, meant_there,
    words_meant,
};
pub use learning::{LearnedList, Learning};
pub use lexicon::Lexicon;
pub use table::{
    KeyTable, Stroke, convert_text, layouts_after, next_layout, source_layout, type_in,
};
pub use typist::{
    Desk, Do, Field, Front, HOLD_MS, Keyboard, Known, Learned, Pointer, Press, Rules, Told, Typist,
    convert_selection,
};
