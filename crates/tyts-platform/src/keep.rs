//! A device of the system kept open while it is wanted, whatever happens to it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use cpal::{DeviceId, ErrorKind, SampleFormat};

use crate::MicError;
use crate::microphone::trouble;

pub struct Pace {
    /// How often the default device is looked at.
    pub look: Duration,
    /// How long a device may take to open, all tries together.
    pub patience: Duration,
    /// The pause between the tries.
    pub again: Duration,
}

pub const PACE: Pace = Pace {
    look: Duration::from_secs(1),
    patience: Duration::from_secs(5),
    again: Duration::from_millis(100),
};

/// Whether a device's samples can be of this format: both systems give nothing else by default.
pub fn can_be(format: SampleFormat) -> Result<(), ErrorKind> {
    match format {
        SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 => Ok(()),
        _ => Err(ErrorKind::UnsupportedConfig),
    }
}

pub struct Device<O, D> {
    /// Gives what keeps the device open.
    pub open: O,
    /// Which device is the system's default one now. It may hang, as the opening may.
    pub default: D,
    /// Its sound goes all the time, so when it does not, it hangs.
    pub never_quiet: bool,
}

/// The numbers are of the openings.
enum Event {
    /// With the default device just before it.
    Opened(u32, Option<DeviceId>),
    Failed(u32, ErrorKind),
    /// The default device, asked while that opening was the last.
    Default(u32, Option<DeviceId>),
    /// The `Kept` is dropped.
    Close,
}

/// Where an open device tells that it failed.
#[derive(Clone)]
pub struct Fails {
    tell: Sender<Event>,
    number: u32,
}

impl Fails {
    pub fn fail(&self, kind: ErrorKind) {
        // A hitch, a wish for a faster thread and a new route: the sound goes on.
        if !matches!(
            kind,
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
        ) {
            let _ = self.tell.send(Event::Failed(self.number, kind)); // no one listens any more
        }
    }
}

/// Our end of an open device: what it speaks into or plays from. Each opening has its own.
pub trait End: Clone + Send + 'static {
    /// What all the openings share.
    type Shared: Send + 'static;

    fn new(shared: &Self::Shared, fails: Fails) -> Self;

    /// Whether it is not closed yet.
    fn is_wanted(&self) -> bool;

    /// When its sound last went.
    fn idle(&self, now: Instant) -> Option<Instant>;

    /// The device is not needed any more, and may be hanging: it gets nothing more out of this.
    fn close(&self);

    /// There is no device, and there will be none.
    fn lost(shared: &Self::Shared, pace: &Pace);
}

/// Has the device kept open until it is dropped, and dropping waits for no one.
pub struct Kept {
    tell: Sender<Event>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = self.tell.send(Event::Close); // it has ended already
    }
}

/// Returns when the device is open, or when the patience is over.
pub fn keep<E, S, O, D>(
    device: Device<O, D>,
    pace: Pace,
    shared: E::Shared,
) -> Result<Kept, MicError>
where
    E: End,
    S: 'static,
    O: Fn(&E) -> Result<S, ErrorKind> + Send + Sync + 'static,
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
    let mut keeper = Keeper::<E, O, D> {
        device,
        ask,
        asked: None,
        pace,
        shared,
        tell: tell.clone(),
        events,
        number: 0,
    };
    let kept = Kept { tell };
    let (started, starts) = channel();
    thread::Builder::new()
        .name("tyts-keep".into())
        .spawn(move || match keeper.opened(true) {
            Ok(open) => {
                let _ = started.send(Ok(())); // then it is dropped, and `Close` came
                keeper.keep(open);
            }
            Err(why) => {
                let _ = started.send(Err(why));
            }
        })
        .map_err(|_| trouble(ErrorKind::ResourceExhausted))?;
    let late = || Err(Some(too_late()));
    match starts.recv().unwrap_or_else(|_| late()) {
        Ok(()) => Ok(kept),
        Err(why) => Err(why.unwrap_or_else(too_late)),
    }
}

fn too_late() -> MicError {
    MicError::System("The device did not open in time.".into())
}

/// Keeps a device open, on a thread of its own.
struct Keeper<E: End, O, D> {
    device: Arc<Device<O, D>>,
    /// Asks for the default device.
    ask: Sender<u32>,
    /// Since when there is no answer. Nothing more is asked until it comes.
    asked: Option<Instant>,
    pace: Pace,
    shared: E::Shared,
    tell: Sender<Event>,
    events: Receiver<Event>,
    number: u32,
}

/// A device that is open. Dropped, it is no longer used, and closed when it will.
struct Open<E: End> {
    end: E,
    /// Gone, it tells the device's thread to close the device.
    _wanted: Sender<()>,
    /// The default device when it was opened.
    id: Option<DeviceId>,
    since: Instant,
}

impl<E: End> Drop for Open<E> {
    fn drop(&mut self) {
        self.end.close();
    }
}

impl<E, S, O, D> Keeper<E, O, D>
where
    E: End,
    S: 'static,
    O: Fn(&E) -> Result<S, ErrorKind> + Send + Sync + 'static,
    D: Fn() -> Option<DeviceId> + Send + Sync + 'static,
{
    /// Opens the default device, in as many tries as there is time for. At the start only a
    /// device that changed meanwhile is tried again. The error is `None` when it was dropped.
    fn opened(&mut self, at_start: bool) -> Result<Open<E>, Option<MicError>> {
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
    fn begin(&mut self) -> Result<Open<E>, ErrorKind> {
        self.number += 1;
        let (wanted, wants) = channel::<()>();
        let fails = Fails {
            tell: self.tell.clone(),
            number: self.number,
        };
        let end = E::new(&self.shared, fails.clone());
        let (device, its) = (Arc::clone(&self.device), end.clone());
        thread::Builder::new()
            .name("tyts-sound".into())
            .spawn(move || {
                // Asked before: a change meanwhile is seen at the next look.
                let id = (device.default)();
                if !its.is_wanted() {
                    return; // given up meanwhile
                }
                match (device.open)(&its) {
                    Ok(_stream) => {
                        let _ = fails.tell.send(Event::Opened(fails.number, id)); // no one waits
                        let _ = wants.recv(); // until it is not wanted
                    }
                    Err(kind) => fails.fail(kind),
                }
            })
            .map_err(|_| ErrorKind::ResourceExhausted)?;
        Ok(Open {
            end,
            _wanted: wanted,
            id: None, // it comes with `Opened`
            since: Instant::now(),
        })
    }

    fn keep(&mut self, mut open: Open<E>) {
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
                    let last = open.end.idle(now).unwrap_or(open.since);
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

    fn lost(&self) {
        E::lost(&self.shared, &self.pace);
    }
}

#[cfg(test)]
pub mod fake {
    use std::f32::consts::TAU;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};

    use super::*;

    pub const PACE: Pace = Pace {
        look: Duration::from_millis(20),
        patience: Duration::from_millis(400),
        again: Duration::from_millis(5),
    };

    pub const LONG: Duration = Duration::from_secs(5);

    /// How much of `hz` there is in the sound: the amplitude of such a sine.
    pub fn amount(sound: &[f32], hz: f32, rate: usize) -> f32 {
        let (mut sin, mut cos) = (0.0, 0.0);
        for (i, x) in sound.iter().enumerate() {
            let at = TAU * hz * i as f32 / rate as f32;
            sin += x * at.sin();
            cos += x * at.cos();
        }
        2.0 * (sin * sin + cos * cos).sqrt() / sound.len() as f32
    }

    /// What hangs while it is shut.
    #[derive(Default)]
    pub struct Gate {
        shut: Mutex<bool>,
        /// Only who asks from time to time hangs, and not who opens.
        pub opening_is_free: AtomicBool,
        moved: Condvar,
        /// How many hang now, and how many ever came.
        pub inside: AtomicUsize,
        pub came: AtomicUsize,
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

        pub fn shut(&self, shut: bool) {
            *self.shut.lock().unwrap() = shut;
            self.moved.notify_all();
        }

        /// Shuts it and waits until someone hangs in it.
        pub fn catch(&self) {
            self.shut(true);
            let by = Instant::now() + LONG;
            while self.inside.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < by, "no one asks");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// A device under the test's hand.
    pub struct Fake<E> {
        /// Passed by whoever asks for the default device.
        pub gate: Arc<Gate>,
        /// Which device is the default one.
        pub id: Arc<AtomicUsize>,
        pub opened: Arc<AtomicUsize>,
        pub closed: Arc<AtomicUsize>,
        pub ends: Arc<Mutex<Vec<E>>>,
        opens: Arc<dyn Fn(usize) -> Result<(), ErrorKind> + Send + Sync>,
        pub closes: Arc<dyn Fn() + Send + Sync>,
    }

    impl<E> Clone for Fake<E> {
        fn clone(&self) -> Fake<E> {
            Fake {
                gate: Arc::clone(&self.gate),
                id: Arc::clone(&self.id),
                opened: Arc::clone(&self.opened),
                closed: Arc::clone(&self.closed),
                ends: Arc::clone(&self.ends),
                opens: Arc::clone(&self.opens),
                closes: Arc::clone(&self.closes),
            }
        }
    }

    pub struct Stream<E>(Fake<E>);

    impl<E> Drop for Stream<E> {
        fn drop(&mut self) {
            (self.0.closes)();
            self.0.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl<E: End + Sync> Fake<E> {
        /// `opens` gets how many times it was opened before.
        pub fn new(
            opens: impl Fn(usize) -> Result<(), ErrorKind> + Send + Sync + 'static,
        ) -> Fake<E> {
            Fake {
                gate: Arc::default(),
                id: Arc::default(),
                opened: Arc::default(),
                closed: Arc::default(),
                ends: Arc::default(),
                opens: Arc::new(opens),
                closes: Arc::new(|| {}),
            }
        }

        /// `takes` is what the device does with its end once it is open.
        pub fn open(
            &self,
            takes: impl Fn(&E) -> Result<(), ErrorKind> + Send + Sync + 'static,
        ) -> impl Fn(&E) -> Result<Stream<E>, ErrorKind> + Send + Sync + 'static {
            let fake = self.clone();
            move |end: &E| {
                (fake.opens)(fake.opened.fetch_add(1, Ordering::SeqCst))?;
                takes(end)?;
                fake.ends.lock().unwrap().push(end.clone());
                Ok(Stream(fake.clone()))
            }
        }

        pub fn default(&self) -> impl Fn() -> Option<DeviceId> + Send + Sync + 'static {
            let (id, gate) = (Arc::clone(&self.id), Arc::clone(&self.gate));
            move || {
                let now = id.load(Ordering::SeqCst).to_string();
                gate.pass();
                Some(DeviceId::new(cpal::default_host().id(), now))
            }
        }

        /// Our end of the device opened as number `i`.
        pub fn end(&self, i: usize) -> E {
            self.ends.lock().unwrap()[i].clone()
        }

        /// Waits until no thread has the device: each would hold the gate.
        pub fn is_left(&self) {
            let by = Instant::now() + LONG;
            while Arc::strong_count(&self.gate) > 1 {
                assert!(Instant::now() < by, "a thread is still there");
                thread::sleep(PACE.look);
            }
        }

        pub fn has(&self, opened: usize, closed: usize) {
            let by = Instant::now() + Duration::from_secs(5);
            let now = || {
                let ends = self.ends.lock().unwrap().len();
                (ends, self.closed.load(Ordering::SeqCst))
            };
            while now() != (opened, closed) {
                assert!(Instant::now() < by, "{:?}, not {opened}, {closed}", now());
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}
