//! The computer's sound, for real. It makes the system ask the person about recording the sound,
//! in the name of the program this was started from, so it runs only when the person wants it.
#![cfg(target_os = "macos")]

use std::f32::consts::TAU;
use std::process::Command;
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use tyts_platform::{Listener, Sound, Source};

const RATE: usize = 16_000;

/// 16 bits, one channel.
fn wav(sound: &[f32]) -> Vec<u8> {
    let size = 2 * sound.len() as u32;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend((RATE as u32).to_le_bytes());
    out.extend((2 * RATE as u32).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(size.to_le_bytes());
    for x in sound {
        out.extend(((x * 32_000.0) as i16).to_le_bytes());
    }
    out
}

/// How often it goes up through zero in a second: the frequency of a pure tone.
fn hz(sound: &[f32]) -> f32 {
    let ups = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
    ups.count() as f32 * RATE as f32 / sound.len() as f32
}

#[test]
#[ignore = "plays a quiet tone for 3 s, and the system asks about recording the sound"]
fn a_tone_is_heard_as_it_is_played() {
    let tone: Vec<_> = (0..3 * RATE)
        .map(|i| 0.5 * (TAU * 440.0 * i as f32 / RATE as f32).sin())
        .collect();
    let file = std::env::temp_dir().join(format!("tyts-tone-{}.wav", std::process::id()));
    std::fs::write(&file, wav(&tone)).unwrap();

    let (to, from) = sync_channel(1000);
    let listener = Listener::start(Source::Computer, to).unwrap();
    let played = Command::new("/usr/bin/afplay")
        .args(["-v", "0.1"])
        .arg(&file)
        .status();
    thread::sleep(Duration::from_millis(700));
    drop(listener);
    let _ = std::fs::remove_file(&file);
    assert!(played.unwrap().success());

    let mut portions = vec![];
    for sound in from.try_iter() {
        match sound {
            Sound::Heard { at, samples } => portions.push((at, samples)),
            Sound::Lost => panic!("the device was lost"),
        }
    }
    let loud = |samples: &[f32]| samples.iter().any(|x| x.abs() > 0.001);
    let first = portions.iter().position(|(_, s)| loud(s));
    let first = first.expect("only zeros: the sound may not be recorded");
    let last = portions.iter().rposition(|(_, s)| loud(s)).unwrap();
    let length = portions[last].0 - portions[first].0;
    println!("{} portions, the tone lasted {length:?}", portions.len());
    assert!((2.8..3.3).contains(&length.as_secs_f64()));
    let middle: Vec<f32> = portions[first + 5..last - 5]
        .iter()
        .flat_map(|(_, s)| s.iter().copied())
        .collect();
    let hz = hz(&middle);
    println!("{hz} Hz");
    assert!((hz - 440.0).abs() < 3.0);
}
