use std::path::Path;

use tyts_core::Lang;

use crate::{SpeechError, VAD_FILE, Word};

const MODEL_FILE: &str = "en-ru-uk.tzf";

/// The speech model, loaded. Dropping it frees its memory.
pub struct Recognizer {
    models: tinyasr::Models,
}

impl Recognizer {
    /// `models`: the folder with `en-ru-uk.tzf` and `silero_vad.onnx`.
    pub fn load(models: &Path, threads: usize) -> Result<Recognizer, SpeechError> {
        let mut loaded = tinyasr::Models::load_file(models.join(MODEL_FILE), models.join(VAD_FILE))
            .map_err(|e| SpeechError::Model(format!("{MODEL_FILE}, {VAD_FILE}: {e}")))?;
        loaded.set_threads(threads);
        Ok(Recognizer { models: loaded })
    }

    /// The words of a whole phrase: mono, 16 kHz. No speech, no words.
    ///
    /// `words`: the person's own words, which the model then prefers. **tinyasr looks only at the first 64 of them and
    /// says nothing about the rest**: a caller with more has to choose which 64 matter. It also skips a word that is
    /// too short or too long for it: one token, or more than 12.
    ///
    /// `beam`: how many variants are kept at once; 1 is the fastest.
    pub fn recognize(
        &self,
        sound: &[f32],
        lang: Lang,
        words: &[&str],
        beam: usize,
    ) -> Result<Vec<Word>, SpeechError> {
        let mut pass = tinyasr::Transcription::new(&self.models, lang.code(), beam)
            .map_err(SpeechError::Language)?;
        if !words.is_empty() {
            pass.set_context_phrases(words, tinyasr::DEFAULT_CONTEXT_SCORE);
        }
        // In one push: fed in parts, tinyasr can lose the first word (dkaraush/tinyasr#84).
        pass.push(sound);
        pass.finish();
        Ok(pass
            .flatten()
            .map(|w| Word {
                text: w.text,
                start: w.start,
                end: w.end,
            })
            .collect())
    }
}
