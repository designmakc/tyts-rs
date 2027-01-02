//! The person's own files, sound and film: their sound becomes a track.
//!
//! What a file holds and how it is named is the person's: no error says anything of it.

use std::f32::consts::FRAC_1_SQRT_2;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};
use std::{cell::Cell, fmt, panic};

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, Track};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::units::{self, TimeBase};
use symphonia::default;

use crate::recorder::{TO_BEGIN, TO_GO_ON};
use crate::{Calls, Kind, State, TrackWriter};

mod mp4;

/// Of the tracks, Hz.
const RATE: u32 = 16_000;
/// The rates sound is kept in. Another one is damage, and would take any amount of memory.
const RATES: std::ops::RangeInclusive<u32> = 4_000..=384_000;
/// So much is written at once: a second.
const PORTION: usize = RATE as usize;
/// The sound may be this far behind the time the file names, in seconds, before silence is put in.
const LET_BE: f64 = 0.05;
/// Sound that begins this much later than the file, in seconds, is as good as at once.
const AT_ONCE: f64 = 0.1;
/// A hole from this long on is silence only if the file says it is that long itself.
const LONGEST_HOLE: f64 = 600.0;
/// Shorter than the file promises by more than this, in seconds, is broken off, and so is a step back this long.
const SHORT: f64 = 1.0;
/// After so many pieces of a film without a sound among them the person is asked whether to go on.
const SILENT: usize = 100;

/// Why a file gave no sound, or not all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaError {
    /// A film without sound, or a recording of nothing.
    NoSound,
    /// No sound, or of a kind that Tyts does not read.
    Unknown,
    /// There is a sound, of a kind that Tyts does not read.
    NoDecoder,
    /// The file breaks off or is damaged here. What came before is in the track.
    Broken { after: Duration },
    /// `go_on` said so.
    Cancelled,
    /// The file cannot be opened, or the track cannot be written.
    Disk(io::ErrorKind),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::NoSound => write!(f, "the file has no sound"),
            MediaError::Unknown => write!(f, "the file is of an unknown kind"),
            MediaError::NoDecoder => {
                write!(f, "the sound of the file is of a kind that is not read")
            }
            MediaError::Broken { after } => {
                write!(f, "the file breaks off after {} s", after.as_secs())
            }
            MediaError::Cancelled => write!(f, "stopped"),
            MediaError::Disk(why) => write!(f, "the file or its track: {why}"),
        }
    }
}

impl std::error::Error for MediaError {}

/// Writes the first sound of a file that Tyts can read into a new track, all its channels as one; how long it is.
/// `go_on` hears how much of the file is read, from 0 to 1, about every second of the sound, and stops it with
/// false. Only a small piece is in memory at a time.
pub fn import(
    file: &Path,
    to: &mut TrackWriter,
    mut go_on: impl FnMut(f64) -> bool,
) -> Result<Duration, MediaError> {
    let mut write = |at, sound: &[f32]| to.write(at, sound);
    match read(file, false, &mut write, &mut go_on) {
        // A film cut short is not opened by its size, but can be read from the start on.
        Err(MediaError::Unknown) => read(file, true, &mut write, &mut go_on),
        answer => answer,
    }
}

/// How often the free space is looked at while a file is read.
const LOOK: Duration = Duration::from_millis(250);

/// A file of the person's that waits to be transcribed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub id: String,
    /// The file breaks off: what came before is there.
    pub broken: bool,
}

/// Reads a file into the library, as a call that waits to be transcribed. When that does not work, or `go_on` stops
/// it, nothing is left there. `free`: how much space there is, if the system says.
pub fn take_file(
    calls: &Calls,
    file: &Path,
    title: &str,
    free: impl Fn() -> Option<u64>,
    go_on: impl FnMut(f64) -> bool,
) -> Result<Taken, MediaError> {
    let disk = |e: io::Error| MediaError::Disk(e.kind());
    if free().is_some_and(|free| free < TO_BEGIN) {
        return Err(MediaError::Disk(io::ErrorKind::StorageFull));
    }
    let id = calls.create(Kind::File, title, None).map_err(disk)?.id;
    let taken = fill(calls, &id, file, &free, go_on);
    if taken.is_err() {
        // What is left behind goes at the next start: see `Calls::recover`.
        let _ = calls.remove(&id);
    }
    taken.map(|broken| Taken { id, broken })
}

/// Whether the file breaks off.
fn fill(
    calls: &Calls,
    id: &str,
    file: &Path,
    free: &dyn Fn() -> Option<u64>,
    mut go_on: impl FnMut(f64) -> bool,
) -> Result<bool, MediaError> {
    let disk = |e: io::Error| MediaError::Disk(e.kind());
    let track = calls.track(id, crate::Track::Microphone).map_err(disk)?;
    let mut track = TrackWriter::create(&track).map_err(disk)?;
    let (mut looked, mut full) = (None::<Instant>, false);
    let answer = import(file, &mut track, |share| {
        if looked.is_none_or(|at| at.elapsed() >= LOOK) {
            looked = Some(Instant::now());
            full = free().is_some_and(|free| free < TO_GO_ON);
        }
        !full && go_on(share)
    });
    let broken = match answer {
        Ok(_) => false,
        Err(MediaError::Broken { .. }) => true,
        Err(MediaError::Cancelled) if full => {
            return Err(MediaError::Disk(io::ErrorKind::StorageFull));
        }
        Err(e) => return Err(e),
    };
    let seconds = track.finish().map_err(disk)?.as_secs_f64();
    let done = calls.change(id, |call| {
        call.seconds = seconds;
        call.broken = broken;
        call.state = State::Waiting;
    });
    done.map_err(disk)?;
    Ok(broken)
}

type Write<'a> = &'a mut dyn FnMut(Duration, &[f32]) -> io::Result<()>;
type GoOn<'a> = &'a mut dyn FnMut(f64) -> bool;

/// `Unknown` when nothing was written. `cut`: the file is known to be cut short.
fn read(file: &Path, cut: bool, write: Write, go_on: GoOn) -> Result<Duration, MediaError> {
    let mut media = Media::open(file, cut)?;
    if !cut && matches!(media.kind, "mp1" | "mp2" | "mp3" | "aac") {
        // By its size symphonia guesses how long such a file is, and leaves out what is beyond the guess.
        media = Media::open(file, true)?;
    }
    pour(&mut media, cut, write, go_on)
}

fn pour(media: &mut Media, cut: bool, write: Write, go_on: GoOn) -> Result<Duration, MediaError> {
    let mut out = Out::new(write);
    // Where the times of the file begin, by the time of the track.
    let mut origin = None;
    // The silence before the first sound, in seconds.
    let mut before = None;
    let mut silent = 0;
    let whole = loop {
        match quietly(|| media.next()).unwrap_or(Next::End { whole: false }) {
            Next::Sound { at, rate } => {
                let start = *before.get_or_insert_with(|| at.map_or(0.0, |at| media.before(at)));
                let late = at.map(|at| {
                    let origin = origin.get_or_insert(at - out.heard.max(start));
                    at - *origin - out.heard
                });
                let late = late.unwrap_or(0.0);
                let fits = || {
                    media
                        .long
                        .is_some_and(|long| out.heard + late < long + SHORT)
                };
                // The time of what follows would be wrong.
                if late < -SHORT || late >= LONGEST_HOLE && !fits() {
                    break false;
                }
                if late >= LET_BE {
                    out.silence(late, || go_on(media.part()))?;
                }
                silent = 0;
                if !out.push(rate, &media.sound)? {
                    continue;
                }
            }
            Next::Other if silent < SILENT => {
                silent += 1;
                continue;
            }
            Next::Other => silent = 0,
            Next::Again => {
                origin = None;
                continue;
            }
            Next::End { whole } => {
                let sound = out.heard - before.unwrap_or(0.0);
                let promised = media.promised.is_none_or(|long| sound + SHORT > long);
                break whole && promised && !cut;
            }
        }
        if !go_on(media.part()) {
            return Err(MediaError::Cancelled);
        }
    };
    let after = out.finish()?;
    match whole {
        true if after.is_zero() => Err(MediaError::NoSound),
        true => Ok(after),
        false if after.is_zero() => Err(MediaError::Unknown),
        false => Err(MediaError::Broken { after }),
    }
}

/// What comes next in a file.
enum Next {
    /// `Media::sound` has it; when it sounds by the file, in seconds.
    Sound {
        at: Option<f64>,
        rate: u32,
    },
    /// Not of this sound, damaged or empty.
    Other,
    /// Another recording begins in the same file.
    Again,
    End {
        whole: bool,
    },
}

/// A file being read.
struct Media {
    format: Box<dyn FormatReader>,
    kind: &'static str,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    /// How long the file says the sound is, in seconds.
    promised: Option<f64>,
    /// How long it says it is itself, by its longest track.
    long: Option<f64>,
    /// How long after the file the sound begins, if its times do not tell, in seconds.
    delay: f64,
    /// The last piece, one channel.
    sound: Vec<f32>,
    /// The same with all its channels.
    channels: Vec<f32>,
    place: Arc<AtomicU64>,
    size: u64,
}

impl Media {
    /// `from_the_start`: read it on and on, as if it had no size and no way back.
    fn open(path: &Path, from_the_start: bool) -> Result<Media, MediaError> {
        let disk = |e: io::Error| MediaError::Disk(e.kind());
        let mut file = File::open(path).map_err(disk)?;
        let size = file.metadata().map_err(disk)?.len();
        // A folder opens too, and says so only here. symphonia would take it for an unknown kind.
        file.read(&mut [0]).map_err(disk)?;
        file.rewind().map_err(disk)?;
        let place = Arc::<AtomicU64>::default();
        let source = Source {
            file,
            place: Arc::clone(&place),
            size: (!from_the_start).then_some(size),
        };
        let opened = quietly(|| {
            let stream = MediaSourceStream::new(Box::new(source), Default::default());
            let probe = default::get_probe();
            let format = probe
                .probe(&Hint::new(), stream, Default::default(), Default::default())
                .ok()?;
            let chosen = choose(format.tracks());
            Some((format, chosen))
        });
        let (format, chosen) = opened.flatten().ok_or(MediaError::Unknown)?;
        let chosen = chosen?;
        let about = format.media_info();
        let long = in_seconds(about.time_base, about.duration);
        let kind = format.format_info().short_name;
        let delay = match kind {
            "isomp4" => File::open(path)
                .ok()
                .and_then(|mut file| mp4::delay(&mut file, chosen.track)),
            _ => None,
        };
        Ok(Media {
            kind,
            delay: delay.unwrap_or(0.0),
            format,
            decoder: chosen.decoder,
            track: chosen.track,
            promised: chosen.promised,
            long,
            sound: Vec::new(),
            channels: Vec::new(),
            place,
            size,
        })
    }

    /// The silence before the first sound, `at` by its times, in seconds. A piece of a broadcast may keep the clock of
    /// the whole: then the times do not fit into the file, and it begins with the sound.
    fn before(&self, at: f64) -> f64 {
        let start = self.delay + at;
        let fits = match self.long {
            Some(long) => start + self.promised.unwrap_or(0.0) < long + SHORT,
            None => start < LONGEST_HOLE,
        };
        if start >= AT_ONCE && fits { start } else { 0.0 }
    }

    fn next(&mut self) -> Next {
        let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => return Next::End { whole: true },
            Err(Error::ResetRequired) => {
                return match choose(self.format.tracks()) {
                    Ok(chosen) => {
                        self.decoder = chosen.decoder;
                        self.track = chosen.track;
                        self.promised = None;
                        self.long = None;
                        Next::Again
                    }
                    Err(_) => Next::End { whole: false },
                };
            }
            Err(e) => {
                return Next::End {
                    whole: self.is_live(&e),
                };
            }
        };
        if packet.track_id != self.track {
            return Next::Other;
        }
        let base = self.time_base();
        let at = base.and_then(|base| base.calc_time(packet.pts));
        let at = at.map(|at| at.as_secs_f64());
        let opus = self.decoder.codec_params().codec == CODEC_ID_OPUS;
        match self.decoder.decode(&packet) {
            Ok(piece) => {
                let rate = piece.spec().rate();
                let weights = weights(piece.spec().channels(), opus);
                piece.copy_to_vec_interleaved(&mut self.channels);
                self.sound.clear();
                let mix = |all: &[f32]| all.iter().zip(&weights).map(|(x, w)| x * w).sum::<f32>();
                self.sound
                    .extend(self.channels.chunks_exact(weights.len()).map(mix));
                if self.sound.is_empty() || !RATES.contains(&rate) {
                    return Next::Other;
                }
                Next::Sound { at, rate }
            }
            Err(e) => {
                if matches!(e, Error::ResetRequired) {
                    self.decoder.reset();
                }
                // The next piece tells by its time how long this one was.
                Next::Other
            }
        }
    }

    /// Whether this is how a file ends that was written as the sound came and never got its length.
    fn is_live(&self, e: &Error) -> bool {
        let end = matches!(e, Error::IoError(e) if e.kind() == io::ErrorKind::UnexpectedEof);
        end && self.promised.is_none() && matches!(self.kind, "wave" | "matroska")
    }

    fn time_base(&self) -> Option<TimeBase> {
        let mut tracks = self.format.tracks().iter();
        tracks.find(|t| t.id == self.track)?.time_base
    }

    /// How much of the file is read.
    fn part(&self) -> f64 {
        let place = self.place.load(Ordering::Relaxed);
        (place as f64 / self.size.max(1) as f64).min(1.0)
    }
}

/// How much of each channel goes into the one, 1 in all. A voice in a film is in the middle, so of the sound around
/// the middle is the loudest: as ffmpeg does it.
fn weights(channels: &Channels, opus: bool) -> Vec<f32> {
    let count = channels.count().max(1);
    let known = match channels {
        _ if opus => around_opus(count),
        Channels::Positioned(places) => around(*places),
        _ => None,
    };
    let weights = known.unwrap_or_else(|| vec![1.0; count]);
    let sum: f32 = weights.iter().sum();
    weights.iter().map(|w| w / sum).collect()
}

/// None for places that are no usual set of speakers. A file with many channels that does not tell their places comes
/// with the first places there are: four microphones would lose the fourth as the low sound.
fn around(places: Position) -> Option<Vec<f32>> {
    let front = Position::FRONT_LEFT | Position::FRONT_RIGHT;
    let rear = Position::REAR_LEFT | Position::REAR_RIGHT;
    let side = Position::SIDE_LEFT | Position::SIDE_RIGHT;
    let behind = rear | side | Position::REAR_CENTER;
    let both = |pair| places.contains(pair) || !places.intersects(pair);
    let usual = places.contains(front) && both(rear) && both(side);
    if !usual || places.contains(Position::LFE1) && !places.intersects(behind) {
        return None;
    }
    let weight = |place| match place {
        Position::FRONT_CENTER => Some(1.0),
        Position::LFE1 => Some(0.0),
        _ if front.contains(place) => Some(FRAC_1_SQRT_2),
        _ if behind.contains(place) => Some(0.5),
        _ => None,
    };
    // The channels come in the order of the places.
    places.iter().map(weight).collect()
}

/// Opus has a set of speakers for each number of channels and its own order of them; its decoder refuses all else. The
/// places that come with them are in another order, or missing.
fn around_opus(count: usize) -> Option<Vec<f32>> {
    const FRONT: f32 = FRAC_1_SQRT_2;
    let weights: &[f32] = match count {
        3 => &[FRONT, 1.0, FRONT],
        4 => &[FRONT, FRONT, 0.5, 0.5],
        5 => &[FRONT, 1.0, FRONT, 0.5, 0.5],
        6 => &[FRONT, 1.0, FRONT, 0.5, 0.5, 0.0],
        7 => &[FRONT, 1.0, FRONT, 0.5, 0.5, 0.5, 0.0],
        8 => &[FRONT, 1.0, FRONT, 0.5, 0.5, 0.5, 0.5, 0.0],
        _ => return None,
    };
    Some(weights.to_vec())
}

fn in_seconds(base: Option<TimeBase>, long: Option<units::Duration>) -> Option<f64> {
    let long = base?.calc_duration(long?)?.as_secs_f64();
    // A film in pieces says 0.
    Some(long).filter(|long| *long > 0.0)
}

struct Chosen {
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    promised: Option<f64>,
}

/// The first sound there is a decoder for.
fn choose(tracks: &[Track]) -> Result<Chosen, MediaError> {
    let mut codecs = CodecRegistry::new();
    default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<symphonia_opus::OpusDecoder>();
    let mut why = MediaError::NoSound;
    for track in tracks {
        let Some(sound) = track.codec_params.as_ref().and_then(|p| p.audio()) else {
            continue;
        };
        why = MediaError::NoDecoder;
        if let Ok(decoder) = codecs.make_audio_decoder(sound, &AudioDecoderOptions::default()) {
            return Ok(Chosen {
                decoder,
                track: track.id,
                promised: in_seconds(track.time_base, track.duration),
            });
        }
    }
    Err(why)
}

/// The file, and how far it is read.
struct Source {
    file: File,
    place: Arc<AtomicU64>,
    /// None: it is read on and on.
    size: Option<u64>,
}

impl Read for Source {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(to)?;
        self.place.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = self.file.seek(to)?;
        self.place.store(place, Ordering::Relaxed);
        Ok(place)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        self.size.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.size
    }
}

/// The track being written.
struct Out<'a> {
    write: Write<'a>,
    written: u64,
    /// Seconds of the file that came, silence too.
    heard: f64,
    rate: u32,
    resampler: Option<To16k>,
    /// 16 kHz, not written yet.
    ready: Vec<f32>,
}

impl<'a> Out<'a> {
    fn new(write: Write<'a>) -> Out<'a> {
        Out {
            write,
            written: 0,
            heard: 0.0,
            rate: RATE,
            resampler: None,
            ready: Vec::new(),
        }
    }

    /// Whether some of it was written.
    fn push(&mut self, rate: u32, sound: &[f32]) -> Result<bool, MediaError> {
        if rate != self.rate {
            self.drain();
            self.rate = rate;
            self.resampler = match rate {
                RATE => None,
                _ => Some(To16k::new(rate as usize).ok_or(MediaError::Unknown)?),
            };
        }
        match &mut self.resampler {
            Some(resampler) => resampler
                .push(sound, &mut self.ready)
                .ok_or(MediaError::Unknown)?,
            None => self.ready.extend_from_slice(sound),
        }
        self.heard += sound.len() as f64 / f64::from(rate);
        if self.ready.len() < PORTION {
            return Ok(false);
        }
        self.write()?;
        Ok(true)
    }

    fn silence(&mut self, seconds: f64, mut go_on: impl FnMut() -> bool) -> Result<(), MediaError> {
        let mut left = (seconds * f64::from(self.rate)) as usize;
        let second = vec![0.0; self.rate as usize];
        while left > 0 {
            let now = left.min(second.len());
            if self.push(self.rate, &second[..now])? && !go_on() {
                return Err(MediaError::Cancelled);
            }
            left -= now;
        }
        Ok(())
    }

    fn write(&mut self) -> Result<(), MediaError> {
        (self.write)(length(self.written), &self.ready).map_err(|e| MediaError::Disk(e.kind()))?;
        self.written += self.ready.len() as u64;
        self.ready.clear();
        Ok(())
    }

    /// Takes the end of the sound out of the resampler.
    fn drain(&mut self) {
        if let Some(resampler) = &mut self.resampler {
            let all = (self.heard * f64::from(RATE)).round() as u64;
            let left = all.saturating_sub(self.written);
            resampler.finish(left as usize, &mut self.ready);
        }
    }

    fn finish(mut self) -> Result<Duration, MediaError> {
        self.drain();
        self.write()?;
        Ok(length(self.written))
    }
}

fn length(samples: u64) -> Duration {
    Duration::from_nanos(samples * 1_000_000_000 / u64::from(RATE))
}

/// One channel of any rate into 16 kHz.
struct To16k {
    resampler: Fft<f32>,
    /// Less than the resampler takes at once.
    waiting: Vec<f32>,
    given: Vec<f32>,
    /// So many more of its first samples are not sound.
    skip: usize,
}

impl To16k {
    fn new(rate: usize) -> Option<To16k> {
        // An eighth of a second at once: with less the sound is worse at high rates.
        let resampler = Fft::new(rate, RATE as usize, rate / 8, 1, FixedSync::Both).ok()?;
        Some(To16k {
            waiting: Vec::with_capacity(resampler.input_frames_max()),
            given: vec![0.0; resampler.output_frames_max()],
            skip: resampler.output_delay(),
            resampler,
        })
    }

    /// None is a mistake of ours in the sizes.
    fn push(&mut self, mut sound: &[f32], to: &mut Vec<f32>) -> Option<()> {
        while !sound.is_empty() {
            let wanted = self.resampler.input_frames_next();
            let (now, later) = sound.split_at(sound.len().min(wanted - self.waiting.len()));
            // What is not a number would spoil the sound around it.
            let number = |x: &f32| if x.is_finite() { *x } else { 0.0 };
            self.waiting.extend(now.iter().map(number));
            sound = later;
            if self.waiting.len() < wanted {
                break;
            }
            let room = self.given.len();
            let from = InterleavedSlice::new(&self.waiting, 1, wanted).ok()?;
            let mut into = InterleavedSlice::new_mut(&mut self.given, 1, room).ok()?;
            let done = self.resampler.process_into_buffer(&from, &mut into, None);
            let (_, given) = done.ok()?;
            self.waiting.clear();
            let skipped = self.skip.min(given);
            self.skip -= skipped;
            to.extend(&self.given[skipped..given]);
        }
        Some(())
    }

    /// Makes `to` exactly `whole` long: silence pushes the end of the sound out.
    fn finish(&mut self, whole: usize, to: &mut Vec<f32>) {
        let silence = vec![0.0; self.resampler.input_frames_max()];
        for _ in 0..3 {
            if to.len() >= whole || self.push(&silence, to).is_none() {
                break;
            }
        }
        to.truncate(whole);
    }
}

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// None when it panicked: a decoder may trip over a damaged file. Nothing is printed of it, since the words of
/// a panic may hold what is in the file.
fn quietly<T>(f: impl FnOnce() -> T) -> Option<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.get() {
                usual(info);
            }
        }));
    });
    QUIET.set(true);
    let answer = catch_unwind(AssertUnwindSafe(f)).ok();
    QUIET.set(false);
    answer
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn a_full_disk_stops_it() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/media/data/voice.ogg");
        let mut times = 0;
        let mut write = |_, _: &[f32]| {
            times += 1;
            match times {
                1 => Ok(()),
                _ => Err(io::ErrorKind::StorageFull.into()),
            }
        };
        let answer = read(Path::new(file), false, &mut write, &mut |_| true);
        assert_eq!(answer, Err(MediaError::Disk(io::ErrorKind::StorageFull)));
        assert_eq!(times, 2);
    }

    #[test]
    fn a_panic_of_a_decoder_is_not_printed() {
        let run = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "media::tests::panics",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&[run.stdout, run.stderr].concat()).into_owned();
        assert!(!printed.contains("secret"), "{printed}");
        assert!(printed.contains("in the open"), "{printed}");
    }

    #[test]
    #[ignore = "run by a_panic_of_a_decoder_is_not_printed"]
    fn panics() {
        assert_eq!(quietly(|| 7), Some(7));
        assert_eq!(quietly(|| -> u8 { panic!("secret") }), None);
        panic!("in the open");
    }

    #[test]
    fn a_hole_is_silence_and_the_rate_may_change() {
        let mut track = Vec::new();
        let mut write = |at, sound: &[f32]| {
            assert_eq!(at, length(track.len() as u64));
            track.extend_from_slice(sound);
            Ok(())
        };
        let mut out = Out::new(&mut write);
        out.push(8000, &[0.5; 8000]).unwrap();
        out.silence(2.5, || true).unwrap();
        out.push(48_000, &[0.5; 48_000]).unwrap();
        out.push(16_000, &[0.5; 16_000]).unwrap();
        assert_eq!(out.finish(), Ok(Duration::from_millis(5500)));
        let at = |second: f64| track[(second * f64::from(RATE)) as usize];
        assert!([0.5, 4.0, 5.0].iter().all(|t| (at(*t) - 0.5).abs() < 0.01));
        assert!([1.1, 2.0, 3.4].iter().all(|t| at(*t).abs() < 0.01));
    }
}
