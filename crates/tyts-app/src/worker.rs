//! The thread that records, recognizes and types, one phrase at a time.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use tyts_core::Lang;
use tyts_platform::{Landed, MicError, Microphone, PasteError, Paster};
use tyts_speech::{Speech, SpeechError};

use crate::dictation::Trouble;
use crate::models::models_dir;

/// The longest phrase.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long the models stay in memory without a phrase.
const REST: Duration = Duration::from_secs(10 * 60);
/// How long the end of a worker waits for the clipboard to be given back.
pub const GIVING_BACK: Duration = Duration::from_secs(1);
/// How often a recording is looked at.
const LOOK: Duration = Duration::from_millis(50);

/// What the thread tells.
#[derive(Debug, PartialEq)]
pub enum Told {
    /// The microphone hears.
    Opened,
    /// The recording ended by itself: the limit, or the microphone is gone. What was heard is there.
    Ended,
    Heard(String),
    Failed(Trouble),
    /// Whether a program took the text.
    Typed(bool),
    /// Whether the text is on the clipboard. The number is not a phrase's: see `copy`.
    Copied(bool),
    /// The clipboard is as the person had it. The number is for `given_back`.
    GivenBack,
}

/// What the words of a phrase are looked for with.
pub struct Wanted {
    /// The person's languages, the native one first.
    pub among: Vec<Lang>,
    pub hints: Vec<String>,
}

enum Order {
    Open(u64),
    Finish(u64, Wanted),
    Drop,
    Paste(u64, String),
    Copy(u64, String),
    GiveBack(u64),
}

/// What is done with the clipboard.
enum Clip<'a> {
    /// True: a program took the text.
    Paste(&'a str),
    /// To stay there. True: it is there.
    Copy(&'a str),
    /// What the person had there goes back at once.
    GiveBack,
}

type Recognize<S> = Box<dyn FnMut(&S, &[f32], &Wanted) -> Result<String, Trouble> + Send>;

/// What the thread works with: a microphone `M` and loaded models `S`.
struct Parts<M, S> {
    open: Box<dyn FnMut() -> Result<M, Trouble> + Send>,
    ended: fn(&M) -> bool,
    level: fn(&M) -> f32,
    finish: fn(M) -> Vec<f32>,
    load: fn() -> Result<S, Trouble>,
    recognize: Recognize<S>,
    clip: Box<dyn FnMut(Clip) -> bool + Send>,
}

pub struct Worker {
    orders: Option<Sender<Order>>,
    /// The phrase the person is waiting for. What concerns another is thrown away.
    current: Arc<AtomicU64>,
    /// The bits of an f32: how loud it is now, 0 when nothing is recorded.
    level: Arc<AtomicU32>,
    /// How many times the clipboard was borrowed, and how many of them are known to be over.
    borrowed: Cell<u64>,
    returned: Cell<u64>,
    /// Ends with the thread.
    alive: Receiver<()>,
}

impl Worker {
    /// `tell` gets what happened and the number of its phrase: see `is_current`.
    pub fn start(tell: impl Fn(u64, Told) + Send + 'static) -> Worker {
        #[cfg(debug_assertions)]
        if let Some(file) = std::env::var_os("TYTS_RS_SOUND") {
            let open = move || sound_of(&file).ok_or(Trouble::NoMicrophone);
            return Worker::with(parts(open, |_| false, |_| 0.3, |sound| sound), REST, tell);
        }
        let open = || Microphone::start(LIMIT).map_err(no_microphone);
        let ended = |m: &Microphone| m.ended().is_some();
        Worker::with(
            parts(open, ended, Microphone::level, Microphone::finish),
            REST,
            tell,
        )
    }

    /// `rest`: how long the models stay without a phrase.
    fn with<M: 'static, S: Send + 'static>(
        parts: Parts<M, S>,
        rest: Duration,
        tell: impl Fn(u64, Told) + Send + 'static,
    ) -> Worker {
        let (orders, receiver) = channel();
        let (living, alive) = channel();
        let current = Arc::<AtomicU64>::default();
        let phrase = Arc::clone(&current);
        let level = Arc::<AtomicU32>::default();
        let loud = Arc::clone(&level);
        thread::spawn(move || {
            // Declared first, dropped last: after the clipboard is given back.
            let _living: Sender<()> = living;
            Desk {
                parts,
                models: Models::Away,
                used: Instant::now(),
                microphone: None,
                current: phrase,
                level: loud,
                tell,
            }
            .work(&receiver, rest);
        });
        Worker {
            orders: Some(orders),
            current,
            level,
            borrowed: Cell::new(0),
            returned: Cell::new(0),
            alive,
        }
    }

    /// How loud the microphone hears now, 0 to 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Starts a phrase.
    pub fn open(&self) {
        self.order(Order::Open(self.next()));
    }

    pub fn finish(&self, wanted: Wanted) {
        self.order(Order::Finish(self.current.load(Ordering::SeqCst), wanted));
    }

    /// Nothing more is told of the phrase.
    pub fn give_up(&self) {
        self.next();
        self.order(Order::Drop);
    }

    pub fn paste(&self, text: String) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Paste(self.next(), text));
    }

    /// The phrase was typed without the thread, in a window of Tyts: the number to tell of it with.
    pub fn typed_here(&self) -> u64 {
        self.next()
    }

    /// Copies a text for good. `number` comes back with `Told::Copied`; the phrase goes on.
    pub fn copy(&self, number: u64, text: String) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Copy(number, text));
    }

    /// Whether the main thread may use the clipboard: on a Mac two threads that do may crash Tyts.
    pub fn clipboard_is_free(&self) -> bool {
        self.returned.get() == self.borrowed.get()
    }

    /// Asks for the clipboard; `Told::GivenBack` answers.
    pub fn free_clipboard(&self) {
        self.order(Order::GiveBack(self.borrowed.get()));
    }

    pub fn given_back(&self, number: u64) {
        self.returned.set(number);
    }

    /// Whether it is told of the phrase the person is waiting for.
    pub fn is_current(&self, phrase: u64) -> bool {
        self.current.load(Ordering::SeqCst) == phrase
    }

    fn next(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn order(&self, order: Order) {
        if let Some(orders) = &self.orders {
            // The thread ends only with the worker.
            let _ = orders.send(order);
        }
    }
}

impl Drop for Worker {
    /// Waits for the clipboard to be given back, but not for a microphone or models that are slow.
    fn drop(&mut self) {
        self.orders = None;
        let _ = self.alive.recv_timeout(GIVING_BACK);
    }
}

enum Models<S> {
    Away,
    Loading(Receiver<Result<S, Trouble>>),
    Here(S),
}

impl<S> Models<S> {
    /// Takes what the loading thread has given, `wait`ing for it or not. The error leaves them away.
    fn settle(&mut self, wait: bool) -> Result<(), Trouble> {
        let Models::Loading(loaded) = self else {
            return Ok(());
        };
        let loaded = if wait {
            loaded.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            loaded.try_recv()
        };
        let (models, answer) = match loaded {
            Err(TryRecvError::Empty) => return Ok(()),
            Ok(Ok(models)) => (Models::Here(models), Ok(())),
            Ok(Err(why)) => (Models::Away, Err(why)),
            // The loading thread broke.
            Err(TryRecvError::Disconnected) => (Models::Away, Err(Trouble::NoModel)),
        };
        *self = models;
        answer
    }
}

struct Open<M> {
    phrase: u64,
    microphone: M,
    ended: bool,
}

/// The thread's own.
struct Desk<M, S, T> {
    parts: Parts<M, S>,
    models: Models<S>,
    /// When a phrase last needed the models.
    used: Instant,
    microphone: Option<Open<M>>,
    current: Arc<AtomicU64>,
    level: Arc<AtomicU32>,
    tell: T,
}

impl<M, S: Send + 'static, T: Fn(u64, Told)> Desk<M, S, T> {
    fn work(mut self, orders: &Receiver<Order>, rest: Duration) {
        loop {
            let order = if self.microphone.is_some() {
                orders.recv_timeout(LOOK)
            } else if matches!(self.models, Models::Away) {
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                orders.recv_timeout(rest.saturating_sub(self.used.elapsed()))
            };
            if !matches!(order, Err(_) | Ok(Order::Copy(..) | Order::GiveBack(_))) {
                // The recording does not go on.
                self.hears(0.0);
            }
            match order {
                Ok(Order::Open(phrase)) => self.open(phrase),
                Ok(Order::Finish(phrase, wanted)) => self.finish(phrase, &wanted),
                Ok(Order::Drop) => self.microphone = None,
                Ok(Order::Paste(phrase, text)) => {
                    let landed = (self.parts.clip)(Clip::Paste(&text));
                    (self.tell)(phrase, Told::Typed(landed));
                }
                Ok(Order::Copy(number, text)) => {
                    let copied = (self.parts.clip)(Clip::Copy(&text));
                    (self.tell)(number, Told::Copied(copied));
                }
                Ok(Order::GiveBack(number)) => {
                    (self.parts.clip)(Clip::GiveBack);
                    (self.tell)(number, Told::GivenBack);
                }
                Err(RecvTimeoutError::Timeout) if self.microphone.is_some() => self.look(),
                Err(RecvTimeoutError::Timeout) => self.models = Models::Away,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn hears(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    fn gone(&self, phrase: u64) -> bool {
        self.current.load(Ordering::SeqCst) != phrase
    }

    fn open(&mut self, phrase: u64) {
        if self.gone(phrase) {
            return;
        }
        self.used = Instant::now();
        // They are tried again if they failed before.
        let _ = self.models.settle(false);
        if matches!(self.models, Models::Away) {
            let (give, loaded) = channel();
            let load = self.parts.load;
            thread::spawn(move || give.send(load()));
            self.models = Models::Loading(loaded);
        }
        match (self.parts.open)() {
            // The microphone closes here if the phrase was given up meanwhile.
            Ok(_) if self.gone(phrase) => {}
            Ok(microphone) => {
                self.microphone = Some(Open {
                    phrase,
                    microphone,
                    ended: false,
                });
                (self.tell)(phrase, Told::Opened);
            }
            Err(why) => (self.tell)(phrase, Told::Failed(why)),
        }
    }

    /// While recording, from time to time.
    fn look(&mut self) {
        let failed = self.models.settle(false).err();
        let Some(open) = &mut self.microphone else {
            return;
        };
        if let Some(why) = failed {
            let phrase = open.phrase;
            self.microphone = None;
            (self.tell)(phrase, Told::Failed(why));
        } else if !open.ended && (self.parts.ended)(&open.microphone) {
            open.ended = true;
            (self.tell)(open.phrase, Told::Ended);
        }
        let level = self.microphone.as_ref();
        self.hears(level.map_or(0.0, |open| (self.parts.level)(&open.microphone)));
    }

    fn finish(&mut self, phrase: u64, wanted: &Wanted) {
        let Some(open) = self.microphone.take() else {
            return;
        };
        if self.gone(phrase) {
            return;
        }
        let sound = (self.parts.finish)(open.microphone);
        let told = match self.words(&sound, wanted) {
            Ok(text) => Told::Heard(text),
            Err(why) => Told::Failed(why),
        };
        self.used = Instant::now();
        (self.tell)(phrase, told);
    }

    fn words(&mut self, sound: &[f32], wanted: &Wanted) -> Result<String, Trouble> {
        self.models.settle(true)?;
        let Models::Here(models) = &self.models else {
            return Err(Trouble::NoModel);
        };
        let recognize = &mut self.parts.recognize;
        // A fault in the recognizer must cost one phrase, not dictation until Tyts is started again.
        let words = catch_unwind(AssertUnwindSafe(|| recognize(models, sound, wanted)));
        words.unwrap_or_else(|_| {
            self.models = Models::Away;
            Err(Trouble::NoModel)
        })
    }
}

fn parts<M>(
    open: impl FnMut() -> Result<M, Trouble> + Send + 'static,
    ended: fn(&M) -> bool,
    level: fn(&M) -> f32,
    finish: fn(M) -> Vec<f32>,
) -> Parts<M, Speech> {
    let mut paster = None;
    Parts {
        open: Box::new(open),
        ended,
        level,
        finish,
        load,
        recognize: Box::new(recognize),
        clip: Box::new(move |clip| {
            let (done, what) = match clip {
                Clip::Paste(text) => {
                    let landed = with(&mut paster, |p| p.paste(text));
                    (landed.map(|l| l == Landed::Read), "typed")
                }
                Clip::Copy(text) => (with(&mut paster, |p| p.copy(text)).map(|()| true), "copied"),
                Clip::GiveBack => {
                    paster = None;
                    (Ok(true), "given back")
                }
            };
            done.unwrap_or_else(|e| {
                eprintln!("tyts: a phrase was not {what}: {e:?}");
                false
            })
        }),
    }
}

fn no_microphone(e: MicError) -> Trouble {
    match e {
        MicError::NotAllowed => Trouble::MicrophoneDenied,
        MicError::NoDevice => Trouble::NoMicrophone,
        MicError::Silent => Trouble::MicrophoneSilent,
        MicError::System(why) => {
            eprintln!("tyts: the microphone did not open: {why}");
            Trouble::NoMicrophone
        }
    }
}

fn load() -> Result<Speech, Trouble> {
    let Some(dir) = models_dir() else {
        eprintln!("tyts: no speech models beside the program");
        return Err(Trouble::NoModel);
    };
    Speech::load(&dir, num_cpus::get_physical().clamp(1, 4)).map_err(no_model)
}

fn recognize(speech: &Speech, sound: &[f32], wanted: &Wanted) -> Result<String, Trouble> {
    let hints: Vec<&str> = wanted.hints.iter().map(String::as_str).collect();
    let pieces = speech
        .phrase(sound, &wanted.among, &hints)
        .map_err(no_model)?;
    let texts: Vec<String> = pieces.iter().map(|p| tyts_speech::text(&p.words)).collect();
    Ok(texts.join(" "))
}

fn no_model(e: SpeechError) -> Trouble {
    eprintln!("tyts: {e}");
    Trouble::NoModel
}

fn with<A>(
    paster: &mut Option<Paster>,
    work: impl FnOnce(&Paster) -> Result<A, PasteError>,
) -> Result<A, PasteError> {
    work(match paster {
        Some(paster) => paster,
        None => paster.insert(Paster::start()?),
    })
}

/// Raw `f32` samples, 16 kHz, one channel: for trying Tyts without a voice.
#[cfg(any(debug_assertions, test))]
fn sound_of(file: &std::ffi::OsStr) -> Option<Vec<f32>> {
    let bytes = std::fs::read(file).ok()?;
    let (samples, _) = bytes.as_chunks();
    Some(samples.iter().map(|s| f32::from_le_bytes(*s)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// A microphone, models and a program that do as a test says.
    struct Bench {
        worker: Worker,
        told: Receiver<(u64, Told)>,
        /// Lets the microphone open, or fail.
        opens: Sender<Result<Mic, Trouble>>,
        ended: Arc<AtomicBool>,
        typed: Arc<Mutex<Vec<String>>>,
    }

    struct Mic {
        ended: Arc<AtomicBool>,
        closed: Arc<AtomicUsize>,
        sound: Vec<f32>,
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    const WAIT: Duration = Duration::from_secs(5);
    const LONG: Duration = Duration::from_secs(600);

    impl Bench {
        fn new<S: Send + 'static>(
            rest: Duration,
            load: fn() -> Result<S, Trouble>,
            mut recognize: impl FnMut(&[f32]) -> String + Send + 'static,
        ) -> Bench {
            let (opens, opened) = channel::<Result<Mic, Trouble>>();
            let (tell, told) = channel();
            let typed = Arc::new(Mutex::new(Vec::new()));
            let types = Arc::clone(&typed);
            let parts = Parts {
                open: Box::new(move || opened.recv().unwrap()),
                ended: |m: &Mic| m.ended.load(Ordering::SeqCst),
                level: |_| 0.5,
                finish: |mut m| std::mem::take(&mut m.sound),
                load,
                recognize: Box::new(move |_, sound, _| Ok(recognize(sound))),
                clip: Box::new(move |clip| {
                    types.lock().unwrap().push(match clip {
                        Clip::Paste(text) => text.into(),
                        Clip::Copy(text) => format!("copy {text}"),
                        Clip::GiveBack => "back".into(),
                    });
                    true
                }),
            };
            Bench {
                worker: Worker::with(parts, rest, move |n, what| tell.send((n, what)).unwrap()),
                told,
                opens,
                ended: Arc::default(),
                typed,
            }
        }

        fn mic(&self, closed: &Arc<AtomicUsize>) -> Mic {
            Mic {
                ended: Arc::clone(&self.ended),
                closed: Arc::clone(closed),
                sound: vec![0.5; 3],
            }
        }

        /// The next word about the phrase waited for.
        fn hear(&self) -> Told {
            loop {
                let (n, what) = self.told.recv_timeout(WAIT).expect("the worker is silent");
                if self.worker.is_current(n) {
                    return what;
                }
            }
        }

        fn silent(&self) -> bool {
            let quiet = self.told.recv_timeout(Duration::from_millis(200));
            quiet == Err(RecvTimeoutError::Timeout)
        }
    }

    fn wanted() -> Wanted {
        Wanted {
            among: vec![Lang::Ru],
            hints: vec![],
        }
    }

    #[test]
    fn a_phrase_is_recorded_recognized_and_typed() {
        let d = Bench::new(LONG, || Ok(()), |sound| format!("{} samples", sound.len()));
        let closed = Arc::default();
        d.worker.open();
        d.opens.send(Ok(d.mic(&closed))).unwrap();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("3 samples".into()));
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        d.worker.paste("a ".into());
        assert_eq!(d.hear(), Told::Typed(true));
        assert_eq!(*d.typed.lock().unwrap(), ["a "]);
    }

    #[test]
    fn a_copy_leaves_the_phrase_being_said_alone() {
        let d = Bench::new(LONG, || Ok(()), |_| "words".into());
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.copy(77, "old".into());
        let copied = d.told.recv_timeout(WAIT).unwrap();
        assert_eq!(copied, (77, Told::Copied(true)));
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("words".into()));
        assert_eq!(*d.typed.lock().unwrap(), ["copy old"]);
    }

    #[test]
    fn the_clipboard_is_free_when_the_last_borrowing_is_over() {
        let d = Bench::new(LONG, || Ok(()), |_| String::new());
        assert!(d.worker.clipboard_is_free());
        d.worker.paste("a".into());
        d.worker.free_clipboard();
        // Borrowed again before the answer: that answer is about the first alone.
        d.worker.paste("b".into());
        d.worker.free_clipboard();
        let mut free = vec![];
        while free.len() < 2 {
            let (number, told) = d.told.recv_timeout(WAIT).unwrap();
            if told == Told::GivenBack {
                d.worker.given_back(number);
                free.push(d.worker.clipboard_is_free());
            }
        }
        assert_eq!(free, [false, true]);
        assert_eq!(*d.typed.lock().unwrap(), ["a", "back", "b", "back"]);
    }

    #[test]
    fn a_phrase_given_up_while_the_microphone_opens_closes_it() {
        let d = Bench::new(LONG, || Ok(()), |_| "old".into());
        let (first, second) = (Arc::default(), Arc::default());
        d.worker.open();
        d.worker.give_up();
        d.worker.open();
        d.opens.send(Ok(d.mic(&first))).unwrap();
        d.opens.send(Ok(d.mic(&second))).unwrap();
        assert_eq!(d.hear(), Told::Opened);
        // The first may not have been opened at all: then the second is still to come.
        assert_eq!(second.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn words_of_a_phrase_given_up_are_not_taken_for_the_next_one() {
        let (go, wait) = channel();
        let mut n = 0;
        let d = Bench::new(
            LONG,
            || Ok(()),
            move |_| {
                wait.recv().unwrap();
                n += 1;
                format!("phrase {n}")
            },
        );
        let closed = Arc::default();
        for _ in 0..2 {
            d.opens.send(Ok(d.mic(&closed))).unwrap();
        }
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        thread::sleep(Duration::from_millis(100)); // it is being recognized
        d.worker.give_up();
        d.worker.open();
        go.send(()).unwrap();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        go.send(()).unwrap();
        assert_eq!(d.hear(), Told::Heard("phrase 2".into()));
    }

    #[test]
    fn a_recording_that_ended_by_itself_is_told_once_and_keeps_its_sound() {
        let d = Bench::new(LONG, || Ok(()), |sound| sound.len().to_string());
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        assert!(d.silent());
        d.ended.store(true, Ordering::SeqCst);
        assert_eq!(d.hear(), Told::Ended);
        assert!(d.silent());
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("3".into()));
    }

    #[test]
    fn the_level_is_told_while_recording_only() {
        let (go, wait) = channel();
        let d = Bench::new(LONG, || Ok(()), move |_| wait.recv().unwrap());
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        assert_eq!(d.worker.level(), 0.0);
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        let becomes = |level: f32| {
            let by = Instant::now() + WAIT;
            while d.worker.level() != level {
                assert!(Instant::now() < by, "it never becomes {level}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        becomes(0.5);
        d.worker.finish(wanted());
        // Already while the words are looked for.
        becomes(0.0);
        go.send(String::new()).unwrap();
    }

    #[test]
    fn a_microphone_that_does_not_open_is_told() {
        let d = Bench::new(LONG, || Ok(()), |_| String::new());
        d.opens.send(Err(Trouble::MicrophoneSilent)).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Failed(Trouble::MicrophoneSilent));
    }

    #[test]
    fn no_model_is_told_while_the_person_speaks_and_looked_for_again() {
        static TRIES: AtomicUsize = AtomicUsize::new(0);
        let load = || match TRIES.fetch_add(1, Ordering::SeqCst) {
            0 => Err(Trouble::NoModel),
            _ => Ok(()),
        };
        let d = Bench::new(LONG, load, |_| "words".into());
        let closed = Arc::default();
        for _ in 0..2 {
            d.opens.send(Ok(d.mic(&closed))).unwrap();
        }
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        assert_eq!(d.hear(), Told::Failed(Trouble::NoModel));
        assert_eq!(closed.load(Ordering::SeqCst), 1, "the microphone is off");
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("words".into()));
    }

    #[test]
    fn the_model_goes_after_a_rest_and_comes_back() {
        static LOADED: AtomicUsize = AtomicUsize::new(0);
        static GONE: AtomicUsize = AtomicUsize::new(0);
        struct Model;
        impl Drop for Model {
            fn drop(&mut self) {
                GONE.fetch_add(1, Ordering::SeqCst);
            }
        }
        let load = || {
            LOADED.fetch_add(1, Ordering::SeqCst);
            Ok(Model)
        };
        let counts = || (LOADED.load(Ordering::SeqCst), GONE.load(Ordering::SeqCst));
        let d = Bench::new(Duration::from_millis(400), load, |_| "a".into());
        let phrase = || {
            d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
            d.worker.open();
            assert_eq!(d.hear(), Told::Opened);
            d.worker.finish(wanted());
            assert_eq!(d.hear(), Told::Heard("a".into()));
        };
        phrase();
        phrase();
        assert_eq!(counts(), (1, 0), "kept between phrases");
        thread::sleep(Duration::from_millis(900));
        assert_eq!(counts(), (1, 1));
        phrase();
        assert_eq!(counts(), (2, 1));
    }

    #[test]
    fn a_recognizer_that_breaks_costs_one_phrase() {
        let mut first = true;
        let d = Bench::new(
            LONG,
            || Ok(()),
            move |_| {
                assert!(!std::mem::take(&mut first), "broken on purpose");
                "a".into()
            },
        );
        for heard in [Told::Failed(Trouble::NoModel), Told::Heard("a".into())] {
            d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
            d.worker.open();
            assert_eq!(d.hear(), Told::Opened);
            d.worker.finish(wanted());
            assert_eq!(d.hear(), heard);
        }
    }

    #[test]
    fn leaving_waits_until_the_clipboard_is_given_back() {
        struct Clipboard(Arc<AtomicBool>);
        impl Drop for Clipboard {
            fn drop(&mut self) {
                thread::sleep(Duration::from_millis(100));
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let back = Arc::new(AtomicBool::new(false));
        let clipboard = Clipboard(Arc::clone(&back));
        let parts = Parts {
            open: Box::new(|| Ok(())),
            ended: |_| false,
            level: |_| 0.0,
            finish: |_| vec![],
            load: || Ok(()),
            recognize: Box::new(|_, _, _| Ok(String::new())),
            clip: Box::new(move |_| {
                let _ = &clipboard;
                true
            }),
        };
        drop(Worker::with(parts, LONG, |_, _| {}));
        assert!(back.load(Ordering::SeqCst));
    }

    /// Needs scripts/fetch-models.sh and the voice Milena: cargo test -p tyts-app -- --ignored
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs the downloaded models"]
    fn a_spoken_phrase_becomes_words() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("said.wav");
        let said = std::process::Command::new("say")
            .args(["-v", "Milena", "--data-format=LEF32@16000", "-o"])
            .arg(&file)
            .arg("Мама мыла раму, а потом пошла гулять.")
            .status();
        assert!(said.unwrap().success());
        // The header of the file is a click too short to matter.
        let open = move || sound_of(file.as_os_str()).ok_or(Trouble::NoMicrophone);
        let (tell, told) = channel();
        let worker = Worker::with(
            parts(open, |_| false, |_| 0.0, |s| s),
            LONG,
            move |_, what| {
                tell.send(what).unwrap();
            },
        );
        for _ in 0..2 {
            worker.open();
            assert_eq!(told.recv_timeout(WAIT).unwrap(), Told::Opened);
            worker.finish(wanted());
            let Told::Heard(words) = told.recv_timeout(Duration::from_secs(60)).unwrap() else {
                panic!("no words");
            };
            assert!(words.to_lowercase().contains("мыла раму"), "{words}");
        }
    }
}
