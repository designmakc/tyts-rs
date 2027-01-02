//! The thread that records, recognizes and types, one phrase at a time, and the one that transcribes
//! calls with the same models while there is no phrase.

use std::cell::Cell;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tyts_calls::{CallError, Calls, End, Job, State};
use tyts_core::{Lang, Settings};
use tyts_platform::{
    InFront, Landed, MicError, Microphone, PasteError, Paster, Replaced, Selection,
};
use tyts_speech::{Speech, SpeechError};

use crate::dictation::{Trouble, put_right};
use crate::models::models_dir;
use crate::translate::Put;

/// The longest phrase.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long the models stay in memory without a phrase.
const REST: Duration = Duration::from_secs(10 * 60);
/// How long the end of a worker waits for the clipboard to be given back.
pub const GIVING_BACK: Duration = Duration::from_secs(1);
/// How long a text for the selection waits for its program to be in front.
const COMES_BACK: Duration = Duration::from_millis(800);
/// How often a recording is looked at.
const LOOK: Duration = Duration::from_millis(50);
/// How soon a call that waits for a phrase learns that it is no longer wanted.
const CANCEL: Duration = Duration::from_millis(100);

/// What the thread tells.
#[derive(PartialEq)]
pub enum Told {
    /// The microphone hears.
    Opened,
    /// The recording ended by itself: the limit, or the microphone is gone. What was heard is there.
    Ended,
    Heard(String),
    Failed(Trouble),
    /// Whether a program took the text.
    Typed(bool),
    /// The number is not a phrase's: see `convert`.
    Converted(Converted),
    /// What was selected. The number is not a phrase's: see `select`.
    Selected(Result<Option<Target>, Moved>),
    /// The number is not a phrase's: see `replace`.
    Replaced(Put),
    /// Whether the text is on the clipboard. The number is not a phrase's: see `copy`.
    Copied(bool),
    /// The clipboard is as the person had it. The number is for `given_back`.
    GivenBack,
    /// How much of the call is transcribed, 0 to 1. The number is not a phrase's.
    Progress(f64),
    /// The last word of a call: see `transcribe`. The number is not a phrase's.
    Transcribed(Result<End, CallError>),
}

/// The layout the selection went into, and whether it is selected again.
pub type Converted = Result<(Option<u16>, bool), Moved>;

/// The keyboard is no longer in the window where the key was pressed: nothing is done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved;

// What the person says and selects is never printed.
impl fmt::Debug for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |text: &str| text.chars().count();
        match self {
            Told::Opened => write!(f, "Opened"),
            Told::Ended => write!(f, "Ended"),
            Told::Heard(text) => write!(f, "Heard({} characters)", count(text)),
            Told::Failed(why) => write!(f, "Failed({why:?})"),
            Told::Typed(well) => write!(f, "Typed({well})"),
            Told::Converted(how) => write!(f, "Converted({how:?})"),
            Told::Selected(Err(Moved)) => write!(f, "Selected(moved)"),
            Told::Selected(Ok(None)) => write!(f, "Selected(nothing)"),
            Told::Selected(Ok(Some(target))) => {
                write!(f, "Selected({} characters)", count(target.text()))
            }
            Told::Replaced(put) => write!(f, "Replaced({put:?})"),
            Told::Copied(well) => write!(f, "Copied({well})"),
            Told::GivenBack => write!(f, "GivenBack"),
            Told::Progress(share) => write!(f, "Progress({share})"),
            Told::Transcribed(end) => write!(f, "Transcribed({})", end.is_ok()),
        }
    }
}

/// Where a translation goes: remembered when the key was pressed, and good whatever is selected or
/// copied since, with another `Paster` too. No `Debug`: there is the person's text in it.
#[derive(Clone)]
pub enum Target {
    /// Over this.
    Selection(Selection),
    /// This was selected in a window that its program does not name: nothing can be put over it.
    Unnamed(String),
    /// Where the cursor is in this window.
    Window(InFront),
    #[cfg(test)]
    Made(&'static str),
}

impl Target {
    /// What is selected there.
    pub fn text(&self) -> &str {
        match self {
            Target::Selection(selection) => selection.text(),
            Target::Unnamed(text) => text,
            Target::Window(_) => "",
            #[cfg(test)]
            Target::Made(text) => text,
        }
    }

    /// See `InFront::give_back`.
    pub fn give_back(&self) -> bool {
        match self {
            Target::Selection(selection) => selection.give_back(),
            Target::Window(window) => window.give_back(),
            Target::Unnamed(_) => false,
            #[cfg(test)]
            Target::Made(_) => false,
        }
    }

    fn has_the_keyboard(&self) -> bool {
        match self {
            Target::Selection(selection) => selection.has_the_keyboard(),
            Target::Window(window) => window.has_the_keyboard(),
            Target::Unnamed(_) => false,
            #[cfg(test)]
            Target::Made(_) => false,
        }
    }
}

/// By what is selected alone: windows are not compared.
impl PartialEq for Target {
    fn eq(&self, other: &Target) -> bool {
        self.text() == other.text()
    }
}

/// What the words of a phrase are looked for with.
pub struct Wanted {
    /// The person's languages, the native one first.
    pub among: Vec<Lang>,
    pub hints: Vec<String>,
}

/// A call to transcribe.
pub struct Call {
    pub calls: Arc<Calls>,
    pub job: Job,
    pub wanted: Wanted,
    /// The person's words and corrections, for the lines.
    pub settings: Settings,
}

enum Order {
    Open(u64),
    Finish(u64, Wanted),
    Drop,
    /// Into this window alone, if it is named.
    Paste(u64, String, Option<Target>),
    Copy(u64, String),
    Convert(u64, Convert, Option<Target>),
    Select(u64, Option<Target>),
    Replace(u64, String, Option<Target>),
    Lend(Borrow),
    GiveBack(u64),
    Transcribe(Box<Call>),
}

/// What is done with the lent `Paster`, on a thread of its own. None: there is none.
pub type Borrow = Box<dyn FnOnce(Option<Arc<Paster>>) + Send>;

/// Gives the selected text as it should be, and the layout that types it so.
pub type Convert = Box<dyn Fn(&str) -> Option<(String, u16)> + Send>;

/// What is done with the clipboard.
enum Clip<'a> {
    /// The selection in this window becomes what this makes of it. What came of it goes there.
    Convert(&'a Convert, &'a Target, &'a mut Converted),
    /// True: a program took the text.
    Paste(&'a str, Option<&'a Target>),
    /// To stay there. True: it is there.
    Copy(&'a str),
    /// In this window. True: the program did as asked, whether or not anything is selected.
    Select(&'a Target, &'a mut Result<Option<Target>, Moved>),
    /// True: it is there. If not, why.
    Replace(&'a str, &'a Target, &'a mut Put),
    /// For the selection of a piece of the screen, which takes minutes.
    Lend(&'a mut Option<Arc<Paster>>),
    /// What the person had there goes back at once.
    GiveBack,
}

type Recognize<S> = Box<dyn FnMut(&S, &[f32], &Wanted) -> Result<String, Trouble> + Send>;

/// The last one is `go_on` of `tyts_calls::transcribe`.
type Transcribe<S> =
    Arc<dyn Fn(&S, &Call, &mut dyn FnMut(f64) -> bool) -> Result<End, CallError> + Send + Sync>;

/// What the thread works with: a microphone `M` and loaded models `S`.
struct Parts<M, S> {
    open: Box<dyn FnMut() -> Result<M, Trouble> + Send>,
    ended: fn(&M) -> bool,
    level: fn(&M) -> f32,
    finish: fn(M) -> Vec<f32>,
    load: fn() -> Result<S, Trouble>,
    recognize: Recognize<S>,
    transcribe: Transcribe<S>,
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
    turn: Arc<Turn>,
    /// Ends with the thread.
    alive: Receiver<()>,
    patience: Duration,
}

impl Worker {
    /// `tell` gets what happened and the number of its phrase: see `is_current`.
    pub fn start(tell: impl Fn(u64, Told) + Send + Sync + 'static) -> Worker {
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
    fn with<M: 'static, S: Send + Sync + 'static>(
        parts: Parts<M, S>,
        rest: Duration,
        tell: impl Fn(u64, Told) + Send + Sync + 'static,
    ) -> Worker {
        let (orders, receiver) = channel();
        let (living, alive) = channel();
        let current = Arc::<AtomicU64>::default();
        let phrase = Arc::clone(&current);
        let level = Arc::<AtomicU32>::default();
        let loud = Arc::clone(&level);
        let turn = Arc::<Turn>::default();
        let turns = Arc::clone(&turn);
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
                call: None,
                turn: turns,
                tell: Arc::new(tell),
            }
            .work(&receiver, rest);
        });
        Worker {
            orders: Some(orders),
            current,
            level,
            borrowed: Cell::new(0),
            returned: Cell::new(0),
            turn,
            alive,
            patience: GIVING_BACK,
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
        self.order(Order::Paste(self.next(), text, None));
    }

    /// As `paste`, but nowhere else than in this window.
    pub fn paste_into(&self, text: String, window: Target) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Paste(self.next(), text, Some(window)));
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

    /// Converts what is selected; `Told::Converted` answers with `number`. The phrase goes on.
    /// `window`: where the key was pressed, as its turn here may come when the person is
    /// elsewhere. None: in no program, and nothing is selected.
    pub fn convert(&self, number: u64, convert: Convert, window: Option<Target>) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Convert(number, convert, window));
    }

    /// Takes what is selected; `Told::Selected` answers with `number`. The phrase goes on.
    /// `window`: as of `convert`.
    pub fn select(&self, number: u64, window: Option<Target>) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Select(number, window));
    }

    /// Puts a text there; `Told::Replaced` answers with `number`. None: where is not known.
    pub fn replace(&self, number: u64, text: String, to: Option<Target>) {
        self.borrowed.set(self.borrowed.get() + 1);
        self.order(Order::Replace(number, text, to));
    }

    /// Lends what works with the clipboard and the screen, for `Paster::snip` alone. `work` only
    /// hands it on to another thread.
    pub fn lend(&self, work: Borrow) {
        self.order(Order::Lend(work));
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

    /// Transcribes a call while no phrase is said: `Told::Progress`, and at last
    /// `Told::Transcribed`. One at a time.
    pub fn transcribe(&self, call: Call) {
        self.order(Order::Transcribe(Box::new(call)));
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
        self.turn.over.store(true, Ordering::SeqCst);
        let _ = self.alive.recv_timeout(self.patience);
    }
}

/// Whose turn it is to use the models: a phrase comes first.
#[derive(Default)]
struct Turn {
    /// A phrase is said or recognized.
    phrase: Mutex<bool>,
    free: Condvar,
    /// The worker is gone.
    over: AtomicBool,
}

impl Turn {
    fn phrase(&self, is_said: bool) {
        *self.phrase.lock().unwrap_or_else(PoisonError::into_inner) = is_said;
        self.free.notify_all();
    }

    /// For the call: waits until there is no phrase. False: the call is not wanted any more.
    fn wait(&self, cancel: &AtomicBool) -> bool {
        let mut phrase = self.phrase.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if cancel.load(Ordering::SeqCst) || self.over.load(Ordering::SeqCst) {
                return false;
            }
            if !*phrase {
                return true;
            }
            let waited = self.free.wait_timeout(phrase, CANCEL);
            phrase = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

enum Models<S> {
    Away,
    Loading(Receiver<Result<S, Trouble>>),
    /// A call being transcribed has them too.
    Here(Arc<S>),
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
            Ok(Ok(models)) => (Models::Here(Arc::new(models)), Ok(())),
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
    /// A call that waits for the models.
    call: Option<Box<Call>>,
    turn: Arc<Turn>,
    tell: Arc<T>,
}

impl<M, S, T> Desk<M, S, T>
where
    S: Send + Sync + 'static,
    T: Fn(u64, Told) + Send + Sync + 'static,
{
    fn work(mut self, orders: &Receiver<Order>, rest: Duration) {
        loop {
            self.turn.phrase(self.microphone.is_some());
            self.begin_call();
            let order = if self.microphone.is_some() || self.call.is_some() {
                orders.recv_timeout(LOOK)
            } else if matches!(self.models, Models::Away) {
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                orders.recv_timeout(rest.saturating_sub(self.used.elapsed()))
            };
            if !matches!(
                order,
                Err(_)
                    | Ok(Order::Copy(..)
                        | Order::Convert(..)
                        | Order::Select(..)
                        | Order::Replace(..)
                        | Order::Lend(_)
                        | Order::GiveBack(_)
                        | Order::Transcribe(_))
            ) {
                // The recording does not go on.
                self.hears(0.0);
            }
            match order {
                Ok(Order::Open(phrase)) => self.open(phrase),
                Ok(Order::Finish(phrase, wanted)) => self.finish(phrase, &wanted),
                Ok(Order::Drop) => self.microphone = None,
                Ok(Order::Paste(phrase, text, window)) => {
                    let landed = (self.parts.clip)(Clip::Paste(&text, window.as_ref()));
                    (self.tell)(phrase, Told::Typed(landed));
                }
                Ok(Order::Copy(number, text)) => {
                    let copied = (self.parts.clip)(Clip::Copy(&text));
                    (self.tell)(number, Told::Copied(copied));
                }
                Ok(Order::Convert(number, convert, window)) => {
                    let mut how = Ok((None, false));
                    if let Some(window) = window {
                        (self.parts.clip)(Clip::Convert(&convert, &window, &mut how));
                    }
                    (self.tell)(number, Told::Converted(how));
                }
                Ok(Order::Select(number, window)) => {
                    let mut target = Ok(None);
                    if let Some(window) = window {
                        (self.parts.clip)(Clip::Select(&window, &mut target));
                    }
                    (self.tell)(number, Told::Selected(target));
                }
                Ok(Order::Replace(number, text, to)) => {
                    let mut put = Put::Moved;
                    if let Some(to) = to {
                        (self.parts.clip)(Clip::Replace(&text, &to, &mut put));
                    }
                    (self.tell)(number, Told::Replaced(put));
                }
                Ok(Order::Lend(work)) => {
                    let mut paster = None;
                    (self.parts.clip)(Clip::Lend(&mut paster));
                    work(paster);
                }
                Ok(Order::GiveBack(number)) => {
                    (self.parts.clip)(Clip::GiveBack);
                    (self.tell)(number, Told::GivenBack);
                }
                Ok(Order::Transcribe(call)) => {
                    self.used = Instant::now();
                    self.load();
                    self.call = Some(call);
                }
                Err(RecvTimeoutError::Timeout) if self.microphone.is_some() => self.look(),
                Err(RecvTimeoutError::Timeout) if self.call.is_some() => {}
                Err(RecvTimeoutError::Timeout) => match &self.models {
                    // A call has them: they rest once it is done.
                    Models::Here(models) if Arc::strong_count(models) > 1 => {
                        self.used = Instant::now();
                    }
                    _ => self.models = Models::Away,
                },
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
        self.turn.phrase(true);
        self.used = Instant::now();
        self.load();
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

    /// The models are here or on their way. They are tried again if they failed before.
    fn load(&mut self) {
        let _ = self.models.settle(false);
        if matches!(self.models, Models::Away) {
            let (give, loaded) = channel();
            let load = self.parts.load;
            thread::spawn(move || give.send(load()));
            self.models = Models::Loading(loaded);
        }
    }

    /// The call that waits, once the models are here. On a thread of its own: the microphone is to
    /// open for a phrase at once, whatever the call is at.
    fn begin_call(&mut self) {
        if self.call.is_none() {
            return;
        }
        // While recording, `look` does it, and tells of a failure.
        if self.microphone.is_none() {
            let _ = self.models.settle(false);
        }
        let models = match &self.models {
            Models::Loading(_) => return,
            Models::Here(models) => Some(Arc::clone(models)),
            Models::Away => None,
        };
        let Some(call) = self.call.take() else {
            return;
        };
        let transcribe = Arc::clone(&self.parts.transcribe);
        let (turn, tell) = (Arc::clone(&self.turn), Arc::clone(&self.tell));
        thread::spawn(move || {
            let mut go_on = |share| {
                tell(0, Told::Progress(share));
                turn.wait(&call.job.cancel)
            };
            let ended = models.ok_or(CallError::Speech).and_then(|models| {
                if !turn.wait(&call.job.cancel) {
                    return Ok(End::Stopped);
                }
                let work = || transcribe(&models, &call, &mut go_on);
                // A fault in the recognizer costs this call, and neither the next one nor dictation.
                catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(CallError::Speech))
            });
            if ended.is_err() {
                // `tyts_calls::transcribe` may not have come so far as to write it down. One that is
                // deleted meanwhile has nothing to be changed.
                let _ = call
                    .calls
                    .change(&call.job.id, |call| call.state = State::Failed);
            }
            tell(0, Told::Transcribed(ended));
        });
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
    let mut paster = Lent(None);
    Parts {
        open: Box::new(open),
        ended,
        level,
        finish,
        load,
        recognize: Box::new(recognize),
        transcribe: Arc::new(transcribe),
        clip: Box::new(move |clip| {
            let (done, what) = match clip {
                Clip::Paste(text, Some(window)) => {
                    (with(&mut paster, |p| replace(p, text, window)), "typed")
                }
                Clip::Paste(text, None) => {
                    let landed = with(&mut paster, |p| p.paste(text));
                    (landed.map(|l| l == Landed::Read), "typed")
                }
                Clip::Copy(text) => (with(&mut paster, |p| p.copy(text)).map(|()| true), "copied"),
                Clip::Convert(convert, window, how) => {
                    let done = with(&mut paster, |p| {
                        let Some(was) = selected(p, window)? else {
                            return Ok((None, false));
                        };
                        let Some((text, layout)) = convert(was.text()) else {
                            return Ok((None, false));
                        };
                        if !was.has_the_keyboard() {
                            // The program does not name its window: nothing can be put over it.
                            return Ok((None, false));
                        }
                        let replaced = p.replace(&text, &was)?;
                        let to = (replaced != Replaced::NotRead).then_some(layout);
                        Ok((to, replaced == Replaced::Selected))
                    });
                    *how = or_moved(&done, (None, false));
                    (done.map(|(_, selected)| selected), "converted")
                }
                Clip::Select(window, target) => {
                    let done = with(&mut paster, |p| selected(p, window));
                    let done = done.map(|was| was.map(target_of));
                    *target = or_moved(&done, None);
                    (done.map(|_| true), "taken")
                }
                Clip::Replace(text, to, put) => {
                    let done = with(&mut paster, |p| replace(p, text, to));
                    *put = put_of(done);
                    (done, "replaced")
                }
                Clip::Lend(lent) => (
                    with(&mut paster, |_| Ok(())).map(|()| {
                        *lent = paster.0.clone();
                        true
                    }),
                    "lent",
                ),
                Clip::GiveBack => {
                    paster = Lent(None);
                    (Ok(true), "given back")
                }
            };
            done.unwrap_or_else(|e| {
                tyts_core::log!("a text was not {what}: {e:?}");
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
            tyts_core::log!("the microphone did not open: {why}");
            Trouble::NoMicrophone
        }
    }
}

fn load() -> Result<Speech, Trouble> {
    let Some(dir) = models_dir() else {
        tyts_core::log!("no speech models beside the program");
        return Err(Trouble::NoModel);
    };
    Speech::load(&dir, num_cpus::get_physical().clamp(1, 4)).map_err(no_model)
}

/// For the check of a package: whether the models beside the program are whole and load.
pub fn models_load() -> bool {
    load().is_ok()
}

fn recognize(speech: &Speech, sound: &[f32], wanted: &Wanted) -> Result<String, Trouble> {
    let hints: Vec<&str> = wanted.hints.iter().map(String::as_str).collect();
    let pieces = speech
        .phrase(sound, &wanted.among, &hints)
        .map_err(no_model)?;
    let texts: Vec<String> = pieces.iter().map(|p| tyts_speech::text(&p.words)).collect();
    Ok(texts.join(" "))
}

fn transcribe(
    speech: &Speech,
    call: &Call,
    go_on: &mut dyn FnMut(f64) -> bool,
) -> Result<End, CallError> {
    let words: Vec<&str> = call.wanted.hints.iter().map(String::as_str).collect();
    tyts_calls::transcribe(
        &call.calls,
        &call.job.id,
        speech,
        &call.wanted.among,
        &words,
        |line| put_right(line, &call.settings),
        go_on,
    )
}

fn no_model(e: SpeechError) -> Trouble {
    tyts_core::log!("{e}");
    Trouble::NoModel
}

/// The `Paster`, which a selection of a piece of the screen may be using as well.
struct Lent(Option<Arc<Paster>>);

impl Drop for Lent {
    /// The clipboard is given back with the end of the `Paster`: ends the selection too.
    fn drop(&mut self) {
        let Some(mut paster) = self.0.take() else {
            return;
        };
        paster.cancel_snip();
        let by = Instant::now() + GIVING_BACK;
        while let Err(lent) = Arc::try_unwrap(paster) {
            if Instant::now() >= by {
                return;
            }
            paster = lent;
            paster.cancel_snip();
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn with<A>(
    Lent(paster): &mut Lent,
    work: impl FnOnce(&Paster) -> Result<A, PasteError>,
) -> Result<A, PasteError> {
    work(match paster {
        Some(paster) => paster,
        None => paster.insert(Arc::new(Paster::start()?)),
    })
}

/// What is selected in this window, and only there.
fn selected(paster: &Paster, window: &Target) -> Result<Option<Selection>, PasteError> {
    match window {
        Target::Window(window) => paster.selected_in(window),
        // No key is pressed in one of these.
        _ => Err(PasteError::Moved),
    }
}

/// Asked at once: the person is still there, so a no means that the program does not say. If they
/// have just left, the translation is only to be copied.
fn target_of(was: Selection) -> Target {
    if was.has_the_keyboard() {
        Target::Selection(was)
    } else {
        Target::Unnamed(was.text().to_owned())
    }
}

/// `nothing`: for any other failure.
fn or_moved<A: Clone>(done: &Result<A, PasteError>, nothing: A) -> Result<A, Moved> {
    match done {
        Ok(done) => Ok(done.clone()),
        Err(PasteError::Moved) => Err(Moved),
        Err(_) => Ok(nothing),
    }
}

/// Whether it is there. Its program comes to the front a moment after Tyts's window has gone.
fn replace(paster: &Paster, text: &str, to: &Target) -> Result<bool, PasteError> {
    comes_back(|| to.has_the_keyboard(), COMES_BACK);
    // If it has not come, these say so and paste nothing.
    match to {
        Target::Selection(was) => Ok(paster.replace(text, was)? != Replaced::NotRead),
        Target::Window(window) => Ok(paster.paste_into(text, window)? == Landed::Read),
        Target::Unnamed(_) => Err(PasteError::Moved),
        #[cfg(test)]
        Target::Made(_) => Err(PasteError::Moved),
    }
}

fn comes_back(is_there: impl Fn() -> bool, within: Duration) {
    let by = Instant::now() + within;
    while !is_there() && Instant::now() < by {
        thread::sleep(Duration::from_millis(30));
    }
}

fn put_of(done: Result<bool, PasteError>) -> Put {
    match done {
        Ok(true) => Put::There,
        Err(PasteError::Moved) => Put::Moved,
        Ok(false) | Err(_) => Put::NotTaken,
    }
}

/// Raw `f32` samples, 16 kHz, one channel: for trying Tyts without a voice.
#[cfg(any(debug_assertions, test))]
fn sound_of(file: &std::ffi::OsStr) -> Option<Vec<f32>> {
    let bytes = std::fs::read(file).ok()?;
    let (samples, _) = bytes.as_chunks();
    Some(samples.iter().map(|s| f32::from_le_bytes(*s)).collect())
}

/// A worker that records nothing, and what it was to type: nothing gets to a program.
#[cfg(test)]
pub fn silent() -> (Worker, Arc<std::sync::Mutex<Vec<String>>>) {
    let typed = Arc::<std::sync::Mutex<Vec<String>>>::default();
    let types = Arc::clone(&typed);
    let parts = Parts::<(), ()> {
        open: Box::new(|| Err(Trouble::NoMicrophone)),
        ended: |()| false,
        level: |()| 0.0,
        finish: |()| Vec::new(),
        load: || Ok(()),
        recognize: Box::new(|(), _, _| Err(Trouble::NoModel)),
        transcribe: Arc::new(|(), _, _| Ok(End::Stopped)),
        clip: Box::new(move |clip| {
            match clip {
                Clip::Paste(text, None) => types.lock().unwrap().push(text.into()),
                Clip::Paste(text, Some(window)) => {
                    let text = format!("into {}: {text}", window.text());
                    types.lock().unwrap().push(text);
                }
                Clip::Copy(text) => types.lock().unwrap().push(format!("copy {text}")),
                Clip::Convert(..) => types.lock().unwrap().push("convert".into()),
                Clip::Select(..) | Clip::Replace(..) | Clip::Lend(_) | Clip::GiveBack => {}
            }
            true
        }),
    };
    (Worker::with(parts, REST, |_, _| {}), typed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tyts_calls::Kind;
    #[cfg(target_os = "macos")]
    use tyts_calls::{Track, TrackWriter};

    /// A microphone, models and a program that do as a test says.
    struct Bench {
        worker: Worker,
        told: Receiver<(u64, Told)>,
        /// Lets the microphone open, or fail.
        opens: Sender<Result<Mic, Trouble>>,
        ended: Arc<AtomicBool>,
        typed: Arc<Mutex<Vec<String>>>,
        /// The window in front, by what is selected there.
        front: Arc<Mutex<&'static str>>,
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

    const WAIT: Duration = Duration::from_secs(20);
    const LONG: Duration = Duration::from_secs(600);

    impl Bench {
        fn new<S: Send + Sync + 'static>(
            rest: Duration,
            load: fn() -> Result<S, Trouble>,
            recognize: impl FnMut(&[f32]) -> String + Send + 'static,
        ) -> Bench {
            Bench::with_calls(rest, load, recognize, |_, _| Ok(End::Stopped))
        }

        fn with_calls<S: Send + Sync + 'static>(
            rest: Duration,
            load: fn() -> Result<S, Trouble>,
            mut recognize: impl FnMut(&[f32]) -> String + Send + 'static,
            transcribe: impl Fn(&str, &mut dyn FnMut(f64) -> bool) -> Result<End, CallError>
            + Send
            + Sync
            + 'static,
        ) -> Bench {
            let (opens, opened) = channel::<Result<Mic, Trouble>>();
            let (tell, told) = channel();
            let typed = Arc::new(Mutex::new(Vec::new()));
            let types = Arc::clone(&typed);
            let front = Arc::new(Mutex::new("selected"));
            let seen = Arc::clone(&front);
            // As `Paster::selected_in`.
            let take = move |window: &Target| match *seen.lock().unwrap() {
                front if front == window.text() => Ok(Some(front)),
                _ => Err(PasteError::Moved),
            };
            let parts = Parts {
                open: Box::new(move || opened.recv().unwrap()),
                ended: |m: &Mic| m.ended.load(Ordering::SeqCst),
                level: |_| 0.5,
                finish: |mut m| std::mem::take(&mut m.sound),
                load,
                recognize: Box::new(move |_, sound, _| Ok(recognize(sound))),
                transcribe: Arc::new(move |_, call, go_on| transcribe(&call.job.id, go_on)),
                clip: Box::new(move |clip| {
                    types.lock().unwrap().push(match clip {
                        Clip::Paste(text, _) => text.into(),
                        Clip::Copy(text) => format!("copy {text}"),
                        Clip::Convert(convert, window, how) => match take(window) {
                            Ok(was) => {
                                let (text, layout) = convert(was.unwrap()).unwrap();
                                *how = Ok((Some(layout), true));
                                text
                            }
                            Err(e) => {
                                *how = or_moved(&Err(e), (None, false));
                                "convert nothing".into()
                            }
                        },
                        Clip::Select(window, target) => {
                            let taken = take(window).map(|was| was.map(Target::Made));
                            *target = or_moved(&taken, None);
                            "select".into()
                        }
                        Clip::Replace(text, to, put) => {
                            *put = Put::There;
                            format!("replace {text} over {}", to.text())
                        }
                        Clip::Lend(_) => "lend".into(),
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
                front,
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

        /// The next word about the call.
        fn hear_of_call(&self) -> Told {
            loop {
                let (_, what) = self.told.recv_timeout(WAIT).expect("the worker is silent");
                if matches!(what, Told::Progress(_) | Told::Transcribed(_)) {
                    return what;
                }
            }
        }

        fn silent(&self) -> bool {
            let quiet = self.told.recv_timeout(Duration::from_millis(200));
            quiet == Err(RecvTimeoutError::Timeout)
        }
    }

    fn turns_into<A: PartialEq + std::fmt::Debug>(now: impl Fn() -> A, wanted: A) {
        let by = Instant::now() + WAIT;
        while now() != wanted {
            assert!(Instant::now() < by, "{:?} and not {wanted:?}", now());
            thread::sleep(Duration::from_millis(5));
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
    fn a_translation_leaves_the_phrase_being_said_alone() {
        let d = Bench::new(LONG, || Ok(()), |_| "words".into());
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.select(7, Some(Target::Made("selected")));
        d.worker
            .replace(8, "text".into(), Some(Target::Made("selected")));
        assert!(!d.worker.clipboard_is_free());
        let (lent, given) = channel();
        d.worker
            .lend(Box::new(move |paster| lent.send(paster.is_none()).unwrap()));
        assert_eq!(given.recv_timeout(WAIT), Ok(true));
        let told = [(); 2].map(|()| d.told.recv_timeout(WAIT).unwrap());
        let selected = Told::Selected(Ok(Some(Target::Made("selected"))));
        assert_eq!(told, [(7, selected), (8, Told::Replaced(Put::There))]);
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("words".into()));
        let done = d.typed.lock().unwrap().clone();
        assert_eq!(done, ["select", "replace text over selected", "lend"]);
    }

    /// As ⌘V in the card between the two: the `Paster` that took the selection is gone by then.
    #[test]
    fn a_translation_goes_over_its_own_selection_whatever_came_between() {
        let d = Bench::new(LONG, || Ok(()), |_| String::new());
        d.worker.free_clipboard();
        d.worker.select(2, Some(Target::Made("selected")));
        d.worker
            .replace(3, "A".into(), Some(Target::Made("the first")));
        d.worker.replace(4, "B".into(), None);
        let told = [(); 4].map(|()| d.told.recv_timeout(WAIT).unwrap());
        assert_eq!(told[2], (3, Told::Replaced(Put::There)));
        assert_eq!(told[3], (4, Told::Replaced(Put::Moved)));
        let done = d.typed.lock().unwrap().clone();
        assert_eq!(done, ["back", "select", "replace A over the first"]);
    }

    /// Both keys are pressed in the window A while the clipboard is busy.
    fn pressed_in_a_while_busy(then: &[&'static str]) -> (Vec<(u64, Told)>, Vec<String>) {
        let d = Bench::new(LONG, || Ok(()), |_| String::new());
        *d.front.lock().unwrap() = "a";
        let (go, wait) = channel::<()>();
        d.worker.lend(Box::new(move |_| wait.recv().unwrap()));
        let swap = |text: &str| Some((text.to_uppercase(), 3));
        d.worker.select(5, Some(Target::Made("a")));
        d.worker.convert(6, Box::new(swap), Some(Target::Made("a")));
        for &window in then {
            *d.front.lock().unwrap() = window;
        }
        go.send(()).unwrap();
        let told = [(); 2].map(|()| d.told.recv_timeout(WAIT).unwrap());
        let done = d.typed.lock().unwrap().clone();
        (told.into(), done)
    }

    #[test]
    fn a_key_whose_turn_comes_in_another_window_does_nothing_there() {
        let (told, done) = pressed_in_a_while_busy(&["b"]);
        let moved = [
            (5, Told::Selected(Err(Moved))),
            (6, Told::Converted(Err(Moved))),
        ];
        assert_eq!(told, moved);
        assert_eq!(done, ["lend", "select", "convert nothing"]);
    }

    #[test]
    fn a_key_whose_turn_comes_when_the_person_is_back_works() {
        let (told, done) = pressed_in_a_while_busy(&["b", "a"]);
        let taken = Told::Selected(Ok(Some(Target::Made("a"))));
        let converted = Told::Converted(Ok((Some(3), true)));
        assert_eq!(told, [(5, taken), (6, converted)]);
        assert_eq!(done, ["lend", "select", "A"]);
    }

    #[test]
    fn a_key_pressed_in_no_program_takes_nothing() {
        let d = Bench::new(LONG, || Ok(()), |_| String::new());
        d.worker.select(5, None);
        d.worker.convert(6, Box::new(|_| None), None);
        let told = [(); 2].map(|()| d.told.recv_timeout(WAIT).unwrap());
        let nothing = Told::Converted(Ok((None, false)));
        assert_eq!(told, [(5, Told::Selected(Ok(None))), (6, nothing)]);
        assert!(d.typed.lock().unwrap().is_empty());
    }

    #[test]
    fn only_another_window_is_told_as_one() {
        assert_eq!(or_moved(&Ok(1), 0), Ok(1));
        assert_eq!(or_moved(&Err(PasteError::Moved), 0), Err(Moved));
        assert_eq!(or_moved(&Err(PasteError::Busy), 0), Ok(0));
    }

    #[test]
    fn what_became_of_a_text_is_told_apart() {
        assert_eq!(put_of(Ok(true)), Put::There);
        assert_eq!(put_of(Ok(false)), Put::NotTaken);
        assert_eq!(put_of(Err(PasteError::Moved)), Put::Moved);
        assert_eq!(put_of(Err(PasteError::Busy)), Put::NotTaken);
    }

    #[test]
    fn a_window_that_comes_back_is_waited_for_and_no_longer() {
        let looks = Cell::new(0);
        let third = || looks.replace(looks.get() + 1) == 2;
        comes_back(third, WAIT);
        assert_eq!(looks.get(), 3);
        let began = Instant::now();
        comes_back(|| false, Duration::from_millis(60));
        assert!(began.elapsed() < WAIT);
    }

    #[test]
    fn what_is_printed_of_it_has_no_texts() {
        let told = [
            Told::Heard("secret".into()),
            Told::Selected(Ok(Some(Target::Made("secret")))),
        ];
        let printed = format!("{told:?}");
        assert!(!printed.contains("secret"), "{printed}");
        assert!(printed.contains("6 characters"), "{printed}");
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
        let (begins, began) = channel();
        let mut n = 0;
        let d = Bench::new(
            LONG,
            || Ok(()),
            move |_| {
                begins.send(()).unwrap();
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
        began.recv_timeout(WAIT).unwrap();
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
        turns_into(|| d.worker.level(), 0.5);
        d.worker.finish(wanted());
        // Already while the words are looked for.
        turns_into(|| d.worker.level(), 0.0);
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
        // More than a slow computer needs between two phrases.
        let d = Bench::new(Duration::from_secs(3), load, |_| "a".into());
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
        turns_into(counts, (1, 1));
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

    /// A folder with a call that waits.
    struct Shelf {
        _folder: tempfile::TempDir,
        calls: Arc<Calls>,
        id: String,
    }

    impl Shelf {
        fn new() -> Shelf {
            let folder = tempfile::tempdir().unwrap();
            let calls = Arc::new(Calls::new(folder.path().join("calls")));
            let id = calls.create(Kind::Call, "", None).unwrap().id;
            calls.change(&id, |c| c.state = State::Waiting).unwrap();
            Shelf {
                _folder: folder,
                calls,
                id,
            }
        }

        fn call(&self) -> Call {
            Call {
                calls: Arc::clone(&self.calls),
                job: Job {
                    id: self.id.clone(),
                    cancel: Arc::default(),
                },
                wanted: wanted(),
                settings: Settings::default(),
            }
        }

        fn state(&self) -> State {
            self.calls.list()[0].state
        }
    }

    const DONE: Told = Told::Transcribed(Ok(End::Done { skipped: 0 }));

    /// What a call is transcribed with: its id comes in, and `go_on`.
    type Work =
        Box<dyn Fn(&str, &mut dyn FnMut(f64) -> bool) -> Result<End, CallError> + Send + Sync>;

    /// Two stretches, each done when the test says so; that it began is told.
    fn stretches() -> (Sender<()>, Receiver<()>, Work) {
        let (go, wait) = channel();
        let (begins, began) = channel();
        let wait = Mutex::new(wait);
        let work = move |_: &str, go_on: &mut dyn FnMut(f64) -> bool| {
            begins.send(()).unwrap();
            for share in [0.5, 1.0] {
                wait.lock().unwrap().recv().unwrap();
                if !go_on(share) {
                    return Ok(End::Stopped);
                }
            }
            Ok(End::Done { skipped: 0 })
        };
        (go, began, Box::new(work))
    }

    #[test]
    fn a_phrase_is_said_in_the_middle_of_a_call_and_the_call_goes_on_after_it() {
        let shelf = Shelf::new();
        let (go, began, work) = stretches();
        let d = Bench::with_calls(LONG, || Ok(()), |_| "words".into(), work);
        d.worker.transcribe(shelf.call());
        began.recv_timeout(WAIT).unwrap();
        // The first stretch is being done: the microphone waits for nothing.
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(d.hear_of_call(), Told::Progress(0.5));
        assert!(d.silent(), "the call waits while a phrase is said");
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("words".into()));
        assert_eq!(d.hear_of_call(), Told::Progress(1.0));
        assert_eq!(d.hear_of_call(), DONE);
    }

    #[test]
    fn a_call_waits_for_the_words_of_a_phrase_too() {
        let shelf = Shelf::new();
        let (go, began, work) = stretches();
        let (words, said) = channel();
        let d = Bench::with_calls(LONG, || Ok(()), move |_| said.recv().unwrap(), work);
        d.worker.transcribe(shelf.call());
        began.recv_timeout(WAIT).unwrap();
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(d.hear_of_call(), Told::Progress(0.5));
        assert!(d.silent());
        words.send("words".into()).unwrap();
        assert_eq!(d.hear_of_call(), Told::Progress(1.0));
    }

    #[test]
    fn a_phrase_that_came_to_nothing_lets_the_call_go_on() {
        let ends: [fn(&Bench); 2] = [
            |d| {
                d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
                d.worker.open();
                assert_eq!(d.hear(), Told::Opened);
                d.worker.give_up();
            },
            |d| {
                d.opens.send(Err(Trouble::NoMicrophone)).unwrap();
                d.worker.open();
                assert_eq!(d.hear(), Told::Failed(Trouble::NoMicrophone));
            },
        ];
        for end in ends {
            let shelf = Shelf::new();
            let (go, began, work) = stretches();
            let d = Bench::with_calls(LONG, || Ok(()), |_| String::new(), work);
            end(&d);
            d.worker.transcribe(shelf.call());
            began.recv_timeout(WAIT).unwrap();
            go.send(()).unwrap();
            go.send(()).unwrap();
            assert_eq!(d.hear_of_call(), Told::Progress(0.5));
            assert_eq!(d.hear_of_call(), Told::Progress(1.0));
            assert_eq!(d.hear_of_call(), DONE);
        }
    }

    #[test]
    fn a_call_and_a_phrase_share_one_model_which_rests_after_both() {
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
        let shelf = Shelf::new();
        let (go, began, work) = stretches();
        let rest = Duration::from_secs(2);
        let d = Bench::with_calls(rest, load, |_| "a".into(), work);
        d.worker.transcribe(shelf.call());
        began.recv_timeout(WAIT).unwrap();
        thread::sleep(rest * 3 / 2);
        assert_eq!(counts(), (1, 0), "kept while the call is done");
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("a".into()));
        go.send(()).unwrap();
        go.send(()).unwrap();
        while d.hear_of_call() != DONE {}
        assert_eq!(counts(), (1, 0));
        turns_into(counts, (1, 1));
    }

    #[test]
    fn a_call_no_longer_wanted_stops_even_while_a_phrase_is_said() {
        let shelf = Shelf::new();
        let (go, began, work) = stretches();
        let d = Bench::with_calls(LONG, || Ok(()), |_| String::new(), work);
        let call = shelf.call();
        let cancel = Arc::clone(&call.job.cancel);
        d.worker.transcribe(call);
        began.recv_timeout(WAIT).unwrap();
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        go.send(()).unwrap();
        assert_eq!(d.hear_of_call(), Told::Progress(0.5));
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(d.hear_of_call(), Told::Transcribed(Ok(End::Stopped)));
        assert!(shelf.state() == State::Waiting, "it is no failure");
    }

    #[test]
    fn a_worker_that_ends_stops_the_call() {
        let shelf = Shelf::new();
        let (go, began, work) = stretches();
        let Bench { worker, told, .. } =
            Bench::with_calls(LONG, || Ok(()), |_| String::new(), work);
        worker.transcribe(shelf.call());
        began.recv_timeout(WAIT).unwrap();
        go.send(()).unwrap();
        assert_eq!(told.recv_timeout(WAIT), Ok((0, Told::Progress(0.5))));
        drop(worker);
        // It may have stopped already, before this stretch.
        let _ = go.send(());
        let mut last = told.recv_timeout(WAIT);
        if last == Ok((0, Told::Progress(1.0))) {
            last = told.recv_timeout(WAIT);
        }
        assert_eq!(last, Ok((0, Told::Transcribed(Ok(End::Stopped)))));
    }

    #[test]
    fn a_recognizer_that_breaks_costs_one_call_and_no_phrase() {
        let shelf = Shelf::new();
        let broken = AtomicBool::new(true);
        let d = Bench::with_calls(
            LONG,
            || Ok(()),
            |_| "words".into(),
            move |_, _| {
                assert!(!broken.swap(false, Ordering::SeqCst), "broken on purpose");
                Ok(End::Done { skipped: 0 })
            },
        );
        d.worker.transcribe(shelf.call());
        let failed = Told::Transcribed(Err(CallError::Speech));
        assert_eq!(d.hear_of_call(), failed);
        assert!(shelf.state() == State::Failed);
        d.worker.transcribe(shelf.call());
        assert_eq!(d.hear_of_call(), DONE);
        d.opens.send(Ok(d.mic(&Arc::default()))).unwrap();
        d.worker.open();
        assert_eq!(d.hear(), Told::Opened);
        d.worker.finish(wanted());
        assert_eq!(d.hear(), Told::Heard("words".into()));
    }

    #[test]
    fn without_a_model_a_call_fails_and_is_told() {
        let shelf = Shelf::new();
        let load = || Err::<(), _>(Trouble::NoModel);
        let d = Bench::new(LONG, load, |_| String::new());
        for _ in 0..2 {
            d.worker.transcribe(shelf.call());
            let failed = Told::Transcribed(Err(CallError::Speech));
            assert_eq!(d.hear_of_call(), failed);
            assert!(shelf.state() == State::Failed);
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
            transcribe: Arc::new(|_, _, _| Ok(End::Stopped)),
            clip: Box::new(move |_| {
                let _ = &clipboard;
                true
            }),
        };
        let mut worker = Worker::with(parts, LONG, |_, _| {});
        worker.patience = WAIT;
        drop(worker);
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

    /// TYTS_RS_SOUND=<f32 samples at 16 kHz> cargo test --release -p tyts-app what_dictation_takes
    /// -- --ignored --nocapture
    ///
    /// It takes 11 minutes: the last number is of the models let go. Prints numbers alone.
    #[test]
    #[ignore = "measures, and takes 11 minutes"]
    fn what_dictation_takes() {
        let file = std::env::var_os("TYTS_RS_SOUND").expect("TYTS_RS_SOUND=<file>");
        let length = sound_of(&file).expect("a sound").len();
        println!("sound: {:.1} s", length as f32 / 16_000.0);
        let open = move || sound_of(&file).ok_or(Trouble::NoMicrophone);
        let (tell, told) = channel();
        println!("memory before: {} MB", memory());
        let worker = Worker::with(
            parts(open, |_| false, |_| 0.0, |s| s),
            REST,
            move |_, what| tell.send(what).unwrap(),
        );
        let phrase = || {
            worker.open();
            assert_eq!(told.recv_timeout(WAIT).unwrap(), Told::Opened);
            let began = Instant::now();
            worker.finish(wanted());
            let heard = told.recv_timeout(Duration::from_secs(120)).unwrap();
            assert!(matches!(heard, Told::Heard(_)), "no words");
            began.elapsed().as_millis()
        };
        println!("first phrase, with the models: {} ms", phrase());
        println!("memory after it: {} MB", memory());
        for i in 1..=10 {
            println!("phrase {i}: {} ms, {} MB", phrase(), memory());
        }
        // One more, not timed: looking takes time too.
        worker.open();
        assert_eq!(told.recv_timeout(WAIT).unwrap(), Told::Opened);
        worker.finish(wanted());
        let mut most = 0;
        while let Err(e) = told.recv_timeout(Duration::from_millis(20)) {
            assert_eq!(e, RecvTimeoutError::Timeout);
            most = most.max(memory());
        }
        println!("memory during a phrase, at most: {most} MB");
        thread::sleep(REST + Duration::from_secs(60));
        println!("memory after 11 minutes: {} MB", memory());
    }

    /// Needs scripts/fetch-models.sh and the voice Milena, as the phrase above.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs the downloaded models"]
    fn a_spoken_call_becomes_lines_put_right() {
        let shelf = Shelf::new();
        let file = shelf._folder.path().join("said.wav");
        let said = std::process::Command::new("say")
            .args(["-v", "Milena", "--data-format=LEF32@16000", "-o"])
            .arg(&file)
            .arg("Мама мыла раму, а потом пошла гулять.")
            .status();
        assert!(said.unwrap().success());
        let sound = sound_of(file.as_os_str()).unwrap();
        let track = shelf.calls.track(&shelf.id, Track::Microphone).unwrap();
        let mut writer = TrackWriter::create(&track).unwrap();
        writer.write(Duration::ZERO, &sound).unwrap();
        writer.finish().unwrap();

        let (tell, told) = channel();
        let no_microphone = || Err::<Vec<f32>, _>(Trouble::NoMicrophone);
        let worker = Worker::with(
            parts(no_microphone, |_| false, |_| 0.0, |s| s),
            LONG,
            move |_, what| tell.send(what).unwrap(),
        );
        let mut call = shelf.call();
        call.settings.corrections = vec![tyts_core::Correction {
            heard: "раму".into(),
            right: "окно".into(),
        }];
        worker.transcribe(call);
        let ended = loop {
            match told.recv_timeout(Duration::from_secs(60)).unwrap() {
                Told::Progress(_) => {}
                ended => break ended,
            }
        };
        assert_eq!(ended, DONE);
        assert!(shelf.state() == State::Done);
        let lines = shelf.calls.lines(&shelf.id).unwrap();
        assert!(lines[0].text.to_lowercase().contains("мыла окно"));
    }

    /// TYTS_RS_SOUND=<f32 samples at 16 kHz, 30 s of speech> cargo test --release -p tyts-app
    /// what_a_phrase_takes_in_the_middle_of_a_call -- --ignored --nocapture
    ///
    /// Prints numbers alone.
    #[test]
    #[ignore = "measures"]
    fn what_a_phrase_takes_in_the_middle_of_a_call() {
        let file = std::env::var_os("TYTS_RS_SOUND").expect("TYTS_RS_SOUND=<file>");
        let sound = Arc::new(sound_of(&file).expect("a sound"));
        let speech = Arc::new(load().unwrap());
        println!("models: {} MB", memory());
        // How long each part took, and the most memory meanwhile.
        let at_once = |parts: &[usize]| {
            let began = Instant::now();
            let threads: Vec<_> = parts
                .iter()
                .map(|seconds| {
                    let (speech, sound) = (Arc::clone(&speech), Arc::clone(&sound));
                    let length = (seconds * 16_000).min(sound.len());
                    thread::spawn(move || {
                        recognize(&speech, &sound[..length], &wanted()).unwrap();
                        began.elapsed().as_millis()
                    })
                })
                .collect();
            let mut most = 0;
            while threads.iter().any(|t| !t.is_finished()) {
                most = most.max(memory());
            }
            let took: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            println!(
                "{parts:?} s: {took:?} ms, at most {most} MB, then {} MB",
                memory()
            );
        };
        for parts in [&[5][..], &[28], &[28, 5]] {
            for _ in 0..4 {
                at_once(parts);
            }
        }
    }

    /// Of this process, as the system counts it.
    fn memory() -> u64 {
        let id = std::process::id().to_string();
        let mut ask = if cfg!(windows) {
            let mut ask = std::process::Command::new("powershell");
            let what = format!("(Get-Process -Id {id}).WorkingSet64 / 1KB");
            ask.args(["-NoProfile", "-Command", &what]);
            ask
        } else {
            let mut ask = std::process::Command::new("/bin/ps");
            ask.args(["-o", "rss=", "-p", &id]);
            ask
        };
        let out = ask.output().unwrap().stdout;
        let kilobytes: f64 = String::from_utf8(out).unwrap().trim().parse().unwrap();
        kilobytes as u64 / 1024
    }
}
