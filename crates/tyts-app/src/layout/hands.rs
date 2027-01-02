//! The thread that carries out what the typist decides: it switches, presses and asks, while the
//! hook goes on hearing.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tyts_layout::{Front, Press, Told};

use super::hook::{Batch, Job, Place, Task, Went, note_held, split};

const TICK: Duration = Duration::from_millis(100);
/// How long the clock goes on after the person's last key: longer than anything the typist waits
/// for.
const AWAKE: Duration = Duration::from_secs(6);
/// The hook answers sooner, or not at all.
const ANSWER: Duration = Duration::from_millis(500);
/// How long after each refusal keys are pressed again. All of it is less than `HOLD_MS`, while newer
/// keys are kept; a key to be let go types nothing and has as long once more.
const AGAIN: [Duration; 3] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
];

/// What the thread works with: the system, or a test's.
pub trait Hands: Send + 'static {
    fn switch(&mut self, window: u64, id: &str);
    /// An error: how many of the first went.
    fn press(&mut self, keys: &[Press]) -> Result<(), usize>;
    /// What the keys go to.
    fn front(&mut self) -> Front;
    /// Keys of the person's did not reach the program and never will.
    fn lost(&mut self);
    /// The answer goes to the hook as `Task::Field`.
    fn ask(&mut self, question: u32);
    fn convert(&mut self, cycle: Vec<u16>, now: Option<u16>);
    fn tell(&mut self, told: Told);
    /// To the hook.
    fn send(&mut self, task: Task);
}

/// The ends for the hook, and the thread. It ends when the hook lets go of the first.
pub fn start(hands: impl Hands) -> (Sender<Job>, Sender<Vec<Job>>, JoinHandle<()>) {
    let (jobs, orders) = channel();
    let (due, answers) = channel();
    let thread = thread::spawn(move || {
        Desk {
            hands,
            orders,
            answers,
            refused: false,
            held: Vec::new(),
            awake: None,
        }
        .work();
    });
    (jobs, due, thread)
}

struct Desk<H> {
    hands: H,
    orders: Receiver<Job>,
    /// The system took no keys the last time: one try is enough now.
    refused: bool,
    /// Down in the program, as far as is known here: letting one go once too often does no harm.
    held: Vec<u16>,
    answers: Receiver<Vec<Job>>,
    /// Until when the clock goes.
    awake: Option<Instant>,
}

impl<H: Hands> Desk<H> {
    fn work(mut self) {
        let mut tick = Instant::now() + TICK;
        loop {
            let now = Instant::now();
            if self.awake.is_some_and(|until| now >= until) {
                self.awake = None;
            }
            let job = if self.awake.is_some() {
                let left = tick.saturating_duration_since(now);
                self.orders.recv_timeout(left)
            } else {
                let job = self.orders.recv();
                job.map_err(|_| RecvTimeoutError::Disconnected)
            };
            // An answer that came too late to be waited for.
            while let Ok(jobs) = self.answers.try_recv() {
                self.carry_out_all(jobs);
            }
            match job {
                Ok(job) => {
                    if self.awake.is_none() {
                        tick = Instant::now() + TICK;
                    }
                    self.awake = Some(Instant::now() + AWAKE);
                    self.carry_out(job);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.awake.is_some() && Instant::now() >= tick {
                self.hands.send(Task::Tick);
                tick = Instant::now() + TICK;
            }
        }
    }

    fn carry_out_all(&mut self, jobs: Vec<Job>) {
        for job in jobs {
            self.carry_out(job);
        }
    }

    fn carry_out(&mut self, job: Job) {
        match job {
            Job::Switch { window, id } => self.hands.switch(window, &id),
            Job::Press(batch) => {
                let number = batch.number;
                let went = self.press_batch(batch);
                self.hands.send(Task::Pressed(number, went));
            }
            Job::Ask(question) => self.hands.ask(question),
            Job::Due => {
                self.hands.send(Task::Due);
                if let Ok(jobs) = self.answers.recv_timeout(ANSWER) {
                    self.carry_out_all(jobs);
                }
            }
            Job::Convert { cycle, now } => self.hands.convert(cycle, now),
            Job::Tell(told) => self.hands.tell(told),
            Job::Awake => {}
        }
    }

    fn press_batch(&mut self, batch: Batch) -> Went {
        for vk in batch.held {
            note_held(&mut self.held, vk, true);
        }
        let (mut keys, mut lost) = split(batch.left, &self.held);
        keys.extend(batch.keys);
        let mut went = self.press(keys, &batch.place);
        if !lost.is_empty() {
            if lost.iter().any(types) {
                self.hands.lost();
            }
            went.whole = false;
            lost.append(&mut went.lost);
            went.lost = lost;
        }
        went
    }

    /// `Hands::press`, and what is down after it is known.
    fn try_keys(&mut self, keys: &[Press]) -> Result<(), usize> {
        let pressed = self.hands.press(keys);
        let sent = pressed.err().unwrap_or(keys.len());
        for key in keys.iter().take(sent) {
            if let &Press::Again { vk, down } = key {
                note_held(&mut self.held, vk, down);
            }
        }
        pressed
    }

    /// They are this thread's until the system has them. What it did not take is pressed again while
    /// the typist keeps newer keys. Nothing is once the person is elsewhere, or a newer key went by.
    fn press(&mut self, mut keys: Vec<Press>, place: &Place) -> Went {
        if !keys.iter().any(types) {
            return self.finish(keys, true, false);
        }
        let window = place.window.unwrap_or_else(|| self.hands.front().window);
        let tries = if self.refused { 0 } else { AGAIN.len() };
        let mut pauses = AGAIN.iter().take(tries);
        let mut began = false;
        let mut whole = true;
        let mut cut = false;
        loop {
            let elsewhere = place.is_left() || self.hands.front().window != window;
            if elsewhere || place.is_overtaken() {
                return self.leave(keys, cut);
            }
            let Err(sent) = self.try_keys(&keys) else {
                self.refused = false;
                if cut {
                    self.hands.lost();
                }
                return Went {
                    mark: true,
                    whole: whole && !cut,
                    ..Went::default()
                };
            };
            began |= sent > 0;
            // The last that went may be only begun, and then the end of a text is gone.
            let last = keys.drain(..sent.min(keys.len())).next_back();
            cut |= matches!(last, Some(Press::Text(_)));
            if !began {
                // Nothing is erased yet: the word stays as typed.
                let all = keys.len();
                keys.retain(|key| matches!(key, Press::Again { .. }));
                whole &= keys.len() == all;
            }
            if keys.is_empty() {
                if cut {
                    self.hands.lost();
                }
                return Went::default();
            }
            if !keys.iter().any(types) {
                return self.finish(keys, whole, cut);
            }
            let next = pauses.next();
            let Some(&pause) = next.filter(|&&p| Instant::now() + p < place.until) else {
                self.refused = true;
                return self.leave(keys, cut);
            };
            thread::sleep(pause);
        }
    }

    /// Nothing is left but keys to let go, or the mark alone. `cut`: a text before them may lack
    /// its end.
    fn finish(&mut self, ups: Vec<Press>, whole: bool, cut: bool) -> Went {
        let (mark, held) = self.let_go(ups);
        if cut || !held.is_empty() {
            self.hands.lost();
        }
        Went {
            mark,
            whole: whole && mark && !cut,
            lost: held,
        }
    }

    /// Gives keys up, and tells the person. One the program holds is let go all the same.
    fn leave(&mut self, keys: Vec<Press>, cut: bool) -> Went {
        let (ups, mut lost) = split(keys, &self.held);
        let (mark, held) = if ups.is_empty() {
            (false, ups)
        } else {
            self.let_go(ups)
        };
        if cut || !held.is_empty() || lost.iter().any(types) {
            self.hands.lost();
        }
        lost.extend(held);
        Went {
            mark,
            whole: false,
            lost,
        }
    }

    /// Lets keys go wherever the person is: that types nothing, and one left down would stay so
    /// for all programs. Whether the mark went, and the keys the system did not take to the last.
    fn let_go(&mut self, mut ups: Vec<Press>) -> (bool, Vec<Press>) {
        let mut pauses = AGAIN.iter();
        loop {
            let Err(sent) = self.try_keys(&ups) else {
                self.refused = false;
                return (true, Vec::new());
            };
            ups.drain(..sent.min(ups.len()));
            if ups.is_empty() {
                return (false, ups);
            }
            let Some(&pause) = pauses.next() else {
                self.refused = true;
                return (false, ups);
            };
            thread::sleep(pause);
        }
    }
}

/// Whether anything is there after it: a key let go types nothing.
fn types(key: &Press) -> bool {
    !matches!(key, Press::Again { down: false, .. })
}
