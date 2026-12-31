//! The person's own files: each kind there is, and what is wrong with them.
//! How the files were made: `examples/media_samples.rs`.

#[path = "media/signal.rs"]
mod signal;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use signal::{LONG, data, speechlike, wav, wav_around};
use tempfile::TempDir;
use tyts_calls::{
    Calls, Kind, MediaError, State, Taken, Track, TrackReader, TrackWriter, import, take_file,
};

const RATE: usize = 16_000;

struct Bench {
    dir: TempDir,
}

fn bench() -> Bench {
    Bench {
        dir: tempfile::tempdir().unwrap(),
    }
}

impl Bench {
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let file = self.dir.path().join(name);
        fs::write(&file, bytes).unwrap();
        file
    }

    /// The answer, and what the track holds after it.
    fn import(
        &self,
        file: &Path,
        go_on: impl FnMut(f64) -> bool,
    ) -> (Result<Duration, MediaError>, Vec<f32>) {
        let track = self.dir.path().join("track.wav");
        let _ = fs::remove_file(&track);
        let mut to = TrackWriter::create(&track).unwrap();
        let answer = import(file, &mut to, go_on);
        let long = to.finish().unwrap();
        if let Ok(told) | Err(MediaError::Broken { after: told }) = answer {
            assert_eq!(told, long);
        }
        let sound = TrackReader::open(&track)
            .unwrap()
            .read(Duration::ZERO, long);
        (answer, sound.unwrap())
    }

    fn whole(&self, file: &Path) -> Vec<f32> {
        let (answer, sound) = self.import(file, |_| true);
        assert!(answer.is_ok(), "{file:?}: {answer:?}");
        sound
    }

    fn error(&self, file: &Path) -> MediaError {
        self.import(file, |_| true).0.expect_err("an error")
    }

    /// The first part of a file.
    fn cut(&self, name: &str, part: f64) -> PathBuf {
        let bytes = fs::read(data(name)).unwrap();
        let left = (bytes.len() as f64 * part) as usize;
        self.file(&format!("cut-{name}"), &bytes[..left])
    }
}

/// How like the computed sound this stretch is, 1 when the same, and how many samples later it comes. The coders put
/// up to 0.15 s before the sound.
fn like(sound: &[f32], from: f64, to: f64) -> (f64, i64) {
    let wanted = speechlike(RATE);
    let place = |t: f64| (t * RATE as f64) as usize;
    let wanted = &wanted[place(from)..place(to)];
    let one = |late: i64, step: usize| {
        let dot = |a: &[f32], b: &[f32]| -> f64 {
            let pairs = a.iter().step_by(step).zip(b.iter().step_by(step));
            pairs.map(|(a, b)| f64::from(a * b)).sum()
        };
        let start = usize::try_from(place(from) as i64 + late).ok()?;
        let heard = sound.get(start..start + wanted.len())?;
        let size = (dot(heard, heard) * dot(wanted, wanted)).sqrt();
        Some((dot(heard, wanted) / size.max(1e-9), late))
    };
    // A few of the samples are enough to find the place.
    let found = (-40..2400).filter_map(|late| one(late, 23));
    let best = found.max_by(|a, b| a.0.total_cmp(&b.0));
    let (_, late) = best.expect("a stretch that long");
    (late - 4..=late + 4)
        .filter_map(|late| one(late, 1))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .expect("a stretch that long")
}

fn seconds(sound: &[f32]) -> f64 {
    sound.len() as f64 / RATE as f64
}

#[test]
fn each_kind_of_file_is_heard() {
    let b = bench();
    let kinds = [
        ("sound.mp3", 0.99),
        ("sound.aac", 0.95),
        ("sound.m4a", 0.95),
        ("alac.m4a", 0.98),
        ("sound.flac", 0.98),
        ("vorbis.ogg", 0.99),
        ("voice.ogg", 0.95),
        ("long.opus", 0.8),
        ("around.opus", 0.9),
        ("opus.mp4", 0.97),
        ("opus.mkv", 0.97),
        ("live.webm", 0.97),
        ("film.mp4", 0.95),
        ("ready.mp4", 0.95),
        ("pieces.mp4", 0.95),
        ("he.m4a", 0.95),
    ];
    for (name, wanted) in kinds {
        let sound = b.whole(&data(name));
        assert!(
            (seconds(&sound) - LONG).abs() < 0.2,
            "{name}: {}",
            seconds(&sound)
        );
        // The start and the end: the time does not run away.
        let (start, late) = like(&sound, 0.1, 1.2);
        let (end, later) = like(&sound, 1.7, 2.8);
        assert!(
            start > wanted && end > wanted,
            "{name}: {start:.3} {end:.3}"
        );
        assert!((late - later).abs() < 16, "{name}: {late} {later}");
    }
    let sound = b.whole(&data("pcm.mov"));
    assert!(like(&sound, 0.1, 0.8).0 > 0.98);
}

#[test]
fn the_end_of_an_mp3_that_does_not_tell_its_length_is_heard() {
    let b = bench();
    let sound = b.whole(&data("bare.mp3"));
    assert!(seconds(&sound) > LONG, "{}", seconds(&sound));
    assert!(like(&sound, 1.7, 2.9).0 > 0.95);
}

#[test]
fn any_rate_and_any_number_of_channels() {
    let b = bench();
    for (rate, channels) in [
        (8000, 1),
        (11_025, 1),
        (16_000, 2),
        (22_050, 1),
        (44_100, 2),
        (48_000, 6),
        (96_000, 1),
    ] {
        let file = b.file("a.wav", &wav(rate, channels, &speechlike(rate)));
        let sound = b.whole(&file);
        assert_eq!(sound.len(), (LONG * RATE as f64) as usize, "{rate}");
        let (same, late) = like(&sound, 0.1, 2.9);
        assert!(same > 0.98 && late.abs() <= 1, "{rate}: {same} {late}");
    }
}

#[test]
fn a_file_that_breaks_off_keeps_what_came_before() {
    let b = bench();
    let one = fs::read(data("voice.ogg")).unwrap();
    let chain = [one.as_slice(), &one[..one.len() / 2]].concat();
    let halves = [
        (b.cut("sound.mp3", 0.6), 1.5),
        (b.cut("sound.aac", 0.6), 1.5),
        (b.cut("sound.flac", 0.6), 1.0),
        (b.cut("voice.ogg", 0.7), 0.9),
        (b.cut("opus.mkv", 0.6), 1.2),
        (b.cut("ready.mp4", 0.7), 0.9),
        (
            b.file("a.wav", &wav(RATE, 1, &speechlike(RATE))[..60_000]),
            1.8,
        ),
        (b.file("chain.ogg", &chain), 3.0),
    ];
    for (file, least) in halves {
        let (answer, sound) = b.import(&file, |_| true);
        assert!(
            matches!(answer, Err(MediaError::Broken { .. })),
            "{file:?}: {answer:?}"
        );
        assert!(seconds(&sound) > least, "{file:?}: {}", seconds(&sound));
        assert!(like(&sound, 0.1, 0.8).0 > 0.8, "{file:?}");
    }
}

#[test]
fn a_recording_whose_length_was_never_written_is_whole() {
    let b = bench();
    let mut bytes = wav(RATE, 1, &speechlike(RATE));
    bytes[4..8].fill(0xff);
    bytes[40..44].fill(0xff);
    assert_eq!(b.whole(&b.file("a.wav", &bytes)).len(), 48_000);
}

#[test]
fn one_file_after_another_in_an_ogg() {
    let b = bench();
    let voice = fs::read(data("voice.ogg")).unwrap();
    let long = fs::read(data("long.opus")).unwrap();
    let first = seconds(&b.whole(&data("voice.ogg")));
    let sound = b.whole(&b.file("a.ogg", &[voice, long].concat()));
    assert!(
        (seconds(&sound) - 2.0 * LONG).abs() < 0.3,
        "{}",
        seconds(&sound)
    );
    let second = &sound[(first * RATE as f64) as usize..];
    assert!(like(second, 0.1, 2.5).0 > 0.85);
}

#[test]
fn a_damaged_piece_does_not_move_the_rest() {
    let b = bench();
    // In the middle of the sound, not of what tells about it.
    for name in ["sound.m4a", "sound.flac", "opus.mp4"] {
        let mut bytes = fs::read(data(name)).unwrap();
        let place = bytes.len() * 45 / 100;
        for byte in &mut bytes[place..place + 700] {
            *byte ^= 0x5a;
        }
        let whole = b.whole(&data(name));
        let (_, sound) = b.import(&b.file("a.bin", &bytes), |_| true);
        assert!(
            (seconds(&sound) - seconds(&whole)).abs() < 0.25,
            "{name}: {}",
            seconds(&sound)
        );
        // Opus comes back to its sound slowly.
        let ((same, now), (_, before)) = (like(&sound, 2.2, 2.7), like(&whole, 2.2, 2.7));
        assert!(
            same > 0.9 && (now - before).abs() < 160,
            "{name}: {same} {now} {before}"
        );
    }
}

#[test]
fn a_hole_in_a_film_is_silence_and_can_be_stopped_in() {
    let b = bench();
    let sound = b.whole(&data("hole.mkv"));
    assert!(
        (seconds(&sound) - 60.0 - LONG).abs() < 0.2,
        "{}",
        seconds(&sound)
    );
    assert!(sound[20_000..900_000].iter().all(|x| x.abs() < 0.01));
    assert!(like(&sound, 0.1, 0.9).0 > 0.8);
    assert!(like(&sound[60 * RATE..], 1.7, 2.7).0 > 0.8);
    let mut calls = 0;
    let (answer, sound) = b.import(&data("hole.mkv"), |_| {
        calls += 1;
        calls < 10
    });
    assert_eq!((answer, calls), (Err(MediaError::Cancelled), 10));
    assert!(
        (8.0..12.0).contains(&seconds(&sound)),
        "{}",
        seconds(&sound)
    );
}

/// `opus.mkv` with other times, in ms: when its sound begins, and how long the file is said to be.
fn late(start: u32, long: f64) -> Vec<u8> {
    let mut bytes = fs::read(data("opus.mkv")).unwrap();
    assert_eq!(bytes[245..248], [0x44, 0x89, 0x88]);
    bytes[248..256].copy_from_slice(&long.to_be_bytes());
    // The time of the cluster needs more room: it takes that of the first piece of 20 ms, the rest of which is void.
    assert_eq!(bytes[484..489], [0xe7, 0x81, 0, 0xa3, 0x80 | 48]);
    bytes[484..486].copy_from_slice(&[0xe7, 0x84]);
    bytes[486..490].copy_from_slice(&(start.saturating_sub(14)).to_be_bytes());
    bytes[490..492].copy_from_slice(&[0xec, 0x80 | 45]);
    bytes
}

/// How long the silence before the sound of a file is.
fn before(b: &Bench, name: &str, bytes: &[u8]) -> f64 {
    let sound = b.whole(&b.file(name, bytes));
    let silence = seconds(&sound) - LONG;
    let start = (silence.max(0.0) * RATE as f64) as usize;
    assert!(sound[..start.saturating_sub(800)].iter().all(|x| *x == 0.0));
    // The piece that is void is missing.
    let sound = [&[0.0; 800], &sound[start..]].concat();
    assert!(like(&sound, 1.7, 2.7).0 > 0.9);
    silence
}

#[test]
fn before_a_sound_that_begins_later_is_silence() {
    let b = bench();
    for (start, long, wanted) in [
        (5_000, 8_000.0, 5.0),
        (150, 3_150.0, 0.15),
        // So little is left out.
        (90, 3_090.0, 0.0),
        (700_000, 703_000.0, 700.0),
        // How long it is nobody knows.
        (5_000, 0.0, 5.0),
        // A piece of a broadcast: its clock went before it began.
        (700_000, 0.0, 0.0),
        (700_000, 3_000.0, 0.0),
        (300_000, 3_000.0, 0.0),
    ] {
        let heard = before(&b, "a.mkv", &late(start, long));
        assert!((heard - wanted).abs() < 0.04, "{start} {long}: {heard}");
    }
}

#[test]
fn the_silence_before_the_sound_can_be_stopped_in() {
    let b = bench();
    let mut calls = 0;
    let (answer, sound) = b.import(&b.file("a.mkv", &late(50_000, 53_000.0)), |_| {
        calls += 1;
        calls < 10
    });
    assert_eq!((answer, calls), (Err(MediaError::Cancelled), 10));
    assert_eq!(seconds(&sound), 10.0);
}

/// `opus.mp4` whose sound begins later: an MP4 tells it apart from the times of the sound.
fn late_mp4(start: u32, long: u32) -> Vec<u8> {
    let mut bytes = fs::read(data("opus.mp4")).unwrap();
    let place = |bytes: &[u8], name: &[u8]| bytes.windows(4).position(|x| x == name).unwrap();
    let head = place(&bytes, b"mvhd");
    assert_eq!(bytes[head + 16..head + 20], 48_000u32.to_be_bytes());
    bytes[head + 20..head + 24].copy_from_slice(&(long * 48).to_be_bytes());
    // One more edit at the start of the list: nothing for so long.
    let list = place(&bytes, b"elst");
    let mut empty = (start * 48).to_be_bytes().to_vec();
    empty.extend([0xff, 0xff, 0xff, 0xff, 0, 1, 0, 0]);
    bytes[list + 11] += 1;
    bytes.splice(list + 12..list + 12, empty);
    for name in [b"moov", b"trak", b"edts", b"elst"] {
        let size = place(&bytes, name) - 4;
        let more = u32::from_be_bytes(bytes[size..size + 4].try_into().unwrap()) + 12;
        bytes[size..size + 4].copy_from_slice(&more.to_be_bytes());
    }
    bytes
}

#[test]
fn before_a_sound_that_begins_later_in_an_mp4_is_silence() {
    let b = bench();
    for (start, long, wanted) in [
        (5_000, 8_000, 5.0),
        (90, 3_090, 0.0),
        (5_000, 0, 5.0),
        (300_000, 3_000, 0.0),
        // The sound itself would not fit any more.
        (5_000, 5_500, 0.0),
    ] {
        let heard = before(&b, "a.mp4", &late_mp4(start, long));
        assert!((heard - wanted).abs() < 0.04, "{start} {long}: {heard}");
    }
}

#[test]
fn a_file_that_begins_later_and_breaks_off() {
    let b = bench();
    // Its table says that the last of its pieces are longer: 1.5 s more than there is.
    let mut bytes = late_mp4(5_000, 9_500);
    let table = bytes.windows(4).position(|x| x == b"stts").unwrap();
    let last = table + 8 + 8 * usize::from(bytes[table + 11]);
    let long = u32::from_be_bytes(bytes[last..last + 4].try_into().unwrap());
    bytes[last..last + 4].copy_from_slice(&(long + 72_000).to_be_bytes());
    let (answer, _) = b.import(&b.file("a.mp4", &bytes), |_| true);
    assert!(
        matches!(answer, Err(MediaError::Broken { .. })),
        "{answer:?}"
    );
}

/// `hole.mkv` with other times, in ms: of the last piece before the hole, of the first one after it, and how long
/// the film is said to be.
fn hole(before: u16, after: u32, long: f64) -> Vec<u8> {
    let mut bytes = fs::read(data("hole.mkv")).unwrap();
    assert_eq!(bytes[245..248], [0x44, 0x89, 0x88]);
    bytes[248..256].copy_from_slice(&long.to_be_bytes());
    assert_eq!(bytes[7886..7888], [0xe7, 0x82]);
    bytes[7888..7890].copy_from_slice(&before.to_be_bytes());
    // The time of the cluster needs a byte more: it takes the place of a picture, and the rest of that is void.
    assert_eq!(bytes[9540..9545], [0xe7, 0x82, 0xe5, 0xb0, 0xa3]);
    // The sound begins 2261 ms after its cluster.
    let [_, time @ ..] = (after - 2261).to_be_bytes();
    bytes[9540..9542].copy_from_slice(&[0xe7, 0x83]);
    bytes[9542..9545].copy_from_slice(&time);
    bytes[9545..9547].copy_from_slice(&[0xec, 0x80 | 21]);
    bytes
}

#[test]
fn a_hole_of_any_length_is_silence_if_the_file_is_that_long() {
    let b = bench();
    let file = b.file("a.mkv", &hole(1041, 701_061, 703_000.0));
    let sound = b.whole(&file);
    assert!(
        (seconds(&sound) - 700.0 - LONG).abs() < 0.2,
        "{}",
        seconds(&sound)
    );
    assert!(like(&sound[700 * RATE..], 1.7, 2.7).0 > 0.8);
}

#[test]
fn times_that_cannot_be_true_end_the_sound() {
    let b = bench();
    let wrong = [
        // Longer than the film.
        (hole(1041, 701_061, 63_008.0), 1.061),
        // The film does not say how long it is.
        (hole(1041, 701_061, 0.0), 1.061),
        // Back by 2.8 s.
        (hole(5000, 2261, 63_008.0), 5.02),
    ];
    for (bytes, wanted) in wrong {
        let (answer, sound) = b.import(&b.file("a.mkv", &bytes), |_| true);
        assert!(
            matches!(answer, Err(MediaError::Broken { .. })),
            "{answer:?}"
        );
        assert!(
            (seconds(&sound) - wanted).abs() < 0.05,
            "{}",
            seconds(&sound)
        );
        assert!(like(&sound, 0.1, 0.9).0 > 0.8);
    }
}

fn loud(sound: &[f32]) -> f32 {
    sound.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// How loud each channel comes out alone.
fn weights(b: &Bench, places: u32) -> Vec<f32> {
    let sound = speechlike(RATE);
    let one = |only| {
        let file = b.file("a.wav", &wav_around(RATE, places, only, &sound));
        loud(&b.whole(&file)) / loud(&sound)
    };
    (0..places.count_ones() as usize).map(one).collect()
}

#[test]
fn the_middle_of_the_sound_around_is_the_loudest() {
    let b = bench();
    // What `ffmpeg -ac 1` gives, channel by channel.
    let known: [(u32, &[f32]); 7] = [
        (0b11, &[0.5, 0.5]),
        (0b111, &[0.293, 0.293, 0.414]),
        (0b11_0011, &[0.293, 0.293, 0.207, 0.207]),
        (0b11_0111, &[0.207, 0.207, 0.293, 0.146, 0.146]),
        (0b11_1111, &[0.207, 0.207, 0.293, 0.0, 0.146, 0.146]),
        (0b110_0000_1111, &[0.207, 0.207, 0.293, 0.0, 0.146, 0.146]),
        (
            0b110_0011_1111,
            &[0.16, 0.16, 0.227, 0.0, 0.113, 0.113, 0.113, 0.113],
        ),
    ];
    for (places, wanted) in known {
        let heard = weights(&b, places);
        let near = heard.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.002);
        assert!(near && heard.len() == wanted.len(), "{places:b}: {heard:?}");
    }
}

#[test]
fn the_middle_is_found_in_opus_too() {
    // Its channels come in an order of their own. The sound of this file is in the middle one only.
    let sound = bench().whole(&data("around.opus"));
    let heard = loud(&sound) / (sound.len() as f32).sqrt();
    // By `ffmpeg -ac 1`; as another front channel it would be 0.0195.
    assert!((heard - 0.0276).abs() < 0.0005, "{heard}");
}

#[test]
fn places_nobody_told_are_all_as_loud() {
    let b = bench();
    // A guess at four microphones, a guess at five, speakers above, and the left without the right.
    for places in [0b1111u32, 0b1_1111, 0b101_0000_0011_1111, 0b101] {
        let one = 1.0 / places.count_ones() as f32;
        let heard = weights(&b, places);
        let near = heard.iter().all(|x| (x - one).abs() < 0.002);
        assert!(near, "{places:b}: {heard:?}");
    }
}

#[test]
fn a_film_without_sound() {
    let b = bench();
    assert_eq!(b.error(&data("mute.mp4")), MediaError::NoSound);
    assert_eq!(
        b.error(&b.file("a.wav", &wav(RATE, 1, &[]))),
        MediaError::NoSound
    );
}

#[test]
fn what_is_no_sound_or_of_an_unknown_kind() {
    let b = bench();
    for name in ["sound.avi", "sound.wma", "sound.caf"] {
        assert_eq!(b.error(&data(name)), MediaError::Unknown, "{name}");
    }
    let words = "Not a sound, only words. ".repeat(4000);
    assert_eq!(
        b.error(&b.file("a.mp3", words.as_bytes())),
        MediaError::Unknown
    );
    assert_eq!(b.error(&b.file("b.mp3", b"")), MediaError::Unknown);
    // Its table of contents would have come last.
    assert_eq!(b.error(&b.cut("film.mp4", 0.5)), MediaError::Unknown);
}

#[test]
fn a_sound_of_a_kind_that_is_not_read() {
    let b = bench();
    for name in ["ac3.mp4", "adpcm.wav"] {
        assert_eq!(b.error(&data(name)), MediaError::NoDecoder, "{name}");
    }
    // AAC with six channels: only what tells of them is changed.
    let mut bytes = fs::read(data("sound.m4a")).unwrap();
    let kind = bytes.windows(4).position(|x| x == [5, 0x80, 0x80, 0x80]);
    let kind = kind.unwrap() + 5;
    assert_eq!(bytes[kind..kind + 2], [0x11, 0x88]);
    bytes[kind + 1] = 0x80 | 6 << 3;
    assert_eq!(b.error(&b.file("a.m4a", &bytes)), MediaError::NoDecoder);
}

#[test]
fn a_file_that_cannot_be_opened() {
    let b = bench();
    let gone = b.dir.path().join("gone.mp3");
    assert_eq!(b.error(&gone), MediaError::Disk(ErrorKind::NotFound));
    // It opens, and cannot be read.
    #[cfg(unix)]
    assert_eq!(
        b.error(b.dir.path()),
        MediaError::Disk(ErrorKind::IsADirectory)
    );
}

#[test]
fn the_person_may_stop_it_and_sees_how_far_it_is() {
    let b = bench();
    let long = speechlike(RATE).repeat(10);
    let file = b.file("a.wav", &wav(RATE, 1, &long));
    let mut told = Vec::new();
    let (answer, sound) = b.import(&file, |part| {
        told.push(part);
        true
    });
    assert!(answer.is_ok() && sound.len() == long.len());
    assert!(told.len() >= 20, "{told:?}");
    assert!(told.is_sorted() && told.iter().all(|p| (0.0..=1.0).contains(p)));
    let half = told[told.len() / 2];
    assert!((0.3..0.8).contains(&half), "{half}");

    let mut calls = 0;
    let (answer, sound) = b.import(&file, |_| {
        calls += 1;
        calls < 5
    });
    assert_eq!((answer, calls), (Err(MediaError::Cancelled), 5));
    assert!(sound.len() < long.len() / 2);
}

#[test]
fn the_file_is_only_read() {
    let b = bench();
    let bytes = fs::read(data("sound.m4a")).unwrap();
    let file = b.file("a.m4a", &bytes);
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();
    let before = fs::metadata(&file).unwrap().modified().unwrap();
    b.whole(&file);
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), before);
}

/// A library beside the files.
fn library(b: &Bench) -> Calls {
    Calls::new(b.dir.path().join("calls"))
}

/// What is in the folder of the calls: nothing, when what was begun is gone.
fn left(b: &Bench) -> usize {
    fs::read_dir(b.dir.path().join("calls")).map_or(0, Iterator::count)
}

#[test]
fn a_file_becomes_a_call_that_waits() {
    let b = bench();
    let calls = library(&b);
    let bytes = fs::read(data("sound.m4a")).unwrap();
    let file = b.file("a.m4a", &bytes);
    let Taken { id, broken } = take_file(&calls, &file, "My film", || None, |_| true).unwrap();
    assert!(!broken);
    let call = calls.list().remove(0);
    assert!(call.id == id && call.kind == Kind::File && call.state == State::Waiting);
    assert!(call.title == "My film" && call.app.is_none() && !call.broken);
    let track = calls.track(&id, Track::Microphone).unwrap();
    let long = TrackReader::open(&track).unwrap().length().as_secs_f64();
    assert!(long > 1.0 && call.seconds == long);
    assert_eq!(fs::read(&file).unwrap(), bytes);
}

#[test]
fn a_file_that_breaks_off_is_kept_and_says_so() {
    let b = bench();
    let calls = library(&b);
    let mut bytes = wav(RATE, 1, &speechlike(RATE).repeat(4));
    bytes.truncate(bytes.len() / 2);
    let file = b.file("a.wav", &bytes);
    assert!(
        take_file(&calls, &file, "f", || None, |_| true)
            .unwrap()
            .broken
    );
    let call = calls.list().remove(0);
    assert!(call.broken && call.state == State::Waiting && call.seconds > 1.0);
}

#[test]
fn a_file_that_gives_nothing_leaves_nothing() {
    let b = bench();
    let calls = library(&b);
    let good = b.file("a.wav", &wav(RATE, 1, &speechlike(RATE).repeat(10)));
    let text = b.file("b.mp3", b"no sound at all");
    let full = MediaError::Disk(ErrorKind::StorageFull);
    let gone = b.dir.path().join("gone.wav");
    let take = |file: &Path, free: &dyn Fn() -> Option<u64>, most: usize| {
        let mut asked = 0;
        take_file(&calls, file, "f", free, |_| {
            asked += 1;
            asked < most
        })
    };
    let much = || Some(u64::MAX);
    let missing = Err(MediaError::Disk(ErrorKind::NotFound));
    assert_eq!(take(&text, &much, 9), Err(MediaError::Unknown));
    assert_eq!(take(&gone, &much, 9), missing);
    assert!(take(b.dir.path(), &much, 9).is_err());
    assert_eq!(take(&good, &much, 5), Err(MediaError::Cancelled));
    assert_eq!(take(&good, &|| Some(499_999_999), 99), Err(full));
    // It fills up on the way.
    let looks = std::cell::Cell::new(0);
    let fills = || {
        looks.set(looks.get() + 1);
        Some(if looks.get() == 1 { 500_000_000 } else { 1 })
    };
    assert_eq!(take(&good, &fills, 99), Err(full));
    assert_eq!((left(&b), calls.list().len()), (0, 0));
}
