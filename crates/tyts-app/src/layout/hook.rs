//! The part of the layouts on the hook's thread: the typist, and what becomes of the person's keys
//! when something goes wrong with it or with the thread that types.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use tyts_core::Verdict;
use tyts_layout::{
    Desk, Do, Field, Front, HOLD_MS, Keyboard, Known, Lexicon, Pointer, Press, Rules, Told, Typist,
};
use tyts_platform::Desktop;

/// Typing not over by then is stuck, and the keys go past the typist until it is.
const STUCK_MS: u64 = 2000;
/// A mark not heard so long after its keys were pressed never comes.
const LOST_MS: u64 = 500;
/// How often the other thread is told that the person types.
const AWAKE_MS: u64 = 1000;

/// What the other threads have for the typist.
pub enum Task {
    /// From now on it fixes and switches; what is to be done goes to these.
    Begin {
        jobs: Sender<Job>,
        due: Sender<Vec<Job>>,
        paused: bool,
    },
    Set(Box<Setup>),
    Lexicons(Vec<(String, Lexicon)>),
    Pause(bool),
    /// No more of it, once all it kept is given back.
    End,
    /// The other thread is about to type a fix.
    Due,
    Tick,
    Field(u32, Field),
    /// See `Typist::converted`.
    Converted(Option<u16>, bool),
    /// What became of the keys of the job with this number.
    Pressed(u64, Went),
    /// Tyts typed something else there: what was typed before is no longer at the cursor.
    Forget,
}

/// What became of keys that were to be pressed. No `Debug`: these are the person's words.
#[derive(Default, PartialEq)]
pub struct Went {
    /// The mark at their end is on its way.
    pub mark: bool,
    /// All went. If not, what is at the cursor is not what the typist takes to be there.
    pub whole: bool,
    /// Never pressed, and not to be any more.
    pub lost: Vec<Press>,
}

/// The keys to be let go that are down in the program, and all the others. `held`: known to be down
/// there before these. One that goes down again is only repeated.
pub fn split(keys: Vec<Press>, held: &[u16]) -> (Vec<Press>, Vec<Press>) {
    let mut never = Vec::new();
    keys.into_iter().partition(|key| match *key {
        Press::Again { vk, down: true } => {
            if !held.contains(&vk) {
                never.push(vk);
            }
            false
        }
        Press::Again { vk, .. } => !never.contains(&vk),
        _ => false,
    })
}

/// Notes what keys leave down in the program.
pub fn note_held(held: &mut Vec<u16>, vk: u16, down: bool) {
    held.retain(|&k| k != vk);
    if down {
        held.push(vk);
    }
}

/// Where the person types, told by the hook to the thread that presses. Only changes matter.
#[derive(Default)]
pub struct Now {
    /// Another after a click, and when the typist asks about a field it does not know.
    field: AtomicU64,
    /// Another after each key that went by to the program.
    passed: AtomicU64,
}

impl Now {
    /// The person is in another field, or may be.
    pub fn moves(&self) {
        self.field.fetch_add(1, Ordering::Relaxed);
    }

    /// A key went by to the program.
    pub fn types(&self) {
        self.passed.fetch_add(1, Ordering::Relaxed);
    }

    pub fn place(self: &Arc<Now>, window: Option<u64>) -> Place {
        Place {
            window,
            until: Instant::now() + Duration::from_millis(HOLD_MS),
            field: self.field.load(Ordering::Relaxed),
            passed: self.passed.load(Ordering::Relaxed),
            now: self.clone(),
        }
    }
}

/// What keys are for, as it was when they were decided on.
#[derive(Clone)]
pub struct Place {
    /// None: it could not be told.
    pub window: Option<u64>,
    /// Until then the typist keeps newer keys.
    pub until: Instant,
    field: u64,
    passed: u64,
    now: Arc<Now>,
}

impl Place {
    /// The person is in another field since, or may be.
    pub fn is_left(&self) -> bool {
        self.now.field.load(Ordering::Relaxed) != self.field
    }

    /// Newer keys are in the program already.
    pub fn is_overtaken(&self) -> bool {
        self.now.passed.load(Ordering::Relaxed) != self.passed
    }
}

pub struct Setup {
    pub eyes: Eyes,
    pub keyboards: Vec<Keyboard>,
    pub rules: Rules,
    pub known: Known,
}

/// Keys to press as one piece. No `Debug`: these are the person's words.
pub struct Batch {
    /// `Task::Pressed` tells of it with this.
    pub number: u64,
    pub place: Place,
    pub keys: Vec<Press>,
    /// Kept before these, for a place the person has left: only let go.
    pub left: Vec<Press>,
    /// Down in the program before all of them.
    pub held: Vec<u16>,
}

/// What the other thread is to do, in this order. No `Debug`: these are the person's words.
pub enum Job {
    Switch {
        window: u64,
        id: String,
    },
    Press(Batch),
    Ask(u32),
    /// Tell `Task::Due` and do what comes back before anything else.
    Due,
    Convert {
        cycle: Vec<u16>,
        now: Option<u16>,
    },
    Tell(Told),
    /// The person types: the typist needs its clock for a while.
    Awake,
}

/// Whether words are fixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fixing {
    #[default]
    Works,
    /// Typing is stuck.
    Waits,
    /// Something broke: not until Tyts is started again.
    Broken,
}

/// What a key of the layouts does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// To a layout, or to the next.
    Switch(Option<u16>),
    /// The tap that switched was the first of two.
    Unswitch,
    Fix,
}

pub struct Eyes(pub Box<dyn Desk + Send>);

impl Desk for Eyes {
    fn front(&self) -> Front {
        self.0.front()
    }

    fn layout(&self) -> Option<u16> {
        self.0.layout()
    }

    fn caps(&self) -> bool {
        self.0.caps()
    }

    fn full_screen(&self) -> bool {
        self.0.full_screen()
    }
}

/// The desktop itself, with the ids of the layouts in the order of the keyboards.
pub struct System(pub Arc<Desktop>, pub Vec<String>);

impl Desk for System {
    fn front(&self) -> Front {
        let (window, program) = self.0.front();
        Front { window, program }
    }

    fn layout(&self) -> Option<u16> {
        let id = self.0.keyboard()?;
        let place = self.1.iter().position(|known| *known == id)?;
        u16::try_from(place).ok()
    }

    fn caps(&self) -> bool {
        self.0.caps()
    }

    fn full_screen(&self) -> bool {
        self.0.full_screen()
    }
}

/// A key of the person's that was kept.
struct Kept {
    vk: u16,
    down: bool,
    /// It was kept before too, and pressed again.
    replayed: bool,
    /// None: it could not be told.
    window: Option<u64>,
    /// The person has clicked since.
    left: bool,
}

struct Mark {
    number: u64,
    sent: u64,
    pressed: Option<u64>,
    /// Of the fixer before: this typist knows nothing of it.
    old: bool,
}

/// The typist and what keeps the keyboard safe from it. While `past`, keys do not come to it: when
/// Tyts is paused, a key is recorded, typing is stuck or the typist broke.
pub struct Fixer {
    typist: Typist,
    /// None: it is not set yet.
    eyes: Option<Eyes>,
    ids: Vec<String>,
    jobs: Sender<Job>,
    due: Sender<Vec<Job>>,
    past: bool,
    paused: bool,
    recording: bool,
    ending: bool,
    fixing: Fixing,
    /// Pressed, and not heard to the end yet.
    marks: VecDeque<Mark>,
    number: u64,
    /// The keys the person holds.
    down: Vec<u16>,
    /// While past: given back, down in the program, and not up again.
    given: Vec<u16>,
    /// Kept from the program by the typist and not given back yet.
    kept: Vec<Kept>,
    /// Down in the program, as far as the hook let them by.
    held: Vec<u16>,
    awake: Option<u64>,
    now: Arc<Now>,
}

impl Fixer {
    /// `life`: no other fixer has the same, and so no two jobs have the same number.
    pub fn new(life: u32, jobs: Sender<Job>, due: Sender<Vec<Job>>, paused: bool) -> Fixer {
        Fixer {
            typist: Typist::default(),
            eyes: None,
            ids: Vec::new(),
            jobs,
            due,
            past: paused,
            paused,
            recording: false,
            ending: false,
            fixing: Fixing::Works,
            marks: VecDeque::new(),
            number: u64::from(life) << 32,
            down: Vec::new(),
            given: Vec::new(),
            kept: Vec::new(),
            held: Vec::new(),
            awake: None,
            now: Arc::default(),
        }
    }

    /// Takes the place of `old`, whose keys may still be on their way: until they are heard, all
    /// go past.
    pub fn follow(&mut self, mut old: Fixer, at: u64) {
        if !old.past {
            old.go_past(at);
        }
        self.now = old.now.clone();
        self.held = std::mem::take(&mut old.held);
        self.marks = std::mem::take(&mut old.marks);
        self.marks.iter_mut().for_each(|m| m.old = true);
        self.given = std::mem::take(&mut old.given);
        self.past |= !self.marks.is_empty();
    }

    /// Something broke in a fixer before: this one lets every key by.
    pub fn stay_broken(&mut self) {
        self.fixing = Fixing::Broken;
        self.past = true;
    }

    pub fn fixing(&self) -> Fixing {
        self.fixing
    }

    /// Everything is given back, and it was to end.
    pub fn is_over(&self) -> bool {
        self.ending && self.past && self.marks.is_empty()
    }

    /// Whether a key goes to the typist before Tyts's own keys are looked for.
    pub fn holding(&self, replayed: bool) -> bool {
        !self.past && self.typist.holding(replayed)
    }

    /// Every key of the person's, whatever becomes of it.
    pub fn see(&mut self, vk: u16, down: bool) {
        self.down.retain(|&k| k != vk);
        if down {
            self.down.push(vk);
        } else {
            self.given.retain(|&k| k != vk);
        }
    }

    /// `Pass`: the typist does not mind the key.
    pub fn key(&mut self, vk: u16, down: bool, replayed: bool, at: u64) -> Verdict {
        let verdict = self.judge(vk, down, replayed, at);
        if verdict == Verdict::Pass {
            note_held(&mut self.held, vk, down);
            if down && !replayed {
                self.now.types();
            }
        }
        verdict
    }

    fn judge(&mut self, vk: u16, down: bool, replayed: bool, at: u64) -> Verdict {
        if self.past {
            if replayed {
                self.given_back(vk, down, at);
            }
            return Verdict::Pass;
        }
        if self.awake.is_none_or(|told| at >= told + AWAKE_MS) {
            self.awake = Some(at);
            self.send(vec![Job::Awake]);
        }
        let Some(eyes) = &self.eyes else {
            return Verdict::Pass;
        };
        let typist = &mut self.typist;
        let heard = catch_unwind(AssertUnwindSafe(|| {
            typist.key(vk, down, replayed, at, eyes)
        }));
        let Ok((verdict, does)) = heard else {
            // After those kept before it, or it would overtake them.
            let behind = !self.kept.is_empty();
            if behind {
                self.keep(vk, down, replayed);
            }
            self.broke(at);
            return if behind { Verdict::Take } else { Verdict::Pass };
        };
        if verdict == Verdict::Take {
            self.keep(vk, down, replayed);
        }
        self.carry_on(does, at);
        verdict
    }

    /// While past, a key given back goes by to the program. The typist only notes that it came:
    /// it decides nothing until all it gave out is heard, and what it says is not done.
    fn given_back(&mut self, vk: u16, down: bool, at: u64) {
        self.given.retain(|&k| k != vk);
        if down {
            self.given.push(vk);
        }
        if self.marks.iter().any(|m| m.old) {
            // Of the fixer before.
            return;
        }
        self.note(at, |typist, eyes| typist.key(vk, down, true, at, eyes).1);
    }

    /// The typist hears of something, and what it wants done is not done.
    fn note(&mut self, at: u64, work: impl FnOnce(&mut Typist, &Eyes) -> Vec<Do>) -> Vec<Do> {
        let Some(eyes) = self.eyes.as_ref().filter(|_| self.fixing != Fixing::Broken) else {
            return Vec::new();
        };
        let typist = &mut self.typist;
        catch_unwind(AssertUnwindSafe(|| work(typist, eyes))).unwrap_or_else(|_| {
            self.broke(at);
            Vec::new()
        })
    }

    pub fn act(&mut self, act: Act, at: u64) {
        self.ask(at, |typist, eyes| match act {
            Act::Switch(to) => typist.switch(to, at, eyes),
            Act::Unswitch => typist.unswitch(at, eyes),
            Act::Fix => typist.fix(at, eyes),
        });
    }

    pub fn foreign(&mut self, vk: u16, down: bool, at: u64) {
        if down {
            self.now.types();
        }
        self.ask(at, |typist, _| typist.foreign_key(vk, down, at));
    }

    pub fn pointer(&mut self, kind: tyts_platform::Pointer, x: i32, y: i32, at: u64) {
        let kind = match kind {
            tyts_platform::Pointer::LeftDown => Pointer::LeftDown,
            tyts_platform::Pointer::LeftUp => Pointer::LeftUp,
            tyts_platform::Pointer::Other => Pointer::Other,
        };
        if kind != Pointer::LeftUp {
            self.kept.iter_mut().for_each(|k| k.left = true);
            self.now.moves();
        }
        self.ask(at, |typist, _| typist.pointer(kind, x, y, at));
    }

    /// The mark at the end of what was pressed is heard.
    pub fn typed(&mut self, at: u64) {
        if !self.marks.pop_front().is_some_and(|m| m.old) {
            self.tell(at, |typist, _| typist.pressed(at));
        }
        self.settle(at);
    }

    /// The hook began anew: keys may have been missed.
    pub fn restarted(&mut self, at: u64) {
        self.now.types();
        self.down.clear();
        self.given.clear();
        self.held.clear();
        self.tell(at, |typist, _| typist.forget());
    }

    pub fn record(&mut self, recording: bool, at: u64) {
        self.recording = recording;
        self.stop_or_go(at);
    }

    pub fn work(&mut self, task: Task, at: u64) {
        match task {
            // The listener's own.
            Task::Begin { .. } => {}
            Task::Set(setup) => {
                let Setup {
                    eyes,
                    keyboards,
                    rules,
                    known,
                } = *setup;
                self.ids = keyboards.iter().map(|k| k.id.clone()).collect();
                self.eyes = Some(eyes);
                self.tell(at, |typist, _| typist.configure(keyboards, rules, known));
            }
            Task::Lexicons(lexicons) => {
                self.tell(at, |typist, _| typist.set_lexicons(lexicons));
            }
            Task::Pause(paused) => {
                self.paused = paused;
                self.stop_or_go(at);
            }
            Task::End => {
                self.ending = true;
                self.stop_or_go(at);
            }
            Task::Due => {
                let mut jobs = Vec::new();
                if let (false, Some(eyes)) = (self.past, &self.eyes) {
                    let typist = &mut self.typist;
                    match catch_unwind(AssertUnwindSafe(|| typist.due(at, eyes))) {
                        Ok(does) => jobs = self.jobs(does, at),
                        Err(_) => self.broke(at),
                    }
                }
                // The other thread waits for it, empty or not.
                let _ = self.due.send(jobs);
            }
            Task::Tick => {
                self.ask(at, |typist, eyes| typist.tick(at, eyes));
                self.settle(at);
            }
            Task::Field(question, answer) => {
                self.ask(at, |typist, _| typist.field(question, answer, at));
            }
            Task::Converted(to, selected) => {
                self.ask(at, |typist, eyes| typist.converted(to, selected, at, eyes));
            }
            Task::Pressed(number, went) => {
                self.went(number, went, at);
                self.settle(at);
            }
            Task::Forget => self.ask(at, |typist, _| typist.forget()),
        }
    }

    fn went(&mut self, number: u64, went: Went, at: u64) {
        let place = self.marks.iter().position(|m| m.number == number);
        let old = place.is_some_and(|i| self.marks[i].old);
        match place {
            Some(i) if went.mark => self.marks[i].pressed = Some(at),
            Some(i) => drop(self.marks.remove(i)),
            // It is heard already, or waited for no more.
            None => {}
        }
        if went.whole || old {
            return;
        }
        let gone = place.is_some() && !went.mark;
        let does = self.note(at, |typist, _| {
            let mut does = if gone { typist.pressed(at) } else { vec![] };
            does.extend(typist.forget());
            does
        });
        if self.fixing == Fixing::Broken {
            return;
        }
        // Each key kept behind these knows what place it is for: see `those_left`.
        self.carry_on(does, at);
        // The typist waits for all it gave out: it is told that these came, and forgets them.
        for key in went.lost {
            if let Press::Again { vk, down } = key {
                self.unsaid(at, |typist, eyes| typist.key(vk, down, true, at, eyes).1);
            }
        }
        self.unsaid(at, |typist, _| typist.forget());
    }

    /// As `note`, and the marks of what is not pressed are not waited for.
    fn unsaid(&mut self, at: u64, work: impl FnOnce(&mut Typist, &Eyes) -> Vec<Do>) {
        let does = self.note(at, work);
        for _ in does.iter().filter(|d| matches!(d, Do::Press(_))) {
            self.note(at, |typist, _| typist.pressed(at));
        }
    }

    /// Before each key: the clock itself is in the thread that may be stuck.
    pub fn settle(&mut self, at: u64) {
        let lost = |m: &Mark| m.pressed.is_some_and(|p| at >= p + LOST_MS);
        self.marks.retain(|m| !lost(m));
        let stuck = |m: &Mark| m.pressed.is_none() && at >= m.sent + STUCK_MS;
        if self.fixing == Fixing::Works && self.marks.iter().any(stuck) {
            self.fixing = Fixing::Waits;
            if !self.past {
                self.go_past(at);
            }
            return;
        }
        if !self.past || !self.marks.is_empty() {
            return;
        }
        // Keys given back late, which the person has let go of since: the program holds them.
        let down = &self.down;
        let ups: Vec<Press> = std::mem::take(&mut self.given)
            .into_iter()
            .filter(|vk| !down.contains(vk))
            .map(|vk| Press::Again { vk, down: false })
            .collect();
        if !ups.is_empty() {
            let job = self.press(ups, at);
            return self.send(vec![job]);
        }
        if self.fixing == Fixing::Waits {
            self.fixing = Fixing::Works;
        }
        if !self.is_stopped() {
            self.past = false;
            self.tell(at, |typist, _| typist.forget());
        }
    }

    fn is_stopped(&self) -> bool {
        self.paused || self.recording || self.ending || self.fixing != Fixing::Works
    }

    fn stop_or_go(&mut self, at: u64) {
        if self.is_stopped() && !self.past {
            self.go_past(at);
        } else {
            self.settle(at);
        }
    }

    fn go_past(&mut self, at: u64) {
        self.tell(at, |typist, _| typist.forget());
        self.past = true;
    }

    /// The typist is not to be trusted any more, but it owes keys.
    fn broke(&mut self, at: u64) {
        self.typist = Typist::default();
        self.fixing = Fixing::Broken;
        self.past = true;
        let kept = self.all_kept();
        if !kept.is_empty() {
            let job = self.press(kept, at);
            self.send(vec![job]);
        }
    }

    /// Asks the typist when keys come to it.
    fn ask(&mut self, at: u64, work: impl FnOnce(&mut Typist, &Eyes) -> Vec<Do>) {
        if !self.past {
            self.tell(at, work);
        }
    }

    fn tell(&mut self, at: u64, work: impl FnOnce(&mut Typist, &Eyes) -> Vec<Do>) {
        let Some(eyes) = &self.eyes else {
            return;
        };
        let typist = &mut self.typist;
        match catch_unwind(AssertUnwindSafe(|| work(typist, eyes))) {
            Ok(does) => self.carry_on(does, at),
            Err(_) => self.broke(at),
        }
    }

    fn carry_on(&mut self, does: Vec<Do>, at: u64) {
        let jobs = self.jobs(does, at);
        self.send(jobs);
    }

    fn send(&self, jobs: Vec<Job>) {
        for job in jobs {
            // The other thread ends only after this one.
            let _ = self.jobs.send(job);
        }
    }

    fn jobs(&mut self, does: Vec<Do>, at: u64) -> Vec<Job> {
        // First: keys decided on in the same breath are for the field asked about.
        if does.iter().any(|d| matches!(d, Do::AskField(_))) {
            self.now.moves();
        }
        let job = |what| {
            Some(match what {
                Do::Switch { window, to } => Job::Switch {
                    window,
                    id: self.ids.get(usize::from(to))?.clone(),
                },
                Do::Press(keys) => self.press(keys, at),
                Do::AskField(number) => Job::Ask(number),
                Do::Later => Job::Due,
                Do::ConvertSelection { cycle, now } => Job::Convert { cycle, now },
                Do::Tell(told) => Job::Tell(told),
            })
        };
        does.into_iter().filter_map(job).collect()
    }

    fn press(&mut self, keys: Vec<Press>, at: u64) -> Job {
        self.number += 1;
        self.marks.push_back(Mark {
            number: self.number,
            sent: at,
            pressed: None,
            old: false,
        });
        Job::Press(self.batch(self.number, keys))
    }

    fn batch(&mut self, number: u64, keys: Vec<Press>) -> Batch {
        let window = self.window();
        let (left, keys) = match keys[..] {
            [] => (vec![], keys),
            // One let go late goes alone; anything else brings all that is kept.
            [Press::Again { vk, down: false }] => {
                let late = self.kept.iter().rposition(|k| k.vk == vk && !k.down);
                late.into_iter().for_each(|i| {
                    self.kept.remove(i);
                });
                (vec![], keys)
            }
            _ => self.those_left(keys, window),
        };
        Batch {
            number,
            place: self.now.place(window),
            keys,
            left,
            held: self.held.clone(),
        }
    }

    /// Keys are for where the person was when they were kept, and not for where they are by now.
    /// First those for a place that was left.
    fn those_left(&mut self, keys: Vec<Press>, now: Option<u64>) -> (Vec<Press>, Vec<Press>) {
        let mut kept = std::mem::take(&mut self.kept);
        // As the typist gives them back: those pressed again before go first.
        kept.sort_by_key(|k| !k.replayed);
        let is_left = |was: Kept| {
            let elsewhere = was.window.zip(now).is_some_and(|(was, now)| was != now);
            was.left || elsewhere
        };
        // The key that ended a word was kept first. It comes back as what it types, by itself or at
        // the end of the fix. No key pressed again is before a new one that ended a word: while any is
        // on its way, new keys are kept or `behind`, and end none.
        let again = |key: &Press| matches!(key, Press::Again { .. });
        let ended = !keys.iter().all(again) && !kept.is_empty() && is_left(kept.remove(0));
        keys.into_iter().partition(|key| {
            let &Press::Again { vk, down } = key else {
                return ended;
            };
            let place = kept.iter().position(|k| k.vk == vk && k.down == down);
            place.is_some_and(|i| is_left(kept.remove(i)))
        })
    }

    fn keep(&mut self, vk: u16, down: bool, replayed: bool) {
        self.kept.push(Kept {
            vk,
            down,
            replayed,
            window: self.window(),
            left: false,
        });
    }

    fn all_kept(&self) -> Vec<Press> {
        let again = |k: &Kept| Press::Again {
            vk: k.vk,
            down: k.down,
        };
        self.kept.iter().map(again).collect()
    }

    /// The one in front. Keys are kept and pressed even if it is this that broke.
    fn window(&self) -> Option<u64> {
        let eyes = self.eyes.as_ref();
        eyes.and_then(|e| catch_unwind(AssertUnwindSafe(|| e.front().window)).ok())
    }
}

impl Drop for Fixer {
    /// The hook is gone: what was kept still belongs to the person.
    fn drop(&mut self) {
        let kept = self.all_kept();
        if !kept.is_empty() {
            let batch = self.batch(0, kept);
            let _ = self.jobs.send(Job::Press(batch));
        }
    }
}
