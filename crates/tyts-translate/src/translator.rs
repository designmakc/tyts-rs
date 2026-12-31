//! The thread that translates. It keeps one engine with one direction loaded, and lets it go when there is
//! nothing to do.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use std::{fmt, fs, io, thread};

use tyts_core::write_whole;

use crate::text::{Line, cut_long, plain_text, translate_text};
use crate::{Engine, ModelFiles, ModelState, Models, TranslateError};

/// The longest text translated at once, in characters.
pub const MAX_TEXT: usize = 6000;
/// How long the engine stays in memory without a text.
const REST: Duration = Duration::from_secs(5 * 60);

/// Who asks. A new question takes the place of the last one from the same place only: a translation in place
/// does not leave a pinned card waiting for ever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Card,
    InPlace,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Ask {
    pub text: String,
    pub from: String,
    pub to: String,
}

/// A translation.
#[derive(Clone, PartialEq, Eq)]
pub struct Done {
    pub lines: Vec<Line>,
    /// The end of a text longer than `MAX_TEXT`, as it was.
    pub rest: String,
}

impl Done {
    /// What was translated, to copy.
    pub fn text(&self) -> String {
        plain_text(&self.lines)
    }

    /// The translation and the rest, to paste over the text: nothing of it is lost.
    pub fn whole(&self) -> String {
        self.text() + &self.rest
    }

    /// Whether a part of the text stayed as it was; the person is told.
    pub fn is_cut(&self) -> bool {
        !self.rest.is_empty()
    }
}

/// The answer to a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Done(Done),
    /// These languages have no models here yet; their size together. Nothing is downloaded by itself.
    Missing {
        languages: Vec<String>,
        bytes: u64,
    },
    Failed(TranslateError),
}

// What the person translates is never printed.
impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Ask { text, from, to } = self;
        write!(f, "Ask({from}-{to}, {} characters)", text.chars().count())
    }
}

impl fmt::Debug for Done {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rest = self.rest.chars().count();
        write!(f, "Done({:?}, rest of {rest} characters)", self.lines)
    }
}

struct Order {
    place: Place,
    /// Which question of its place it is.
    turn: u64,
    number: u64,
    ask: Ask,
}

type Start<E> = Box<dyn FnMut(bool) -> Result<E, TranslateError> + Send>;
type Translate<E> = fn(&mut E, &str, &str, &[String]) -> Result<Vec<String>, TranslateError>;
type FilesOf = Box<dyn Fn(&str, &str) -> Option<ModelFiles> + Send>;
type StateOf = Box<dyn Fn(&str) -> (ModelState, u64) + Send>;

/// What the thread works with: an engine `E`.
struct Parts<E> {
    /// Told whether to make the machine code anew rather than trust what was kept.
    start: Start<E>,
    load: fn(&mut E, &str, &str, &ModelFiles) -> Result<(), TranslateError>,
    translate: Translate<E>,
    files: FilesOf,
    /// The state of a language's models, and their size.
    models: StateOf,
}

/// The last question of each place.
#[derive(Default)]
struct Turns([AtomicU64; 2]);

impl Turns {
    fn of(&self, place: Place) -> &AtomicU64 {
        &self.0[place as usize]
    }

    fn next(&self, place: Place) -> u64 {
        self.of(place).fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// The thread ends when this is dropped, after the question it is at.
pub struct Translator {
    /// None: only to look whether to rest.
    orders: Sender<Option<Order>>,
    rests: Arc<AtomicBool>,
    turns: Arc<Turns>,
}

impl Translator {
    /// `wasm`: the file of the engine. `cache`: a folder of Tyts's own for its machine code and nothing else,
    /// an absolute path: it is deleted whole when the engine does not start. A link there is left alone. `tell` is called in the thread,
    /// with the number the question came with.
    pub fn start(
        wasm: PathBuf,
        cache: PathBuf,
        models: Arc<Models>,
        tell: impl Fn(Place, u64, Told) + Send + 'static,
    ) -> Translator {
        let there = Arc::clone(&models);
        let parts = Parts {
            start: Box::new(move |anew| {
                let wasm = fs::read(&wasm).map_err(|_| TranslateError::Engine)?;
                // Without the cache the start only takes longer.
                let cache = is_safe(&cache, anew).then_some(cache.as_path());
                let code = cache.map(|cache| cache.join(CODE));
                let engine = Engine::new(&wasm, code.as_deref())?;
                if let Some(cache) = cache {
                    leave(cache);
                }
                Ok(engine)
            }),
            load: Engine::load,
            translate: Engine::translate,
            files: Box::new(move |from, to| there.files(from, to)),
            models: Box::new(move |code| (models.state(code), models.size(code).unwrap_or(0))),
        };
        Translator::with(parts, REST, tell)
    }

    /// `rest`: how long the engine stays without a text.
    fn with<E: 'static>(
        parts: Parts<E>,
        rest: Duration,
        tell: impl Fn(Place, u64, Told) + Send + 'static,
    ) -> Translator {
        let (orders, receiver) = channel();
        let turns = Arc::<Turns>::default();
        let current = Arc::clone(&turns);
        let rests = Arc::<AtomicBool>::default();
        let rests_now = Arc::clone(&rests);
        thread::spawn(move || {
            Desk {
                parts,
                engine: None,
                turns: current,
                rests: rests_now,
            }
            .work(&receiver, rest, tell);
        });
        Translator {
            orders,
            rests,
            turns,
        }
    }

    /// The answer comes with `number`, unless another question of the same place comes first.
    pub fn ask(&self, place: Place, number: u64, ask: Ask) {
        let turn = self.turns.next(place);
        // The thread ends only with the translator.
        let _ = self.orders.send(Some(Order {
            place,
            turn,
            number,
            ask,
        }));
    }

    /// While `now` lasts the engine does not stay after what it is asked: something else needs the memory.
    /// Nothing is waited for here.
    pub fn rest_now(&self, now: bool) {
        if !self.rests.swap(now, Ordering::SeqCst) && now {
            let _ = self.orders.send(None);
        }
    }

    /// The last question of this place needs no answer any more.
    pub fn forget(&self, place: Place) {
        self.turns.next(place);
    }
}

/// An engine and the direction loaded into it.
struct Loaded<E> {
    engine: E,
    from: String,
    to: String,
}

struct Desk<E> {
    parts: Parts<E>,
    engine: Option<Loaded<E>>,
    turns: Arc<Turns>,
    rests: Arc<AtomicBool>,
}

impl<E> Desk<E> {
    fn work(
        mut self,
        orders: &Receiver<Option<Order>>,
        rest: Duration,
        tell: impl Fn(Place, u64, Told),
    ) {
        loop {
            let order = if self.engine.is_some() {
                // What is asked already comes first all the same.
                let now = self.rests.load(Ordering::SeqCst);
                orders.recv_timeout(if now { Duration::ZERO } else { rest })
            } else {
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let order = match order {
                Ok(Some(order)) => order,
                Ok(None) => continue,
                Err(RecvTimeoutError::Timeout) => {
                    self.engine = None;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if !self.wanted(&order) {
                continue;
            }
            let told = catch_unwind(AssertUnwindSafe(|| self.answer(&order)));
            let told = told.unwrap_or_else(|_| {
                self.engine = None;
                Told::Failed(TranslateError::Stopped)
            });
            if self.wanted(&order) {
                tell(order.place, order.number, told);
            }
        }
    }

    fn wanted(&self, order: &Order) -> bool {
        self.turns.of(order.place).load(Ordering::SeqCst) == order.turn
    }

    fn answer(&mut self, order: &Order) -> Told {
        let Ask { text, from, to } = &order.ask;
        if from != to {
            let mut missing = Vec::new();
            let mut bytes = 0;
            for code in [from, to].into_iter().filter(|code| *code != "en") {
                match (self.parts.models)(code) {
                    (ModelState::Ready, _) => {}
                    (ModelState::Absent, size) => {
                        missing.push(code.clone());
                        bytes += size;
                    }
                    (ModelState::Unsupported, _) => return Told::Failed(TranslateError::NoPair),
                }
            }
            if !missing.is_empty() {
                return Told::Missing {
                    languages: missing,
                    bytes,
                };
            }
        }
        let (head, rest) = cut_long(text, MAX_TEXT);
        // One question deletes the kept machine code once at most.
        let mut cleared = false;
        let lines = translate_text(head, from, to, |sentences, from, to| {
            if !self.wanted(order) {
                // Nobody hears it.
                return Err(TranslateError::Stopped);
            }
            self.translate(from, to, sentences, &mut cleared)
        });
        match lines {
            Ok(lines) => Told::Done(Done {
                lines,
                rest: rest.to_string(),
            }),
            Err(e) => Told::Failed(e),
        }
    }

    fn translate(
        &mut self,
        from: &str,
        to: &str,
        sentences: &[String],
        cleared: &mut bool,
    ) -> Result<Vec<String>, TranslateError> {
        if !matches!(&self.engine, Some(l) if l.from == from && l.to == to) {
            // Gone before the next one comes: two directions at once take half as much memory again.
            self.engine = None;
            let files = (self.parts.files)(from, to).ok_or(TranslateError::NoPair)?;
            self.engine = Some(self.load(from, to, &files, cleared)?);
        }
        let loaded = self.engine.as_mut().ok_or(TranslateError::Stopped)?;
        let answers = (self.parts.translate)(&mut loaded.engine, from, to, sentences);
        if answers.is_err() {
            self.engine = None;
        }
        answers
    }

    /// A new engine with one direction. The kept machine code may be damaged in a way only its work shows:
    /// after a failure it is made anew, and the engine gets a second try.
    fn load(
        &mut self,
        from: &str,
        to: &str,
        files: &ModelFiles,
        cleared: &mut bool,
    ) -> Result<Loaded<E>, TranslateError> {
        let mut anew = false;
        loop {
            let engine = (self.parts.start)(anew).and_then(|mut engine| {
                (self.parts.load)(&mut engine, from, to, files)?;
                Ok(engine)
            });
            match engine {
                Ok(engine) => {
                    return Ok(Loaded {
                        engine,
                        from: from.to_string(),
                        to: to.to_string(),
                    });
                }
                Err(e) if !*cleared && may_be_the_cache(e) => {
                    *cleared = true;
                    anew = true;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// The file in the cache that tells what the others held when Tyts left them.
const SUM: &str = "sum";
/// The characters of a sum.
const SUM_LONG: usize = 16;
/// The folder in the cache that wasmtime has to itself: it deletes what it does not know there.
const CODE: &str = "code";

// All this is against damage, and against reaching out of Tyts's own folder. It is no protection from malice:
// who can write into the folder can write the sum too.

/// Whether the engine may use the cache: it is as the last start left it, or there is nothing in it any more.
/// `anew`: what is there is not to be trusted, whatever the sum says.
fn is_safe(cache: &Path, anew: bool) -> bool {
    match fs::symlink_metadata(cache) {
        // A link is not a folder here: where it leads is not Tyts's to run or to delete.
        Ok(found) if !found.is_dir() => false,
        Ok(_) => (!anew && is_as_left(cache)) || fs::remove_dir_all(cache).is_ok(),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Whether the machine code is what the last start left. wasmtime does not notice a changed byte, and running
/// it may end the whole program, each time again: no error comes that could be answered.
fn is_as_left(cache: &Path) -> bool {
    // In this order: where there is a link in the place of the sum, `sum` fails, and the link is not read.
    sum(cache).is_ok_and(|now| left(cache).is_ok_and(|left| now == left))
}

/// The sum of the last start. A longer file is not a sum, and is not read whole.
fn left(cache: &Path) -> io::Result<String> {
    let mut left = String::new();
    let file = fs::File::open(cache.join(SUM))?;
    file.take(SUM_LONG as u64 + 1).read_to_string(&mut left)?;
    Ok(left)
}

fn leave(cache: &Path) {
    if let Ok(sum) = sum(cache) {
        // Without it the next start only takes longer.
        let _ = write_whole(&cache.join(SUM), sum.as_bytes());
    }
}

/// Of the names and the bytes of the machine code. Another version of Rust may count otherwise: then the code
/// is made again. Links are not followed: wasmtime makes none, and with one there is no sum.
fn sum(cache: &Path) -> io::Result<String> {
    let mut files = Vec::new();
    let mut folders = vec![cache.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            // What wasmtime notes about a file lies beside it, under a name with an ending, and changes.
            let is_code = path.extension().is_none() && path.file_name() != Some(SUM.as_ref());
            if kind.is_dir() {
                folders.push(path);
            } else if !kind.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            } else if is_code {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for file in files {
        file.hash(&mut hasher);
        fs::read(file)?.hash(&mut hasher);
    }
    Ok(format!("{:0SUM_LONG$x}", hasher.finish()))
}

/// Not when a file of the model is what cannot be read.
fn may_be_the_cache(e: TranslateError) -> bool {
    matches!(
        e,
        TranslateError::Engine
            | TranslateError::Model(io::ErrorKind::InvalidData | io::ErrorKind::OutOfMemory)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc::Receiver;

    use super::*;

    const SOON: Duration = Duration::from_secs(10);
    const LONG: Duration = Duration::from_secs(1000);

    /// What the engines did, in order.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl Log {
        fn add(&self, what: impl Into<String>) {
            self.0.lock().unwrap().push(what.into());
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    struct Fake {
        log: Log,
        fail_load: Option<TranslateError>,
        /// Taken before each translation: the test lets it go on.
        gate: Arc<Mutex<()>>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.log.add("end");
        }
    }

    fn files() -> ModelFiles {
        ModelFiles {
            model: "m".into(),
            lex: "l".into(),
            vocabs: Vec::new(),
        }
    }

    struct Bench {
        translator: Translator,
        told: Receiver<(Place, u64, Told)>,
        log: Log,
        gate: Arc<Mutex<()>>,
    }

    /// `starts`: how each start goes, an error of the start or of the first load; then all go well.
    fn bench(rest: Duration, starts: Vec<Result<Option<TranslateError>, TranslateError>>) -> Bench {
        let log = Log::default();
        let gate = Arc::<Mutex<()>>::default();
        let (sender, told) = channel();
        let mut starts = starts.into_iter();
        let (start_log, start_gate) = (log.clone(), Arc::clone(&gate));
        let parts = Parts {
            start: Box::new(move |anew| {
                if anew {
                    start_log.add("clear");
                }
                start_log.add("start");
                Ok(Fake {
                    fail_load: starts.next().unwrap_or(Ok(None))?,
                    log: start_log.clone(),
                    gate: Arc::clone(&start_gate),
                })
            }),
            load: |fake: &mut Fake, from, to, _| {
                fake.log.add(format!("load {from}-{to}"));
                fake.fail_load.map_or(Ok(()), Err)
            },
            translate: |fake, from, to, sentences| {
                fake.log.add(format!("{from}-{to}"));
                drop(fake.gate.lock().unwrap());
                match sentences[0].as_str() {
                    "Panic." => panic!("on purpose"),
                    "Break." => Err(TranslateError::Stopped),
                    _ => Ok(sentences.iter().map(|s| format!("{to}({s})")).collect()),
                }
            },
            files: Box::new(|_, _| Some(files())),
            models: Box::new(|code| match code {
                "de" | "uk" | "ru" => (ModelState::Ready, 1),
                "fr" => (ModelState::Absent, 30),
                "es" => (ModelState::Absent, 12),
                _ => (ModelState::Unsupported, 0),
            }),
        };
        let translator = Translator::with(parts, rest, move |place, number, told| {
            let _ = sender.send((place, number, told));
        });
        Bench {
            translator,
            told,
            log,
            gate,
        }
    }

    impl Bench {
        fn ask(&self, place: Place, number: u64, text: &str, from: &str, to: &str) {
            let ask = Ask {
                text: text.into(),
                from: from.into(),
                to: to.into(),
            };
            self.translator.ask(place, number, ask);
        }

        fn next(&self) -> (Place, u64, Told) {
            self.told.recv_timeout(SOON).expect("an answer")
        }

        /// The answer to a question of the card.
        fn answer(&self, text: &str, from: &str, to: &str) -> Told {
            self.ask(Place::Card, 7, text, from, to);
            let (place, number, told) = self.next();
            assert_eq!((place, number), (Place::Card, 7));
            told
        }

        fn until(&self, what: &str) {
            let start = std::time::Instant::now();
            while !self.log.0.lock().unwrap().iter().any(|w| w == what) {
                assert!(start.elapsed() < SOON, "no {what}");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn text(told: Told) -> String {
        match told {
            Told::Done(done) => done.whole(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_direction_is_kept_and_another_takes_its_place() {
        let b = bench(LONG, vec![]);
        assert_eq!(text(b.answer("A.", "ru", "en")), "en(A.)");
        assert_eq!(text(b.answer("B.", "ru", "en")), "en(B.)");
        assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "ru-en"]);
        assert_eq!(text(b.answer("C.", "en", "ru")), "ru(C.)");
        assert_eq!(b.log.take(), ["end", "start", "load en-ru", "en-ru"]);
    }

    #[test]
    fn through_english_all_of_the_first_step_goes_before_the_second() {
        let b = bench(LONG, vec![]);
        assert_eq!(text(b.answer("A. B.", "de", "uk")), "uk(en(A.)) uk(en(B.))");
        let steps = [
            "start",
            "load de-en",
            "de-en",
            "end",
            "start",
            "load en-uk",
            "en-uk",
        ];
        assert_eq!(b.log.take(), steps);
    }

    #[test]
    fn the_engine_goes_when_there_is_nothing_to_do_and_comes_back() {
        let b = bench(Duration::from_millis(20), vec![]);
        b.answer("A.", "ru", "en");
        b.until("end");
        b.log.take();
        assert_eq!(text(b.answer("B.", "ru", "en")), "en(B.)");
        b.until("end");
        assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "end"]);
    }

    #[test]
    fn asked_to_rest_the_engine_goes_at_once_and_comes_back() {
        let b = bench(LONG, vec![]);
        b.answer("A.", "ru", "en");
        b.log.take();
        b.translator.rest_now(true);
        b.until("end");
        b.translator.rest_now(false);
        b.log.take();
        assert_eq!(text(b.answer("B.", "ru", "en")), "en(B.)");
        // It stays again.
        assert_eq!(text(b.answer("C.", "ru", "en")), "en(C.)");
        assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "ru-en"]);
    }

    #[test]
    fn what_is_asked_already_is_translated_before_the_rest() {
        let b = bench(LONG, vec![]);
        let hold = b.gate.lock().unwrap();
        b.ask(Place::Card, 1, "A.", "ru", "en");
        b.until("ru-en");
        b.ask(Place::InPlace, 2, "B.", "ru", "en");
        b.translator.rest_now(true);
        drop(hold);
        for (place, number, is) in [(Place::Card, 1, "en(A.)"), (Place::InPlace, 2, "en(B.)")] {
            let told = b.next();
            assert_eq!((told.0, told.1, text(told.2)), (place, number, is.into()));
        }
        b.until("end");
        // One engine for both.
        assert_eq!(
            b.log.take(),
            ["start", "load ru-en", "ru-en", "ru-en", "end"]
        );
    }

    #[test]
    fn a_rest_that_is_over_before_the_translation_lets_nothing_go() {
        let b = bench(LONG, vec![]);
        let hold = b.gate.lock().unwrap();
        b.ask(Place::Card, 1, "A.", "ru", "en");
        b.until("ru-en");
        b.translator.rest_now(true);
        b.translator.rest_now(false);
        drop(hold);
        b.next();
        b.answer("B.", "ru", "en");
        assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "ru-en"]);
    }

    #[test]
    fn asked_while_it_rests_a_text_is_translated_and_the_engine_goes_again() {
        let b = bench(LONG, vec![]);
        b.translator.rest_now(true);
        for _ in 0..2 {
            assert_eq!(text(b.answer("A.", "ru", "en")), "en(A.)");
            b.until("end");
            assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "end"]);
        }
    }

    #[test]
    fn a_failed_start_or_first_load_clears_the_cache_and_is_tried_once_more() {
        let bad = TranslateError::Model(io::ErrorKind::InvalidData);
        for failure in [Err(TranslateError::Engine), Ok(Some(bad))] {
            let b = bench(LONG, vec![failure]);
            assert_eq!(text(b.answer("A.", "ru", "en")), "en(A.)");
            let log = b.log.take();
            assert_eq!(log.iter().filter(|w| *w == "clear").count(), 1);
            assert_eq!(log.iter().filter(|w| *w == "start").count(), 2);

            let b = bench(LONG, vec![failure, failure]);
            let error = failure.err().unwrap_or(bad);
            assert_eq!(b.answer("A.", "ru", "en"), Told::Failed(error));
            let log = b.log.take();
            assert_eq!(log.iter().filter(|w| *w == "clear").count(), 1);
            assert_eq!(log.iter().filter(|w| *w == "start").count(), 2);
            // The next question begins anew.
            assert_eq!(text(b.answer("A.", "ru", "en")), "en(A.)");
        }
    }

    #[test]
    fn two_steps_of_one_question_clear_the_cache_once() {
        let engine = Err(TranslateError::Engine);
        let b = bench(LONG, vec![engine, Ok(None), engine]);
        assert_eq!(
            b.answer("A.", "de", "uk"),
            Told::Failed(TranslateError::Engine)
        );
        assert_eq!(b.log.take().iter().filter(|w| *w == "clear").count(), 1);
    }

    #[test]
    fn a_model_file_that_is_not_there_is_not_the_cache() {
        let gone = TranslateError::Model(io::ErrorKind::NotFound);
        let b = bench(LONG, vec![Ok(Some(gone))]);
        assert_eq!(b.answer("A.", "ru", "en"), Told::Failed(gone));
        assert_eq!(b.log.take(), ["start", "load ru-en", "end"]);
    }

    #[test]
    fn after_a_break_or_a_panic_the_next_question_gets_a_new_engine() {
        let b = bench(LONG, vec![]);
        for text_of_it in ["Break.", "Panic."] {
            assert_eq!(
                b.answer(text_of_it, "ru", "en"),
                Told::Failed(TranslateError::Stopped)
            );
            assert_eq!(b.log.take().last().unwrap(), "end");
            assert_eq!(text(b.answer("A.", "ru", "en")), "en(A.)");
        }
    }

    #[test]
    fn an_older_question_of_the_same_place_is_not_answered() {
        let b = bench(LONG, vec![]);
        let hold = b.gate.lock().unwrap();
        b.ask(Place::Card, 1, "A.", "de", "uk");
        b.until("de-en");
        b.ask(Place::Card, 2, "B.", "de", "uk");
        b.ask(Place::InPlace, 3, "C.", "de", "en");
        b.ask(Place::Card, 4, "D.", "de", "en");
        drop(hold);
        let (place, number, told) = b.next();
        assert_eq!(
            (place, number, text(told)),
            (Place::InPlace, 3, "en(C.)".into())
        );
        let (place, number, told) = b.next();
        assert_eq!(
            (place, number, text(told)),
            (Place::Card, 4, "en(D.)".into())
        );
        assert!(b.told.try_recv().is_err());
        // The second step of the first question was never begun, nor the second question.
        assert_eq!(
            b.log.take(),
            ["start", "load de-en", "de-en", "de-en", "de-en"]
        );
    }

    #[test]
    fn a_forgotten_question_is_not_answered_and_the_engine_stays() {
        let b = bench(LONG, vec![]);
        let hold = b.gate.lock().unwrap();
        b.ask(Place::Card, 1, "A.", "ru", "en");
        b.until("ru-en");
        b.translator.forget(Place::Card);
        drop(hold);
        b.ask(Place::InPlace, 2, "B.", "ru", "en");
        assert_eq!(b.next().1, 2);
        assert_eq!(b.log.take(), ["start", "load ru-en", "ru-en", "ru-en"]);
    }

    #[test]
    fn without_models_the_answer_is_their_size_and_no_engine_starts() {
        let b = bench(LONG, vec![]);
        let missing = |languages: &[&str], bytes| Told::Missing {
            languages: languages.iter().map(|l| l.to_string()).collect(),
            bytes,
        };
        assert_eq!(b.answer("A.", "fr", "en"), missing(&["fr"], 30));
        assert_eq!(b.answer("A.", "ru", "es"), missing(&["es"], 12));
        assert_eq!(b.answer("A.", "fr", "es"), missing(&["fr", "es"], 42));
        let none = Told::Failed(TranslateError::NoPair);
        assert_eq!(b.answer("A.", "xx", "en"), none);
        // Into the same language there is nothing to translate.
        assert_eq!(text(b.answer("A.", "xx", "xx")), "A.");
        assert!(b.log.take().is_empty());
    }

    #[test]
    fn the_end_of_a_long_text_comes_back_as_it_was() {
        let b = bench(LONG, vec![]);
        let head = "а".repeat(MAX_TEXT - 1) + ".";
        let Told::Done(done) = b.answer(&head, "ru", "en") else {
            panic!("no translation");
        };
        assert!(!done.is_cut() && done.whole() == done.text());
        let rest = "\r\nКонец  как был.\n";
        let Told::Done(done) = b.answer(&(head.clone() + rest), "ru", "en") else {
            panic!("no translation");
        };
        assert!(done.is_cut());
        assert_eq!(done.text(), format!("en({head})"));
        assert_eq!(done.whole(), format!("en({head}){rest}"));
    }

    #[test]
    fn a_changed_missing_or_added_file_of_the_cache_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("engine");
        assert!(!is_as_left(&cache));
        fs::create_dir_all(cache.join("modules/v1")).unwrap();
        let code = cache.join("modules/v1/abc");
        fs::write(&code, "code").unwrap();
        assert!(!is_as_left(&cache));
        leave(&cache);
        assert!(is_as_left(&cache));
        fs::write(cache.join("modules/v1/abc.stats"), "used").unwrap();
        assert!(is_as_left(&cache));
        fs::write(&code, "cods").unwrap();
        assert!(!is_as_left(&cache));
        fs::write(&code, "code").unwrap();
        assert!(is_as_left(&cache));
        fs::write(cache.join("modules/v1/other"), "").unwrap();
        assert!(!is_as_left(&cache));
        leave(&cache);
        fs::remove_file(&code).unwrap();
        assert!(!is_as_left(&cache));
    }

    /// A cache as a start left it, and the file with its code.
    fn cache_in(dir: &Path) -> (PathBuf, PathBuf) {
        let cache = dir.join("engine");
        let code = cache.join("modules/v1/abc");
        fs::create_dir_all(cache.join("modules/v1")).unwrap();
        fs::write(&code, "code").unwrap();
        leave(&cache);
        (cache, code)
    }

    /// While it lives, this file cannot be deleted. It lets go in a failed test too.
    struct Held {
        #[cfg(unix)]
        folder: PathBuf,
        #[cfg(windows)]
        _open: fs::File,
    }

    impl Held {
        #[cfg(unix)]
        fn new(file: &Path) -> Held {
            let folder = file.parent().unwrap().to_path_buf();
            allow(&folder, 0o500);
            Held { folder }
        }

        #[cfg(windows)]
        fn new(file: &Path) -> Held {
            use std::os::windows::fs::OpenOptionsExt;
            // Others may read and write, not delete.
            let open = fs::OpenOptions::new().read(true).share_mode(3).open(file);
            Held {
                _open: open.unwrap(),
            }
        }
    }

    #[cfg(unix)]
    impl Drop for Held {
        fn drop(&mut self) {
            allow(&self.folder, 0o700);
        }
    }

    #[cfg(unix)]
    fn allow(folder: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_cache_is_used_as_it_was_left_or_begun_anew() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_safe(&dir.path().join("none"), false));
        let (cache, code) = cache_in(dir.path());
        assert!(is_safe(&cache, false) && code.exists());
        fs::write(&code, "cods").unwrap();
        assert!(is_safe(&cache, false) && !cache.exists());
        let (cache, _) = cache_in(dir.path());
        assert!(is_safe(&cache, true) && !cache.exists());
    }

    #[test]
    fn a_damaged_cache_that_cannot_be_deleted_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, code) = cache_in(dir.path());
        {
            let _held = Held::new(&code);
            assert!(is_safe(&cache, false));
            // The engine failed with it, though the sum is right.
            assert!(!is_safe(&cache, true));
        }
        let (cache, code) = cache_in(dir.path());
        fs::write(&code, "cods").unwrap();
        let held = Held::new(&code);
        assert!(!is_safe(&cache, false));
        assert!(code.exists());
        drop(held);
        assert!(is_safe(&cache, false) && !cache.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_the_cache_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (theirs, code) = cache_in(dir.path());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&theirs, &link).unwrap();
        for anew in [false, true] {
            assert!(!is_safe(&link, anew));
        }
        fs::write(&code, "cods").unwrap();
        assert!(!is_safe(&link, false));
        assert!(code.exists() && link.is_symlink());
        // Nor one that leads nowhere.
        fs::remove_dir_all(&theirs).unwrap();
        assert!(!is_safe(&link, false) && link.is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_cache_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("theirs");
        let file = theirs.join("file");
        fs::create_dir(&theirs).unwrap();
        fs::write(&file, "theirs").unwrap();
        for (target, name) in [(&theirs, "more"), (&file, "code"), (&file, "code.stats")] {
            let (cache, _) = cache_in(dir.path());
            std::os::unix::fs::symlink(target, cache.join(name)).unwrap();
            assert!(sum(&cache).is_err(), "{name}");
            leave(&cache);
            assert!(is_safe(&cache, false) && !cache.exists(), "{name}");
            assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_the_sum_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _) = cache_in(dir.path());
        // Whoever opens it waits for ever.
        let pipe = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        fs::remove_file(cache.join(SUM)).unwrap();
        std::os::unix::fs::symlink(&pipe, cache.join(SUM)).unwrap();
        let (sender, told) = channel();
        thread::spawn(move || sender.send(is_safe(&cache, false) && !cache.exists()));
        assert_eq!(told.recv_timeout(SOON), Ok(true));
        assert!(pipe.exists());
    }

    #[test]
    fn no_more_is_read_of_the_sum_than_a_sum_is_long() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, _) = cache_in(dir.path());
        assert_eq!(left(&cache).unwrap(), sum(&cache).unwrap());
        let more = left(&cache).unwrap() + &"0".repeat(100_000);
        fs::write(cache.join(SUM), more).unwrap();
        assert!(left(&cache).unwrap().len() <= SUM_LONG + 1);
        assert!(!is_as_left(&cache));
    }

    #[test]
    fn the_sum_is_written_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, code) = cache_in(dir.path());
        // The program ended while it wrote the next one.
        fs::write(cache.join("sum.new"), "01").unwrap();
        assert!(is_as_left(&cache));
        leave(&cache);
        assert!(is_as_left(&cache) && !cache.join("sum.new").exists());
        // The next one cannot be written: the last one stays.
        let left = fs::read(cache.join(SUM)).unwrap();
        fs::create_dir(cache.join("sum.new")).unwrap();
        fs::write(&code, "other").unwrap();
        leave(&cache);
        assert_eq!(fs::read(cache.join(SUM)).unwrap(), left);
        assert!(!is_as_left(&cache));
    }

    #[test]
    fn nothing_printed_holds_the_text() {
        let b = bench(LONG, vec![]);
        let ask = Ask {
            text: "secret".into(),
            from: "ru".into(),
            to: "en".into(),
        };
        assert_eq!(format!("{ask:?}"), "Ask(ru-en, 6 characters)");
        let long = "secret ".repeat(1000);
        let printed = format!("{:?}", b.answer(&long, "ru", "en"));
        assert!(!printed.contains("secret"), "{printed}");
    }
}
