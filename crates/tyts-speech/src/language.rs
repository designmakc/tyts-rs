use std::ops::Range;
use std::path::Path;

use tyts_core::Lang;

use crate::{RATE, SpeechError, VAD_FILE};

const MODEL_FILE: &str = "tinylid.bin";

/// The longest piece of speech recognized at once: 30 s.
pub(crate) const LONGEST: usize = 30 * RATE as usize;
/// A longer one is cut in the quietest place of the last 5 s before that.
const CUT_WITHIN: usize = 5 * RATE as usize;
/// How much sound is weighed to find that place: 0.1 s, longer than the gaps inside a word.
const QUIET: usize = RATE as usize / 10;

/// Tells which language is spoken, and where there is speech at all.
pub struct LanguageGuess {
    model: tinyasr::lid::Model,
}

impl LanguageGuess {
    /// `models`: the folder with `tinylid.bin` and `silero_vad.onnx`.
    pub fn load(models: &Path) -> Result<LanguageGuess, SpeechError> {
        let mut model = tinyasr::lid::Model::from_file(models.join(MODEL_FILE))
            .map_err(|e| SpeechError::Model(format!("{MODEL_FILE}: {e}")))?;
        let vad = std::fs::read(models.join(VAD_FILE))
            .map_err(|e| SpeechError::Model(format!("{VAD_FILE}: {e}")))?;
        model
            .set_vad(&vad)
            .map_err(|e| SpeechError::Model(format!("{VAD_FILE}: {e}")))?;
        Ok(LanguageGuess { model })
    }

    /// The likeliest language `among` the given ones and how sure that is, 0 to 1. None: no speech.
    pub fn guess(&self, sound: &[f32], among: &[Lang]) -> Option<(Lang, f32)> {
        if among.is_empty() {
            return None; // tinyasr would choose among all the languages it knows
        }
        let codes: Vec<&str> = among.iter().map(|l| l.code()).collect();
        let (code, sure) = self.model.detect(sound, &codes)?;
        Some((Lang::from_code(&code)?, sure))
    }

    /// The stretches of speech between pauses, in order, each up to 30 s.
    pub fn pieces(&self, sound: &[f32]) -> Vec<Range<usize>> {
        self.model
            .speech_ranges(sound)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(start, end)| up_to_30_seconds(sound, start..end))
            .collect()
    }
}

fn up_to_30_seconds(sound: &[f32], mut speech: Range<usize>) -> Vec<Range<usize>> {
    let mut pieces = Vec::new();
    while speech.len() > LONGEST {
        let latest = speech.start + LONGEST;
        let cut = quietest(sound, latest - CUT_WITHIN..latest);
        pieces.push(speech.start..cut);
        speech.start = cut;
    }
    pieces.push(speech);
    pieces
}

/// The middle of the quietest 0.1 s of `within`.
fn quietest(sound: &[f32], within: Range<usize>) -> usize {
    let loudness = |at: usize| -> f32 { sound[at..at + QUIET].iter().map(|x| x * x).sum() };
    within
        .clone()
        .step_by(QUIET / 2)
        .take_while(|at| at + QUIET <= within.end)
        .min_by(|a, b| loudness(*a).total_cmp(&loudness(*b)))
        .map_or(within.end, |at| at + QUIET / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = RATE as usize;

    /// Speech without a pause: a tone, loud everywhere but in the `quiet` places.
    fn tone(seconds: usize, quiet: &[Range<usize>]) -> Vec<f32> {
        (0..seconds * SECOND)
            .map(|i| {
                let volume = if quiet.iter().any(|q| q.contains(&i)) {
                    0.01
                } else {
                    0.5
                };
                (i as f32 * 0.17).sin() * volume
            })
            .collect()
    }

    #[test]
    fn long_speech_is_cut_in_a_quiet_place() {
        // The one at 10 s is too early to cut at.
        let quiet = [
            10 * SECOND..10 * SECOND + 4_800,
            27 * SECOND..27 * SECOND + 4_800,
        ];
        let sound = tone(50, &quiet);
        let pieces = up_to_30_seconds(&sound, 0..sound.len());
        assert_eq!(pieces.len(), 2);
        assert!(quiet[1].contains(&pieces[0].end), "{pieces:?}");
        assert_eq!(pieces[1], pieces[0].end..sound.len());
    }

    #[test]
    fn speech_without_quiet_places_is_cut_anyway_and_whole() {
        let sound = tone(100, &[]);
        let speech = SECOND..sound.len();
        let pieces = up_to_30_seconds(&sound, speech.clone());
        assert!(pieces.iter().all(|p| !p.is_empty() && p.len() <= LONGEST));
        assert!(pieces.windows(2).all(|p| p[0].end == p[1].start));
        assert_eq!(pieces[0].start, speech.start);
        assert_eq!(pieces[pieces.len() - 1].end, speech.end);
    }

    #[test]
    fn exactly_30_seconds_stay_in_one_piece() {
        let sound = tone(30, &[]);
        assert_eq!(up_to_30_seconds(&sound, 0..LONGEST).len(), 1);
    }
}
