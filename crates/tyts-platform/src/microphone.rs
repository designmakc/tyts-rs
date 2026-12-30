//! The microphone. The sound is kept in memory only, already as the models take it.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::{Access, Permission, access};

/// The rate the speech models take, Hz.
const RATE: usize = 16_000;
/// How long the first sound may take. A Bluetooth headset needs up to a second.
const PATIENCE: Duration = Duration::from_secs(5);
/// The pause before a device that changed is opened again.
const AGAIN: Duration = Duration::from_millis(50);
/// The level is measured over this part of a second: 50 ms.
const LEVEL_SPANS: usize = 20;
/// Speech is far quieter than the loudest sound there can be: this makes it fill the scale.
const LEVEL_GAIN: f32 = 4.0;

/// A recording from the system's default microphone: 16 kHz, one channel, 5 minutes are 19 MB.
/// Dropping it stops the recording.
///
/// When the default microphone changes on Windows, the recording ends with `MicEnd::Lost`: it
/// does not move to the new one.
pub struct Microphone {
    line: Arc<Line>,
    /// Gone, it tells the device's thread to close the device. No one waits for that: a device
    /// may hang.
    _open: Sender<()>,
}

/// Why the recording ended by itself. What was heard before stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicEnd {
    Limit,
    /// The microphone was unplugged, or it works in another way now.
    Lost,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicError {
    /// Also when the person was never asked: see `ask_for_microphone`.
    NotAllowed,
    NoDevice,
    /// The device is open, but gives no sound or only zeros: it is muted, for one. A microphone
    /// whose driver cuts all noise out may give zeros until the person speaks.
    Silent,
    /// What went wrong, in English, without the device's name: a person's name may be in it.
    System(String),
}

impl Microphone {
    /// Returns when the first sound has come, and keeps the sound from there on. It waits up to
    /// 5 seconds, so not on the main thread. Asks the person nothing.
    pub fn start(limit: Duration) -> Result<Microphone, MicError> {
        if access(Permission::Microphone) != Access::Allowed {
            return Err(MicError::NotAllowed);
        }
        let deadline = Instant::now() + PATIENCE;
        record(deadline, move || open(limit, deadline))
    }

    /// How loud the last 50 ms were, 0 to 1. 0 once the recording has ended.
    pub fn level(&self) -> f32 {
        self.line.ear().level
    }

    /// Why the recording has ended by itself; `None` while it goes on.
    pub fn ended(&self) -> Option<MicEnd> {
        self.line.ear().ended
    }

    /// Stops and gives everything heard, also after the recording ended by itself.
    pub fn finish(self) -> Vec<f32> {
        self.line.ear().finish()
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.line.ear().close();
    }
}

/// What the device's thread tells.
enum Told {
    /// The line of the device that is open now, if one is.
    Open(Option<Arc<Line>>),
    /// The first sound has come on that line.
    Heard,
    Failed(ErrorKind),
}

/// Starts a recording on what `open` gives: the device's stream and its line. The stream lives
/// and is closed on a thread of its own, as the system may hang there. Once `deadline` has
/// passed, this returns whatever the device does, and a device that opens later is closed.
fn record<S: 'static>(
    deadline: Instant,
    open: impl FnMut() -> Result<(S, Arc<Line>), ErrorKind> + Send + 'static,
) -> Result<Microphone, MicError> {
    let (tell, told) = channel();
    let (wanted, wants) = channel();
    thread::Builder::new()
        .name("tyts-microphone".into())
        .spawn(move || run(deadline, open, &tell, &wants))
        .map_err(|_| trouble(ErrorKind::ResourceExhausted))?;

    let mut device: Option<Arc<Line>> = None;
    // Told nothing more: the time is up, for the device's thread too.
    while let Ok(news) = told.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        match news {
            Told::Open(line) => device = line,
            Told::Heard => {
                if let Some(line) = device.take_if(|line| line.begin()) {
                    let _open = wanted;
                    return Ok(Microphone { line, _open });
                }
                break;
            }
            Told::Failed(kind) => return Err(trouble(kind)),
        }
    }
    Err(if let Some(line) = device {
        line.ear().close(); // here too: the device's thread may hang
        MicError::Silent
    } else {
        MicError::System("The device did not open in time.".into())
    })
}

/// Closes the ear when the device's thread leaves the line, before the stream is closed: that
/// may hang, and the device go on speaking.
struct Shut(Arc<Line>);

impl Drop for Shut {
    fn drop(&mut self) {
        self.0.ear().close();
    }
}

/// The device's thread. `wants` lasts as long as someone wants the device. A failure to tell
/// means that no one does: the stream is then closed by leaving.
fn run<S>(
    deadline: Instant,
    mut open: impl FnMut() -> Result<(S, Arc<Line>), ErrorKind>,
    tell: &Sender<Told>,
    wants: &Receiver<()>,
) {
    loop {
        let (stream, kind) = match open() {
            Ok((stream, line)) => {
                let shut = Shut(line);
                if tell.send(Told::Open(Some(Arc::clone(&shut.0)))).is_err() {
                    return;
                }
                match shut.0.wait(deadline) {
                    Ok(()) => {
                        if tell.send(Told::Heard).is_ok() {
                            let _ = wants.recv(); // until the recording is over
                        }
                        return;
                    }
                    Err(None) => return,
                    Err(Some(kind)) => (Some(stream), kind),
                }
            }
            Err(kind) => (None, kind),
        };
        // Told before the stream is closed: that may hang.
        // A Bluetooth headset changes its rate when its microphone is opened: only then again.
        if kind != ErrorKind::StreamInvalidated {
            let _ = tell.send(Told::Failed(kind)); // no one waits any more
            return;
        }
        if tell.send(Told::Open(None)).is_err() {
            return;
        }
        drop(stream);
        thread::sleep(AGAIN);
        if Instant::now() >= deadline {
            return;
        }
    }
}

/// The system's default microphone, already giving sound to the line.
fn open(limit: Duration, deadline: Instant) -> Result<(cpal::Stream, Arc<Line>), ErrorKind> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or(ErrorKind::DeviceNotAvailable)?;
    let config = device.default_input_config().map_err(|e| e.kind())?;
    let (channels, rate) = (config.channels().into(), config.sample_rate() as usize);
    let line = Arc::new(Line::new(Ear::new(channels, rate, limit)?, deadline));
    let stream = match config.sample_format() {
        SampleFormat::F32 => listen::<f32>(&device, config.into(), &line),
        SampleFormat::I16 => listen::<i16>(&device, config.into(), &line),
        SampleFormat::I32 => listen::<i32>(&device, config.into(), &line),
        _ => return Err(ErrorKind::UnsupportedConfig),
    }
    .map_err(|e| e.kind())?;
    if Instant::now() >= deadline {
        return Err(ErrorKind::Other); // no one waits any more: the microphone stays off
    }
    if let Err(e) = stream.play() {
        line.ear().close(); // before the stream is, which may hang
        return Err(e.kind());
    }
    Ok((stream, line))
}

fn trouble(kind: ErrorKind) -> MicError {
    match kind {
        ErrorKind::PermissionDenied => MicError::NotAllowed,
        ErrorKind::DeviceNotAvailable => MicError::NoDevice,
        // Only the kind: the message of the error may name the device.
        kind => MicError::System(kind.to_string()),
    }
}

fn listen<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    line: &Arc<Line>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let (hears, fails) = (Arc::clone(line), Arc::clone(line));
    device.build_input_stream(
        config,
        move |sound: &[T], _: &_| hears.tell(|ear| ear.hear(sound)),
        move |e: cpal::Error| fails.tell(|ear| ear.fail(e.kind())),
        None,
    )
}

/// The ear, between the system's sound thread and the one that records.
struct Line {
    ear: Mutex<Ear>,
    told: Condvar,
}

impl Line {
    /// The recording is to begin before `deadline`, or not at all.
    fn new(ear: Ear, deadline: Instant) -> Line {
        Line {
            ear: Mutex::new(Ear {
                begins_by: Some(deadline),
                ..ear
            }),
            told: Condvar::new(),
        }
    }

    fn ear(&self) -> MutexGuard<'_, Ear> {
        self.ear.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, what: impl FnOnce(&mut Ear)) {
        what(&mut self.ear());
        self.told.notify_all();
    }

    /// The recording begins: from now on its sound is kept however long it takes. Not when the
    /// time is up.
    fn begin(&self) -> bool {
        let mut ear = self.ear();
        let in_time = !ear.closed && ear.begins_by.is_none_or(|by| Instant::now() < by);
        if in_time {
            ear.begins_by = None;
        }
        in_time
    }

    /// Until the first sound. The error is why there will be none; `None` when the time is up.
    fn wait(&self, deadline: Instant) -> Result<(), Option<ErrorKind>> {
        let left = deadline.saturating_duration_since(Instant::now());
        let (ear, _) = self
            .told
            .wait_timeout_while(self.ear(), left, |ear| !ear.heard && ear.failed.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        if ear.heard { Ok(()) } else { Err(ear.failed) }
    }
}

/// Takes the device's sound in portions of any size and keeps it as 16 kHz mono.
struct Ear {
    channels: usize,
    rate: usize,
    /// `None` when the device gives 16 kHz itself.
    resampler: Option<Fft<f32>>,
    /// Mono sound of the device, less than the resampler takes at once.
    waiting: Vec<f32>,
    /// What the resampler gave last.
    resampled: Vec<f32>,
    /// The resampler's delay: so many more of its first samples are not sound.
    skip: usize,
    sound: Vec<f32>,
    /// Frames of the device taken, and how many may be.
    taken: usize,
    limit: usize,
    squares: f32,
    squared: usize,
    level: f32,
    /// The first sound has come. Zeros before it are not sound: a Bluetooth headset gives them
    /// while it wakes up.
    heard: bool,
    ended: Option<MicEnd>,
    /// Until the recording has begun: when it must have.
    begins_by: Option<Instant>,
    /// No one listens any more; the device may still speak until it is closed.
    closed: bool,
    failed: Option<ErrorKind>,
}

impl Ear {
    fn new(channels: usize, rate: usize, limit: Duration) -> Result<Ear, ErrorKind> {
        if channels == 0 || rate == 0 {
            return Err(ErrorKind::UnsupportedConfig);
        }
        let resampler = (rate != RATE)
            .then(|| Fft::new(rate, RATE, 1024, 1, FixedSync::Both))
            .transpose()
            .map_err(|_| ErrorKind::UnsupportedConfig)?;
        let (chunk, given, skip) = resampler.as_ref().map_or((0, 0, 0), |r| {
            (
                r.input_frames_max(),
                r.output_frames_max(),
                r.output_delay(),
            )
        });
        let frames = |rate: usize| (limit.as_secs_f64() * rate as f64).round() as usize;
        Ok(Ear {
            channels,
            rate,
            resampler,
            waiting: Vec::with_capacity(chunk),
            resampled: vec![0.0; given],
            skip,
            // All at once: the system's sound thread must not wait for memory. The system gives
            // it only as the sound comes.
            sound: Vec::with_capacity(frames(RATE) + 2 * given),
            taken: 0,
            limit: frames(rate),
            squares: 0.0,
            squared: 0,
            level: 0.0,
            heard: false,
            ended: None,
            begins_by: None,
            closed: false,
            failed: None,
        })
    }

    fn hear<T: Copy>(&mut self, sound: &[T])
    where
        f32: FromSample<T>,
    {
        if self.begins_by.is_some_and(|by| Instant::now() >= by) {
            self.close();
        }
        for frame in sound.chunks_exact(self.channels) {
            if self.closed || self.ended.is_some() {
                return;
            }
            let sum: f32 = frame.iter().map(|x| f32::from_sample_(*x)).sum();
            let x = sum / self.channels as f32;
            self.heard |= x != 0.0;
            if !self.heard {
                continue;
            }
            self.measure(x);
            self.keep(x);
            self.taken += 1;
            if self.taken >= self.limit {
                self.end(MicEnd::Limit);
            }
        }
    }

    fn fail(&mut self, kind: ErrorKind) {
        // A hitch, a wish for a faster thread and a new route: the sound goes on.
        if matches!(
            kind,
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
        ) {
            return;
        }
        self.failed.get_or_insert(kind);
        self.end(MicEnd::Lost);
    }

    fn end(&mut self, why: MicEnd) {
        self.ended.get_or_insert(why);
        self.level = 0.0;
    }

    fn measure(&mut self, x: f32) {
        self.squares += x * x;
        self.squared += 1;
        if self.squared >= self.rate / LEVEL_SPANS {
            let loud = (self.squares / self.squared as f32).sqrt();
            self.level = (loud * LEVEL_GAIN).min(1.0);
            (self.squares, self.squared) = (0.0, 0);
        }
    }

    fn keep(&mut self, x: f32) {
        let Some(resampler) = &mut self.resampler else {
            self.sound.push(x);
            return;
        };
        self.waiting.push(x);
        if self.waiting.len() < resampler.input_frames_next() {
            return;
        }
        let given = resample(resampler, &self.waiting, &mut self.resampled);
        self.waiting.clear();
        let Some(given) = given else {
            return self.fail(ErrorKind::Other);
        };
        let skipped = self.skip.min(given);
        self.skip -= skipped;
        self.sound.extend(&self.resampled[skipped..given]);
    }

    /// Everything heard. Nothing is left here and no more is taken.
    fn finish(&mut self) -> Vec<f32> {
        let whole = (self.taken as f64 * RATE as f64 / self.rate as f64).round() as usize;
        // The end of the sound is still in the resampler: silence pushes it out. Two chunks are
        // more than it holds.
        for _ in 0..2 * self.waiting.capacity() {
            if self.sound.len() >= whole {
                break;
            }
            self.keep(0.0);
        }
        self.sound.truncate(whole);
        let sound = std::mem::take(&mut self.sound);
        self.close();
        sound
    }

    /// Takes no more, and forgets what was heard.
    fn close(&mut self) {
        self.closed = true;
        self.sound = Vec::new();
    }
}

/// How many samples it gave. `None` is a mistake of ours in the sizes.
fn resample(resampler: &mut Fft<f32>, from: &[f32], to: &mut [f32]) -> Option<usize> {
    let from = InterleavedSlice::new(from, 1, from.len()).ok()?;
    let room = to.len();
    let mut to = InterleavedSlice::new_mut(to, 1, room).ok()?;
    let (_, given) = resampler.process_into_buffer(&from, &mut to, None).ok()?;
    Some(given)
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    /// It starts at its loudest: the first sample is not zero.
    fn sine(hz: f32, rate: usize, frames: usize, loud: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| loud * (TAU * hz * i as f32 / rate as f32).cos())
            .collect()
    }

    fn stereo(mono: &[f32]) -> Vec<f32> {
        mono.iter().flat_map(|x| [*x, *x]).collect()
    }

    fn ear(channels: usize, rate: usize, limit: Duration) -> Ear {
        Ear::new(channels, rate, limit).unwrap()
    }

    /// A line with no sound yet, for a recording that is to start by `deadline`.
    fn quiet(deadline: Instant) -> Arc<Line> {
        Arc::new(Line::new(ear(1, RATE, MINUTE), deadline))
    }

    /// The device speaks: nothing of it may be kept.
    fn keeps_nothing(line: &Line) {
        assert!(line.ear().closed);
        line.tell(|ear| ear.hear(&[0.5f32; 100]));
        assert_eq!(line.ear().sound.capacity(), 0);
    }

    fn heard(channels: usize, rate: usize, sound: &[f32], portion: usize) -> Vec<f32> {
        let mut ear = ear(channels, rate, MINUTE);
        for part in sound.chunks(portion * channels) {
            ear.hear(part);
        }
        ear.finish()
    }

    /// How much of `hz` there is in the sound: the amplitude of such a sine.
    fn amount(sound: &[f32], hz: f32) -> f32 {
        let (mut sin, mut cos) = (0.0, 0.0);
        for (i, x) in sound.iter().enumerate() {
            let at = TAU * hz * i as f32 / RATE as f32;
            sin += x * at.sin();
            cos += x * at.cos();
        }
        2.0 * (sin * sin + cos * cos).sqrt() / sound.len() as f32
    }

    #[test]
    fn any_device_becomes_16k_mono_of_the_same_length() {
        for rate in [8_000, 16_000, 24_000, 44_100, 48_000, 96_000] {
            for frames in [rate, rate * 7 / 3] {
                let sound = heard(2, rate, &stereo(&sine(440.0, rate, frames, 0.5)), 480);
                let expected = (frames as f64 * 16_000.0 / rate as f64).round() as usize;
                assert_eq!(sound.len(), expected, "{rate} Hz, {frames} frames");
            }
        }
    }

    #[test]
    fn a_tone_stays_the_same_tone_to_the_very_end() {
        for rate in [16_000, 44_100, 48_000] {
            let sound = heard(2, rate, &stereo(&sine(440.0, rate, rate, 0.5)), 480);
            assert!((amount(&sound, 440.0) - 0.5).abs() < 0.01, "{rate} Hz");
            assert!(amount(&sound, 880.0) < 0.01, "{rate} Hz");
            // In place too: neither shifted by the filter nor cut.
            let direct = sine(440.0, RATE, RATE, 0.5);
            let off = |from: usize, to: usize| {
                (from..to)
                    .map(|i| (sound[i] - direct[i]).abs())
                    .fold(0.0, f32::max)
            };
            assert!(
                off(100, RATE - 100) < 0.02,
                "{rate} Hz: {}",
                off(100, RATE - 100)
            );
        }
    }

    #[test]
    fn sound_above_what_16k_can_hold_does_not_turn_into_noise() {
        let sound = heard(1, 48_000, &sine(12_000.0, 48_000, 48_000, 0.5), 480);
        let middle = &sound[400..15_600];
        assert!(middle.iter().all(|x| x.abs() < 0.01));
    }

    #[test]
    fn the_size_of_the_portions_changes_nothing() {
        for rate in [16_000, 44_100, 48_000] {
            let sound = stereo(&sine(440.0, rate, rate + 77, 0.5));
            let one = heard(2, rate, &sound, 1);
            assert_eq!(one, heard(2, rate, &sound, 441), "{rate} Hz");
            assert_eq!(one, heard(2, rate, &sound, 4800), "{rate} Hz");
        }
    }

    #[test]
    fn the_channels_are_mixed_equally() {
        let mut ear = ear(2, RATE, MINUTE);
        ear.hear(&[0.5f32, 0.0, 0.0, 0.25]);
        assert_eq!(ear.finish(), [0.25, 0.125]);
    }

    #[test]
    fn whole_numbers_mean_the_same_as_fractions() {
        let as_f32 = [0.5f32, -0.25, 0.125];
        let hear = |feed: &dyn Fn(&mut Ear)| {
            let mut ear = ear(1, RATE, MINUTE);
            feed(&mut ear);
            ear.finish()
        };
        assert_eq!(hear(&|e| e.hear(&as_f32)), as_f32);
        assert_eq!(hear(&|e| e.hear(&[16384i16, -8192, 4096])), as_f32);
        let i32s = [1i32 << 30, -(1 << 29), 1 << 28];
        assert_eq!(hear(&|e| e.hear(&i32s)), as_f32);
    }

    #[test]
    fn the_limit_cuts_exactly_there() {
        for (rate, portion) in [(16_000, 480), (44_100, 441), (48_000, 4800)] {
            let mut ear = ear(1, rate, Duration::from_secs(2));
            let sound = sine(440.0, rate, 3 * rate, 0.5);
            let (before, after) = sound.split_at(2 * rate - 1);
            before.chunks(portion).for_each(|part| ear.hear(part));
            assert_eq!(ear.ended, None, "{rate} Hz");
            after.chunks(portion).for_each(|part| ear.hear(part));
            assert_eq!(ear.ended, Some(MicEnd::Limit), "{rate} Hz");
            assert_eq!(ear.finish().len(), 2 * RATE, "{rate} Hz");
        }
    }

    #[test]
    fn a_lost_microphone_leaves_what_was_heard() {
        let mut ear = ear(1, 48_000, MINUTE);
        let sound = sine(440.0, 48_000, 48_000, 0.5);
        ear.hear(&sound);
        ear.fail(ErrorKind::DeviceNotAvailable);
        assert_eq!(ear.ended, Some(MicEnd::Lost));
        assert_eq!(ear.level, 0.0);
        ear.hear(&sound);
        assert_eq!(ear.finish().len(), RATE);
    }

    #[test]
    fn the_first_reason_to_end_stays() {
        let mut lost = ear(1, RATE, Duration::from_millis(1));
        lost.hear(&[0.5f32]);
        lost.fail(ErrorKind::StreamInvalidated);
        lost.hear(&[0.5f32; 100]);
        assert_eq!(lost.ended, Some(MicEnd::Lost));

        let mut full = ear(1, RATE, Duration::from_millis(1));
        full.hear(&[0.5f32; 100]);
        full.fail(ErrorKind::DeviceNotAvailable);
        assert_eq!(full.ended, Some(MicEnd::Limit));
    }

    #[test]
    fn a_hitch_does_not_end_the_recording() {
        let mut ear = ear(1, RATE, MINUTE);
        ear.hear(&[0.5f32]);
        for kind in [
            ErrorKind::Xrun,
            ErrorKind::RealtimeDenied,
            ErrorKind::DeviceChanged,
        ] {
            ear.fail(kind);
        }
        ear.hear(&[0.25f32]);
        assert_eq!(ear.ended, None);
        assert_eq!(ear.finish(), [0.5, 0.25]);
    }

    #[test]
    fn the_level_follows_the_last_50_ms() {
        let mut ear = ear(1, 48_000, MINUTE);
        let mut level = |loud| {
            ear.hear(&sine(440.0, 48_000, 4800, loud));
            ear.level
        };
        let quiet = level(0.05);
        assert!((quiet - 0.05 * 0.5f32.sqrt() * 4.0).abs() < 0.01, "{quiet}");
        assert_eq!(level(1.0), 1.0);
        assert_eq!(level(0.0), 0.0);
    }

    #[test]
    fn nothing_heard_is_no_sound() {
        assert!(ear(2, 48_000, MINUTE).finish().is_empty());
        let mut zeros = ear(2, 48_000, MINUTE);
        zeros.hear(&[0.0f32; 9600]);
        assert!(!zeros.heard);
        assert!(zeros.finish().is_empty());
    }

    #[test]
    fn a_pause_inside_the_speech_is_kept() {
        let mut ear = ear(1, RATE, MINUTE);
        ear.hear(&[0.0f32, 0.0, 0.5, 0.0, 0.0]);
        ear.hear(&[0.0f32, 0.25]);
        assert_eq!(ear.finish(), [0.5, 0.0, 0.0, 0.0, 0.25]);
    }

    #[test]
    fn speech_after_zeros_starts_the_recording_at_once_and_from_its_first_sample() {
        let line = quiet(Instant::now() + MINUTE);
        let feeds = Arc::clone(&line);
        let driver = thread::spawn(move || {
            for _ in 0..10 {
                feeds.tell(|ear| ear.hear(&[0.0f32; 160]));
                thread::sleep(Duration::from_millis(10));
            }
            feeds.tell(|ear| ear.hear(&[0.0f32, 0.0, 0.5, 0.25]));
        });
        let began = Instant::now();
        assert_eq!(line.wait(began + PATIENCE), Ok(()));
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(90), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
        driver.join().unwrap();
        assert_eq!(line.ear().finish(), [0.5, 0.25]);
    }

    #[test]
    fn a_device_that_gives_zeros_or_nothing_is_silent() {
        let line = quiet(Instant::now() + MINUTE);
        let soon = || Instant::now() + Duration::from_millis(50);
        assert_eq!(line.wait(soon()), Err(None));
        line.tell(|ear| ear.hear(&[0.0f32; 1600]));
        assert_eq!(line.wait(soon()), Err(None));
    }

    #[test]
    fn a_device_lost_before_the_first_sound_does_not_make_wait() {
        let line = quiet(Instant::now() + MINUTE);
        line.tell(|ear| ear.fail(ErrorKind::StreamInvalidated));
        let began = Instant::now();
        let kind = Some(ErrorKind::StreamInvalidated);
        assert_eq!(line.wait(began + PATIENCE), Err(kind));
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    /// A device's stream that is not there. While `hangs` has its sender, closing it hangs.
    struct Fake {
        closed: Arc<AtomicBool>,
        hangs: Option<Receiver<()>>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            if let Some(hangs) = &self.hangs {
                let _ = hangs.recv();
            }
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    fn until(what: &AtomicBool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !what.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        what.load(Ordering::SeqCst)
    }

    fn speaking() -> Arc<Line> {
        let line = quiet(Instant::now() + MINUTE);
        line.tell(|ear| ear.hear(&[0.5f32, 0.25]));
        line
    }

    const SHORT: Duration = Duration::from_millis(200);
    /// Far from `SHORT`, and far from the time a hung device is given in these tests.
    const SOON: Duration = Duration::from_secs(1);

    #[test]
    fn an_opening_that_hangs_is_given_up_in_time_and_closed_when_it_comes() {
        let closed = Arc::new(AtomicBool::new(false));
        let (go, wait) = channel::<()>();
        let fake = Arc::clone(&closed);
        let began = Instant::now();
        let result = record(began + SHORT, move || {
            let _ = wait.recv();
            let closed = Arc::clone(&fake);
            // It speaks at once, but too late.
            Ok((
                Fake {
                    closed,
                    hangs: None,
                },
                speaking(),
            ))
        });
        assert!(matches!(result, Err(MicError::System(_))));
        assert!(began.elapsed() >= SHORT && began.elapsed() < SOON);
        assert!(!closed.load(Ordering::SeqCst));
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn an_open_device_without_sound_is_silent_in_time_and_closed() {
        let closed = Arc::new(AtomicBool::new(false));
        let fake = Arc::clone(&closed);
        let began = Instant::now();
        let result = record(began + SHORT, move || {
            let closed = Arc::clone(&fake);
            let line = quiet(Instant::now() + MINUTE);
            Ok((
                Fake {
                    closed,
                    hangs: None,
                },
                line,
            ))
        });
        assert!(matches!(result, Err(MicError::Silent)));
        assert!(began.elapsed() >= SHORT && began.elapsed() < SOON);
        assert!(until(&closed));
    }

    #[test]
    fn a_sound_after_the_time_is_up_is_no_success() {
        let result = record(Instant::now() + SHORT, move || {
            thread::sleep(SHORT * 2);
            Ok(((), speaking()))
        });
        assert!(matches!(result, Err(MicError::System(_))));
    }

    #[test]
    fn a_device_that_changes_its_rate_is_opened_again() {
        let mut opened = 0;
        let result = record(Instant::now() + PATIENCE, move || {
            opened += 1;
            match opened {
                1 => Err(ErrorKind::StreamInvalidated),
                2 => {
                    let line = quiet(Instant::now() + MINUTE);
                    line.tell(|ear| ear.fail(ErrorKind::StreamInvalidated));
                    Ok(((), line))
                }
                _ => Ok(((), speaking())),
            }
        });
        let Ok(microphone) = result else {
            panic!("not opened again");
        };
        assert_eq!(microphone.finish(), [0.5, 0.25]);
    }

    #[test]
    fn no_opening_starts_after_the_time_is_up() {
        let opened = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&opened);
        let deadline = Instant::now() + SHORT;
        let late = Arc::new(AtomicBool::new(false));
        let is_late = Arc::clone(&late);
        let result = record(deadline, move || {
            count.fetch_add(1, Ordering::SeqCst);
            is_late.fetch_or(Instant::now() >= deadline, Ordering::SeqCst);
            Err::<((), _), _>(ErrorKind::StreamInvalidated)
        });
        assert!(matches!(result, Err(MicError::System(_))));
        assert!(Instant::now() < deadline + SOON);
        thread::sleep(AGAIN * 3);
        assert!(opened.load(Ordering::SeqCst) >= 1);
        assert!(!late.load(Ordering::SeqCst));
    }

    #[test]
    fn a_failure_is_told_before_a_closing_that_hangs() {
        let closed = Arc::new(AtomicBool::new(false));
        let (go, wait) = channel();
        let (mut hangs, fake) = (Some(wait), Arc::clone(&closed));
        let began = Instant::now();
        let result = record(began + PATIENCE, move || {
            let line = quiet(Instant::now() + MINUTE);
            line.tell(|ear| ear.fail(ErrorKind::DeviceNotAvailable));
            let closed = Arc::clone(&fake);
            Ok((
                Fake {
                    closed,
                    hangs: hangs.take(),
                },
                line,
            ))
        });
        assert!(matches!(result, Err(MicError::NoDevice)));
        assert!(began.elapsed() < SOON);
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn a_device_that_opens_late_and_hangs_while_closing_is_not_listened_to() {
        let closed = Arc::new(AtomicBool::new(false));
        let (go, wait) = channel();
        let (mut hangs, fake) = (Some(wait), Arc::clone(&closed));
        let deadline = Instant::now() + SHORT;
        let line = quiet(deadline);
        let device = Arc::clone(&line);
        let result = record(deadline, move || {
            // It speaks in time, but the opening itself takes too long.
            device.tell(|ear| ear.hear(&[0.5f32, 0.25]));
            thread::sleep(SHORT * 2);
            let closed = Arc::clone(&fake);
            let hangs = hangs.take();
            Ok((Fake { closed, hangs }, Arc::clone(&device)))
        });
        assert!(matches!(result, Err(MicError::System(_))));
        let by = Instant::now() + SOON;
        while !line.ear().closed && Instant::now() < by {
            thread::sleep(Duration::from_millis(5));
        }
        keeps_nothing(&line);
        assert!(!closed.load(Ordering::SeqCst));
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn a_silent_device_that_hangs_while_closing_is_not_listened_to() {
        let closed = Arc::new(AtomicBool::new(false));
        let (go, wait) = channel();
        let (mut hangs, fake) = (Some(wait), Arc::clone(&closed));
        let deadline = Instant::now() + SHORT;
        let line = quiet(deadline);
        let device = Arc::clone(&line);
        let result = record(deadline, move || {
            let closed = Arc::clone(&fake);
            let hangs = hangs.take();
            Ok((Fake { closed, hangs }, Arc::clone(&device)))
        });
        assert!(matches!(result, Err(MicError::Silent)));
        keeps_nothing(&line);
        assert!(!closed.load(Ordering::SeqCst));
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn a_failed_device_that_hangs_while_closing_is_not_listened_to() {
        // The second one is to be opened again, which its closing does not let happen.
        for kind in [ErrorKind::DeviceNotAvailable, ErrorKind::StreamInvalidated] {
            let closed = Arc::new(AtomicBool::new(false));
            let (go, wait) = channel();
            let (mut hangs, fake) = (Some(wait), Arc::clone(&closed));
            let deadline = Instant::now() + SHORT;
            let line = quiet(deadline);
            let device = Arc::clone(&line);
            let result = record(deadline, move || {
                device.tell(|ear| ear.fail(kind));
                let closed = Arc::clone(&fake);
                let hangs = hangs.take();
                Ok((Fake { closed, hangs }, Arc::clone(&device)))
            });
            assert!(result.is_err());
            keeps_nothing(&line);
            assert!(!closed.load(Ordering::SeqCst));
            drop(go);
            assert!(until(&closed));
        }
    }

    #[test]
    fn a_device_that_speaks_while_its_opening_hangs_is_not_listened_to_after_the_time() {
        let deadline = Instant::now() + SHORT;
        let line = quiet(deadline);
        let (go, wait) = channel::<()>();
        let device = Arc::clone(&line);
        let result = record(deadline, move || {
            let _ = wait.recv();
            Ok(((), Arc::clone(&device)))
        });
        assert!(matches!(result, Err(MicError::System(_))));
        line.tell(|ear| ear.hear(&[0.5f32; 100]));
        keeps_nothing(&line);
        drop(go);
    }

    #[test]
    fn a_recording_that_has_started_goes_on_after_the_time_to_start() {
        let deadline = Instant::now() + SHORT;
        let line = quiet(deadline);
        line.tell(|ear| ear.hear(&[0.5f32]));
        let device = Arc::clone(&line);
        let Ok(microphone) = record(deadline, move || Ok(((), Arc::clone(&device)))) else {
            panic!("not opened");
        };
        thread::sleep(SHORT * 2);
        line.tell(|ear| ear.hear(&[0.25f32]));
        assert_eq!(microphone.finish(), [0.5, 0.25]);
    }

    /// A recording whose closing hangs until the sender is dropped.
    fn hanging() -> (Microphone, Arc<Line>, Sender<()>, Arc<AtomicBool>) {
        let closed = Arc::new(AtomicBool::new(false));
        let (go, wait) = channel();
        let (mut hangs, fake) = (Some(wait), Arc::clone(&closed));
        let line = speaking();
        let device = Arc::clone(&line);
        let result = record(Instant::now() + PATIENCE, move || {
            let closed = Arc::clone(&fake);
            Ok((
                Fake {
                    closed,
                    hangs: hangs.take(),
                },
                Arc::clone(&device),
            ))
        });
        let Ok(microphone) = result else {
            panic!("not opened");
        };
        (microphone, line, go, closed)
    }

    #[test]
    fn finish_gives_the_sound_while_the_device_hangs_and_takes_no_more() {
        let (microphone, line, go, closed) = hanging();
        let began = Instant::now();
        assert_eq!(microphone.finish(), [0.5, 0.25]);
        assert!(began.elapsed() < SOON);
        assert!(!closed.load(Ordering::SeqCst));
        // The hung device still speaks.
        line.tell(|ear| ear.hear(&[0.5f32; 100]));
        assert!(line.ear().sound.is_empty());
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn dropping_waits_for_no_device_and_keeps_no_sound() {
        let (microphone, line, go, closed) = hanging();
        let began = Instant::now();
        drop(microphone);
        assert!(began.elapsed() < SOON);
        line.tell(|ear| ear.hear(&[0.5f32; 100]));
        assert_eq!(line.ear().sound.capacity(), 0);
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn a_new_recording_starts_while_the_last_one_is_still_closing() {
        let (last, last_line, go, closed) = hanging();
        assert_eq!(last.finish(), [0.5, 0.25]);
        let began = Instant::now();
        let Ok(next) = record(began + PATIENCE, || Ok(((), speaking()))) else {
            panic!("not opened");
        };
        assert!(began.elapsed() < SOON);
        assert!(!closed.load(Ordering::SeqCst));
        // What the last device says does not get into the new recording.
        last_line.tell(|ear| ear.hear(&[1.0f32; 100]));
        assert_eq!(next.finish(), [0.5, 0.25]);
        drop(go);
        assert!(until(&closed));
    }

    #[test]
    fn an_error_names_no_device() {
        let told = cpal::Error::with_message(ErrorKind::BackendError, "Olena's AirPods");
        let MicError::System(text) = trouble(told.kind()) else {
            panic!("not a system's error");
        };
        assert!(!text.is_empty() && !text.contains("Olena"));
        assert_eq!(trouble(ErrorKind::DeviceNotAvailable), MicError::NoDevice);
        assert_eq!(trouble(ErrorKind::PermissionDenied), MicError::NotAllowed);
    }

    #[test]
    fn the_microphone_may_move_to_another_thread() {
        fn sends<T: Send>() {}
        sends::<Microphone>();
    }
}
