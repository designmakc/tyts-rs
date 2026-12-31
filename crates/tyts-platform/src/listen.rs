//! The sound of a call: the microphone, or all that the computer plays, as long as it is wanted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Data, DeviceId, ErrorKind, FromSample, InputCallbackInfo, SampleFormat};

use crate::microphone::trouble;
use crate::rate::{RATE, To16k};
use crate::{Access, MicError, Permission, access, sys};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Microphone,
    /// All that is played, Tyts' own sounds too.
    Computer,
}

/// Not `Debug`: it is what people said.
#[derive(Clone, PartialEq)]
pub enum Sound {
    /// 16 kHz, one channel. `at` is when the first sample sounded: what is missing between two
    /// portions was not heard, or no one took it.
    Heard { at: Instant, samples: Vec<f32> },
    /// The device is gone, and no other opened in 5 seconds. Nothing more comes.
    Lost,
}

/// Listens until it is dropped, and dropping waits for no one.
///
/// When the system's default device changes, it goes on with the new one.
pub struct Listener {
    closed: Arc<AtomicBool>,
    tell: Sender<Event>,
}

impl Listener {
    /// Returns when the device is open, or in 5 seconds: not for the main thread. The portions
    /// are up to a fifth of a second long. When `to` is full they are lost: the device waits for
    /// no one.
    ///
    /// Zeros are given as they are. A Mac gives them, and no error, when the person has not
    /// allowed the computer's sound to be recorded: it asks the first time. While nothing is
    /// played, both systems may give nothing at all.
    pub fn start(source: Source, to: SyncSender<Sound>) -> Result<Listener, MicError> {
        const PACE: Pace = Pace {
            look: Duration::from_secs(1),
            patience: Duration::from_secs(5),
            again: Duration::from_millis(100),
        };
        let host = cpal::default_host;
        match source {
            Source::Microphone => {
                if access(Permission::Microphone) != Access::Allowed {
                    return Err(MicError::NotAllowed);
                }
                let open = move |ears: &Ears| {
                    let device = host().default_input_device();
                    let device = device.ok_or(ErrorKind::DeviceNotAvailable)?;
                    let config = device.default_input_config().map_err(|e| e.kind())?;
                    hearing(&device, &config, ears)
                };
                let device = Device {
                    open,
                    default: move || host().default_input_device()?.id().ok(),
                    never_quiet: true,
                };
                listen(device, PACE, to)
            }
            Source::Computer => {
                let open = |ears: &Ears| {
                    let (device, config, tap) = sys::computer()?;
                    // The stream goes first, then what it listens to.
                    Ok((hearing(&device, &config, ears)?, tap))
                };
                let device = Device {
                    open,
                    default: move || host().default_output_device()?.id().ok(),
                    never_quiet: false,
                };
                listen(device, PACE, to)
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.tell.send(Event::Close); // it has ended already
    }
}

/// The device's stream, giving sound to `ears`.
fn hearing(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    ears: &Ears,
) -> Result<cpal::Stream, ErrorKind> {
    let format = config.sample_format();
    if !matches!(
        format,
        SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32
    ) {
        return Err(ErrorKind::UnsupportedConfig);
    }
    ears.takes(config.channels().into(), config.sample_rate() as usize)?;
    let (hears, fails) = (ears.clone(), ears.clone());
    let hear = move |sound: &Data, info: &InputCallbackInfo| {
        let stamp = Duration::from_nanos(info.timestamp().capture.as_nanos() as u64);
        let now = Instant::now();
        if let Some(sound) = sound.as_slice::<f32>() {
            hears.hear(sound, stamp, now);
        } else if let Some(sound) = sound.as_slice::<i16>() {
            hears.hear(sound, stamp, now);
        } else if let Some(sound) = sound.as_slice::<i32>() {
            hears.hear(sound, stamp, now);
        }
    };
    let stream = device
        .build_input_stream_raw(
            config.config(),
            format,
            hear,
            move |e: cpal::Error| fails.fail(e.kind()),
            None,
        )
        .map_err(|e| e.kind())?;
    stream.play().map_err(|e| e.kind())?;
    Ok(stream)
}

struct Pace {
    /// How often the default device is looked at.
    look: Duration,
    /// How long a device may take to open, all tries together.
    patience: Duration,
    /// The pause between the tries.
    again: Duration,
}

struct Device<O, D> {
    /// Gives what keeps the device open.
    open: O,
    /// Which device is the system's default one now. It may hang, as the opening may.
    default: D,
    /// It gives sound all the time, so when it does not, it hangs.
    never_quiet: bool,
}

/// The numbers are of the openings.
enum Event {
    /// With the default device just before it.
    Opened(u32, Option<DeviceId>),
    Failed(u32, ErrorKind),
    /// The default device, asked while that opening was the last.
    Default(u32, Option<DeviceId>),
    /// The listener is dropped.
    Close,
}

fn listen<S, O, D>(
    device: Device<O, D>,
    pace: Pace,
    to: SyncSender<Sound>,
) -> Result<Listener, MicError>
where
    S: 'static,
    O: Fn(&Ears) -> Result<S, ErrorKind> + Send + Sync + 'static,
    D: Fn() -> Option<DeviceId> + Send + Sync + 'static,
{
    let (tell, events) = channel();
    let device = Arc::new(device);
    let (ask, asked) = channel();
    let (asks, answer) = (Arc::clone(&device), tell.clone());
    // It has nothing of the sound: when the system hangs, only this thread stays with it.
    thread::Builder::new()
        .name("tyts-default".into())
        .spawn(move || {
            for number in asked {
                let _ = answer.send(Event::Default(number, (asks.default)())); // no one listens
            }
        })
        .map_err(|_| trouble(ErrorKind::ResourceExhausted))?;
    let closed = Arc::new(AtomicBool::new(false));
    let mut keeper = Keeper {
        device,
        ask,
        asked: None,
        pace,
        to,
        closed: Arc::clone(&closed),
        tell: tell.clone(),
        events,
        number: 0,
    };
    let listener = Listener { closed, tell };
    let (started, starts) = channel();
    thread::Builder::new()
        .name("tyts-listen".into())
        .spawn(move || match keeper.opened(true) {
            Ok(open) => {
                let _ = started.send(Ok(())); // then its listener is dropped, and `Close` came
                keeper.keep(open);
            }
            Err(why) => {
                let _ = started.send(Err(why));
            }
        })
        .map_err(|_| trouble(ErrorKind::ResourceExhausted))?;
    let late = || Err(Some(too_late()));
    match starts.recv().unwrap_or_else(|_| late()) {
        Ok(()) => Ok(listener),
        Err(why) => Err(why.unwrap_or_else(too_late)),
    }
}

fn too_late() -> MicError {
    MicError::System("The device did not open in time.".into())
}

/// Keeps a device open for the listener, on a thread of its own.
struct Keeper<O, D> {
    device: Arc<Device<O, D>>,
    /// Asks for the default device.
    ask: Sender<u32>,
    /// Since when there is no answer. Nothing more is asked until it comes.
    asked: Option<Instant>,
    pace: Pace,
    to: SyncSender<Sound>,
    closed: Arc<AtomicBool>,
    tell: Sender<Event>,
    events: Receiver<Event>,
    number: u32,
}

/// A device that is open. Dropped, it is no longer listened to, and closed when it will.
struct Open {
    ears: Ears,
    /// Gone, it tells the device's thread to close the device.
    _wanted: Sender<()>,
    /// The default device when it was opened.
    id: Option<DeviceId>,
    since: Instant,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.ears.close();
    }
}

impl<S, O, D> Keeper<O, D>
where
    S: 'static,
    O: Fn(&Ears) -> Result<S, ErrorKind> + Send + Sync + 'static,
    D: Fn() -> Option<DeviceId> + Send + Sync + 'static,
{
    /// Opens the default device, in as many tries as there is time for. At the start only a
    /// device that changed meanwhile is tried again. The error is `None` when it was dropped.
    fn opened(&mut self, at_start: bool) -> Result<Open, Option<MicError>> {
        let by = Instant::now() + self.pace.patience;
        loop {
            let mut open = self.begin().map_err(|kind| Some(trouble(kind)))?;
            let kind = loop {
                let left = by.saturating_duration_since(Instant::now());
                match self.events.recv_timeout(left) {
                    Ok(Event::Opened(number, id)) if number == self.number => {
                        open.id = id;
                        return Ok(open);
                    }
                    Ok(Event::Failed(number, kind)) if number == self.number => break kind,
                    Ok(Event::Default(..)) => self.asked = None, // of a device that is closed
                    Ok(Event::Close) => return Err(None),
                    Ok(_) => {} // of a device that is closed
                    Err(_) => return Err(Some(too_late())),
                }
            };
            drop(open);
            let changed = kind == ErrorKind::StreamInvalidated;
            if (at_start && !changed) || Instant::now() + self.pace.again >= by {
                return Err(Some(trouble(kind)));
            }
            thread::sleep(self.pace.again);
        }
    }

    /// Has the device opened on a thread of its own, where it is also closed: the system may hang
    /// at both.
    fn begin(&mut self) -> Result<Open, ErrorKind> {
        self.number += 1;
        let (wanted, wants) = channel::<()>();
        let ears = Ears {
            line: Arc::new(Mutex::new(Line {
                pipe: None,
                to: Some(self.to.clone()),
            })),
            closed: Arc::clone(&self.closed),
            tell: self.tell.clone(),
            number: self.number,
        };
        let (device, line) = (Arc::clone(&self.device), ears.clone());
        thread::Builder::new()
            .name("tyts-sound".into())
            .spawn(move || {
                // Asked before: a change meanwhile is seen at the next look.
                let id = (device.default)();
                if line.line().to.is_none() {
                    return; // given up meanwhile
                }
                match (device.open)(&line) {
                    Ok(_stream) => {
                        let _ = line.tell.send(Event::Opened(line.number, id)); // no one waits
                        let _ = wants.recv(); // until it is not wanted
                    }
                    Err(kind) => line.fail(kind),
                }
            })
            .map_err(|_| ErrorKind::ResourceExhausted)?;
        Ok(Open {
            ears,
            _wanted: wanted,
            id: None, // it comes with `Opened`
            since: Instant::now(),
        })
    }

    fn keep(&mut self, mut open: Open) {
        loop {
            let works = match self.events.recv_timeout(self.pace.look) {
                Ok(Event::Close) => return,
                Ok(Event::Failed(number, _)) => number != self.number,
                Ok(Event::Opened(..)) => true,
                Ok(Event::Default(number, id)) => {
                    self.asked = None;
                    number != self.number || id == open.id
                }
                Err(_) => {
                    let now = Instant::now();
                    let last = open.ears.idle(now).unwrap_or(open.since);
                    let long = |since| now.saturating_duration_since(since) >= self.pace.patience;
                    // The system hangs, and would at an opening too. But sound that still comes
                    // is not to be cut off.
                    match self.asked {
                        Some(since) if long(since) && long(last) => {
                            drop(open);
                            return self.lost();
                        }
                        Some(_) => true,
                        None => {
                            if self.ask.send(self.number).is_ok() {
                                self.asked = Some(now);
                            }
                            !(self.device.never_quiet && long(last))
                        }
                    }
                }
            };
            if works {
                continue;
            }
            drop(open);
            open = match self.opened(false) {
                Ok(open) => open,
                Err(None) => return,
                Err(Some(_)) => return self.lost(),
            };
        }
    }

    /// This is told however long the channel is full.
    fn lost(&self) {
        while !self.closed.load(Ordering::SeqCst)
            && matches!(self.to.try_send(Sound::Lost), Err(TrySendError::Full(_)))
        {
            thread::sleep(self.pace.again);
        }
    }
}

/// What the device speaks into.
#[derive(Clone)]
struct Ears {
    line: Arc<Mutex<Line>>,
    /// The listener is dropped.
    closed: Arc<AtomicBool>,
    tell: Sender<Event>,
    number: u32,
}

/// Empty once another device is listened to, or none: a device that hangs must not keep the
/// channel open.
struct Line {
    pipe: Option<Pipe>,
    /// Until there is a pipe.
    to: Option<SyncSender<Sound>>,
}

impl Ears {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The device is to speak in this way.
    fn takes(&self, channels: usize, rate: usize) -> Result<(), ErrorKind> {
        let mut line = self.line();
        // Without it no one waits any more: the device stays off.
        let to = line.to.take().ok_or(ErrorKind::Other)?;
        let pipe = Pipe::new(channels, rate, to);
        line.pipe = Some(pipe.ok_or(ErrorKind::UnsupportedConfig)?);
        Ok(())
    }

    fn hear<T: Copy>(&self, sound: &[T], stamp: Duration, now: Instant)
    where
        f32: FromSample<T>,
    {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        if let Some(pipe) = &mut self.line().pipe {
            pipe.hear(sound, stamp, now);
        }
    }

    fn fail(&self, kind: ErrorKind) {
        // A hitch, a wish for a faster thread and a new route: the sound goes on.
        if !matches!(
            kind,
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
        ) {
            let _ = self.tell.send(Event::Failed(self.number, kind)); // no one listens any more
        }
    }

    /// When the device last spoke.
    fn idle(&self, now: Instant) -> Option<Instant> {
        self.line().pipe.as_mut()?.idle(now)
    }

    /// Gives what it still has, and takes no more.
    fn close(&self) {
        let mut line = self.line();
        line.to = None;
        if let Some(mut pipe) = line.pipe.take()
            && !self.closed.load(Ordering::SeqCst)
        {
            pipe.end();
        }
    }
}

/// So many samples go at once: a tenth of a second.
const PORTION: usize = RATE / 10;
/// A device that has said nothing for so long is quiet: what it said last is not to wait.
const QUIET: Duration = Duration::from_millis(500);

/// Makes portions of what a device says.
struct Pipe {
    channels: usize,
    rate: usize,
    to_16k: To16k,
    clock: Clock,
    /// Ready, less than a portion.
    sound: Vec<f32>,
    /// Since the last break: frames of the device taken, and samples given.
    taken: usize,
    given: usize,
    last: Option<Instant>,
    to: SyncSender<Sound>,
}

impl Pipe {
    /// `None` for a device that cannot be.
    fn new(channels: usize, rate: usize, to: SyncSender<Sound>) -> Option<Pipe> {
        if channels == 0 || rate == 0 {
            return None;
        }
        Some(Pipe {
            channels,
            rate,
            to_16k: To16k::new(rate)?,
            clock: Clock::new(rate, Instant::now()),
            sound: Vec::new(),
            taken: 0,
            given: 0,
            last: None,
            to,
        })
    }

    /// `stamp` is when the first of the sound was, by the device; `now` is when it came.
    fn hear<T: Copy>(&mut self, sound: &[T], stamp: Duration, now: Instant)
    where
        f32: FromSample<T>,
    {
        let frames = sound.len() / self.channels;
        if frames == 0 {
            return;
        }
        self.last = Some(now);
        let time = self.clock.time(frames, stamp, now);
        if self.clock.is_off(time) {
            self.end();
        }
        self.clock.follow(time);
        for frame in sound.chunks_exact(self.channels) {
            let sum: f32 = frame.iter().map(|x| f32::from_sample_(*x)).sum();
            if self.sound.capacity() < PORTION {
                self.sound = Vec::with_capacity(PORTION + self.to_16k.most_given());
            }
            // A mistake in the sizes loses a part of the sound, and the clock goes on.
            let _ = self
                .to_16k
                .push(sum / self.channels as f32, &mut self.sound);
            if self.sound.len() >= PORTION {
                self.give();
            }
        }
        self.taken += frames;
        self.clock.heard(frames);
    }

    fn give(&mut self) {
        let samples = std::mem::take(&mut self.sound);
        let at = self.clock.at(self.given as f64);
        self.given += samples.len();
        let _ = self.to.try_send(Sound::Heard { at, samples }); // lost, as `Listener::start` says
    }

    /// Gives all there is. What comes next is not a continuation.
    fn end(&mut self) {
        let whole = (self.taken as f64 * RATE as f64 / self.rate as f64).round() as usize;
        let left = whole.saturating_sub(self.given);
        self.to_16k.finish(left, &mut self.sound);
        if !self.sound.is_empty() {
            self.give();
        }
        if let Some(fresh) = To16k::new(self.rate) {
            self.to_16k = fresh;
        }
        (self.taken, self.given) = (0, 0);
        self.clock.forget();
    }

    /// When it last spoke. What is left of it goes, once it is quiet.
    fn idle(&mut self, now: Instant) -> Option<Instant> {
        let last = self.last?;
        if self.taken > 0 && now.saturating_duration_since(last) >= QUIET {
            self.end();
        }
        Some(last)
    }
}

/// Tells when each sample sounded. It counts the samples, and follows the system's clock slowly,
/// as a device's own is never quite the same. All in seconds from `origin`.
struct Clock {
    rate: f64,
    origin: Instant,
    /// How far the stamps of the device are from our time.
    base: Option<f64>,
    /// When the first frame since the last break sounded.
    start: Option<f64>,
    frames: u64,
}

/// A difference this large is a break in the sound, not a clock that runs away.
const BREAK: f64 = 0.2;
/// This part of the difference is made up for with each portion.
const FOLLOW: f64 = 0.02;
/// A stamp this old is none.
const STALE: f64 = 5.0;

impl Clock {
    fn new(rate: usize, origin: Instant) -> Clock {
        Clock {
            rate: rate as f64,
            origin,
            base: None,
            start: None,
            frames: 0,
        }
    }

    /// When the first of `frames` sounded.
    fn time(&mut self, frames: usize, stamp: Duration, now: Instant) -> f64 {
        // It has not come before it sounded, so the least delay seen is the nearest to the truth.
        let latest =
            now.saturating_duration_since(self.origin).as_secs_f64() - frames as f64 / self.rate;
        let stamp = stamp.as_secs_f64();
        let base = *self.base.get_or_insert(latest - stamp);
        if stamp + base > latest {
            self.base = Some(latest - stamp);
        }
        let time = stamp + base.min(latest - stamp);
        if latest - time > STALE { latest } else { time }
    }

    fn expected(&self) -> Option<f64> {
        Some(self.start? + self.frames as f64 / self.rate)
    }

    fn is_off(&self, time: f64) -> bool {
        self.expected().is_some_and(|e| (time - e).abs() > BREAK)
    }

    fn follow(&mut self, time: f64) {
        self.start = Some(match (self.start, self.expected()) {
            (Some(start), Some(expected)) => start + (time - expected) * FOLLOW,
            _ => time,
        });
    }

    fn heard(&mut self, frames: usize) {
        self.frames += frames as u64;
    }

    fn forget(&mut self) {
        (self.start, self.frames) = (None, 0);
    }

    /// When sample `i` of 16 kHz since the last break sounded.
    fn at(&self, i: f64) -> Instant {
        let time = self.start.unwrap_or(0.0) + i / RATE as f64;
        self.origin + Duration::from_secs_f64(time.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::sync::Condvar;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};

    use super::*;

    const PACE: Pace = Pace {
        look: Duration::from_millis(20),
        patience: Duration::from_millis(400),
        again: Duration::from_millis(5),
    };

    fn seconds(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    /// The time between two moments, in seconds, whichever is first.
    fn apart(a: Instant, b: Instant) -> f64 {
        a.saturating_duration_since(b).as_secs_f64() + b.saturating_duration_since(a).as_secs_f64()
    }

    fn portions(from: &Receiver<Sound>) -> Vec<(Instant, Vec<f32>)> {
        from.try_iter()
            .map(|sound| match sound {
                Sound::Heard { at, samples } => (at, samples),
                Sound::Lost => panic!("lost"),
            })
            .collect()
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
    fn any_device_becomes_16k_mono_in_portions_without_gaps() {
        for rate in [44_100, 48_000, 16_000] {
            for channels in [1, 2, 6] {
                let (to, from) = sync_channel(100);
                let mut pipe = Pipe::new(channels, rate, to).unwrap();
                let begin = Instant::now();
                let mut done = 0;
                while done < 2 * rate {
                    let part: Vec<f32> = (done..done + 441)
                        .map(|i| 0.5 * (TAU * 440.0 * i as f32 / rate as f32).sin())
                        .flat_map(|x| vec![x; channels])
                        .collect();
                    let stamp = seconds(done as f64 / rate as f64);
                    done += 441;
                    let now = begin + seconds(done as f64 / rate as f64);
                    pipe.hear(&part, stamp, now);
                }
                pipe.end();
                let heard = portions(&from);
                let mut next = begin;
                for (at, samples) in &heard {
                    assert!(apart(*at, next) < 0.001, "{rate} Hz, {channels} channels");
                    assert!(samples.len() <= RATE / 5);
                    next = *at + seconds(samples.len() as f64 / RATE as f64);
                }
                let sound: Vec<f32> = heard.into_iter().flat_map(|(_, s)| s).collect();
                let whole = done as f64 * RATE as f64 / rate as f64;
                assert!((sound.len() as f64 - whole).abs() <= 1.0);
                let middle = &sound[RATE / 2..RATE * 3 / 2];
                let loud = amount(middle, 440.0);
                assert!((loud - 0.5).abs() < 0.02, "{rate} Hz: {loud}");
            }
        }
    }

    /// Feeds the clock an hour of a device whose own clock is off by `off`, and gives how far
    /// from the truth it ever was.
    fn worst_in_an_hour(off: f64) -> f64 {
        const RATE: f64 = 48_000.0;
        let begin = Instant::now();
        let mut clock = Clock::new(48_000, begin);
        let mut worst: f64 = 0.0;
        for i in 0..360_000 {
            let stamp = f64::from(i) * 480.0 / (RATE * (1.0 + off));
            let shake = f64::from(i % 7) * 0.0002;
            let now = begin + seconds(stamp + 0.012 + shake);
            let time = clock.time(480, seconds(stamp + shake), now);
            assert!(
                !clock.is_off(time),
                "a break where there is none, at {stamp}"
            );
            clock.follow(time);
            let first = f64::from(i) * 160.0;
            worst = worst.max(apart(clock.at(first), begin + seconds(stamp + 0.002)));
            clock.heard(480);
        }
        worst
    }

    #[test]
    fn the_time_does_not_run_away_in_an_hour() {
        for off in [0.0, 0.0001, -0.0001] {
            let worst = worst_in_an_hour(off);
            assert!(worst < 0.01, "{off}: {worst} s");
        }
    }

    const TENTH: [f32; 1600] = [0.25; 1600];

    /// A tenth of a second that began at `at` and came at `now`, both from `begin`.
    fn tenth(pipe: &mut Pipe, begin: Instant, at: f64, now: f64) {
        pipe.hear(&TENTH, seconds(1000.0 + at), begin + seconds(now));
    }

    #[test]
    fn sound_after_a_silence_is_told_at_its_own_time() {
        let (to, from) = sync_channel(100);
        let mut pipe = Pipe::new(1, 16_000, to).unwrap();
        let begin = Instant::now();
        for i in 0..10 {
            tenth(
                &mut pipe,
                begin,
                f64::from(i) / 10.0,
                f64::from(i + 1) / 10.0,
            );
        }
        // Windows gives nothing for 10 minutes.
        tenth(&mut pipe, begin, 600.0, 600.1);
        let heard = portions(&from);
        assert_eq!(heard.iter().map(|(_, s)| s.len()).sum::<usize>(), 11 * 1600);
        let (last, _) = heard.last().unwrap();
        assert!(apart(*last, begin + seconds(600.0)) < 0.001);
    }

    #[test]
    fn the_end_before_a_silence_does_not_wait_for_the_next_sound() {
        let (to, from) = sync_channel(100);
        let mut pipe = Pipe::new(1, 48_000, to).unwrap();
        let begin = Instant::now();
        pipe.hear(&[0.25f32; 5000], seconds(5.0), begin + seconds(0.105));
        pipe.idle(begin + seconds(0.2));
        let early: usize = portions(&from).iter().map(|(_, s)| s.len()).sum();
        assert!(early < 1667);
        pipe.idle(begin + seconds(2.0));
        let late: usize = portions(&from).iter().map(|(_, s)| s.len()).sum();
        assert_eq!(early + late, 1667);
        pipe.idle(begin + seconds(3.0));
        assert_eq!(portions(&from).len(), 0);
    }

    #[test]
    fn a_portion_that_comes_late_moves_nothing() {
        let (to, from) = sync_channel(100);
        let mut pipe = Pipe::new(1, 16_000, to).unwrap();
        let begin = Instant::now();
        for i in 0..10 {
            let late = if i == 4 { 0.9 } else { 0.0 };
            let at = f64::from(i) / 10.0;
            tenth(&mut pipe, begin, at, at + 0.1 + late);
        }
        for (i, (at, samples)) in portions(&from).iter().enumerate() {
            assert_eq!(samples.len(), 1600);
            assert!(apart(*at, begin + seconds(i as f64 / 10.0)) < 0.001);
        }
    }

    #[test]
    fn a_device_without_a_time_of_its_own_is_heard_by_ours() {
        let (to, from) = sync_channel(100);
        let mut pipe = Pipe::new(1, 16_000, to).unwrap();
        let begin = Instant::now();
        for i in 0..20 {
            // Now and then there is no stamp.
            let at = f64::from(i) / 10.0;
            let stamp = if i % 3 == 0 { 0.0 } else { 1000.0 + at };
            pipe.hear(&TENTH, seconds(stamp), begin + seconds(at + 0.1));
        }
        for (i, (at, _)) in portions(&from).iter().enumerate() {
            assert!(apart(*at, begin + seconds(i as f64 / 10.0)) < 0.001, "{i}");
        }
    }

    #[test]
    fn who_does_not_take_the_sound_holds_nothing_and_sees_what_is_missing() {
        let (to, from) = sync_channel(2);
        let mut pipe = Pipe::new(1, 16_000, to).unwrap();
        let begin = Instant::now();
        let at = |i: i32| f64::from(i) / 10.0;
        for i in 0..10 {
            tenth(&mut pipe, begin, at(i), at(i + 1));
        }
        assert_eq!(portions(&from).len(), 2);
        tenth(&mut pipe, begin, at(10), at(11));
        let heard = portions(&from);
        assert_eq!(heard.len(), 1);
        assert!(apart(heard[0].0, begin + seconds(1.0)) < 0.001);
    }

    /// What hangs while it is shut.
    #[derive(Default)]
    struct Gate {
        shut: Mutex<bool>,
        /// Only who asks from time to time hangs, and not who opens.
        opening_is_free: AtomicBool,
        moved: Condvar,
        /// How many hang now, and how many ever came.
        inside: AtomicUsize,
        came: AtomicUsize,
    }

    impl Gate {
        fn pass(&self) {
            if self.opening_is_free.load(Ordering::SeqCst)
                && thread::current().name() == Some("tyts-sound")
            {
                return;
            }
            self.came.fetch_add(1, Ordering::SeqCst);
            let shut = self.shut.lock().unwrap();
            if *shut {
                self.inside.fetch_add(1, Ordering::SeqCst);
                drop(self.moved.wait_while(shut, |shut| *shut).unwrap());
                self.inside.fetch_sub(1, Ordering::SeqCst);
            }
        }

        fn shut(&self, shut: bool) {
            *self.shut.lock().unwrap() = shut;
            self.moved.notify_all();
        }

        /// Shuts it and waits until someone hangs in it.
        fn catch(&self) {
            self.shut(true);
            let by = Instant::now() + LONG;
            while self.inside.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < by, "no one asks");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// A device under the test's hand.
    #[derive(Clone)]
    struct Fake {
        /// Passed by whoever asks for the default device.
        gate: Arc<Gate>,
        /// Which device is the default one.
        id: Arc<AtomicUsize>,
        opened: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
        ears: Arc<Mutex<Vec<Ears>>>,
        opens: Arc<dyn Fn(usize) -> Result<(), ErrorKind> + Send + Sync>,
        closes: Arc<dyn Fn() + Send + Sync>,
    }

    struct Stream(Fake);

    impl Drop for Stream {
        fn drop(&mut self) {
            (self.0.closes)();
            self.0.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Fake {
        /// `opens` gets how many times it was opened before.
        fn new(opens: impl Fn(usize) -> Result<(), ErrorKind> + Send + Sync + 'static) -> Fake {
            Fake {
                gate: Arc::default(),
                id: Arc::default(),
                opened: Arc::default(),
                closed: Arc::default(),
                ears: Arc::default(),
                opens: Arc::new(opens),
                closes: Arc::new(|| {}),
            }
        }

        fn listen(&self, to: SyncSender<Sound>) -> Result<Listener, MicError> {
            self.listen_to(false, to)
        }

        fn listen_to(
            &self,
            never_quiet: bool,
            to: SyncSender<Sound>,
        ) -> Result<Listener, MicError> {
            let (fake, id, gate) = (self.clone(), Arc::clone(&self.id), Arc::clone(&self.gate));
            let device = Device {
                open: move |ears: &Ears| {
                    (fake.opens)(fake.opened.fetch_add(1, Ordering::SeqCst))?;
                    ears.takes(1, 16_000)?;
                    fake.ears.lock().unwrap().push(ears.clone());
                    Ok(Stream(fake.clone()))
                },
                default: move || {
                    let now = id.load(Ordering::SeqCst).to_string();
                    gate.pass();
                    Some(DeviceId::new(cpal::default_host().id(), now))
                },
                never_quiet,
            };
            listen(device, PACE, to)
        }

        /// The device opened as number `i` speaks.
        fn speaks(&self, i: usize) {
            let ears = self.ears.lock().unwrap()[i].clone();
            ears.hear(&TENTH, seconds(0.0), Instant::now());
        }

        fn fails(&self, i: usize, kind: ErrorKind) {
            self.ears.lock().unwrap()[i].fail(kind);
        }

        fn has(&self, opened: usize, closed: usize) {
            let by = Instant::now() + Duration::from_secs(5);
            let now = || {
                let ears = self.ears.lock().unwrap().len();
                (ears, self.closed.load(Ordering::SeqCst))
            };
            while now() != (opened, closed) {
                assert!(Instant::now() < by, "{:?}, not {opened}, {closed}", now());
                thread::sleep(Duration::from_millis(2));
            }
        }
    }

    const LONG: Duration = Duration::from_secs(5);

    fn is_lost(from: &Receiver<Sound>) -> bool {
        matches!(from.recv_timeout(LONG), Ok(Sound::Lost))
    }

    #[test]
    fn another_default_device_is_opened_and_goes_on() {
        let (to, from) = sync_channel(100);
        let fake = Fake::new(|_| Ok(()));
        let listener = fake.listen(to).unwrap();
        fake.speaks(0);
        fake.id.store(1, Ordering::SeqCst);
        fake.has(2, 1);
        fake.speaks(0); // the old one is no longer listened to
        fake.speaks(1);
        assert_eq!(portions(&from).len(), 2);
        // It stays with that one.
        thread::sleep(4 * PACE.look);
        fake.has(2, 1);
        drop(listener);
        fake.has(2, 2);
    }

    #[test]
    fn a_device_that_failed_is_opened_again_and_a_hitch_is_nothing() {
        let (to, from) = sync_channel(100);
        // The new one is not ready at once.
        let fake = Fake::new(|before| match before {
            1..4 => Err(ErrorKind::DeviceNotAvailable),
            _ => Ok(()),
        });
        let _listener = fake.listen(to).unwrap();
        for hitch in [
            ErrorKind::Xrun,
            ErrorKind::RealtimeDenied,
            ErrorKind::DeviceChanged,
        ] {
            fake.fails(0, hitch);
        }
        thread::sleep(2 * PACE.look);
        fake.has(1, 0);
        fake.fails(0, ErrorKind::StreamInvalidated);
        fake.has(2, 1);
        fake.fails(0, ErrorKind::DeviceNotAvailable); // late news of the old one
        fake.speaks(1);
        thread::sleep(2 * PACE.look);
        fake.has(2, 1);
        assert_eq!(portions(&from).len(), 1);
    }

    #[test]
    fn with_no_device_in_time_it_is_lost_even_when_no_one_takes_the_sound() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|before| match before {
            0 => Ok(()),
            _ => Err(ErrorKind::DeviceNotAvailable),
        });
        let _listener = fake.listen(to).unwrap();
        fake.speaks(0);
        let began = Instant::now();
        fake.fails(0, ErrorKind::DeviceNotAvailable);
        thread::sleep(PACE.patience + 4 * PACE.look);
        assert_eq!(portions(&from).len(), 1);
        assert!(is_lost(&from));
        assert!(began.elapsed() >= PACE.patience);
        assert!(from.recv_timeout(LONG) == Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_new_device_that_hangs_while_opening_is_lost_and_closed_when_it_comes() {
        let (to, from) = sync_channel(1);
        let (go, goes) = channel::<()>();
        let goes = Mutex::new(goes);
        let fake = Fake::new(move |before| {
            if before > 0 {
                let _ = goes.lock().unwrap().recv();
            }
            Ok(())
        });
        let _listener = fake.listen(to).unwrap();
        fake.fails(0, ErrorKind::StreamInvalidated);
        assert!(is_lost(&from));
        drop(go);
        let by = Instant::now() + LONG;
        while fake.closed.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < by);
        }
    }

    #[test]
    fn a_microphone_that_falls_silent_is_opened_again_and_the_computer_is_not() {
        let (to, _from) = sync_channel(100);
        let microphone = Fake::new(|_| Ok(()));
        let computer = Fake::new(|_| Ok(()));
        let _one = microphone.listen_to(true, to.clone()).unwrap();
        let _two = computer.listen_to(false, to).unwrap();
        let by = Instant::now() + LONG;
        while microphone.closed.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < by);
            thread::sleep(PACE.look);
        }
        computer.has(1, 0);
    }

    #[test]
    fn what_does_not_open_is_told_at_the_start() {
        for (kind, told) in [
            (ErrorKind::DeviceNotAvailable, MicError::NoDevice),
            (ErrorKind::PermissionDenied, MicError::NotAllowed),
        ] {
            let (to, from) = sync_channel(1);
            let fake = Fake::new(move |_| Err(kind));
            assert_eq!(fake.listen(to).err(), Some(told));
            assert_eq!(fake.opened.load(Ordering::SeqCst), 1);
            assert!(from.recv_timeout(LONG) == Err(RecvTimeoutError::Disconnected));
        }
        // It changes as it is opened: a Bluetooth headset.
        let (to, _from) = sync_channel(1);
        let fake = Fake::new(|before| match before {
            0 => Err(ErrorKind::StreamInvalidated),
            _ => Ok(()),
        });
        assert!(fake.listen(to).is_ok());
    }

    #[test]
    fn an_opening_that_hangs_is_given_up_in_time() {
        let (to, _from) = sync_channel(1);
        let fake = Fake::new(|_| {
            thread::sleep(3 * PACE.patience);
            Ok(())
        });
        let began = Instant::now();
        assert!(matches!(fake.listen(to), Err(MicError::System(_))));
        assert!(began.elapsed() < 2 * PACE.patience);
        fake.has(0, 0); // it never got ears
        let by = Instant::now() + LONG;
        while Arc::strong_count(&fake.ears) > 1 {
            assert!(Instant::now() < by, "its thread is still there");
            thread::sleep(PACE.look);
        }
    }

    #[test]
    fn dropping_waits_for_no_device_and_nothing_comes_after() {
        let (to, from) = sync_channel(100);
        let mut fake = Fake::new(|_| Ok(()));
        fake.closes = Arc::new(|| thread::sleep(Duration::from_secs(1)));
        let listener = fake.listen(to).unwrap();
        let began = Instant::now();
        drop(listener);
        assert!(began.elapsed() < Duration::from_millis(100));
        fake.speaks(0);
        assert_eq!(portions(&from).len(), 0);
        fake.has(1, 1);
    }

    #[test]
    fn dropping_ends_the_wait_for_a_new_device() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|before| match before {
            0 => Ok(()),
            _ => Err(ErrorKind::DeviceNotAvailable),
        });
        let listener = fake.listen(to).unwrap();
        fake.fails(0, ErrorKind::DeviceNotAvailable);
        fake.has(1, 1);
        drop(listener);
        assert!(from.recv_timeout(PACE.patience / 2) == Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_receiver_that_is_gone_harms_nothing() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|_| Ok(()));
        let listener = fake.listen(to).unwrap();
        drop(from);
        fake.speaks(0);
        drop(listener);
        fake.has(1, 1);
    }

    /// No thread of a listener is left: each would hold the gate.
    fn no_one_is_left(fake: &Fake) {
        let by = Instant::now() + LONG;
        while Arc::strong_count(&fake.gate) > 1 {
            assert!(Instant::now() < by, "a thread is still there");
            thread::sleep(PACE.look);
        }
    }

    #[test]
    fn a_start_is_in_time_when_the_system_does_not_tell_the_default_device() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|_| Ok(()));
        fake.gate.shut(true);
        let (tell, told) = channel();
        let starting = fake.clone();
        thread::spawn(move || tell.send(starting.listen(to).err()));
        let told = told.recv_timeout(3 * PACE.patience).expect("not in time");
        assert!(matches!(told, Some(MicError::System(_))));
        assert!(from.recv_timeout(LONG) == Err(RecvTimeoutError::Disconnected));
        fake.gate.shut(false);
        no_one_is_left(&fake);
        // The computer's sound would ask the person for a permission no one needs.
        assert_eq!(fake.opened.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_quiet_device_whose_system_hangs_is_lost_in_time() {
        for never_quiet in [false, true] {
            let (to, from) = sync_channel(1);
            let fake = Fake::new(|_| Ok(()));
            let _listener = fake.listen_to(never_quiet, to).unwrap();
            fake.gate.catch();
            let began = Instant::now();
            assert!(from.recv_timeout(3 * PACE.patience) == Ok(Sound::Lost));
            assert!(began.elapsed() < 2 * PACE.patience);
            fake.has(1, 1);
            fake.gate.shut(false);
            no_one_is_left(&fake);
        }
    }

    #[test]
    fn a_device_that_speaks_is_kept_while_the_system_hangs_and_one_thread_waits() {
        let (to, from) = sync_channel(1000);
        let fake = Fake::new(|_| Ok(()));
        let _listener = fake.listen_to(true, to).unwrap();
        fake.gate.catch();
        let came = fake.gate.came.load(Ordering::SeqCst);
        let mut said = 0;
        let until = Instant::now() + 3 * PACE.patience;
        while Instant::now() < until {
            fake.speaks(0);
            said += 1;
            thread::sleep(PACE.look);
        }
        assert_eq!(fake.gate.came.load(Ordering::SeqCst), came);
        fake.has(1, 0);
        assert_eq!(portions(&from).len(), said);
        // It answers after all, and a new device is seen again.
        fake.gate.shut(false);
        fake.id.store(1, Ordering::SeqCst);
        fake.has(2, 1);
        let more = fake.gate.came.load(Ordering::SeqCst) - came;
        assert!(more < 10, "{more} questions were waiting");
    }

    #[test]
    fn dropping_closes_the_device_while_the_system_hangs() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|_| Ok(()));
        let listener = fake.listen(to).unwrap();
        fake.gate.catch();
        drop(listener);
        let by = Instant::now() + PACE.patience / 2;
        while fake.closed.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < by, "the device is still open");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(from.recv_timeout(PACE.patience / 2) == Err(RecvTimeoutError::Disconnected));
        assert_eq!(fake.gate.inside.load(Ordering::SeqCst), 1);
        fake.gate.shut(false);
        no_one_is_left(&fake);
    }

    #[test]
    fn a_device_that_fails_while_the_system_hangs_is_lost_in_time() {
        let (to, from) = sync_channel(1);
        let fake = Fake::new(|_| Ok(()));
        let _listener = fake.listen(to).unwrap();
        fake.gate.catch();
        fake.fails(0, ErrorKind::DeviceNotAvailable);
        assert!(from.recv_timeout(3 * PACE.patience) == Ok(Sound::Lost));
        fake.gate.shut(false);
        no_one_is_left(&fake);
        fake.has(1, 1);
    }

    #[test]
    fn what_was_asked_before_a_new_device_says_nothing_of_it() {
        // It is answered when the new device is open, and while it is being opened.
        for while_opening in [false, true] {
            let (to, _from) = sync_channel(100);
            let fake = Fake::new(move |before| {
                if while_opening && before == 1 {
                    thread::sleep(5 * PACE.look);
                }
                Ok(())
            });
            fake.gate.opening_is_free.store(true, Ordering::SeqCst);
            let _listener = fake.listen(to).unwrap();
            fake.gate.catch(); // the answer is the old device
            fake.id.store(1, Ordering::SeqCst);
            fake.fails(0, ErrorKind::StreamInvalidated);
            let opened = || fake.opened.load(Ordering::SeqCst);
            let by = Instant::now() + LONG;
            while opened() < 2 {
                assert!(Instant::now() < by);
                thread::sleep(Duration::from_millis(1));
            }
            if !while_opening {
                fake.has(2, 1);
                thread::sleep(PACE.look / 2);
            }
            fake.gate.shut(false);
            fake.has(2, 1);
            thread::sleep(5 * PACE.look);
            assert_eq!(opened(), 2);
            // And the next change is seen.
            fake.id.store(2, Ordering::SeqCst);
            fake.has(3, 2);
        }
    }
}
