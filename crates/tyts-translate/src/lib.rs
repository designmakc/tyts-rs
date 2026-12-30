//! Translation without the internet: Mozilla's Bergamot, the translator of Firefox, inside wasmtime.
//! The rest of Tyts names neither.

mod embind;
mod engine;

use std::path::PathBuf;
use std::{fmt, io};

pub use engine::Engine;

/// The files of one direction, such as Russian to English.
#[derive(Clone, Debug)]
pub struct ModelFiles {
    pub model: PathBuf,
    pub lex: PathBuf,
    /// One for both languages, or two: of the source and of the target.
    pub vocabs: Vec<PathBuf>,
}

/// Why there is no translation. Never holds what was translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateError {
    /// The engine's file is not the one this crate knows, or it did not start.
    Engine,
    /// A file of the model cannot be read, or the engine did not take it.
    Model(io::ErrorKind),
    /// The model of this pair is not loaded.
    NoPair,
    /// The engine broke off, now or earlier: only a new one will translate.
    Stopped,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TranslateError::Engine => write!(f, "the translator did not start"),
            TranslateError::Model(why) => write!(f, "translation model: {why}"),
            TranslateError::NoPair => write!(f, "no translation model for this pair"),
            TranslateError::Stopped => write!(f, "the translator stopped"),
        }
    }
}

impl std::error::Error for TranslateError {}
