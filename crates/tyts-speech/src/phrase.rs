use std::ops::Range;
use std::path::Path;

use tyts_core::Lang;

use crate::language::LONGEST;
use crate::{LanguageGuess, RATE, Recognizer, SpeechError, Word};

/// How many variants tinyasr keeps at once: on the owner's phrases 4 made fewer mistakes than 1.
const BEAM: usize = 4;

/// tinylid takes Russian for Ukrainian, but is less sure of it than this: docs/speech-check/report.md.
const SURELY_UKRAINIAN: f32 = 0.9;

/// Recognizes a phrase in whichever of the person's languages it was said.
pub struct Speech {
    recognizer: Recognizer,
    languages: LanguageGuess,
}

/// A part of a phrase in one language. The times of its words count from the start of the whole sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub lang: Lang,
    pub words: Vec<Word>,
}

impl Speech {
    /// `models`: the folder with `en-ru-uk.tzf`, `tinylid.bin` and `silero_vad.onnx`.
    pub fn load(models: &Path, threads: usize) -> Result<Speech, SpeechError> {
        Ok(Speech {
            recognizer: Recognizer::load(models, threads)?,
            languages: LanguageGuess::load(models)?,
        })
    }

    /// The words of a phrase, mono, 16 kHz. Up to 30 s it is one piece; a longer one is cut in its pauses, and every
    /// piece gets its own language. No words, no pieces.
    ///
    /// `among`: the person's languages, the native one first. `words`: as in [`Recognizer::recognize`].
    pub fn phrase(
        &self,
        sound: &[f32],
        among: &[Lang],
        words: &[&str],
    ) -> Result<Vec<Piece>, SpeechError> {
        let parts = if sound.len() <= LONGEST {
            std::iter::once(0..sound.len()).collect()
        } else {
            self.languages.pieces(sound)
        };
        let mut pieces = Vec::new();
        for part in parts {
            let from = part.start as f32 / RATE as f32;
            let sound = &sound[part];
            let guess = self.languages.guess(sound, among);
            let piece = hear(guess, among, |lang| {
                self.recognizer.recognize(sound, lang, words, BEAM)
            })?;
            if let Some(mut piece) = piece {
                for word in &mut piece.words {
                    word.start += from;
                    word.end += from;
                }
                pieces.push(piece);
            }
        }
        Ok(pieces)
    }

    /// Where there is speech, in order, each stretch up to 30 s: as [`Speech::phrase`] cuts a longer sound itself.
    pub fn pieces(&self, sound: &[f32]) -> Vec<Range<usize>> {
        self.languages.pieces(sound)
    }
}

/// The language to try first. `among`: the person's languages, the native one first.
fn choose(guess: Lang, sure: f32, among: &[Lang]) -> Lang {
    let place = |lang| among.iter().position(|l| *l == lang);
    let russian_first = match (place(Lang::Ru), place(Lang::Uk)) {
        (Some(ru), Some(uk)) => ru < uk,
        _ => false,
    };
    if guess == Lang::Uk && sure < SURELY_UKRAINIAN && russian_first {
        Lang::Ru
    } else {
        guess
    }
}

/// Speech in a wrong language can give no words at all, so the other languages are tried until one does.
/// `guess`: None if there is no speech.
fn hear(
    guess: Option<(Lang, f32)>,
    among: &[Lang],
    mut recognize: impl FnMut(Lang) -> Result<Vec<Word>, SpeechError>,
) -> Result<Option<Piece>, SpeechError> {
    let Some((guess, sure)) = guess else {
        return Ok(None);
    };
    let first = choose(guess, sure, among);
    let others = among.iter().copied().filter(|l| *l != first);
    for lang in std::iter::once(first).chain(others) {
        let words = recognize(lang)?;
        if words.iter().any(|w| w.text.contains(char::is_alphanumeric)) {
            return Ok(Some(Piece { lang, words }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use Lang::{En, Ru, Uk};

    use super::*;

    fn word(text: &str) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.0,
        }
    }

    /// What `hear` gives when each language answers as `answers` say, and the languages it tried.
    fn heard(
        guess: Option<(Lang, f32)>,
        among: &[Lang],
        answers: &[(Lang, &str)],
    ) -> (Option<Piece>, Vec<Lang>) {
        let mut tried = Vec::new();
        let piece = hear(guess, among, |lang| {
            tried.push(lang);
            let answer = answers.iter().find(|(l, _)| *l == lang);
            Ok(answer.map(|(_, text)| word(text)).into_iter().collect())
        });
        (piece.unwrap(), tried)
    }

    #[test]
    fn an_unsure_ukrainian_is_russian_for_who_speaks_russian_first() {
        assert_eq!(choose(Uk, 0.89, &[Ru, Uk, En]), Ru);
        assert_eq!(choose(Uk, 0.89, &[En, Ru, Uk]), Ru);
        assert_eq!(choose(Uk, 0.9, &[Ru, Uk, En]), Uk);
        assert_eq!(choose(Uk, 0.5, &[Uk, Ru, En]), Uk);
        assert_eq!(choose(Uk, 0.5, &[Uk, En]), Uk);
    }

    #[test]
    fn russian_and_english_never_change() {
        for among in [[Ru, Uk, En], [Uk, Ru, En], [En, Uk, Ru]] {
            for sure in [0.0, 0.5, 1.0] {
                assert_eq!(choose(Ru, sure, &among), Ru);
                assert_eq!(choose(En, sure, &among), En);
            }
        }
    }

    #[test]
    fn the_first_answer_with_words_is_the_last_try() {
        let (piece, tried) = heard(Some((Ru, 0.8)), &[Ru, Uk, En], &[(Ru, "да"), (Uk, "так")]);
        assert_eq!(tried, [Ru]);
        assert_eq!(
            piece,
            Some(Piece {
                lang: Ru,
                words: vec![word("да")]
            })
        );
    }

    #[test]
    fn without_words_the_other_languages_are_tried_in_order() {
        let (piece, tried) = heard(Some((Ru, 0.1)), &[Ru, Uk, En], &[(En, "good")]);
        assert_eq!(tried, [Ru, Uk, En]);
        assert_eq!(piece.unwrap().lang, En);
        // The language already tried is not tried again, wherever it stands.
        let (piece, tried) = heard(Some((En, 0.4)), &[Ru, Uk, En], &[(Uk, "ні")]);
        assert_eq!(tried, [En, Ru, Uk]);
        assert_eq!(piece.unwrap().lang, Uk);
        // Both rules at once.
        let (piece, tried) = heard(Some((Uk, 0.2)), &[Ru, Uk, En], &[(Uk, "ні")]);
        assert_eq!(tried, [Ru, Uk]);
        assert_eq!(piece.unwrap().lang, Uk);
    }

    #[test]
    fn punctuation_is_not_a_word() {
        let (piece, tried) = heard(Some((Ru, 0.9)), &[Ru, En], &[(Ru, "..."), (En, "22")]);
        assert_eq!(tried, [Ru, En]);
        assert_eq!(piece.unwrap().lang, En);
    }

    #[test]
    fn no_words_in_any_language_are_no_piece() {
        assert_eq!(
            heard(Some((Uk, 0.95)), &[Ru, Uk, En], &[]),
            (None, vec![Uk, Ru, En])
        );
    }

    #[test]
    fn without_speech_nothing_is_recognized() {
        assert_eq!(heard(None, &[Ru, Uk, En], &[(Ru, "да")]), (None, vec![]));
        assert_eq!(heard(None, &[], &[(Ru, "да")]), (None, vec![]));
    }

    #[test]
    fn an_error_is_not_an_empty_answer() {
        let mut tries = 0;
        let result = hear(Some((Ru, 0.9)), &[Ru, Uk, En], |_| {
            tries += 1;
            Err(SpeechError::Language("ru".into()))
        });
        assert!(matches!(result, Err(SpeechError::Language(_))));
        assert_eq!(tries, 1);
    }
}
