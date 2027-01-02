//! The system's own voices, on a Mac.

use std::path::Path;
use std::process::Command;

/// A phrase of one of the system's voices, without the silence around it.
pub fn spoken(voice: &str, text: &str) -> Vec<f32> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("said.wav");
    let said = Command::new("say")
        .args(["-v", voice, "--data-format=LEI16@16000", "-o"])
        .arg(&file)
        .arg(text)
        .output()
        .unwrap();
    assert!(said.status.success(), "`say` has no voice {voice}");
    let sound = plain(&file);
    let loud = |s: &f32| s.abs() > 0.01;
    let from = sound.iter().position(loud).unwrap();
    let to = sound.iter().rposition(loud).unwrap();
    sound[from..=to].to_vec()
}

/// `say` puts more into the header than Tyts does: the samples go into a track of Tyts's.
fn plain(file: &Path) -> Vec<f32> {
    let wav = std::fs::read(file).unwrap();
    let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
    let samples = wav[data..].as_chunks().0.iter();
    samples
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect()
}
