//! What Tyts decides about text typed in the wrong keyboard layout. No system calls and no files:
//! the layouts, the word lists and the keys pressed are given by the caller.

mod fix;
#[cfg(test)]
mod fixture;
mod lexicon;
mod table;

pub use fix::{
    CaseSlip, Reading, Slip, best_layout, case_slip, choose_fix, learnable, meant_there,
    words_meant,
};
pub use lexicon::Lexicon;
pub use table::{
    KeyTable, Stroke, convert_text, layouts_after, next_layout, source_layout, type_in,
};
