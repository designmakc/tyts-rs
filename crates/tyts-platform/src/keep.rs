//! A device of the system kept open while it is wanted, whatever happens to it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use cpal::{DeviceId, ErrorKind};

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

/// Our end of an open device: what it speaks into. Each opening has its own.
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
