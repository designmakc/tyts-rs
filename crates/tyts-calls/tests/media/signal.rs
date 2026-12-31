//! A sound like speech, made of numbers: nobody's voice. The files in `data` are coded from it by
//! `examples/media_samples.rs`, and the tests know what must be heard in them.

use std::f64::consts::TAU;
use std::path::PathBuf;

/// How long it is, in seconds.
pub const LONG: f64 = 3.0;

pub fn data(name: &str) -> PathBuf {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/media/data");
    PathBuf::from(folder).join(name)
}

/// One channel at this rate: a tone with overtones that rises and falls, syllables, pauses and hissing.
pub fn speechlike(rate: usize) -> Vec<f32> {
    let count = (LONG * rate as f64) as usize;
    (0..count).map(|i| at(i as f64 / rate as f64)).collect()
}

fn at(t: f64) -> f32 {
    // Syllables of different length: the sound is like itself in one place only.
    let syllable = (TAU * (2.3 * t + 0.35 * (1.7 * t).sin())).sin().max(0.0);
    let pause = (1.3..1.6).contains(&t);
    let loud = if pause { 0.0 } else { syllable.sqrt() };
    // The turns of a tone of 100 to 180 Hz.
    let turns = 140.0 * t + 40.0 / (TAU * 0.7) * (1.0 - (TAU * 0.7 * t).cos());
    let voice: f64 = (1..20)
        .map(|n| {
            let hz = 140.0 * f64::from(n);
            let formant = |middle: f64, wide: f64| (-((hz - middle) / wide).powi(2)).exp();
            let weight = formant(500.0, 300.0) + 0.5 * formant(1500.0, 400.0) + 0.02;
            weight * (TAU * turns * f64::from(n) + f64::from(n * n)).sin()
        })
        .sum();
    // Many tones that have nothing to do with one another, instead of chance: the same at any rate.
    let hiss: f64 = (0..12)
        .map(|n| (TAU * (2300.0 + 137.31 * f64::from(n * n % 17)) * t + f64::from(n)).sin())
        .sum();
    let hissing = (TAU * 1.1 * t).sin() > 0.8;
    let hiss = if hissing && !pause { 0.02 * hiss } else { 0.0 };
    (0.15 * loud * voice + hiss) as f32
}

/// A WAV file of 16 bits; every channel holds the same.
pub fn wav(rate: usize, channels: usize, sound: &[f32]) -> Vec<u8> {
    let format = 1u16.to_le_bytes();
    let all = sound.iter().flat_map(|x| std::iter::repeat_n(*x, channels));
    riff(rate, channels, format, &[], all)
}

/// The same with the places of the speakers told, and the sound in one channel of them only.
#[allow(dead_code)] // The example has no use for it.
pub fn wav_around(rate: usize, places: u32, only: usize, sound: &[f32]) -> Vec<u8> {
    let mut more = 22u16.to_le_bytes().to_vec();
    more.extend(16u16.to_le_bytes());
    more.extend(places.to_le_bytes());
    more.extend([1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    let channels = places.count_ones() as usize;
    let one = move |x: &f32| {
        let x = *x;
        (0..channels).map(move |channel| if channel == only { x } else { 0.0 })
    };
    riff(
        rate,
        channels,
        [0xfe, 0xff],
        &more,
        sound.iter().flat_map(one),
    )
}

fn riff(
    rate: usize,
    channels: usize,
    format: [u8; 2],
    more: &[u8],
    sound: impl Iterator<Item = f32>,
) -> Vec<u8> {
    let sound: Vec<u8> = sound
        .flat_map(|x| ((x * 32767.0) as i16).to_le_bytes())
        .collect();
    let mut file = b"RIFF".to_vec();
    file.extend(((36 + more.len() + sound.len()) as u32).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend((16 + more.len() as u32).to_le_bytes());
    file.extend(format);
    file.extend((channels as u16).to_le_bytes());
    file.extend((rate as u32).to_le_bytes());
    file.extend(((rate * channels * 2) as u32).to_le_bytes());
    file.extend(((channels * 2) as u16).to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(more);
    file.extend(b"data");
    file.extend((sound.len() as u32).to_le_bytes());
    file.extend(sound);
    file
}
