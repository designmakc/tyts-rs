//! Recognition with the real models: scripts/fetch-models.sh, then
//! cargo test -p tyts-speech -- --include-ignored

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tyts_core::Lang;
use tyts_speech::{LanguageGuess, RATE, Recognizer, Speech, SpeechError};

fn models() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models")
}

/// One copy for all tests: they run at the same time.
fn recognizer() -> &'static Recognizer {
    static R: OnceLock<Recognizer> = OnceLock::new();
    R.get_or_init(|| Recognizer::load(&models(), 4).unwrap())
}

fn language_guess() -> &'static LanguageGuess {
    static G: OnceLock<LanguageGuess> = OnceLock::new();
    G.get_or_init(|| LanguageGuess::load(&models()).unwrap())
}

fn speech() -> &'static Speech {
    static S: OnceLock<Speech> = OnceLock::new();
    S.get_or_init(|| Speech::load(&models(), 4).unwrap())
}

fn seconds(s: usize) -> usize {
    s * RATE as usize
}

/// A phrase spoken by the system's Russian voice.
#[cfg(target_os = "macos")]
fn spoken(name: &str, phrase: &str) -> Vec<f32> {
    use std::process::Command;

    let file = std::env::temp_dir().join(format!("tyts-spoken-{}-{name}.wav", std::process::id()));
    let said = Command::new("say")
        .args(["-v", "Milena", "--data-format=LEI16@16000", "-o"])
        .arg(&file)
        .arg(phrase)
        .output()
        .unwrap();
    let wav = std::fs::read(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let sound = samples(&wav);
    assert!(
        said.status.success() && !sound.is_empty(),
        "`say` has no voice Milena. Add it: System Settings > Accessibility > Spoken Content > \
         System Voice > Manage Voices > Russian > Milena"
    );
    sound
}

/// The samples of a 16-bit mono WAV: the contents of its `data` chunk.
#[cfg(target_os = "macos")]
fn samples(wav: &[u8]) -> Vec<f32> {
    let mut at = 12;
    while let Some(head) = wav.get(at..at + 8) {
        let len = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
        let body = &wav[at + 8..(at + 8 + len).min(wav.len())];
        if &head[..4] == b"data" {
            return body
                .as_chunks()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect();
        }
        at += 8 + len + len % 2;
    }
    Vec::new()
}

#[test]
#[ignore = "needs the downloaded models"]
fn silence_gives_no_words() {
    let silence = vec![0.0; seconds(2)];
    let words = recognizer().recognize(&silence, Lang::Ru, &[], 4).unwrap();
    assert!(words.is_empty());
    assert_eq!(language_guess().guess(&silence, &Lang::ALL), None);
}

#[test]
#[ignore = "needs the downloaded models"]
fn empty_sound_gives_no_words() {
    let words = recognizer().recognize(&[], Lang::Ru, &[], 4).unwrap();
    assert!(words.is_empty());
    assert_eq!(language_guess().guess(&[], &Lang::ALL), None);
    assert!(language_guess().pieces(&[]).is_empty());
}

#[test]
#[ignore = "needs the downloaded models"]
#[cfg(target_os = "macos")]
fn a_spoken_phrase_is_recognized() {
    let sound = spoken("phrase", "Сегодня хорошая погода");
    // With and without the person's own words.
    for own in [&[][..], &["погода"][..]] {
        let words = recognizer().recognize(&sound, Lang::Ru, own, 4).unwrap();
        let heard = tyts_speech::text(&words).to_lowercase();
        assert!(
            heard.contains("сегодня") && heard.contains("погода"),
            "{heard}"
        );
        let length = sound.len() as f32 / RATE as f32;
        for w in &words {
            assert!(
                0.0 <= w.start && w.start <= w.end && w.end <= length + 0.1,
                "{w:?}"
            );
        }
    }
    let (lang, sure) = language_guess().guess(&sound, &Lang::ALL).unwrap();
    assert_eq!(lang, Lang::Ru);
    assert!((0.0..=1.0).contains(&sure), "{sure}");
    // Only a language that was asked for; none asked for, none given.
    let only = language_guess().guess(&sound, &[Lang::En]).unwrap();
    assert_eq!(only.0, Lang::En);
    assert_eq!(language_guess().guess(&sound, &[]), None);
}

#[test]
#[ignore = "needs the downloaded models"]
#[cfg(target_os = "macos")]
fn pieces_stay_under_30_seconds() {
    let phrase = spoken("pieces", "Сегодня хорошая погода, и мы идём гулять в парк");
    let mut sound = Vec::new();
    while sound.len() < seconds(70) {
        sound.extend_from_slice(&phrase);
        sound.extend(std::iter::repeat_n(0.0, seconds(1)));
    }
    let pieces = language_guess().pieces(&sound);
    assert!(pieces.len() >= 3, "{pieces:?}");
    for p in &pieces {
        assert!(!p.is_empty() && p.len() <= 480_000, "{p:?}");
    }
    assert!(
        pieces.windows(2).all(|p| p[0].end <= p[1].start),
        "{pieces:?}"
    );
    assert!(pieces.last().unwrap().end <= sound.len());

    assert!(language_guess().pieces(&vec![0.0; seconds(2)]).is_empty());
}

#[test]
#[ignore = "needs the downloaded models"]
#[cfg(target_os = "macos")]
fn a_long_phrase_keeps_the_time_of_its_words() {
    let phrase = spoken("long", "Сегодня хорошая погода, и мы идём гулять в парк");
    let mut sound = Vec::new();
    while sound.len() < seconds(35) {
        sound.extend_from_slice(&phrase);
        sound.extend(std::iter::repeat_n(0.0, seconds(1)));
    }
    let pieces = speech().phrase(&sound, &Lang::ALL, &[]).unwrap();
    assert!(pieces.len() > 1, "{pieces:?}");
    let words: Vec<_> = pieces.iter().flat_map(|p| &p.words).collect();
    assert!(
        words.windows(2).all(|w| w[0].start <= w[1].start),
        "{words:?}"
    );
    let length = sound.len() as f32 / RATE as f32;
    assert!(
        words
            .iter()
            .all(|w| 0.0 <= w.start && w.start <= w.end && w.end <= length + 0.1),
        "{words:?}"
    );
    // The last repetition is heard where it was said, not at the start of its piece.
    assert!(words.last().unwrap().end > length - 5.0, "{words:?}");
}

#[test]
#[ignore = "needs the downloaded models"]
#[cfg(target_os = "macos")]
fn a_phrase_is_only_in_a_language_of_the_person() {
    let sound = spoken("among", "Сегодня хорошая погода");
    for among in [&[Lang::En][..], &[Lang::Uk], &[Lang::En, Lang::Uk]] {
        for piece in speech().phrase(&sound, among, &[]).unwrap() {
            assert!(among.contains(&piece.lang), "{among:?}: {piece:?}");
        }
    }
    let pieces = speech()
        .phrase(&sound, &[Lang::Ru, Lang::Uk, Lang::En], &[])
        .unwrap();
    assert_eq!(pieces.len(), 1);
    assert_eq!(pieces[0].lang, Lang::Ru);
    assert!(speech().phrase(&sound, &[], &[]).unwrap().is_empty());
}

#[test]
#[ignore = "needs the downloaded models"]
fn a_silent_phrase_has_no_pieces() {
    for sound in [vec![], vec![0.0; seconds(2)], vec![0.0; seconds(31)]] {
        assert!(speech().phrase(&sound, &Lang::ALL, &[]).unwrap().is_empty());
    }
}

#[test]
fn a_missing_model_is_an_error() {
    let empty = std::env::temp_dir().join(format!("tyts-no-models-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let recognizer = Recognizer::load(&empty, 1).err();
    let guess = LanguageGuess::load(&empty).err();
    std::fs::remove_dir(&empty).unwrap();
    assert!(
        matches!(recognizer, Some(SpeechError::Model(_))),
        "{recognizer:?}"
    );
    assert!(matches!(guess, Some(SpeechError::Model(_))), "{guess:?}");
}

/// Whatever a bad sound does to the model, a fault included, the next one is recognized as before.
#[test]
#[ignore = "needs the downloaded models"]
#[cfg(target_os = "macos")]
fn a_bad_sound_does_not_spoil_the_next() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let sound = spoken("after", "Сегодня хорошая погода");
    let hear = || speech().phrase(&sound, &Lang::ALL, &[]).unwrap();
    let before = hear();
    assert!(!before.is_empty());
    for bad in [f32::NAN, f32::INFINITY, f32::MAX] {
        let mut spoiled = sound.clone();
        spoiled[8_000..12_000].fill(bad);
        let end = catch_unwind(AssertUnwindSafe(|| {
            let _ = speech().phrase(&spoiled, &Lang::ALL, &[]);
            let _ = recognizer().recognize(&spoiled, Lang::Ru, &[], 4);
        }));
        println!("{bad}: a fault: {}", end.is_err());
        assert_eq!(hear(), before);
    }
}
