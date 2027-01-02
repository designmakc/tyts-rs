//! The thread that records one call or a voice note: takes the sound of its sides and puts it on the disk.
//!
//! The program opens the devices: this crate does not know them.

use std::sync::mpsc::sync_channel;
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

use jiff::Zoned;
use tyts_core::Lang;

use crate::{Calls, Kind, State, Track, TrackWriter, call_title, note_title};

const RATE: f64 = 16_000.0;
/// A recording does not begin with less than this free on the disk.
pub(crate) const TO_BEGIN: u64 = 500_000_000;
/// And stops with less than this: the call itself is still to be written.
pub(crate) const TO_GO_ON: u64 = 50_000_000;
/// How often the free space is looked at.
const LOOK: Duration = Duration::from_secs(10);
/// How often the sound is taken: all that has come goes to the disk.
const PACE: Duration = Duration::from_millis(50);
/// A side that does not open in this time is not recorded. A device itself is waited for 5 s.
const OPENS: Duration = Duration::from_secs(10);
/// The portions of a side that wait to be taken, of a fifth of a second: more than come while it opens.
const PORTIONS: usize = 64;
/// Louder than this somebody is heard (RMS).
const HEARD: f32 = 0.005;
const SECOND: Duration = Duration::from_secs(1);

const SIDES: [Track; 2] = [Track::Microphone, Track::Computer];

/// A recording to begin.
#[derive(Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Comes back with everything that is told of the recording.
    pub number: u64,
    /// A call, or a note: of a note only the microphone is recorded.
    pub kind: Kind,
    /// None: named by the program and the time.
    pub title: Option<String>,
    pub app: Option<&'static str>,
}

// Neither the title nor the program is printed.
impl fmt::Debug for Wanted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Wanted({})", self.number)
    }
}

/// What a device gives. Not `Debug`: it is what people said.
pub enum Sound {
    /// 16 kHz, one channel; `at` is when the first sample sounded.
    Heard { at: Instant, samples: Vec<f32> },
    /// Nothing more comes.
    Lost,
}

/// Why a side is not recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoSource {
    /// The person has not allowed it.
    NotAllowed,
    /// This version of the system cannot.
    NeedsNewer,
    /// There is no device, or it failed.
    Failed,
}

/// What the thread tells.
#[derive(Clone, Debug, PartialEq)]
pub enum Recorded {
    /// The call is on the disk and grows: a side has opened.
    Began { id: String },
    /// This side is not recorded: it did not open. Comes after `Began`.
    Missing(Track, NoSource),
    /// Somebody speaks on this side: once a second at most.
    Heard(Track),
    /// The side is gone; the other one is recorded on.
    Lost(Track),
    /// Of a note: how loud each portion of it is (RMS), a few times in a second.
    Level(f32),
    /// The last word.
    Ended(Ended),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The call waits to be transcribed.
    Saved { id: String, why: Why },
    /// Stopped before it began, or discarded: nothing of it is on the disk.
    Nothing,
    /// The microphone and the computer.
    NoSources([NoSource; 2]),
    /// Too little space to begin.
    NoSpace,
    /// The disk did not take the call. What sound there is is found at the next start.
    Disk(io::ErrorKind),
}

/// Why a saved recording ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Asked,
    SpaceOver,
    /// Both sides are gone.
    SourcesLost,
    Disk(io::ErrorKind),
}

#[derive(Clone, Copy)]
enum Order {
    Pause(Instant),
    Resume(Instant),
    Stop(Instant),
    Discard,
}

/// Dropped, it stops and saves; the last word comes all the same.
pub struct Recorder {
    orders: Sender<Order>,
    moment: Moment,
    /// Where the tracks start.
    #[cfg(test)]
    zero: Instant,
    /// How many times the thread has begun to take what there is.
    #[cfg(test)]
    rounds: Arc<std::sync::atomic::AtomicU64>,
}

/// Held while an order gets its time and is sent, and while the orders are taken: so what was heard before the
/// orders were taken is never of a time after an order that is not seen yet. Nothing slow is done under it, for
/// the orders come from the thread of the windows.
type Moment = Arc<Mutex<()>>;

impl Recorder {
    /// `open` opens a side and gives what keeps it open; it may take seconds, each side has a thread. A full
    /// channel must not hold the device. `sound` makes what comes of it a `Sound`. `free`: the bytes free where
    /// the calls are, None when that is not known. `tell` is called in the thread.
    pub fn start<M: Send + 'static, L: Send + 'static>(
        calls: Arc<Calls>,
        wanted: Wanted,
        lang: Lang,
        open: impl Fn(Track, SyncSender<M>) -> Result<L, NoSource> + Send + Sync + 'static,
        sound: fn(M) -> Sound,
        free: impl Fn() -> Option<u64> + Send + 'static,
        tell: impl Fn(u64, Recorded) + Send + 'static,
    ) -> Recorder {
        let zero = Instant::now();
        let (orders, receiver) = channel();
        let moment = Moment::default();
        let held = Arc::clone(&moment);
        #[cfg(test)]
        let rounds = Arc::<std::sync::atomic::AtomicU64>::default();
        #[cfg(test)]
        let counted = Arc::clone(&rounds);
        thread::spawn(move || {
            let number = wanted.number;
            let desk = Desk {
                calls: &calls,
                orders: &receiver,
                moment: &held,
                sound,
                free: &free,
                tell: &|what| tell(number, what),
                #[cfg(test)]
                rounds: &counted,
            };
            let ended = desk.record(wanted, lang, open, zero);
            tell(number, Recorded::Ended(ended));
        });
        Recorder {
            orders,
            moment,
            #[cfg(test)]
            zero,
            #[cfg(test)]
            rounds,
        }
    }

    /// Nothing is written until `resume`, and the time stands.
    pub fn pause(&self) {
        self.order(Order::Pause);
    }

    pub fn resume(&self) {
        self.order(Order::Resume);
    }

    pub fn stop(&self) {
        self.order(Order::Stop);
    }

    /// Stops and deletes what there is.
    pub fn discard(&self) {
        self.order(|_| Order::Discard);
    }

    fn order(&self, order: impl FnOnce(Instant) -> Order) {
        let _held = self.moment.lock().unwrap_or_else(PoisonError::into_inner);
        // It may have ended by itself.
        let _ = self.orders.send(order(Instant::now()));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // After another end it is not heard any more.
        self.stop();
    }
}

/// Which moments are recorded, and where in the tracks they are: from the start or the end of a pause to the next.
struct Clock(Vec<Span>);

struct Span {
    from: Instant,
    /// None: it goes on.
    to: Option<Instant>,
    /// In the tracks.
    place: Duration,
}

impl Span {
    fn end(&self, now: Instant) -> Duration {
        let to = self.to.unwrap_or(now);
        self.place + to.saturating_duration_since(self.from)
    }
}

impl Clock {
    fn new(zero: Instant) -> Clock {
        Clock(vec![Span {
            from: zero,
            to: None,
            place: Duration::ZERO,
        }])
    }

    fn pause(&mut self, now: Instant) {
        if let Some(last) = self.0.last_mut() {
            last.to.get_or_insert(now);
        }
    }

    fn resume(&mut self, now: Instant) {
        if let Some(last) = self.0.last().filter(|last| last.to.is_some()) {
            let place = last.end(now);
            self.0.push(Span {
                from: now,
                to: None,
                place,
            });
        }
    }

    /// How long the recording is.
    fn length(&self, now: Instant) -> Duration {
        self.0.last().map_or(Duration::ZERO, |last| last.end(now))
    }

    /// The parts of a portion that are recorded, and their places, however late it comes.
    fn parts<'a>(
        &self,
        at: Instant,
        samples: &'a [f32],
    ) -> impl Iterator<Item = (Duration, &'a [f32])> {
        let count = move |to: Instant| {
            let time = to.saturating_duration_since(at).as_secs_f64();
            ((time * RATE).round() as usize).min(samples.len())
        };
        self.0.iter().filter_map(move |span| {
            let start = count(span.from);
            let end = span.to.map_or(samples.len(), count);
            let part = samples.get(start..end).filter(|part| !part.is_empty())?;
            let from = at + Duration::from_secs_f64(start as f64 / RATE);
            Some((span.place + from.saturating_duration_since(span.from), part))
        })
    }
}

/// A side of the call.
enum Side<M, L> {
    Opening(Receiver<Opened<M, L>>),
    Open {
        sound: Receiver<M>,
        _device: L,
    },
    /// It did not open, or it is gone.
    Closed,
}

type Opened<M, L> = Result<(Receiver<M>, L), NoSource>;

/// A side on the disk.
struct Taken {
    track: Track,
    writer: TrackWriter,
    /// When it was last told that somebody is heard.
    told: Option<Instant>,
}

/// How a recording goes on.
enum Next {
    Stop,
    Discard,
}

struct Desk<'a, M> {
    calls: &'a Calls,
    orders: &'a Receiver<Order>,
    moment: &'a Mutex<()>,
    sound: fn(M) -> Sound,
    free: &'a dyn Fn() -> Option<u64>,
    tell: &'a dyn Fn(Recorded),
    #[cfg(test)]
    rounds: &'a std::sync::atomic::AtomicU64,
}

impl<M: Send + 'static> Desk<'_, M> {
    fn record<L: Send + 'static>(
        &self,
        wanted: Wanted,
        lang: Lang,
        open: impl Fn(Track, SyncSender<M>) -> Result<L, NoSource> + Send + Sync + 'static,
        zero: Instant,
    ) -> Ended {
        if (self.free)().is_some_and(|free| free < TO_BEGIN) {
            return Ended::NoSpace;
        }
        let open = Arc::new(open);
        let kind = wanted.kind;
        let mut sides = SIDES.map(|track| match (kind, track) {
            (Kind::Note, Track::Computer) => Side::Closed,
            _ => Self::open(track, Arc::clone(&open)),
        });
        let since = Instant::now();
        let mut clock = Clock::new(zero);
        let mut missing = [None, None];
        // Until a side opens there is nothing on the disk.
        let id = loop {
            self.settle(&mut sides, &mut missing, since);
            if sides.iter().any(|side| matches!(side, Side::Open { .. })) {
                let title = wanted.title.unwrap_or_else(|| match kind {
                    Kind::Note => note_title(&Zoned::now(), lang),
                    _ => call_title(wanted.app, &Zoned::now(), lang),
                });
                match self.calls.create(kind, &title, wanted.app) {
                    Ok(call) => break call.id,
                    Err(e) => return Ended::Disk(e.kind()),
                }
            }
            match (kind, missing) {
                (_, [Some(mine), Some(theirs)]) => return Ended::NoSources([mine, theirs]),
                (Kind::Note, [Some(mine), None]) => return Ended::NoSources([mine, mine]),
                _ => {}
            }
            let order = self.orders.recv_timeout(PACE);
            if follow(order.into_iter().chain(self.ordered()), &mut clock).is_some() {
                return Ended::Nothing;
            }
        };
        (self.tell)(Recorded::Began { id: id.clone() });
        self.fill(id, kind, sides, missing, since, clock)
    }

    /// Opens a side in a thread of its own. When nobody waits any more, the device closes there.
    fn open<L: Send + 'static>(
        track: Track,
        open: Arc<impl Fn(Track, SyncSender<M>) -> Result<L, NoSource> + Send + Sync + 'static>,
    ) -> Side<M, L> {
        let (answer, answers) = channel();
        thread::spawn(move || {
            let (to, sound) = sync_channel(PORTIONS);
            let _ = answer.send(open(track, to).map(|device| (sound, device)));
        });
        Side::Opening(answers)
    }

    /// Looks which sides have opened, and which are not to be waited for.
    fn settle<L>(
        &self,
        sides: &mut [Side<M, L>; 2],
        missing: &mut [Option<NoSource>; 2],
        since: Instant,
    ) {
        for (side, missing) in sides.iter_mut().zip(missing) {
            let Side::Opening(answer) = side else {
                continue;
            };
            let why = match answer.try_recv() {
                Ok(Ok((sound, device))) => {
                    *side = Side::Open {
                        sound,
                        _device: device,
                    };
                    continue;
                }
                Ok(Err(why)) => why,
                Err(TryRecvError::Empty) if since.elapsed() < OPENS => continue,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => NoSource::Failed,
            };
            *side = Side::Closed;
            *missing = Some(why);
        }
    }

    /// The orders given until now.
    fn ordered(&self) -> Vec<Order> {
        let _held = self.moment.lock().unwrap_or_else(PoisonError::into_inner);
        self.orders.try_iter().collect()
    }

    /// Records until the end.
    fn fill<L>(
        &self,
        id: String,
        kind: Kind,
        mut sides: [Side<M, L>; 2],
        mut missing: [Option<NoSource>; 2],
        since: Instant,
        mut clock: Clock,
    ) -> Ended {
        let mut taken: [Option<Taken>; 2] = [None, None];
        let mut looked = Instant::now();
        let mut next = None;
        let why = loop {
            #[cfg(test)]
            self.rounds
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.settle(&mut sides, &mut missing, since);
            for (track, missing) in SIDES.into_iter().zip(&mut missing) {
                if let Some(why) = missing.take() {
                    (self.tell)(Recorded::Missing(track, why));
                }
            }
            // First the sound, then the orders: what was heard after an order comes with the order or later.
            let sounds = sides.each_ref().map(|side| self.waiting(side));
            next = next.or_else(|| follow(self.ordered(), &mut clock));
            if matches!(next, Some(Next::Discard)) {
                // Closed first: Windows does not delete a file that is open.
                drop((sides, taken));
                return match self.calls.remove(&id) {
                    Ok(()) => Ended::Nothing,
                    Err(e) => Ended::Disk(e.kind()),
                };
            }
            let mut failed = None;
            for (i, sounds) in sounds.into_iter().enumerate() {
                if let Side::Open { .. } = sides[i]
                    && let Err(e) = self.take(&id, kind, SIDES[i], &mut taken[i], &sounds, &clock)
                {
                    failed = Some(e.kind());
                }
                if sounds.iter().any(|sound| matches!(sound, Sound::Lost)) {
                    sides[i] = Side::Closed;
                    (self.tell)(Recorded::Lost(SIDES[i]));
                }
            }
            if let Some(kind) = failed {
                if taken.iter().all(Option::is_none) {
                    // Not even an empty track: there is no call.
                    let _ = self.calls.remove(&id);
                    return Ended::Disk(kind);
                }
                break of_the_disk(kind);
            }
            if next.is_some() {
                break Why::Asked;
            }
            if sides.iter().all(|side| matches!(side, Side::Closed)) {
                break Why::SourcesLost;
            }
            if looked.elapsed() >= LOOK {
                looked = Instant::now();
                if (self.free)().is_some_and(|free| free < TO_GO_ON) {
                    break Why::SpaceOver;
                }
            }
            // After a stop once more: the sound that came before it is of the recording still.
            next = follow(self.orders.recv_timeout(PACE), &mut clock);
        };
        drop(sides);
        let taken = taken.into_iter().flatten().collect();
        self.save(&id, taken, clock.length(Instant::now()), why)
    }

    /// All that a side has given since the last time; nothing comes after `Lost`.
    fn waiting<L>(&self, side: &Side<M, L>) -> Vec<Sound> {
        let mut sounds = Vec::new();
        let Side::Open { sound, .. } = side else {
            return sounds;
        };
        loop {
            let next = match sound.try_recv() {
                Ok(next) => (self.sound)(next),
                Err(TryRecvError::Empty) => return sounds,
                Err(TryRecvError::Disconnected) => Sound::Lost,
            };
            let lost = matches!(next, Sound::Lost);
            sounds.push(next);
            if lost {
                return sounds;
            }
        }
    }

    /// Writes what a side has given. Its track begins with it, empty at first.
    fn take(
        &self,
        id: &str,
        kind: Kind,
        track: Track,
        taken: &mut Option<Taken>,
        sounds: &[Sound],
        clock: &Clock,
    ) -> io::Result<()> {
        let taken = match taken {
            Some(taken) => taken,
            None => taken.insert(Taken {
                track,
                writer: TrackWriter::create(&self.calls.track(id, track)?)?,
                told: None,
            }),
        };
        for sound in sounds {
            let Sound::Heard { at, samples } = sound else {
                break;
            };
            for (place, part) in clock.parts(*at, samples) {
                taken.writer.write(place, part)?;
                let loudness = loudness(part);
                if kind == Kind::Note {
                    (self.tell)(Recorded::Level(loudness));
                }
                let quiet = taken.told.is_some_and(|told| told.elapsed() < SECOND);
                if !quiet && loudness > HEARD {
                    taken.told = Some(Instant::now());
                    (self.tell)(Recorded::Heard(taken.track));
                }
            }
        }
        Ok(())
    }

    fn save(&self, id: &str, taken: Vec<Taken>, length: Duration, why: Why) -> Ended {
        let mut seconds = 0.0_f64;
        let mut failed = None;
        for mut side in taken {
            // The silence at the end of a side is a part of it too.
            let last = length.saturating_sub(Duration::from_secs_f64(1.0 / RATE));
            let silence = side.writer.write(last, &[0.0]);
            // The next start puts right what is not finished.
            let there = side.writer.length();
            let finished = side.writer.finish();
            seconds = seconds.max(there.as_secs_f64());
            failed = failed.or(silence.err()).or(finished.err());
        }
        let saved = self.calls.change(id, |call| {
            call.seconds = seconds;
            call.state = State::Waiting;
        });
        let why = match (why, failed) {
            // It ended well, but not all of it is surely on the disk.
            (Why::Asked | Why::SourcesLost, Some(e)) => of_the_disk(e.kind()),
            (why, _) => why,
        };
        match saved {
            Ok(_) => Ended::Saved {
                id: id.to_string(),
                why,
            },
            Err(e) => Ended::Disk(e.kind()),
        }
    }
}

fn of_the_disk(kind: io::ErrorKind) -> Why {
    match kind {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Why::SpaceOver,
        kind => Why::Disk(kind),
    }
}

/// Sets the clock by the orders, up to the one that ends the recording.
fn follow(orders: impl IntoIterator<Item = Order>, clock: &mut Clock) -> Option<Next> {
    for order in orders {
        match order {
            Order::Pause(now) => clock.pause(now),
            Order::Resume(now) => clock.resume(now),
            Order::Stop(now) => {
                clock.pause(now);
                return Some(Next::Stop);
            }
            Order::Discard => return Some(Next::Discard),
        }
    }
    None
}

fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests;
