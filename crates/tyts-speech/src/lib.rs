//! Speech to text through tinyasr. The rest of Tyts never names tinyasr itself.

mod language;
mod phrase;
mod recognizer;

use std::fmt;

pub use language::LanguageGuess;
pub use phrase::{Piece, Speech};
pub use recognizer::Recognizer;

/// Samples per second of all sound here: mono, `f32` in [-1, 1].
pub const RATE: u32 = tinyasr::SAMPLE_RATE;

/// Tells speech from silence; both the recognizer and the language guess need it.
const VAD_FILE: &str = "silero_vad.onnx";

/// A recognized word with its punctuation, and when it was said: seconds from the start of the sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

/// Why there is no recognition. Never holds what was said.
#[derive(Debug)]
pub enum SpeechError {
    /// A model file is missing or damaged.
    Model(String),
    /// The model does not have the language.
    Language(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpeechError::Model(why) => write!(f, "speech model: {why}"),
            SpeechError::Language(why) => write!(f, "speech language: {why}"),
        }
    }
}

impl std::error::Error for SpeechError {}

/// The words as one line.
pub fn text(words: &[Word]) -> String {
    let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    texts.join(" ")
}

/// The version of tinyasr's model files this build reads.
pub fn model_version() -> u32 {
    tinyasr::version()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tyts_core::Lang;

    #[test]
    fn the_pinned_tinyasr_reads_version_10() {
        assert_eq!(super::model_version(), 10);
    }

    #[test]
    fn words_are_joined_with_spaces() {
        let word = |text: &str| super::Word {
            text: text.into(),
            start: 0.0,
            end: 0.0,
        };
        assert_eq!(super::text(&[word("Мама"), word("мыла.")]), "Мама мыла.");
        assert_eq!(super::text(&[]), "");
    }

    /// Needs scripts/fetch-models.sh first: cargo test -p tyts-speech -- --ignored
    #[test]
    #[ignore = "needs the downloaded models"]
    fn the_model_knows_every_language_of_tyts() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        let models =
            tinyasr::Models::load_file(dir.join("en-ru-uk.tzf"), dir.join("silero_vad.onnx"))
                .unwrap();
        for l in Lang::ALL {
            assert!(models.langs().contains(&l.code()), "{l:?}");
        }
    }
}
