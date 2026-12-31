//! Makes the files in `tests/media/data` anew, on a Mac with ffmpeg:
//! cargo run -p tyts-calls --example media_samples
//! The sound in them is computed, see `tests/media/signal.rs`: it is nobody's voice.

#[path = "../tests/media/signal.rs"]
mod signal;

use std::fs;
use std::process::Command;

/// The name, the channels, and how ffmpeg codes it.
const FILES: [(&str, &str, &str); 20] = [
    ("sound.mp3", "1", "-c:a libmp3lame -b:a 32k"),
    // Nothing in it tells how long it is.
    (
        "bare.mp3",
        "1",
        "-c:a libmp3lame -q:a 6 -write_xing 0 -id3v2_version 0",
    ),
    ("sound.aac", "1", "-c:a aac -b:a 32k"),
    ("sound.m4a", "1", "-c:a aac -b:a 32k"),
    ("alac.m4a", "1", "-c:a alac -ar 8000"),
    ("sound.flac", "1", "-c:a flac -ar 8000 -sample_fmt s16"),
    (
        "vorbis.ogg",
        "2",
        "-c:a vorbis -strict -2 -b:a 32k -ar 16000",
    ),
    ("pcm.mov", "1", "-c:a pcm_s16le -ar 8000 -t 0.9"),
    ("voice.ogg", "1", "-c:a libopus -b:a 16k -application voip"),
    (
        "long.opus",
        "1",
        "-c:a libopus -b:a 16k -application voip -frame_duration 60",
    ),
    ("around.opus", "6", "-c:a libopus -b:a 48k"),
    ("opus.mp4", "1", "-c:a libopus -b:a 24k"),
    ("opus.mkv", "2", "-c:a libopus -b:a 24k"),
    // As a browser records: the length is not known when the file begins.
    ("live.webm", "1", "-c:a libopus -b:a 24k -live 1"),
    (
        "pieces.mp4",
        "1",
        "-c:a aac -b:a 32k -movflags frag_keyframe+empty_moov",
    ),
    ("ac3.mp4", "1", "-c:a ac3 -b:a 32k -ar 32000 -t 0.5"),
    ("adpcm.wav", "1", "-c:a adpcm_ima_wav -ar 8000 -t 0.5"),
    (
        "sound.avi",
        "1",
        "-c:a libmp3lame -b:a 16k -ar 16000 -t 0.5",
    ),
    ("sound.wma", "1", "-c:a wmav2 -b:a 32k -ar 16000 -t 0.4"),
    ("sound.caf", "1", "-c:a pcm_alaw -ar 8000 -t 0.4"),
];
const PICTURE: &str = "-f lavfi -i testsrc=duration=3:size=64x48:rate=5";
const LONG_PICTURE: &str = "-f lavfi -i color=duration=63:size=16x16:rate=5";
const HOLE: &str = "-filter:a asetpts=PTS+gte(T\\,1)*60/TB";

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sound.wav").display().to_string();
    fs::write(&wav, signal::wav(48_000, 1, &signal::speechlike(48_000))).unwrap();
    fs::create_dir_all(signal::data("")).unwrap();
    // Without the program's name and the date the same files come out each time, but for afconvert's.
    let exact = "-map_metadata -1 -fflags +bitexact -flags:a +bitexact";
    for (name, channels, how) in FILES {
        run(
            "ffmpeg",
            &format!("-v error -y -i {wav} -ac {channels} {how} {exact}"),
            name,
        );
    }
    let film = "-c:v libx264 -c:a aac -b:a 32k -shortest";
    let films = [
        ("film.mp4", format!("{PICTURE} -i {wav} {film}")),
        (
            "ready.mp4",
            format!("{PICTURE} -i {wav} {film} -movflags +faststart"),
        ),
        ("mute.mp4", format!("{PICTURE} -c:v libx264")),
        // A second of sound, nothing for a minute, and the rest.
        (
            "hole.mkv",
            format!("{LONG_PICTURE} -i {wav} {HOLE} -c:v libx264 -c:a libopus -b:a 16k -shortest"),
        ),
    ];
    for (name, how) in films {
        run(
            "ffmpeg",
            &format!("-v error -y {how} {exact} -flags:v +bitexact"),
            name,
        );
    }
    run(
        "afconvert",
        &format!("-f m4af -d aach -b 32000 {wav}"),
        "he.m4a",
    );
}

fn run(program: &str, how: &str, name: &str) {
    let done = Command::new(program)
        .args(how.split(' '))
        .arg(signal::data(name))
        .status();
    assert!(done.unwrap().success(), "{name}");
}
