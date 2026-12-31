//! Sound for the person to hear: the recording of a call.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Data, DeviceId, ErrorKind, FromSample, OutputCallbackInfo};

use crate::MicError;
use crate::keep::{Device, End, Fails, Kept, PACE, Pace, can_be, keep};
use crate::microphone::trouble;
use crate::rate::{RATE, ToRate};

/// Plays until it is dropped: then it is silent at once, and dropping waits for no one.
///
/// When the system's default device changes or fails, it goes on with another from the same
/// place, without what the old one had taken and not played.
pub struct Player {
    stock: Arc<Stock>,
    _device: Kept,
}

impl Player {
    /// Plays on the system's default device what `more` gives: 16 kHz, one channel. `more` fills
    /// the slice from its beginning and returns how many samples it gave; 0 is the end.
    ///
    /// `more` runs on a thread of its own and may read a disk: up to 0.3 seconds are read ahead
    /// (a second or two for a device of an odd rate, such as 47999 Hz), so what it gave is heard
    /// that much later, and after the device's own delay. While it is late, there is silence and
    /// nothing is lost. If it panics, that is the end.
    ///
    /// Returns when the device is open, or in 5 seconds: not for the main thread. `more` is not
    /// called before that.
    pub fn start(
        more: impl FnMut(&mut [f32]) -> usize + Send + 'static,
    ) -> Result<Player, MicError> {
        let device = Device {
            open: |mouth: &Mouth| {
                let device = cpal::default_host().default_output_device();
                speaking(&device.ok_or(ErrorKind::DeviceNotAvailable)?, mouth)
            },
            default: || cpal::default_host().default_output_device()?.id().ok(),
            never_quiet: true,
        };
        play(device, PACE, more)
    }

    /// Whether all of it was heard, or no device opened in 5 seconds after the last one was gone.
    /// Then drop it: until then the device stays open.
    pub fn is_finished(&self) -> bool {
        let state = self.stock.state();
        state.closed || state.ends.is_some_and(|ends| ends <= Instant::now())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stock.close();
    }
}

/// The device's stream, playing what `mouth` says.
fn speaking(device: &cpal::Device, mouth: &Mouth) -> Result<cpal::Stream, ErrorKind> {
    let config = device.default_output_config().map_err(|e| e.kind())?;
    let format = config.sample_format();
    can_be(format)?;
    mouth.takes(config.channels().into(), config.sample_rate() as usize)?;
    let (says, fails) = (mouth.clone(), mouth.fails.clone());
    let say = move |sound: &mut Data, info: &OutputCallbackInfo| {
        let stamp = info.timestamp();
        let delay = stamp.playback.saturating_duration_since(stamp.callback);
        let now = Instant::now();
        if let Some(sound) = sound.as_slice_mut::<f32>() {
            says.say(sound, delay, now);
        } else if let Some(sound) = sound.as_slice_mut::<i16>() {
            says.say(sound, delay, now);
        } else if let Some(sound) = sound.as_slice_mut::<i32>() {
            says.say(sound, delay, now);
        }
    };
    let stream = device
        .build_output_stream_raw(
            config.config(),
            format,
            say,
            move |e: cpal::Error| fails.fail(e.kind()),
            None,
        )
        .map_err(|e| e.kind())?;
    stream.play().map_err(|e| e.kind())?;
    Ok(stream)
}

fn play<S, O, D>(
    device: Device<O, D>,
    pace: Pace,
    more: impl FnMut(&mut [f32]) -> usize + Send + 'static,
) -> Result<Player, MicError>
where
    S: 'static,
    O: Fn(&Mouth) -> Result<S, ErrorKind> + Send + Sync + 'static,
    D: Fn() -> Option<DeviceId> + Send + Sync + 'static,
{
    let stock = Arc::new(Stock {
        state: Mutex::new(State {
            sound: VecDeque::with_capacity(AHEAD),
            room: AHEAD,
            read_all: false,
            closed: false,
            ends: None,
        }),
        room: Condvar::new(),
    });
    let player = Player {
        _device: keep::<Mouth, S, O, D>(device, pace, Arc::clone(&stock))?,
        stock: Arc::clone(&stock),
    };
    thread::Builder::new()
        .name("tyts-reader".into())
        .spawn(move || read(&stock, more))
        .map_err(|_| trouble(ErrorKind::ResourceExhausted))?;
    Ok(player)
}

/// So many samples are read ahead, 0.3 seconds, and so many at once.
const AHEAD: usize = 3 * PORTION;
const PORTION: usize = RATE / 10;

/// What is read and not played yet. The device takes from it on the system's sound thread, so no
/// one holds it for long.
struct Stock {
    state: Mutex<State>,
    /// There is less in it, or it is closed.
    room: Condvar,
}

struct State {
    sound: VecDeque<f32>,
    /// So many samples it may have.
    room: usize,
    /// Nothing more will come.
    read_all: bool,
    /// No one plays it any more.
    closed: bool,
    /// When the last of it is heard, once the device has it.
    ends: Option<Instant>,
}

impl Stock {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        self.state().closed = true;
        self.room.notify_all();
    }

    /// Waits for room for a portion. `false`: it is closed.
    fn has_room(&self) -> bool {
        let full = |state: &mut State| !state.closed && state.sound.len() + PORTION > state.room;
        let state = self.room.wait_while(self.state(), full);
        !state.unwrap_or_else(PoisonError::into_inner).closed
    }
}

/// Fills the stock until the end, on a thread of its own: only that one stays with a disk that
/// hangs.
fn read(stock: &Stock, mut more: impl FnMut(&mut [f32]) -> usize) {
    /// The end, also when `more` panics.
    struct AtTheEnd<'a>(&'a Stock);
    impl Drop for AtTheEnd<'_> {
        fn drop(&mut self) {
            self.0.state().read_all = true;
        }
    }
    let _end = AtTheEnd(stock);
    let mut portion = [0.0; PORTION];
    while stock.has_room() {
        let count = more(&mut portion).min(PORTION);
        if count == 0 {
            break;
        }
        stock.state().sound.extend(&portion[..count]);
    }
}

/// What the device plays from.
#[derive(Clone)]
struct Mouth {
    line: Arc<Mutex<Line>>,
    fails: Fails,
}

/// Empty once another device plays, or none.
struct Line {
    pipe: Option<Pipe>,
    /// Until there is a pipe.
    stock: Option<Arc<Stock>>,
}

impl Mouth {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The device is to play in this way.
    fn takes(&self, channels: usize, rate: usize) -> Result<(), ErrorKind> {
        let mut line = self.line();
        // Without it no one waits any more: the device stays off.
        let stock = line.stock.take().ok_or(ErrorKind::Other)?;
        let pipe = Pipe::new(channels, rate, stock);
        line.pipe = Some(pipe.ok_or(ErrorKind::UnsupportedConfig)?);
        Ok(())
    }

    /// Fills `sound`, whose first sample is heard `delay` after `now`.
    fn say<T: Copy + FromSample<f32>>(&self, sound: &mut [T], delay: Duration, now: Instant) {
        sound.fill(T::from_sample_(0.0));
        if let Some(pipe) = &mut self.line().pipe {
            pipe.say(sound, delay, now);
        }
    }
}

impl End for Mouth {
    type Shared = Arc<Stock>;

    fn new(stock: &Arc<Stock>, fails: Fails) -> Mouth {
        Mouth {
            line: Arc::new(Mutex::new(Line {
                pipe: None,
                stock: Some(Arc::clone(stock)),
            })),
            fails,
        }
    }

    fn is_wanted(&self) -> bool {
        self.line().stock.is_some()
    }

    /// When the device last asked for sound.
    fn idle(&self, _now: Instant) -> Option<Instant> {
        self.line().pipe.as_ref()?.last
    }

    fn close(&self) {
        *self.line() = Line {
            pipe: None,
            stock: None,
        };
    }

    fn lost(stock: &Arc<Stock>, _pace: &Pace) {
        stock.close();
    }
}

/// Gives a device the stock in its own way. A sample leaves the stock only when the device has
/// it: what was still on its way here is there for the next device.
struct Pipe {
    channels: usize,
    rate: usize,
    stock: Arc<Stock>,
    to_rate: ToRate,
    /// So many of the stock's samples went into `to_rate` already.
    ahead: usize,
    /// At the device's rate, not given yet.
    ready: Vec<f32>,
    /// So many frames are made at once, however many the device asks for.
    part: usize,
    /// Frames the device got, without silence, and samples of the stock that left it for them.
    given: usize,
    gone: usize,
    last: Option<Instant>,
}

/// No device plays its sound so long after it got it. 2 seconds happen, over a network.
const LATEST: Duration = Duration::from_secs(5);

impl Pipe {
    /// `None` for a device that cannot be.
    fn new(channels: usize, rate: usize, stock: Arc<Stock>) -> Option<Pipe> {
        if channels == 0 || rate == 0 {
            return None;
        }
        let to_rate = ToRate::new(RATE, rate)?;
        let part = rate.div_ceil(100);
        // Else it could wait for more while there is no room for more: some rates are made of
        // others only in large pieces.
        let needs = to_rate.most_held() + part * RATE / rate + 1 + PORTION;
        stock.state().room = needs.max(AHEAD);
        Some(Pipe {
            channels,
            rate,
            stock,
            ahead: 0,
            // The most it ever has: nothing is allocated on the device's thread.
            ready: Vec::with_capacity(part + to_rate.most_given()),
            part,
            to_rate,
            given: 0,
            gone: 0,
            last: None,
        })
    }

    /// `sound` is silence, and stays so where there is nothing to play.
    fn say<T: Copy + FromSample<f32>>(&mut self, sound: &mut [T], delay: Duration, now: Instant) {
        self.last = Some(now);
        let frames = sound.len() / self.channels;
        let long = Duration::from_secs_f64(frames as f64 / self.rate as f64);
        let heard = now + delay.min(LATEST) + long;
        for part in sound.chunks_mut(self.part * self.channels) {
            self.say_part(part, heard);
        }
    }

    /// `heard`: when the device is through with all that it asked for.
    fn say_part<T: Copy + FromSample<f32>>(&mut self, sound: &mut [T], heard: Instant) {
        let mut state = self.stock.state();
        if state.closed || state.ends.is_some() {
            return;
        }
        let frames = sound.len() / self.channels;
        while self.ready.len() < frames {
            let next = match state.sound.get(self.ahead) {
                Some(x) => *x,
                // The end is still in `to_rate`, and silence pushes it out.
                None if state.read_all && self.ahead > 0 => 0.0,
                None => break,
            };
            self.ahead += 1;
            if self.to_rate.push(next, &mut self.ready).is_none() {
                break; // a mistake in the sizes: a part of the sound is lost
            }
        }
        let count = frames.min(self.ready.len());
        for (frame, x) in sound
            .chunks_exact_mut(self.channels)
            .zip(self.ready.drain(..count))
        {
            frame.fill(T::from_sample_(x));
        }
        self.given += count;
        let gone = (self.given as u64 * RATE as u64 / self.rate as u64) as usize;
        let leave = (gone - self.gone).min(state.sound.len());
        state.sound.drain(..leave);
        self.gone += leave;
        self.ahead -= leave;
        if state.read_all && state.sound.is_empty() {
            state.ends = Some(heard);
        }
        drop(state);
        self.stock.room.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, channel};

    use super::*;
    use crate::keep::fake::{Fake, LONG, PACE, amount};

    const NO_DELAY: Duration = Duration::ZERO;

    impl Fake<Mouth> {
        fn play(
            &self,
            channels: usize,
            rate: usize,
            more: impl FnMut(&mut [f32]) -> usize + Send + 'static,
        ) -> Result<Player, MicError> {
            let device = Device {
                open: self.open(move |mouth| mouth.takes(channels, rate)),
                default: self.default(),
                never_quiet: false,
            };
            play(device, PACE, more)
        }

        /// What the device opened as number `i` gets for so many samples.
        fn asks(&self, i: usize, samples: usize) -> Vec<f32> {
            let mut sound = vec![0.0; samples];
            self.end(i).say(&mut sound, NO_DELAY, Instant::now());
            sound
        }

        /// The device asks as long as `while_`, not faster than there is something to say.
        fn hears(&self, i: usize, samples: usize, while_: impl Fn(&[f32]) -> bool) -> Vec<f32> {
            let mut heard = Vec::new();
            let by = Instant::now() + LONG;
            while while_(&heard) {
                assert!(Instant::now() < by, "after {} samples", heard.len());
                thread::sleep(Duration::from_micros(500));
                heard.extend(self.asks(i, samples));
            }
            heard
        }
    }

    fn open() -> Fake<Mouth> {
        Fake::new(|_| Ok(()))
    }

    /// Gives this sound and ends.
    fn gives(sound: Vec<f32>) -> impl FnMut(&mut [f32]) -> usize + Send + 'static {
        let mut done = 0;
        move |to| {
            let count = to.len().min(sound.len() - done);
            to[..count].copy_from_slice(&sound[done..done + count]);
            done += count;
            count
        }
    }

    /// No two samples of it are the same, and none is silence.
    fn rising(samples: usize) -> Vec<f32> {
        (1..=samples).map(|i| i as f32 / samples as f32).collect()
    }

    fn without_silence(sound: &[f32]) -> Vec<f32> {
        sound.iter().copied().filter(|x| *x != 0.0).collect()
    }

    fn soon(what: impl Fn() -> bool) {
        let by = Instant::now() + LONG;
        while !what() {
            assert!(Instant::now() < by, "it did not come");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn any_device_plays_it_whole_at_its_own_rate_in_all_channels() {
        for rate in [44_100, 48_000, 16_000] {
            for channels in [1, 2, 6] {
                let sound = (0..RATE)
                    .map(|i| 0.5 * (TAU * 440.0 * i as f32 / RATE as f32).sin())
                    .collect();
                let fake = open();
                let player = fake.play(channels, rate, gives(sound)).unwrap();
                let heard = fake.hears(0, 441 * channels, |_| !player.is_finished());
                let mut one = Vec::new();
                for frame in heard.chunks(channels) {
                    assert!(frame.iter().all(|x| *x == frame[0]));
                    one.push(frame[0]);
                }
                // It may begin and stop for a moment with silence.
                let begin = one.iter().position(|x| x.abs() > 0.01).unwrap();
                let end = one.iter().rposition(|x| x.abs() > 0.01).unwrap();
                let long = (end - begin) as f64 / rate as f64;
                assert!((0.99..1.2).contains(&long), "{rate} Hz: {long} s");
                let middle = &one[begin + rate / 10..begin + rate / 5];
                let loud = amount(middle, 440.0, rate);
                assert!((loud - 0.5).abs() < 0.03, "{rate} Hz: {loud}");
            }
        }
    }

    /// Gives no more than `most` at once.
    fn by(most: usize, sound: Vec<f32>) -> impl FnMut(&mut [f32]) -> usize + Send + 'static {
        let mut read = gives(sound);
        move |to| {
            let most = most.min(to.len());
            read(&mut to[..most])
        }
    }

    #[test]
    fn a_device_of_any_rate_plays_to_the_end_however_little_is_read_at_once() {
        // Those of the devices there are, and two that take much more at once than is read ahead:
        // these get more than all that their stock holds.
        let rates = [
            8_000, 11_025, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400,
            192_000, 47_995, 47_999,
        ];
        for rate in rates {
            let count = if rate % 1000 > 990 { 40_000 } else { 12_000 };
            for most in [1, 1500, PORTION] {
                let fake = open();
                let player = fake.play(1, rate, by(most, vec![0.5; count])).unwrap();
                let portion = rate / 100;
                let heard = fake.hears(0, portion, |_| !player.is_finished());
                let loud = heard.iter().filter(|x| **x > 0.4).count();
                assert!(player.stock.state().room < count || count == 12_000);
                let whole = count * rate / RATE;
                let off = loud.abs_diff(whole);
                assert!(off <= portion, "{rate} Hz by {most}: {loud}, not {whole}");
            }
        }
    }

    #[test]
    fn a_device_that_asks_for_much_at_once_gets_it_with_nothing_allocated() {
        for rate in [RATE, 48_000] {
            for frames in [2048, 8192] {
                let fake = open();
                let player = fake.play(2, rate, gives(vec![0.5; 40_000])).unwrap();
                let room = |mouth: Mouth| mouth.line().pipe.as_ref().unwrap().ready.capacity();
                let before = room(fake.end(0));
                let heard = fake.hears(0, 2 * frames, |_| !player.is_finished());
                assert_eq!(room(fake.end(0)), before);
                let loud = heard.iter().filter(|x| **x > 0.4).count();
                let off = loud.abs_diff(2 * 40_000 * rate / RATE);
                assert!(off <= 2 * frames, "{rate} Hz by {frames}: off by {off}");
            }
        }
    }

    #[test]
    fn each_sample_is_played_once_in_order() {
        let sound = rising(3 * RATE);
        let fake = open();
        let player = fake.play(1, RATE, gives(sound.clone())).unwrap();
        let heard = fake.hears(0, 333, |_| !player.is_finished());
        assert!(without_silence(&heard) == sound);
        assert!(fake.asks(0, 333) == [0.0; 333]);
    }

    #[test]
    fn it_is_finished_when_the_device_has_played_it_out() {
        const DELAY: Duration = Duration::from_millis(300);
        let fake = open();
        let player = fake.play(1, RATE, gives(rising(1600))).unwrap();
        let mut last = None;
        let by = Instant::now() + LONG;
        while !player.is_finished() {
            let now = Instant::now();
            assert!(now < by);
            let mut sound = [0.0; 160];
            fake.end(0).say(&mut sound, DELAY, now);
            if !without_silence(&sound).is_empty() {
                last = Some(now);
            }
            thread::sleep(Duration::from_millis(1));
        }
        // The last of it takes a hundredth of a second itself.
        assert!(last.unwrap().elapsed() >= DELAY + Duration::from_millis(10));
    }

    #[test]
    fn nothing_to_play_is_finished_at_once() {
        let fake = open();
        let player = fake.play(2, 48_000, |_| 0).unwrap();
        let heard = fake.hears(0, 960, |_| !player.is_finished());
        assert_eq!(without_silence(&heard).len(), 0);
    }

    #[test]
    fn a_disk_that_is_slow_makes_silence_and_loses_nothing() {
        for rate in [RATE, 48_000] {
            let sound = rising(8000);
            let mut read = gives(sound.clone());
            let (go, goes) = channel::<()>();
            let fake = open();
            let player = fake
                .play(1, rate, move |to| {
                    let _ = goes.recv();
                    read(to)
                })
                .unwrap();
            let mut heard = Vec::new();
            // Five portions and the end.
            for _ in 0..6 {
                let quiet = fake.hears(0, 480, |heard| heard.len() < 48_000);
                assert!(quiet[24_000..].iter().all(|x| *x == 0.0));
                heard.extend(quiet);
                go.send(()).unwrap();
            }
            heard.extend(fake.hears(0, 480, |_| !player.is_finished()));
            let heard = without_silence(&heard);
            if rate == RATE {
                assert!(heard == sound);
            } else {
                // The end rings a little, until the device has its portion.
                assert!((23_900..=24_480).contains(&heard.len()), "{}", heard.len());
            }
        }
    }

    #[test]
    fn it_reads_ahead_only_a_little() {
        let read = Arc::new(AtomicUsize::new(0));
        let reads = Arc::clone(&read);
        let fake = open();
        let _player = fake
            .play(1, RATE, move |to| {
                reads.fetch_add(to.len(), Ordering::SeqCst);
                to.fill(0.5);
                to.len()
            })
            .unwrap();
        soon(|| read.load(Ordering::SeqCst) == 4800);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(read.load(Ordering::SeqCst), 4800);
        fake.asks(0, 1600);
        soon(|| read.load(Ordering::SeqCst) == 6400);
    }

    #[test]
    fn dropping_is_silence_at_once_and_ends_the_reading() {
        let (alive, gone) = channel::<()>();
        let fake = open();
        let player = fake
            .play(1, RATE, move |to| {
                let _ = &alive;
                to.fill(0.5);
                to.len()
            })
            .unwrap();
        fake.hears(0, 160, |heard| without_silence(heard).is_empty());
        let mouth = fake.end(0);
        drop(player);
        let mut sound = [0.0f32; 160];
        mouth.say(&mut sound, NO_DELAY, Instant::now());
        assert!(sound == [0.0; 160]);
        assert_eq!(gone.recv_timeout(LONG), Err(RecvTimeoutError::Disconnected));
        fake.has(1, 1);
        fake.is_left();
    }

    #[test]
    fn dropping_waits_for_neither_the_disk_nor_the_device() {
        let (go, goes) = channel::<()>();
        let (alive, gone) = channel::<()>();
        let mut fake = open();
        fake.closes = Arc::new(|| thread::sleep(Duration::from_secs(1)));
        let (came, comes) = channel();
        let player = fake
            .play(1, RATE, move |_| {
                let _ = &alive;
                let _ = came.send(());
                let _ = goes.recv();
                0
            })
            .unwrap();
        comes.recv_timeout(LONG).unwrap();
        let began = Instant::now();
        drop(player);
        assert!(began.elapsed() < Duration::from_millis(100));
        fake.has(1, 1);
        drop(go);
        assert_eq!(gone.recv_timeout(LONG), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn another_device_goes_on_from_the_same_place() {
        for rate in [RATE, 48_000] {
            for fails in [true, false] {
                let sound = rising(3 * RATE);
                let fake = open();
                let player = fake.play(1, rate, gives(sound.clone())).unwrap();
                let first = fake.hears(0, 480, |heard| heard.len() < rate);
                if fails {
                    fake.end(0).fails.fail(ErrorKind::DeviceNotAvailable);
                } else {
                    fake.id.store(1, Ordering::SeqCst);
                }
                fake.has(2, 1);
                assert!(fake.asks(0, 480) == [0.0; 480]); // the old one
                let second = fake.hears(1, 480, |_| !player.is_finished());
                let (first, second) = (without_silence(&first), without_silence(&second));
                if rate == RATE {
                    assert!([first, second].concat() == sound);
                    continue;
                }
                let whole = first.len() + second.len();
                assert!((143_800..=144_480).contains(&whole), "{whole}");
                let expected = (first.len() + 1000) as f32 / 144_000.0;
                assert!((second[1000] - expected).abs() < 0.002, "{expected}");
            }
        }
    }

    #[test]
    fn a_device_that_asks_for_nothing_is_opened_again() {
        let fake = open();
        let device = Device {
            open: fake.open(|mouth| mouth.takes(1, RATE)),
            default: fake.default(),
            never_quiet: true,
        };
        let player = play(device, PACE, gives(rising(1600))).unwrap();
        // While it asks, it is kept.
        let until = Instant::now() + 2 * PACE.patience;
        while Instant::now() < until {
            fake.asks(0, 1);
            thread::sleep(Duration::from_millis(5));
        }
        fake.has(1, 0);
        fake.has(2, 1);
        assert!(!player.is_finished());
    }

    #[test]
    fn with_no_device_in_time_it_is_finished_and_reads_no_more() {
        let (alive, gone) = channel::<()>();
        let fake = Fake::new(|before| match before {
            0 => Ok(()),
            _ => Err(ErrorKind::DeviceNotAvailable),
        });
        let player = fake
            .play(1, RATE, move |to| {
                let _ = &alive;
                to.fill(0.5);
                to.len()
            })
            .unwrap();
        assert!(!player.is_finished());
        fake.end(0).fails.fail(ErrorKind::DeviceNotAvailable);
        soon(|| player.is_finished());
        assert_eq!(gone.recv_timeout(LONG), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn what_does_not_open_is_told_in_time_and_nothing_is_read() {
        let hangs = open();
        hangs.gate.shut(true);
        let refuses = Fake::new(|_| Err(ErrorKind::DeviceNotAvailable));
        for (fake, no_device) in [(&hangs, false), (&refuses, true)] {
            let began = Instant::now();
            let told = fake.play(1, RATE, |_| panic!("read")).err().unwrap();
            assert_eq!(told == MicError::NoDevice, no_device);
            assert!(began.elapsed() < 2 * PACE.patience);
        }
        hangs.gate.shut(false);
        hangs.is_left();
    }

    #[test]
    fn a_reading_that_panics_is_the_end() {
        let sound = rising(1000);
        let mut read = gives(sound.clone());
        let fake = open();
        let player = fake
            .play(1, RATE, move |to| match read(to) {
                0 => std::panic::resume_unwind(Box::new(())), // it prints nothing
                count => count,
            })
            .unwrap();
        let heard = fake.hears(0, 160, |_| !player.is_finished());
        assert!(without_silence(&heard) == sound);
    }

    #[test]
    fn a_count_that_cannot_be_is_as_much_as_was_asked_for() {
        let fake = open();
        let _player = fake
            .play(1, RATE, |to| {
                to.fill(0.5);
                usize::MAX
            })
            .unwrap();
        fake.hears(0, 160, |heard| without_silence(heard).len() < RATE);
    }

    #[test]
    fn a_device_of_whole_numbers_plays_as_loud() {
        let fake = open();
        let _player = fake.play(1, RATE, |to| {
            to.fill(0.5);
            to.len()
        });
        soon(|| {
            let mut sound = [0i16; 4];
            fake.end(0).say(&mut sound, NO_DELAY, Instant::now());
            sound == [16_384; 4]
        });
        let mut sound = [0i32; 4];
        fake.end(0).say(&mut sound, NO_DELAY, Instant::now());
        assert_eq!(sound, [1 << 30; 4]);
    }

    #[test]
    fn a_device_that_cannot_be_is_refused() {
        for (channels, rate) in [(0, RATE), (1, 0)] {
            assert!(open().play(channels, rate, |_| 0).is_err());
        }
    }
}
