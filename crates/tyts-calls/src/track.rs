//! The sound of one side of a call: a WAV file of 16 kHz, one channel, 16 bits, where a place is a time.
//!
//! The file is of use at any moment of the recording: every piece goes to it at once, and how long the sound is
//! is told by the size of the file, not by its header.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const RATE: u32 = 16_000;
/// A piece is put where it belongs only when it is this far from the end of the file, 0.2 s: mending every small
/// difference of the clocks would click in the speech.
const LET_BE: u64 = RATE as u64 / 5;

/// Before the samples of a plain file.
const HEADER: u64 = 44;

/// Before the blocks of a shrunk one.
const SMALL_HEADER: u64 = 60;
/// A block of IMA ADPCM: a whole sample, then 4 bits for each of the others.
const BLOCK: usize = 256;
const IN_BLOCK: usize = (BLOCK - 4) * 2 + 1;
/// How many samples are shrunk at a time.
const PIECE: usize = IN_BLOCK * 64;

/// Writes a track as it is heard. Dropped without `finish`, as when the program is killed, it leaves a file that
/// `TrackReader` reads and `repair` puts in order.
pub struct TrackWriter {
    file: File,
    /// Samples in the file.
    length: u64,
    /// Samples known to survive the computer's switching off.
    safe: u64,
}

impl TrackWriter {
    /// Begins a new file; one that is there already is an error.
    pub fn create(file: &Path) -> io::Result<TrackWriter> {
        let mut file = File::create_new(file)?;
        file.write_all(&header(0))?;
        file.sync_all()?;
        Ok(TrackWriter {
            file,
            length: 0,
            safe: 0,
        })
    }

    /// Adds `samples`, heard from `at` on, counted from the start of the track. What was not heard in between is
    /// silence; what the file has already is left out. After an error the file holds what it held.
    pub fn write(&mut self, at: Duration, samples: &[f32]) -> io::Result<()> {
        let too_long = || io::Error::from(io::ErrorKind::FileTooLarge);
        let at = samples_in(at).ok_or_else(too_long)?;
        let mut start = self.length;
        let mut samples = samples;
        if at >= self.length + LET_BE {
            start = at;
        } else if at + LET_BE <= self.length {
            let known = usize::try_from(self.length - at).unwrap_or(usize::MAX);
            samples = samples.get(known..).unwrap_or_default();
        }
        if samples.is_empty() {
            return Ok(());
        }
        let end = start + samples.len() as u64;
        if HEADER + end * 2 > u64::from(u32::MAX) {
            return Err(too_long());
        }
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|s| to_16_bits(*s).to_le_bytes())
            .collect();
        let place = HEADER + start * 2;
        if start > self.length {
            // The system fills a longer file with zeros by itself. What a failed write left goes first.
            self.file.set_len(HEADER + self.length * 2)?;
            self.file.set_len(place)?;
        }
        self.file.seek(SeekFrom::Start(place))?;
        self.file.write_all(&bytes)?;
        self.length = end;
        if self.length - self.safe >= u64::from(RATE) {
            self.file.sync_data()?;
            self.safe = self.length;
        }
        Ok(())
    }

    /// How long the track is by now.
    pub fn length(&self) -> Duration {
        length_of(self.length)
    }

    /// As if `file` held so many samples.
    #[cfg(test)]
    pub(crate) fn over(file: File, samples: u64) -> TrackWriter {
        TrackWriter {
            file,
            length: samples,
            safe: samples,
        }
    }

    /// Puts the header right; how long the track is.
    pub fn finish(mut self) -> io::Result<Duration> {
        close(&mut self.file, self.length)
    }
}

/// Puts a track in order after the program was killed: the header by the size of the file, half a sample at the end
/// cut off. A shrunk track is in order always. What is no track of Tyts's is an error, and is not touched.
pub fn repair(file: &Path) -> io::Result<Duration> {
    let mut file = File::options().read(true).write(true).open(file)?;
    let size = file.metadata()?.len();
    if size < HEADER {
        let mut begun = Vec::new();
        file.read_to_end(&mut begun)?;
        if !header(0).starts_with(&begun) {
            return Err(not_a_track());
        }
        return close(&mut file, 0);
    }
    match look(&mut file)? {
        (Form::Plain, samples) => close(&mut file, samples),
        (Form::Small, samples) => Ok(length_of(samples)),
    }
}

fn close(file: &mut File, samples: u64) -> io::Result<Duration> {
    file.set_len(HEADER + samples * 2)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(samples))?;
    file.sync_all()?;
    Ok(length_of(samples))
}

#[derive(Clone, Copy)]
enum Form {
    Plain,
    Small,
}

/// Reads a track piece by piece, plain or shrunk, even while it is being written.
pub struct TrackReader {
    file: File,
    form: Form,
    samples: u64,
}

impl TrackReader {
    pub fn open(file: &Path) -> io::Result<TrackReader> {
        let mut file = File::open(file)?;
        let (form, samples) = look(&mut file)?;
        Ok(TrackReader {
            file,
            form,
            samples,
        })
    }

    pub fn length(&self) -> Duration {
        length_of(self.samples)
    }

    /// The sound from `from` on, `most` of it, or less at the end of the track. All of it is in memory: an hour is
    /// 230 MB.
    pub fn read(&mut self, from: Duration, most: Duration) -> io::Result<Vec<f32>> {
        let from = samples_in(from).unwrap_or(u64::MAX).min(self.samples);
        let count = samples_in(most)
            .unwrap_or(u64::MAX)
            .min(self.samples - from);
        let samples = self.samples_at(from, count)?;
        Ok(samples
            .into_iter()
            .map(|s| f32::from(s) / 32_768.0)
            .collect())
    }

    /// `from` and `count` are within the track.
    fn samples_at(&mut self, from: u64, count: u64) -> io::Result<Vec<i16>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        match self.form {
            Form::Plain => {
                let bytes = self.bytes(HEADER + from * 2, count * 2)?;
                Ok(bytes
                    .as_chunks()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect())
            }
            Form::Small => {
                let in_block = IN_BLOCK as u64;
                let (first, end) = (from / in_block, (from + count).div_ceil(in_block));
                let block = BLOCK as u64;
                let bytes = self.bytes(SMALL_HEADER + first * block, (end - first) * block)?;
                let mut samples = Vec::with_capacity(bytes.len() * 2);
                for block in bytes.as_chunks().0 {
                    grow(block, &mut samples);
                }
                let before = (from - first * in_block) as usize;
                samples.drain(..before);
                samples.truncate(count as usize);
                Ok(samples)
            }
        }
    }

    fn bytes(&mut self, at: u64, count: u64) -> io::Result<Vec<u8>> {
        let count = usize::try_from(count).map_err(|_| io::ErrorKind::OutOfMemory)?;
        let mut bytes = vec![0; count];
        self.file.seek(SeekFrom::Start(at))?;
        self.file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// Whether it is a track that `shrink` has not made smaller yet.
pub(crate) fn is_plain(file: &Path) -> io::Result<bool> {
    Ok(matches!(TrackReader::open(file)?.form, Form::Plain))
}

/// Makes a track four times smaller, with a little noise: IMA ADPCM, which every player knows. Through
/// `<file>.part`, so that a failure leaves the track as it was.
pub fn shrink(file: &Path) -> io::Result<()> {
    if is_plain(file)?
        && let Some(part) = shrunk(file, |_| Ok(()), || true)?
    {
        part.replace(file)?;
    }
    Ok(())
}

/// A smaller copy of a track beside it, whole and on the disk. Dropped, it is deleted.
pub(crate) struct Part(PathBuf);

impl Part {
    /// How many bytes that frees.
    pub(crate) fn replace(self, file: &Path) -> io::Result<u64> {
        let was = fs::metadata(file)?.len();
        let is = fs::metadata(&self.0)?.len();
        fs::rename(&self.0, file)?;
        Ok(was.saturating_sub(is))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // After `replace` there is none. Left behind, it goes at the next try.
        let _ = fs::remove_file(&self.0);
    }
}

/// `room` is told how many bytes it takes, before it begins. `go_on` is asked before every 2 s of the sound, and
/// at the end. None: it was stopped.
pub(crate) fn shrunk(
    file: &Path,
    room: impl FnOnce(u64) -> io::Result<()>,
    go_on: impl Fn() -> bool,
) -> io::Result<Option<Part>> {
    let mut track = TrackReader::open(file)?;
    let part = part_of(file);
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    room(SMALL_HEADER + track.samples.div_ceil(IN_BLOCK as u64) * BLOCK as u64)?;
    let mut out = File::create_new(&part)?;
    let part = Part(part);
    let whole = write_small(&mut track, &mut out, &go_on);
    // Windows replaces no file that is open, and deletes none.
    drop(out);
    if !whole? || !go_on() {
        return Ok(None);
    }
    let there = TrackReader::open(&part.0)?;
    if there.samples != track.samples || !matches!(there.form, Form::Small) {
        return Err(not_a_track());
    }
    Ok(Some(part))
}

/// False: it was stopped.
fn write_small(
    track: &mut TrackReader,
    out: &mut File,
    go_on: impl Fn() -> bool,
) -> io::Result<bool> {
    out.write_all(&small_header(track.samples))?;
    let (mut at, mut index) = (0, 0);
    while at < track.samples {
        if !go_on() {
            return Ok(false);
        }
        let samples = track.samples_at(at, (track.samples - at).min(PIECE as u64))?;
        at += samples.len() as u64;
        let mut bytes = Vec::with_capacity(PIECE / IN_BLOCK * BLOCK);
        for block in samples.chunks(IN_BLOCK) {
            pack(block, &mut index, &mut bytes);
        }
        out.write_all(&bytes)?;
    }
    out.sync_all()?;
    Ok(true)
}

/// `mic.wav` → `mic.wav.part`.
fn part_of(file: &Path) -> PathBuf {
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    part.into()
}

fn to_16_bits(sample: f32) -> i16 {
    // Not a number becomes 0.
    (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16
}

/// None when there are too many to count.
fn samples_in(time: Duration) -> Option<u64> {
    let samples = (time.as_nanos() * u128::from(RATE) + 500_000_000) / 1_000_000_000;
    // Far more than a file holds, and safe to add to.
    u64::try_from(samples).ok().filter(|n| *n < 1 << 40)
}

fn length_of(samples: u64) -> Duration {
    Duration::from_nanos(samples * (1_000_000_000 / u64::from(RATE)))
}

fn not_a_track() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn header(samples: u64) -> Vec<u8> {
    let size = (samples * 2) as u32;
    let mut h = Vec::with_capacity(HEADER as usize);
    h.extend(b"RIFF");
    h.extend((HEADER as u32 - 8 + size).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    // Plain samples, one channel.
    h.extend([1, 0, 1, 0]);
    h.extend(RATE.to_le_bytes());
    h.extend((RATE * 2).to_le_bytes());
    // Bytes in a sample, bits in it.
    h.extend([2, 0, 16, 0]);
    h.extend(b"data");
    h.extend(size.to_le_bytes());
    h
}

fn small_header(samples: u64) -> Vec<u8> {
    let size = (samples.div_ceil(IN_BLOCK as u64) * BLOCK as u64) as u32;
    let mut h = Vec::with_capacity(SMALL_HEADER as usize);
    h.extend(b"RIFF");
    h.extend((SMALL_HEADER as u32 - 8 + size).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(20u32.to_le_bytes());
    // IMA ADPCM, one channel.
    h.extend([0x11, 0, 1, 0]);
    h.extend(RATE.to_le_bytes());
    h.extend((RATE * BLOCK as u32 / IN_BLOCK as u32).to_le_bytes());
    h.extend((BLOCK as u16).to_le_bytes());
    // Bits in a sample, bytes that follow.
    h.extend([4, 0, 2, 0]);
    h.extend((IN_BLOCK as u16).to_le_bytes());
    h.extend(b"fact");
    h.extend(4u32.to_le_bytes());
    h.extend((samples as u32).to_le_bytes());
    h.extend(b"data");
    h.extend(size.to_le_bytes());
    h
}

/// Which of the two forms the file has, and how many samples. Only what Tyts itself writes is a track.
fn look(file: &mut File) -> io::Result<(Form, u64)> {
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(0))?;
    let mut start = Vec::new();
    file.take(SMALL_HEADER).read_to_end(&mut start)?;
    // But for the sizes.
    let same = |ours: &[u8], sizes: &[usize]| {
        start.len() >= ours.len()
            && (0..ours.len())
                .all(|i| ours[i] == start[i] || sizes.iter().any(|at| (*at..at + 4).contains(&i)))
    };
    if same(&header(0), &[4, 40]) {
        return Ok((Form::Plain, (size - HEADER) / 2));
    }
    if same(&small_header(0), &[4, 48, 56]) {
        let told = u32::from_le_bytes([start[48], start[49], start[50], start[51]]);
        let there = (size - SMALL_HEADER) / BLOCK as u64 * IN_BLOCK as u64;
        return Ok((Form::Small, u64::from(told).min(there)));
    }
    Err(not_a_track())
}

/// How much the next step of IMA ADPCM may be, and how that changes with each 4 bits.
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const NEXT_STEP: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Where the player is after the 4 bits of `code`.
fn follow(code: u8, now: &mut i32, index: &mut i32) {
    let step = STEPS[*index as usize];
    let mut by = step >> 3;
    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
        if code & bit != 0 {
            by += part;
        }
    }
    let by = if code & 8 != 0 { -by } else { by };
    *now = (*now + by).clamp(i16::MIN.into(), i16::MAX.into());
    *index = (*index + NEXT_STEP[usize::from(code & 7)]).clamp(0, 88);
}

/// The 4 bits that bring the player nearest to `sample`.
fn code_for(sample: i32, now: i32, index: i32) -> u8 {
    let step = STEPS[index as usize];
    let mut left = (sample - now).abs();
    let mut code = if sample < now { 8 } else { 0 };
    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
        if left >= part {
            code |= bit;
            left -= part;
        }
    }
    code
}

/// A block of `samples`, one at least; a short one is filled up with its last sample.
fn pack(samples: &[i16], index: &mut i32, out: &mut Vec<u8>) {
    let mut now = i32::from(samples[0]);
    out.extend(samples[0].to_le_bytes());
    out.extend([*index as u8, 0]);
    let mut codes = (1..IN_BLOCK).map(|i| {
        let sample = samples[i.min(samples.len() - 1)];
        let code = code_for(sample.into(), now, *index);
        follow(code, &mut now, index);
        code
    });
    while let (Some(low), Some(high)) = (codes.next(), codes.next()) {
        out.push(low | high << 4);
    }
}

fn grow(block: &[u8; BLOCK], out: &mut Vec<i16>) {
    let first = i16::from_le_bytes([block[0], block[1]]);
    let mut now = i32::from(first);
    let mut index = i32::from(block[2]).min(88);
    out.push(first);
    for code in block[4..].iter().flat_map(|byte| [byte & 15, byte >> 4]) {
        follow(code, &mut now, &mut index);
        // `follow` keeps it within 16 bits.
        out.push(now as i16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn place() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mic.wav");
        (dir, file)
    }

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    /// A tone, never silent for long and never the same as the silence of a gap.
    fn tone(samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|i| 0.5 * (i as f32 * 0.17).sin() + 0.1)
            .collect()
    }

    fn all(file: &Path) -> Vec<f32> {
        let mut track = TrackReader::open(file).unwrap();
        track.read(Duration::ZERO, track.length()).unwrap()
    }

    fn close(a: &[f32], b: &[f32], by: f32) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by)
    }

    #[test]
    fn what_is_written_is_read() {
        let (_dir, file) = place();
        let sound = tone(40_000);
        let mut track = TrackWriter::create(&file).unwrap();
        for (i, piece) in sound.chunks(1000).enumerate() {
            track.write(secs(i as f64 / 16.0), piece).unwrap();
        }
        assert_eq!(track.finish().unwrap(), secs(2.5));
        let bytes = fs::read(&file).unwrap();
        assert_eq!(bytes.len(), 44 + 80_000);
        assert_eq!(
            (&bytes[..4], &bytes[8..12], &bytes[36..40]),
            (&b"RIFF"[..], &b"WAVE"[..], &b"data"[..])
        );
        assert_eq!(bytes[4..8], 80_036u32.to_le_bytes());
        assert_eq!(bytes[40..44], 80_000u32.to_le_bytes());
        assert!(close(&all(&file), &sound, 1e-4));

        let mut track = TrackReader::open(&file).unwrap();
        assert_eq!(track.length(), secs(2.5));
        assert!(close(
            &track.read(secs(1.0), secs(0.5)).unwrap(),
            &sound[16_000..24_000],
            1e-4
        ));
        assert_eq!(track.read(secs(2.0), secs(300.0)).unwrap().len(), 8_000);
        assert!(track.read(secs(9.0), secs(1.0)).unwrap().is_empty());
    }

    #[test]
    fn a_track_is_never_begun_over_another() {
        let (_dir, file) = place();
        fs::write(&file, "somebody's").unwrap();
        assert!(TrackWriter::create(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"somebody's");
    }

    #[test]
    fn too_loud_and_broken_sound_is_kept_within_bounds() {
        let (_dir, file) = place();
        let mut track = TrackWriter::create(&file).unwrap();
        track
            .write(Duration::ZERO, &[9.0, -9.0, f32::NAN, f32::INFINITY])
            .unwrap();
        track.finish().unwrap();
        assert!(close(&all(&file), &[1.0, -1.0, 0.0, 1.0], 1e-3));
    }

    #[test]
    fn a_place_in_the_track_is_a_time() {
        let (_dir, file) = place();
        let sound = tone(16_000);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(secs(0.5), &sound).unwrap();
        // Ten minutes of nothing.
        track.write(secs(601.5), &sound).unwrap();
        assert_eq!(track.finish().unwrap(), secs(602.5));
        let mut track = TrackReader::open(&file).unwrap();
        assert!(
            track
                .read(Duration::ZERO, secs(0.5))
                .unwrap()
                .iter()
                .all(|s| *s == 0.0)
        );
        assert!(close(
            &track.read(secs(0.5), secs(1.0)).unwrap(),
            &sound,
            1e-4
        ));
        assert!(
            track
                .read(secs(1.5), secs(600.0))
                .unwrap()
                .iter()
                .all(|s| *s == 0.0)
        );
        assert!(close(
            &track.read(secs(601.5), secs(1.0)).unwrap(),
            &sound,
            1e-4
        ));
    }

    #[test]
    fn a_piece_over_the_end_loses_what_is_there_already() {
        let (_dir, file) = place();
        let sound = tone(32_000);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &sound[..16_000]).unwrap();
        track.write(secs(0.5), &sound[8_000..24_000]).unwrap();
        // Wholly in the past.
        track.write(secs(0.1), &sound[1_600..4_800]).unwrap();
        track.write(secs(1.5), &sound[24_000..]).unwrap();
        assert_eq!(track.finish().unwrap(), secs(2.0));
        assert!(close(&all(&file), &sound, 1e-4));
    }

    #[test]
    fn a_small_difference_is_let_be_until_it_grows() {
        let (_dir, file) = place();
        let sound = tone(1_600);
        let mut track = TrackWriter::create(&file).unwrap();
        // Each piece is 0.1 s long and comes 0.15 s after the one before.
        for i in 0..4 {
            track.write(secs(0.15 * f64::from(i)), &sound).unwrap();
        }
        assert_eq!(track.finish().unwrap(), secs(0.4));
        fs::remove_file(&file).unwrap();
        let mut track = TrackWriter::create(&file).unwrap();
        for i in 0..5 {
            track.write(secs(0.15 * f64::from(i)), &sound).unwrap();
        }
        assert_eq!(track.finish().unwrap(), secs(0.7));
        let early = [0.0, 0.05, 0.1].map(|at| (secs(at), 1_600));
        fs::remove_file(&file).unwrap();
        let mut track = TrackWriter::create(&file).unwrap();
        for (at, n) in early {
            track.write(at, &sound[..n]).unwrap();
        }
        assert_eq!(track.finish().unwrap(), secs(0.3));
    }

    #[test]
    fn a_track_too_long_for_a_wav_is_an_error_and_what_is_written_stays() {
        let (_dir, file) = place();
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &tone(16_000)).unwrap();
        for at in [Duration::from_secs(40 * 3600), Duration::MAX] {
            let why = track.write(at, &[0.0; 100]).unwrap_err();
            assert_eq!(why.kind(), io::ErrorKind::FileTooLarge);
        }
        assert_eq!(track.finish().unwrap(), secs(1.0));
    }

    #[test]
    fn a_file_that_takes_no_more_keeps_what_it_has() {
        let (_dir, file) = place();
        let sound = tone(16_000);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &sound).unwrap();
        // The disk says no from here on.
        track.file = File::open(&file).unwrap();
        assert!(track.write(secs(1.0), &sound).is_err());
        drop(track);
        assert_eq!(repair(&file).unwrap(), secs(1.0));
        assert!(close(&all(&file), &sound, 1e-4));
    }

    #[test]
    fn a_file_cut_at_any_byte_is_whole_again() {
        let (dir, file) = place();
        let sound = tone(20);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &sound).unwrap();
        // Killed: `finish` never comes.
        drop(track);
        let bytes = fs::read(&file).unwrap();
        assert_eq!(bytes.len(), 44 + 40);
        let cut = dir.path().join("cut.wav");
        for end in 0..=bytes.len() {
            fs::write(&cut, &bytes[..end]).unwrap();
            let samples = end.saturating_sub(44) / 2;
            assert_eq!(repair(&cut).unwrap(), length_of(samples as u64), "{end}");
            let whole = fs::read(&cut).unwrap();
            assert_eq!(whole.len(), 44 + samples * 2);
            assert_eq!(whole[40..44], (samples as u32 * 2).to_le_bytes());
            assert!(close(&all(&cut), &sound[..samples], 1e-4));
            assert_eq!(repair(&cut).unwrap(), length_of(samples as u64));
        }
    }

    #[test]
    fn a_track_that_was_not_finished_can_be_read() {
        let (_dir, file) = place();
        let sound = tone(16_000);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &sound).unwrap();
        assert!(close(&all(&file), &sound, 1e-4));
    }

    #[test]
    fn what_is_no_track_is_not_touched() {
        let (_dir, file) = place();
        for bytes in [&b"notes of the person's"[..], &[7; 100], b"RIFX"] {
            fs::write(&file, bytes).unwrap();
            assert!(repair(&file).is_err());
            assert!(TrackReader::open(&file).is_err());
            assert!(shrink(&file).is_err());
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        fs::remove_file(&file).unwrap();
        assert!(repair(&file).is_err());
        assert!(!file.exists());
    }

    fn names(dir: &TempDir) -> usize {
        fs::read_dir(dir.path()).unwrap().count()
    }

    #[test]
    fn a_shrunk_track_is_four_times_less_and_sounds_the_same() {
        // Around the ends of blocks, and of the pieces it is worked on in.
        for samples in [0, 1, 504, 505, 506, 505 * 64, 100_000] {
            let (dir, file) = place();
            let sound = tone(samples);
            let mut track = TrackWriter::create(&file).unwrap();
            track.write(Duration::ZERO, &sound).unwrap();
            let length = track.finish().unwrap();
            fs::write(
                dir.path().join("mic.wav.part"),
                "what a broken-off one left",
            )
            .unwrap();
            shrink(&file).unwrap();
            assert_eq!(names(&dir), 1);
            let size = fs::metadata(&file).unwrap().len();
            assert_eq!(size, 60 + samples.div_ceil(505) as u64 * 256);
            let mut small = TrackReader::open(&file).unwrap();
            assert_eq!(small.length(), length);
            let whole = small.read(Duration::ZERO, length).unwrap();
            assert_eq!(whole.len(), samples);
            // The first thousandths of a second go by while the steps grow to the sound.
            let heard = whole.iter().zip(&sound).skip(50);
            let noise: f32 = heard.map(|(a, b)| (a - b).powi(2)).sum();
            let loud: f32 = sound.iter().skip(50).map(|s| s * s).sum();
            assert!(noise <= loud / 300.0, "{samples}: {noise} of {loud}");
            // A piece from the middle is what the whole has there.
            let piece = small.read(length / 3, length / 3).unwrap();
            let from = samples_in(length / 3).unwrap() as usize;
            assert_eq!(piece, whole[from..from + piece.len()]);
            // Neither once more nor a repair does anything to it.
            let bytes = fs::read(&file).unwrap();
            shrink(&file).unwrap();
            assert_eq!(repair(&file).unwrap(), length);
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
    }

    #[test]
    fn a_shrinking_that_fails_leaves_the_track() {
        let (dir, file) = place();
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &tone(5_000)).unwrap();
        track.finish().unwrap();
        let bytes = fs::read(&file).unwrap();
        fs::create_dir(dir.path().join("mic.wav.part")).unwrap();
        assert!(shrink(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }

    #[test]
    fn an_hour_is_read_in_pieces() {
        let (_dir, file) = place();
        let sound = tone(16_000);
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(secs(3_599.0), &sound).unwrap();
        assert_eq!(track.finish().unwrap(), secs(3_600.0));
        let mut track = TrackReader::open(&file).unwrap();
        let (mut at, mut last) = (Duration::ZERO, Vec::new());
        while at < track.length() {
            last = track.read(at, secs(300.0)).unwrap();
            assert_eq!(last.len(), 300 * 16_000);
            at += secs(300.0);
        }
        assert!(close(&last[299 * 16_000..], &sound, 1e-4));
    }
}
