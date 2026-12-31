//! The listener with the real matcher and the real typist, over a program that is only a text.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tyts_core::{Binding, Hotkey, Input, Verdict};
use tyts_layout::{
    Desk, Field, Front, KeyTable, Keyboard, Known, Learned, LearnedList, Lexicon, Press, Rules,
    Told,
};
use tyts_platform::{HookEvent, SystemKeyboard};

use super::Layouts;
use crate::LayoutWish;
use crate::state::{Problem, State};

use super::hands::{self, Hands};
use super::hook::{Batch, Eyes, Fixing, Job, Now, Place, Setup, Task, Went, split};
use crate::keys::{Action, Bound, Heard, Listener, Order};

const EN: usize = 0;
const RU: usize = 1;
const IDS: [&str; 2] = ["us", "russian"];
const BACK: u16 = 0x08;
const SHIFT: u16 = 0xa0;
const CTRL: u16 = 0xa2;
const F8: u16 = 0x77;
const F9: u16 = 0x78;
const LEFT: u16 = 0x25;
const TAB: u16 = 0x09;

const KEYS: &[u8] = b"QWERTYUIOP\xdb\xddASDFGHJKL\xba\xdeZXCVBNM\xbc\xbe\xbf ";
const LOWER: [&str; 2] = [
    "qwertyuiop[]asdfghjkl;'zxcvbnm,./ ",
    "йцукенгшщзхъфывапролджэячсмитьбю. ",
];

fn table(layout: usize) -> KeyTable {
    let lower = KEYS.iter().zip(LOWER[layout].chars());
    let letters = lower.flat_map(|(&vk, c)| {
        let upper = c.to_uppercase().next().unwrap();
        [((vk.into(), false), c), ((vk.into(), true), upper)]
    });
    KeyTable::new(letters)
}

pub fn keyboards() -> Vec<Keyboard> {
    [EN, RU]
        .map(|l| Keyboard {
            id: IDS[l].into(),
            lang: ["en", "ru"][l].into(),
            table: table(l),
        })
        .to_vec()
}

fn lexicons() -> Vec<(String, Lexicon)> {
    let list = |lang: &str| {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/layout");
        let words = std::fs::read_to_string(format!("{dir}/{lang}.txt")).unwrap();
        // The most frequent are first; all of them take a debug build a second.
        let words: Vec<&str> = words.lines().take(8000).collect();
        (lang.to_owned(), Lexicon::new(words.join("\n")))
    };
    vec![list("en"), list("ru")]
}

/// The program in front.
struct Screen {
    text: String,
    layout: usize,
    window: u64,
    down: Vec<u16>,
    /// The next question to it panics.
    breaks: bool,
}

struct Seen(Arc<Mutex<Screen>>);

impl Desk for Seen {
    fn front(&self) -> Front {
        let mut screen = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!std::mem::take(&mut screen.breaks), "broken on purpose");
        Front {
            window: screen.window,
            program: "notes".into(),
        }
    }

    fn layout(&self) -> Option<u16> {
        let screen = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Some(screen.layout as u16)
    }

    fn caps(&self) -> bool {
        false
    }

    fn full_screen(&self) -> bool {
        false
    }
}

/// In the system's stream, before the hook.
enum Event {
    Person(u16, bool),
    Ours(Press),
    Mark,
}

struct Bench {
    listener: Listener,
    orders: Sender<Order>,
    heard: Receiver<Heard>,
    screen: Arc<Mutex<Screen>>,
    jobs: Receiver<Job>,
    due: Receiver<Vec<Job>>,
    stream: VecDeque<Event>,
    now: u64,
    password: bool,
    told: Vec<Told>,
    converts: usize,
    /// The thread that types does nothing.
    frozen: bool,
    life: u32,
    /// Keys of these jobs the thread would not have pressed: the person went elsewhere.
    stale: usize,
    /// Tables, for what a key types.
    tables: [KeyTable; 2],
}

fn all() -> Went {
    Went {
        mark: true,
        whole: true,
        ..Went::default()
    }
}

fn rules() -> Rules {
    Rules {
        auto_fix: true,
        cycle: IDS.map(str::to_owned).to_vec(),
        languages: vec!["ru".into(), "en".into()],
        learn: true,
        ..Rules::default()
    }
}

impl Bench {
    fn new(keys: &[(Action, &str)]) -> Bench {
        let (orders, receiver) = channel();
        let (sender, heard) = channel();
        let screen = Arc::new(Mutex::new(Screen {
            text: String::new(),
            layout: EN,
            window: 7,
            down: vec![],
            breaks: false,
        }));
        let mut bench = Bench {
            listener: Listener::new(receiver, sender),
            orders,
            heard,
            screen,
            jobs: channel().1,
            due: channel().1,
            stream: VecDeque::new(),
            now: 10_000,
            password: false,
            told: vec![],
            converts: 0,
            frozen: false,
            life: 0,
            stale: 0,
            tables: [table(EN), table(RU)],
        };
        bench.bind(keys);
        bench.begin();
        bench
    }

    /// Switched on: a typist of its own. The ends of the thread of the one before.
    fn begin(&mut self) -> (Receiver<Job>, Receiver<Vec<Job>>) {
        let (jobs, job) = channel();
        let (due, answer) = channel();
        self.life += 1;
        self.send(Task::Begin {
            jobs,
            due,
            paused: false,
        });
        self.send(Task::Set(Box::new(Setup {
            eyes: Eyes(Box::new(Seen(self.screen.clone()))),
            keyboards: keyboards(),
            rules: rules(),
            known: Known {
                salt: "salt".into(),
                ..Known::default()
            },
        })));
        self.send(Task::Lexicons(lexicons()));
        let job = std::mem::replace(&mut self.jobs, job);
        (job, std::mem::replace(&mut self.due, answer))
    }

    fn bind(&mut self, keys: &[(Action, &str)]) {
        let keys = keys.iter().map(|&(action, key)| Binding {
            action: Bound::Does(action),
            hotkey: Hotkey::parse(key).unwrap(),
            hold: false,
        });
        self.order(Order::Match(keys.collect()));
    }

    fn order(&mut self, order: Order) {
        self.orders.send(order).unwrap();
        self.listener.hear(HookEvent::Woken { at_ms: self.now });
    }

    fn send(&mut self, task: Task) {
        self.order(Order::Layout(self.life, task));
    }

    /// From a thread of the typist before.
    fn send_late(&mut self, task: Task) {
        self.order(Order::Layout(self.life - 1, task));
    }

    fn screen(&self) -> std::sync::MutexGuard<'_, Screen> {
        self.screen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn text(&self) -> String {
        self.screen().text.clone()
    }

    // ---------------------------------------------------------- the system

    /// One thing of the stream comes to the hook, and past it to the program.
    fn hear(&mut self) -> bool {
        let Some(event) = self.stream.pop_front() else {
            return false;
        };
        let at_ms = self.now;
        let key = |vk, down| Input::Key { vk, down };
        match event {
            Event::Person(vk, down) => {
                let input = key(vk, down);
                let verdict = self.listener.hear(HookEvent::Input { input, at_ms });
                self.pass(vk, down, verdict);
            }
            Event::Ours(Press::Again { vk, down }) => {
                let input = key(vk, down);
                let verdict = self.listener.hear(HookEvent::Replayed { input, at_ms });
                self.pass(vk, down, verdict);
            }
            Event::Ours(Press::Key(vk)) => {
                self.type_key(vk, true);
                self.type_key(vk, false);
            }
            Event::Ours(Press::Text(text)) => self.screen().text.push_str(&text),
            Event::Ours(Press::CapsLock) => {}
            Event::Mark => {
                self.listener.hear(HookEvent::Typed { at_ms });
            }
        }
        true
    }

    fn pass(&mut self, vk: u16, down: bool, verdict: Verdict) {
        if verdict != Verdict::Take {
            self.type_key(vk, down);
        }
    }

    fn type_key(&mut self, vk: u16, down: bool) {
        let mut screen = self.screen.lock().unwrap_or_else(|e| e.into_inner());
        screen.down.retain(|&k| k != vk);
        if !down {
            return;
        }
        screen.down.push(vk);
        if vk == BACK {
            screen.text.pop();
        } else {
            let shift = screen.down.contains(&SHIFT);
            let c = self.tables[screen.layout].char_of(vk, shift, false);
            screen.text.extend(c);
        }
    }

    // ---------------------------------------------------------- the thread that types

    fn work(&mut self) -> bool {
        if self.frozen {
            return false;
        }
        let Ok(job) = self.jobs.try_recv() else {
            return false;
        };
        self.carry_out(job);
        true
    }

    fn carry_out(&mut self, job: Job) {
        match job {
            Job::Switch { window, id } => {
                assert_eq!(window, 7);
                self.screen().layout = IDS.iter().position(|i| *i == id).unwrap();
            }
            Job::Press(batch) => {
                self.stale += usize::from(batch.place.is_left());
                let number = batch.number;
                let went = self.pass_on(batch);
                self.send(Task::Pressed(number, went));
            }
            Job::Ask(question) => {
                let answer = if self.password {
                    Field::Password
                } else {
                    Field::Plain
                };
                self.send(Task::Field(question, answer));
            }
            Job::Due => {
                self.send(Task::Due);
                for job in self.due.try_recv().expect("an answer") {
                    self.carry_out(job);
                }
            }
            Job::Convert { .. } => self.converts += 1,
            Job::Tell(told) => self.told.push(told),
            Job::Awake => {}
        }
    }

    /// The system takes them all.
    fn pass_on(&mut self, batch: Batch) -> Went {
        let (ups, lost) = split(batch.left, &batch.held);
        let keys = ups.into_iter().chain(batch.keys);
        self.stream.extend(keys.map(Event::Ours));
        self.stream.push_back(Event::Mark);
        Went {
            whole: lost.is_empty(),
            lost,
            ..all()
        }
    }

    fn settle(&mut self) {
        while self.hear() || self.work() {}
    }

    // ---------------------------------------------------------- the person

    fn press(&mut self, vk: u16, down: bool) {
        self.now += 15;
        self.stream.push_back(Event::Person(vk, down));
    }

    fn tap(&mut self, vk: u16) {
        self.press(vk, true);
        self.press(vk, false);
    }

    /// The keys that type `text` on the US keyboard.
    fn type_keys(&mut self, text: &str) {
        for c in text.chars() {
            let (vk, _) = self.tables[EN].key_of(c).unwrap();
            self.tap(vk);
        }
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.type_keys(&c.to_string());
            self.settle();
        }
    }

    fn fixing(&self) -> Option<Fixing> {
        let fixing = |heard| match heard {
            Heard::Fixing(fixing) => Some(fixing),
            _ => None,
        };
        self.heard.try_iter().filter_map(fixing).last()
    }

    fn no_key_is_left_down(&self) {
        assert!(self.screen().down.is_empty(), "{:?}", self.screen().down);
    }
}

#[test]
fn a_word_in_the_wrong_layout_is_typed_again_in_the_right_one() {
    let mut d = Bench::new(&[]);
    d.type_text("ghbdtn ");
    assert_eq!(d.text(), "привет ");
    assert_eq!(d.screen().layout, RU);
    d.type_text("vbh ");
    assert_eq!(d.text(), "привет мир ");
    d.no_key_is_left_down();
}

#[test]
fn keys_typed_during_a_fix_come_after_it_in_their_order() {
    let mut d = Bench::new(&[]);
    // All of it is in the stream before anything is typed.
    d.type_keys("ghbdtn vbh ");
    d.settle();
    assert_eq!(d.text(), "привет мир ");
    d.no_key_is_left_down();
}

#[test]
fn a_key_given_back_may_begin_a_fix_of_its_own() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn ");
    while d.hear() {}
    // Kept: a whole word and its end, in the layout of now, then two more.
    d.type_keys("hello vbh ");
    while d.hear() {}
    assert_eq!(d.text(), "ghbdtn");
    d.settle();
    d.type_text("vbh ");
    assert!(d.text().starts_with("привет "), "{}", d.text());
    assert!(d.text().contains("мир мир "), "{}", d.text());
    d.no_key_is_left_down();
}

#[test]
fn the_keys_of_the_layouts_never_reach_the_program() {
    let keys = [
        (Action::Switch, "F8"),
        (Action::Fix, "F9"),
        (Action::Layout(EN as u16), "F7"),
    ];
    let mut d = Bench::new(&keys);
    let mut reached = vec![];
    for vk in [F8, F9, 0x76] {
        for down in [true, false] {
            let input = Input::Key { vk, down };
            d.now += 20;
            let at_ms = d.now;
            reached.push(d.listener.hear(HookEvent::Input { input, at_ms }));
            d.settle();
        }
    }
    assert_eq!(reached, [Verdict::Take; 6]);
    // There and back.
    assert_eq!(d.screen().layout, EN);
    d.tap(F8);
    d.settle();
    assert_eq!(d.screen().layout, RU);
    // They are nobody else's business.
    assert!(!d.heard.try_iter().any(|h| matches!(h, Heard::Pressed(..))));
}

#[test]
fn a_letter_right_after_the_switch_comes_in_the_new_layout() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    d.type_keys("vbh ");
    d.settle();
    assert_eq!(d.text(), "мир ");
}

#[test]
fn the_fix_key_goes_there_and_back() {
    let mut d = Bench::new(&[(Action::Fix, "F9")]);
    d.type_text("ghbdtn");
    d.tap(F9);
    d.settle();
    assert_eq!(d.text(), "привет");
    d.tap(F9);
    d.settle();
    assert_eq!(d.text(), "ghbdtn");
    d.no_key_is_left_down();
}

#[test]
fn the_fix_key_converts_a_selection_with_shift_held_too() {
    let fix = Binding {
        action: Bound::Does(Action::Fix),
        hotkey: Hotkey::parse("Shift+F9").unwrap(),
        hold: false,
    };
    let mut d = Bench::new(&[]);
    d.order(Order::Match(vec![fix]));
    d.press(SHIFT, true);
    d.tap(LEFT);
    d.tap(F9);
    d.press(SHIFT, false);
    d.settle();
    assert_eq!(d.converts, 1);
    d.send(Task::Converted(Some(RU as u16), true));
    d.settle();
    assert_eq!(d.screen().layout, RU);
    d.no_key_is_left_down();
}

#[test]
fn the_second_tap_of_a_double_takes_the_switch_back() {
    let bind = |action, key| Binding {
        action,
        hotkey: Hotkey::parse(key).unwrap(),
        hold: false,
    };
    let mut d = Bench::new(&[]);
    d.order(Order::Match(vec![
        bind(Bound::Does(Action::Switch), "LeftControl"),
        bind(Bound::Twice(Action::OpenWindow), "LeftControl*2"),
    ]));
    d.tap(CTRL);
    d.settle();
    assert_eq!(d.screen().layout, RU);
    d.tap(CTRL);
    d.settle();
    assert_eq!(d.screen().layout, EN);
    let opened = |h: &Heard| matches!(h, Heard::Pressed(Action::OpenWindow, _));
    assert_eq!(d.heard.try_iter().filter(opened).count(), 1);
    d.no_key_is_left_down();
}

#[test]
fn a_password_is_never_fixed_nor_learned() {
    let mut d = Bench::new(&[]);
    d.password = true;
    d.type_keys("ghbdtn vbh ");
    d.settle();
    assert_eq!(d.text(), "ghbdtn vbh ");
    assert_eq!(d.told.len(), 0);
    d.no_key_is_left_down();
}

#[test]
fn a_pause_in_the_middle_of_a_fix_gives_the_keys_back() {
    for stop in ["pause", "record", "end"] {
        let mut d = Bench::new(&[]);
        d.type_keys("ghbdtn vb");
        while d.hear() {}
        assert_eq!(d.text(), "ghbdtn");
        match stop {
            "pause" => d.send(Task::Pause(true)),
            "end" => d.send(Task::End),
            _ => d.order(Order::Record {
                until: Instant::now() + Duration::from_secs(10),
            }),
        }
        // Not recorded as a key either.
        d.settle();
        assert_eq!(d.text(), "ghbdtn vb", "{stop}");
        assert!(!d.heard.try_iter().any(|h| matches!(h, Heard::Recorded(_))));
        d.no_key_is_left_down();
        if stop == "record" {
            d.bind(&[]);
        }
        // Nothing is fixed while it lasts, and all is as before after it.
        d.type_text(" ");
        if stop == "pause" {
            d.type_text("ghbdtn ");
            assert_eq!(d.text(), "ghbdtn vb ghbdtn ");
            d.send(Task::Pause(false));
        }
        if stop != "end" {
            d.screen().text.clear();
            d.type_text("ghbdtn ");
            assert_eq!(d.text(), "привет ", "{stop}");
        }
        d.no_key_is_left_down();
    }
}

#[test]
fn a_hook_begun_anew_gives_the_keys_back() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn vb");
    while d.hear() {}
    d.listener.hear(HookEvent::Restarted);
    d.settle();
    assert_eq!(d.text(), "ghbdtn vb");
    d.no_key_is_left_down();
}

#[test]
fn a_key_let_go_while_a_pause_gives_it_back_does_not_stay_down() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn ");
    let v = b'V'.into();
    d.press(v, true);
    while d.hear() {}
    d.send(Task::Pause(true));
    // Up at once, before the thread that types has pressed it again.
    d.press(v, false);
    while d.hear() {}
    d.settle();
    assert_eq!(d.text(), "ghbdtn v");
    d.no_key_is_left_down();
    // And one held all along is not let go for the person.
    d.send(Task::Pause(false));
    d.screen().text.clear();
    d.settle();
    d.type_keys("ghbdtn ");
    d.press(v, true);
    while d.hear() {}
    d.send(Task::Pause(true));
    d.settle();
    assert_eq!(d.screen().down, [v]);
    d.press(v, false);
    d.settle();
    d.no_key_is_left_down();
}

#[test]
fn typing_that_got_stuck_lets_the_keyboard_go_and_comes_back_clean() {
    let mut d = Bench::new(&[]);
    d.frozen = true;
    d.type_keys("ghbdtn ");
    let v = b'V'.into();
    d.press(v, true);
    while d.hear() {}
    assert_eq!(d.text(), "ghbdtn");
    // No clock either: it is in the thread that is stuck.
    d.now += 500;
    d.press(v, false);
    d.type_keys("b");
    while d.hear() {}
    // The typist gives its keys back by itself, but no one presses them.
    d.now += 500;
    d.type_keys("he");
    while d.hear() {}
    assert_eq!(d.fixing(), None);
    d.now += 2100;
    d.type_keys("llo");
    while d.hear() {}
    assert!(d.text().ends_with("hello"), "{}", d.text());
    assert_eq!(d.fixing(), Some(Fixing::Waits));
    d.frozen = false;
    d.settle();
    assert_eq!(d.fixing(), Some(Fixing::Works));
    d.no_key_is_left_down();
    // Every key is there, though not in its place.
    let mut letters: Vec<char> = d.text().chars().collect();
    letters.sort_unstable();
    let mut typed: Vec<char> = "ghbdtn vbhello".chars().collect();
    typed.sort_unstable();
    assert_eq!(letters, typed);
    d.screen().text.clear();
    d.type_text(" ghbdtn ");
    assert_eq!(d.text(), " привет ");
}

#[test]
fn a_mark_that_never_comes_is_not_waited_for() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    while d.work() {}
    d.stream.clear();
    d.type_keys("v");
    while d.hear() {}
    assert_eq!(d.text(), "");
    d.now += 3000;
    d.type_keys("b");
    d.settle();
    assert_eq!(d.fixing(), None);
    assert_eq!(d.text(), "ми");
    d.no_key_is_left_down();
}

#[test]
fn keys_that_could_not_be_pressed_stop_nothing() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    let mut failed = None;
    while let Ok(job) = d.jobs.try_recv() {
        if let Job::Press(batch) = job {
            failed = Some(batch.number);
        }
    }
    d.send(Task::Pressed(failed.expect("a mark"), Went::default()));
    d.type_keys("vbh");
    while d.hear() {}
    assert_eq!(d.text(), "vbh");
    d.no_key_is_left_down();
}

#[test]
fn a_typist_that_breaks_costs_no_key() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn vb");
    while d.hear() {}
    d.screen().breaks = true;
    d.settle();
    assert_eq!(d.fixing(), Some(Fixing::Broken));
    assert!(d.text().ends_with("vb"), "{}", d.text());
    d.type_text("h ghbdtn ");
    assert!(d.text().ends_with("vbh ghbdtn "), "{}", d.text());
    d.no_key_is_left_down();
    // Not even after a pause.
    d.send(Task::Pause(true));
    d.send(Task::Pause(false));
    d.type_text("ghbdtn ");
    assert!(d.text().ends_with("ghbdtn "));
}

#[test]
fn a_phrase_said_between_two_words_is_not_erased() {
    let mut d = Bench::new(&[(Action::Fix, "F9")]);
    d.type_text("ghbdtn");
    d.send(Task::Forget);
    d.screen().text.push_str("said ");
    d.tap(F9);
    d.settle();
    assert_eq!(d.text(), "ghbdtnsaid ");
}

#[test]
fn keys_kept_when_the_hook_ends_are_still_pressed() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn vb");
    while d.hear() {}
    let (orders, heard) = (channel().1, channel().0);
    d.listener = Listener::new(orders, heard);
    let mut left = 0;
    while let Ok(job) = d.jobs.try_recv() {
        if let Job::Press(batch) = job {
            left += batch.keys.len();
        }
    }
    // The space, "v" and "b", down and up.
    assert_eq!(left, 6);
}

#[test]
fn a_word_fixed_by_hand_is_told() {
    let mut d = Bench::new(&[(Action::Fix, "F9")]);
    d.type_text("ghbdtn");
    d.tap(F9);
    d.settle();
    d.type_text(" vbh ");
    assert!(d.told.iter().any(|t| matches!(t, Told::FixedByHand(_))));
}

/// Whatever the pace of the two threads, every key reaches the program once.
#[test]
fn no_key_is_ever_lost() {
    for seed in 0..60u32 {
        let mut d = Bench::new(&[(Action::Switch, "F8"), (Action::Fix, "F9")]);
        d.password = seed % 3 == 0;
        let mut dice = Dice(seed * 7919 + 1);
        let mut typed = 0;
        for _ in 0..400 {
            match dice.roll(12) {
                0..=5 => {
                    let letters = b"GHBDTNVBHELLO  ";
                    d.tap(letters[dice.roll(letters.len())].into());
                    typed += 1;
                }
                6 | 7 => drop(d.hear()),
                8 => drop(d.work()),
                9 => {
                    d.now += 100;
                    d.send(Task::Tick);
                }
                10 => d.settle(),
                _ if dice.roll(12) == 0 => {
                    d.send(Task::Pause(true));
                    d.type_keys("v");
                    typed += 1;
                    d.settle();
                    d.send(Task::Pause(false));
                }
                _ if dice.roll(6) == 0 => d.tap(F8),
                _ => {}
            }
        }
        d.settle();
        d.no_key_is_left_down();
        assert_eq!(d.text().chars().count(), typed, "seed {seed}");
    }
}

/// cargo test --release -p tyts-app the_hook_answers -- --ignored --nocapture
#[test]
#[ignore = "measures"]
fn the_hook_answers_at_once() {
    let mut d = Bench::new(&[(Action::Switch, "F8"), (Action::Fix, "F9")]);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/layout");
    let whole = || {
        ["en", "ru"].map(|lang| {
            let words = std::fs::read_to_string(format!("{dir}/{lang}.txt")).unwrap();
            (lang.to_owned(), Lexicon::new(words))
        })
    };
    d.send(Task::Lexicons(whole().into()));
    let other = whole().into();
    let began = Instant::now();
    d.send(Task::Lexicons(other));
    println!("other word lists: {:?}", began.elapsed());
    let word = |i| Learned {
        word: format!("word{i}"),
        lang: "en".into(),
    };
    let setup = Setup {
        eyes: Eyes(Box::new(Seen(d.screen.clone()))),
        keyboards: keyboards(),
        rules: rules(),
        known: Known {
            words: (0..500).map(word).collect(),
            always: (500..1000).map(word).collect(),
            ..Known::default()
        },
    };
    let began = Instant::now();
    d.send(Task::Set(Box::new(setup)));
    println!("other settings: {:?}", began.elapsed());
    let mut took = Vec::new();
    for _ in 0..2000 {
        d.type_keys("ghbdtn hello vbh zrfr ");
        while !d.stream.is_empty() {
            let began = Instant::now();
            d.hear();
            took.push(began.elapsed());
            while d.work() {}
        }
    }
    took.sort_unstable();
    let count = took.len();
    println!(
        "{count} events: half within {:?}, 99.9 % within {:?}, the longest {:?}",
        took[count / 2],
        took[count * 999 / 1000],
        took[count - 1]
    );
    assert!(took[count * 999 / 1000] < Duration::from_millis(5));
}

struct Dice(u32);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 16) as usize % sides
    }
}

// ------------------------------------------------------------------ the main thread's part

fn system(id: &str, lang: &str, layout: usize) -> SystemKeyboard {
    let lower = KEYS.iter().zip(LOWER[layout].chars());
    SystemKeyboard {
        id: id.into(),
        name: format!("{id} by name"),
        lang: lang.into(),
        keys: lower.map(|(&vk, c)| ((vk.into(), false), c)).collect(),
    }
}

/// Three layouts, and a folder to save to.
fn main_part() -> (tempfile::TempDir, State, Layouts) {
    let dir = tempfile::tempdir().unwrap();
    let mut state = State::load(Some(&dir.path().join("settings.json")));
    let mut layouts = Layouts::load(Some(dir.path()));
    layouts.set(three(), &mut state);
    (dir, state, layouts)
}

fn three() -> Vec<SystemKeyboard> {
    vec![
        system("us", "en", EN),
        system("german", "de", EN),
        system("russian", "ru", RU),
    ]
}

/// For the page: three layouts, a word of each list, and a program.
pub fn full(state: &mut State, words: &[&str]) -> Layouts {
    let mut layouts = Layouts::load(None);
    layouts.problem = None;
    layouts.set(three(), state);
    for word in words {
        let word = Learned {
            word: (*word).into(),
            lang: "ru".into(),
        };
        for _ in 0..2 {
            layouts.hear(&Told::FixedByHand(word.clone()), state);
        }
        let mine = Learned {
            word: format!("my{}", word.word),
            ..word
        };
        let hash = mine.word.clone();
        let (count, word) = (3, Some(mine));
        layouts.hear(&Told::Tally { hash, count, word }, state);
        layouts.hear(&Told::Kept(format!("kept{}", words.len())), state);
    }
    layouts.add_program("notes".into());
    layouts
}

fn ids(layouts: &Layouts, state: &State) -> Vec<String> {
    let cycle = layouts.cycle(&state.settings).into_iter();
    cycle.map(|k| k.id.clone()).collect()
}

#[test]
fn the_order_is_that_of_the_languages_until_the_person_sets_their_own() {
    let (_dir, mut state, mut layouts) = main_part();
    assert_eq!(ids(&layouts, &state), ["us", "russian"]);
    assert!(!layouts.is_own_order(&state.settings));
    layouts.carry_out(LayoutWish::Later, "us", &mut state);
    assert_eq!(state.settings.layouts, ["russian", "us"]);
    assert!(layouts.is_own_order(&state.settings));
    layouts.carry_out(LayoutWish::Add, "german", &mut state);
    layouts.carry_out(LayoutWish::Earlier, "german", &mut state);
    assert_eq!(ids(&layouts, &state), ["russian", "german", "us"]);
    // The ends stay where they are.
    layouts.carry_out(LayoutWish::Earlier, "russian", &mut state);
    layouts.carry_out(LayoutWish::Later, "us", &mut state);
    assert_eq!(ids(&layouts, &state), ["russian", "german", "us"]);

    // One of them is gone from the system, and comes back.
    let all = layouts.keyboards.clone();
    layouts.set(vec![all[0].clone(), all[2].clone()], &mut state);
    assert_eq!(ids(&layouts, &state), ["russian", "us"]);
    layouts.carry_out(LayoutWish::Later, "russian", &mut state);
    layouts.set(all, &mut state);
    assert_eq!(ids(&layouts, &state), ["us", "russian", "german"]);

    for id in ["us", "russian", "german"] {
        layouts.carry_out(LayoutWish::LeaveOut, id, &mut state);
    }
    assert!(state.settings.layouts.is_empty());
    assert_eq!(ids(&layouts, &state), ["us", "russian"]);
    // Of one language alone: all.
    state.settings.languages = vec!["en".into()];
    state.settings.native = "en".into();
    assert_eq!(ids(&layouts, &state), ["us", "german", "russian"]);
}

#[test]
fn other_layouts_of_the_system_end_a_recording() {
    let (_dir, mut state, mut layouts) = main_part();
    state.record(Action::Layout(2));
    let one = vec![layouts.keyboards[2].clone()];
    layouts.set(one, &mut state);
    assert!(state.recording.is_none());
    assert_eq!(state.layouts, ["russian"]);
    assert_eq!(layouts.name(0), "russian by name");
    assert_eq!(layouts.name(9), "");
}

#[test]
fn words_are_read_only_when_something_is_fixed() {
    let (_dir, mut state, layouts) = main_part();
    assert!(layouts.languages(&state.settings).is_empty());
    state.settings.switch_key = "F8".into();
    assert!(layouts.languages(&state.settings).is_empty());
    state.settings.fix_key = "F9".into();
    assert_eq!(layouts.languages(&state.settings), ["en", "ru"]);
    state.settings.fix_key.clear();
    state.settings.auto_fix = true;
    assert_eq!(layouts.languages(&state.settings), ["en", "ru"]);
    let lists = super::lists_in(super::lists_dir().as_deref(), &["de".into(), "ru".into()]);
    let langs: Vec<_> = lists.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(
        langs,
        ["ru"],
        "a language without a list is only switched to"
    );
    assert!(super::lists_in(None, &["ru".into()]).is_empty());
}

#[test]
fn what_is_learned_is_saved_and_can_be_forgotten() {
    let (dir, mut state, mut layouts) = main_part();
    let word = |word: &str, lang: &str| Learned {
        word: word.into(),
        lang: lang.into(),
    };
    let by_hand = Told::FixedByHand(word("ghbdtn", "ru"));
    // The first time it can wait.
    assert!(!layouts.hear(&by_hand, &mut state));
    assert!(layouts.hear(&by_hand, &mut state));
    let mine = Told::Tally {
        hash: "h".into(),
        count: 3,
        word: Some(word("тыц", "ru")),
    };
    assert!(layouts.hear(&mine, &mut state));
    assert!(layouts.hear(&Told::Kept("ok".into()), &mut state));
    assert_eq!(state.settings.keep_words, ["ok"]);
    // At the end too, without a word.
    drop(layouts);
    let mut layouts = Layouts::load(Some(dir.path()));
    let count = |l: &Layouts, list| l.learning.list(list).len();
    assert_eq!(count(&layouts, LearnedList::AlwaysFix), 1);
    assert_eq!(count(&layouts, LearnedList::MyWords), 1);

    layouts.carry_out(LayoutWish::ForgetFix, "ghbdtn", &mut state);
    assert_eq!(count(&layouts, LearnedList::AlwaysFix), 0);
    layouts.carry_out(LayoutWish::ForgetAll, "", &mut state);
    let again = Layouts::load(Some(dir.path()));
    assert_eq!(count(&again, LearnedList::MyWords), 0);
    assert_eq!(state.settings.keep_words, ["ok"], "these are the settings'");
    assert!(!layouts.save_failed && again.problem.is_none());
}

#[test]
fn what_is_learned_without_a_folder_is_told_and_works() {
    let mut state = State::load(None);
    let mut layouts = Layouts::load(None);
    assert_eq!(layouts.problem, Some(Problem::Unreadable));
    layouts.hear(&Told::Kept("ok".into()), &mut state);
    layouts.save();
    assert!(!layouts.save_failed);
}

#[test]
fn a_word_kept_as_typed_is_added_once() {
    let (_dir, mut state, mut layouts) = main_part();
    assert!(layouts.carry_out(LayoutWish::Keep, " OK ", &mut state));
    assert_eq!(state.settings.keep_words, ["ok"]);
    assert!(!layouts.carry_out(LayoutWish::Keep, "ok", &mut state));
    assert!(layouts.kept_there);
    assert!(!layouts.carry_out(LayoutWish::Keep, "  ", &mut state));
    assert!(!layouts.kept_there);
    layouts.carry_out(LayoutWish::Unkeep, "ok", &mut state);
    assert!(state.settings.keep_words.is_empty());
}

#[test]
fn the_programs_last_in_front_can_be_left_out() {
    let (_dir, mut state, mut layouts) = main_part();
    assert!(!layouts.add_program(String::new()));
    for i in 0..15 {
        assert!(layouts.add_program(format!("p{i}")));
    }
    assert!(!layouts.add_program("p14".into()), "it still is in front");
    layouts.add_program("p5".into());
    assert_eq!(layouts.programs.len(), 12);
    assert_eq!(layouts.programs[0], "p5");
    assert_eq!(layouts.programs[1], "p14");
    for _ in 0..2 {
        layouts.carry_out(LayoutWish::LeaveProgram, "p14", &mut state);
    }
    assert_eq!(state.settings.left_out, ["p14"]);
    assert_eq!(layouts.to_leave_out(&state.settings).count(), 11);
    layouts.carry_out(LayoutWish::TakeProgram, "p14", &mut state);
    assert!(state.settings.left_out.is_empty());
}

#[test]
fn a_selection_is_converted_by_the_keys_of_the_system() {
    let (_dir, _state, layouts) = main_part();
    let convert = layouts.converter(vec![0, 2], Some(0));
    assert_eq!(convert("ghbdtn"), Some(("привет".into(), 2)));
    assert_eq!(convert("привет"), Some(("ghbdtn".into(), 0)));
}

/// Keys for where the person is, and none held before.
fn batch(number: u64, place: Place, keys: Vec<Press>) -> Job {
    Job::Press(Batch {
        number,
        place,
        keys,
        left: vec![],
        held: vec![],
    })
}

struct Fake {
    done: Sender<String>,
    /// What the system says to each try; all is well after the last.
    refuses: VecDeque<usize>,
    window: Arc<AtomicU64>,
    /// Taken before each refusal: the test lets it go on.
    gate: Arc<Mutex<()>>,
    due: Arc<Mutex<Option<Sender<Vec<Job>>>>>,
    answers: bool,
}

impl Hands for Fake {
    fn switch(&mut self, _: u64, id: &str) {
        self.done.send(format!("switch {id}")).unwrap();
    }

    fn press(&mut self, keys: &[Press]) -> Result<(), usize> {
        let _ = self.done.send(format!("press {}", said(keys)));
        let Some(sent) = self.refuses.pop_front() else {
            return Ok(());
        };
        drop(self.gate.lock().unwrap());
        Err(sent)
    }

    fn front(&mut self) -> Front {
        Front {
            window: self.window.load(Ordering::Relaxed),
            program: "notes".into(),
        }
    }

    fn lost(&mut self) {
        let _ = self.done.send("lost".into());
    }

    fn ask(&mut self, question: u32) {
        self.done.send(format!("ask {question}")).unwrap();
    }

    fn convert(&mut self, _: Vec<u16>, _: Option<u16>) {
        self.done.send("convert".into()).unwrap();
    }

    fn tell(&mut self, _: Told) {
        self.done.send("tell".into()).unwrap();
    }

    fn send(&mut self, task: Task) {
        let said = match task {
            Task::Due => {
                if self.answers {
                    let due = self.due.lock().unwrap();
                    let fix = batch(9, here(), vec![Press::Key(BACK); 3]);
                    due.as_ref().unwrap().send(vec![fix]).unwrap();
                }
                "due".into()
            }
            Task::Tick => "tick".into(),
            Task::Pressed(number, went) => {
                let end = if went.mark { "to the end" } else { "no end" };
                let whole = if went.whole { ", whole" } else { "" };
                let lost = said(&went.lost);
                format!("{number}: {end}{whole}, lost [{lost}]")
            }
            _ => unreachable!(),
        };
        let _ = self.done.send(said);
    }
}

/// In short: "<" erases, "v+" and "v-" are the person's.
fn said(keys: &[Press]) -> String {
    let key = |key: &Press| match key {
        Press::Key(_) => "<".into(),
        Press::Text(text) => text.clone(),
        Press::CapsLock => "caps".into(),
        &Press::Again { vk, down } => {
            let letter = char::from(vk as u8).to_ascii_lowercase();
            format!("{letter}{}", if down { '+' } else { '-' })
        }
    };
    keys.iter().map(key).collect::<Vec<String>>().join(" ")
}

fn thread(answers: bool) -> (Sender<Job>, Sender<Vec<Job>>, Receiver<String>) {
    let t = refusing(answers, &[]);
    (t.jobs, t.due, t.said)
}

/// Where the person is, and stays.
fn here() -> Place {
    Arc::<Now>::default().place(Some(7))
}

/// The thread that presses, and the hook's end of it.
struct Pressing {
    jobs: Sender<Job>,
    due: Sender<Vec<Job>>,
    said: Receiver<String>,
    /// The one in front.
    window: Arc<AtomicU64>,
    /// While a test has it, no try is refused yet, and so none comes after.
    gate: Arc<Mutex<()>>,
    now: Arc<Now>,
}

impl Pressing {
    /// With time for every try, however late a thread wakes.
    fn press(&self, number: u64, keys: Vec<Press>) {
        let mut place = self.now.place(Some(7));
        place.until += Duration::from_secs(10);
        self.press_at(number, place, keys);
    }

    fn press_at(&self, number: u64, place: Place, keys: Vec<Press>) {
        self.jobs.send(batch(number, place, keys)).unwrap();
    }

    /// What is done, up to what the hook is told of the job.
    fn until(&self, number: u64) -> Vec<String> {
        until_told(&self.said, &format!("{number}: "))
    }
}

/// A system that says `refuses`.
fn refusing(answers: bool, refuses: &[usize]) -> Pressing {
    let (done, said) = channel();
    let window = Arc::new(AtomicU64::new(7));
    let gate = Arc::<Mutex<()>>::default();
    let slot = Arc::new(Mutex::new(None));
    let hands = Fake {
        done,
        refuses: refuses.iter().copied().collect(),
        window: window.clone(),
        gate: gate.clone(),
        due: slot.clone(),
        answers,
    };
    let (jobs, due, _) = hands::start(hands);
    *slot.lock().unwrap() = Some(due.clone());
    Pressing {
        jobs,
        due,
        said,
        window,
        gate,
        now: Arc::default(),
    }
}

#[test]
fn what_is_due_is_done_before_what_was_asked_for_already() {
    let (jobs, _due, said) = thread(true);
    jobs.send(Job::Due).unwrap();
    jobs.send(Job::Switch {
        window: 1,
        id: "us".into(),
    })
    .unwrap();
    jobs.send(batch(10, here(), vec![])).unwrap();
    jobs.send(Job::Ask(4)).unwrap();
    let wanted = [
        "due",
        "press < < <",
        "9: to the end, whole, lost []",
        "switch us",
        "press ",
        "10: to the end, whole, lost []",
        "ask 4",
    ];
    // A slow thread hears its clock between them too.
    assert_eq!(until_told(&said, "ask 4"), wanted);
    let wait = Duration::from_secs(5);
    let clock = [(); 2].map(|()| said.recv_timeout(wait).unwrap());
    assert_eq!(clock, ["tick", "tick"]);
    drop(jobs);
    // The thread is over, and nothing more is said.
    while said.recv_timeout(wait).is_ok() {}
    assert!(said.recv().is_err());
}

#[test]
fn an_answer_that_comes_late_is_still_done() {
    let (jobs, due, said) = thread(false);
    jobs.send(Job::Due).unwrap();
    let wait = Duration::from_secs(5);
    assert_eq!(said.recv_timeout(wait).unwrap(), "due");
    std::thread::sleep(Duration::from_millis(600));
    due.send(vec![batch(3, here(), vec![])]).unwrap();
    let mut heard = said.iter();
    assert!(heard.any(|s| s == "press "));
}

#[test]
fn without_a_key_the_thread_sleeps() {
    let (jobs, _due, said) = thread(false);
    assert!(said.recv_timeout(Duration::from_millis(400)).is_err());
    jobs.send(Job::Awake).unwrap();
    assert_eq!(said.recv_timeout(Duration::from_secs(5)).unwrap(), "tick");
}

fn again(letters: &[(u8, bool)]) -> Vec<Press> {
    let key = |&(vk, down): &(u8, bool)| Press::Again {
        vk: vk.into(),
        down,
    };
    letters.iter().map(key).collect()
}

/// A fix with the person's keys after it: "<", "да", then "v" pressed and let go.
fn fix_and_keys() -> Vec<Press> {
    let mut keys = vec![Press::Key(BACK), Press::Text("да".into())];
    keys.extend(again(&[(b'V', true), (b'V', false)]));
    keys
}

/// What the thread does with one job, up to what the hook is told of it.
fn told_of(refuses: &[usize], keys: Vec<Press>) -> Vec<String> {
    let t = refusing(false, refuses);
    t.press(1, keys);
    t.until(1)
}

/// A system that is busy wakes a thread late: one of so many tries has to be in time.
const TRIES: usize = 50;

fn in_time(most: Duration, work: impl Fn()) -> bool {
    (0..TRIES).any(|_| {
        let began = Instant::now();
        work();
        began.elapsed() < most
    })
}

fn until_told(said: &Receiver<String>, last: &str) -> Vec<String> {
    let mut all = vec![];
    while all.last().is_none_or(|s: &String| !s.starts_with(last)) {
        let next = said.recv_timeout(Duration::from_secs(5)).expect("an end");
        if next != "tick" {
            all.push(next);
        }
    }
    all
}

#[test]
fn keys_the_system_did_not_take_are_pressed_again_once_and_in_their_order() {
    let keys = again(&[(b'V', true), (b'V', false), (b'B', true)]);
    let wanted = [
        "press v+ v- b+",
        "press v+ v- b+",
        "1: to the end, whole, lost []",
    ];
    assert_eq!(told_of(&[0], keys), wanted);
}

#[test]
fn when_nothing_went_the_fix_is_given_up_and_the_keys_are_not() {
    let wanted = [
        "press < да v+ v-",
        "press v+ v-",
        "press v+ v-",
        "1: to the end, lost []",
    ];
    assert_eq!(told_of(&[0, 0], fix_and_keys()), wanted);
    // Nothing of the person's was in it: nothing is lost either.
    let wanted = ["press <", "1: no end, lost []"];
    assert_eq!(told_of(&[0], vec![Press::Key(BACK)]), wanted);
}

#[test]
fn what_went_is_not_pressed_twice() {
    // The word is erased already.
    let wanted = [
        "press < да v+ v-",
        "press да v+ v-",
        "press v-",
        "1: to the end, whole, lost []",
    ];
    assert_eq!(told_of(&[1, 2], fix_and_keys()), wanted);
    // Only the end is missing.
    let wanted = ["press < да v+ v-", "1: no end, lost []"];
    assert_eq!(told_of(&[4], fix_and_keys()), wanted);
}

#[test]
fn a_text_cut_short_is_told_of_and_its_beginning_not_repeated() {
    // The word is erased and "да" begun: how much of it went is not known.
    let wanted = [
        "press < да v+ v-",
        "press v+ v-",
        "lost",
        "1: to the end, lost []",
    ];
    assert_eq!(told_of(&[2], fix_and_keys()), wanted);
    // On the second try, and with nothing after it.
    let fix = || vec![Press::Key(BACK), Press::Text("да".into())];
    let wanted = ["press < да", "press да", "lost", "1: no end, lost []"];
    assert_eq!(told_of(&[1, 1], fix()), wanted);
    // With only a key to let go after it.
    let mut keys = fix();
    keys.extend(again(&[(b'V', false)]));
    let wanted = [
        "press < да v-",
        "press v-",
        "lost",
        "1: to the end, lost []",
    ];
    assert_eq!(told_of(&[2], keys), wanted);
}

#[test]
fn keys_that_never_go_are_told_of_and_a_held_one_is_let_go() {
    let keys = again(&[(b'C', true), (b'C', false), (b'V', true), (b'V', false)]);
    // "c" goes down, and nothing more for as long as the typist keeps newer keys.
    let heard = told_of(&[1, 0, 0, 0], keys);
    assert_eq!(heard[0], "press c+ c- v+ v-");
    assert!(
        heard[1..4].iter().all(|s| s == "press c- v+ v-"),
        "{heard:?}"
    );
    let end = ["press c-", "lost", "1: to the end, lost [v+ v-]"];
    assert_eq!(heard[4..], end);
}

#[test]
fn a_key_to_be_let_go_is_tried_again_and_one_left_down_is_told_of() {
    let c = || again(&[(b'C', true), (b'C', false)]);
    // It goes on the third try.
    let wanted = [
        "press c+ c-",
        "press c-",
        "press c-",
        "1: to the end, whole, lost []",
    ];
    assert_eq!(told_of(&[1, 0], c()), wanted);
    // It never goes.
    let mut wanted = vec!["press c+ c-"];
    wanted.extend(["press c-"; 4]);
    wanted.extend(["lost", "1: no end, lost [c-]"]);
    let never = || assert_eq!(told_of(&[1, 0, 0, 0, 0], c()), wanted);
    let most = Duration::from_millis(1900);
    assert!(in_time(most, never), "the hook would call it stuck");
    // Nor after the last try for the others, on which it went down.
    let keys = again(&[(b'C', true), (b'C', false), (b'V', true)]);
    let mut wanted = vec!["press c+ c- v+"; 4];
    wanted.extend(["press c-"; 4]);
    wanted.extend(["lost", "1: no end, lost [v+ c-]"]);
    assert_eq!(told_of(&[0, 0, 0, 1, 0, 0, 0, 0], keys), wanted);
    // Alone in its job: its key went down with another.
    let wanted = ["press c-", "press c-", "1: to the end, whole, lost []"];
    assert_eq!(told_of(&[0], again(&[(b'C', false)])), wanted);
}

#[test]
fn a_system_that_takes_nothing_is_asked_once_from_then_on() {
    let t = refusing(false, &[0; 5]);
    t.press(1, again(&[(b'V', true)]));
    let heard = t.until(1);
    assert_eq!(heard.iter().filter(|s| *s == "press v+").count(), 4);
    t.press(2, again(&[(b'B', true)]));
    assert_eq!(t.until(2), ["press b+", "lost", "2: no end, lost [b+]"]);
}

#[test]
fn keys_are_pressed_again_only_while_newer_ones_are_kept() {
    let hold = Duration::from_millis(tyts_layout::HOLD_MS);
    let keys = || again(&[(b'V', true)]);
    let given_up = || {
        let t = refusing(false, &[0; 9]);
        t.press_at(1, here(), keys());
        assert_eq!(t.until(1).last().unwrap(), "1: no end, lost [v+]");
    };
    // No try begins after the typist let go.
    assert!(in_time(hold + Duration::from_millis(100), given_up));
    // Part of the time is gone when it comes to them: there is enough for one more try, and a
    // thread that wakes late has not even that.
    let tries = || {
        let t = refusing(false, &[0; 9]);
        let mut place = here();
        place.until = Instant::now() + Duration::from_millis(140);
        t.press_at(1, place, keys());
        let heard = t.until(1);
        let (tries, end) = heard.split_at(heard.len() - 2);
        assert_eq!(end, ["lost", "1: no end, lost [v+]"]);
        assert!(tries.iter().all(|s| s == "press v+"), "{heard:?}");
        assert!(tries.len() <= 2, "{heard:?}");
        tries.len()
    };
    assert!((0..TRIES).any(|_| tries() == 2));
}

#[test]
fn keys_do_not_come_after_newer_ones() {
    // Not kept any more: the next, a Tab it may be, went by while these were tried again.
    let t = refusing(false, &[0]);
    let gate = t.gate.lock().unwrap();
    t.press(1, again(&[(b'V', true), (b'V', false)]));
    let first = t.said.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(first, "press v+ v-");
    t.now.types();
    drop(gate);
    assert_eq!(t.until(1), ["lost", "1: no end, lost [v+ v-]"]);
    // While they waited for their first try, and the typist would still keep keys.
    let place = t.now.place(Some(7));
    t.now.types();
    t.press_at(2, place, again(&[(b'B', true)]));
    assert_eq!(t.until(2), ["lost", "2: no end, lost [b+]"]);
    // Late, but nothing newer is there.
    let mut place = t.now.place(Some(7));
    place.until = Instant::now();
    t.press_at(3, place, again(&[(b'B', true)]));
    assert_eq!(t.until(3), ["press b+", "3: to the end, whole, lost []"]);
}

/// The person goes elsewhere, in one of the ways there are.
fn go_elsewhere(t: &Pressing, how: &str) {
    match how {
        "window" => t.window.store(8, Ordering::Relaxed),
        _ => t.now.moves(),
    }
}

#[test]
fn keys_that_waited_are_not_typed_into_another_window_or_field() {
    for how in ["window", "field"] {
        // The system would take them at once.
        let t = refusing(false, &[]);
        let place = t.now.place(Some(7));
        go_elsewhere(&t, how);
        t.press_at(1, place.clone(), fix_and_keys());
        let wanted = ["lost", "1: no end, lost [< да v+ v-]"];
        assert_eq!(t.until(1), wanted, "{how}");
        // What the program holds is let go, and the mark alone types nothing.
        t.press_at(2, place.clone(), again(&[(b'N', false), (b'B', true)]));
        let wanted = ["press n-", "lost", "2: to the end, lost [b+]"];
        assert_eq!(t.until(2), wanted, "{how}");
        t.press_at(3, place, vec![]);
        let wanted = ["press ", "3: to the end, whole, lost []"];
        assert_eq!(t.until(3), wanted, "{how}");
        // What is typed there is.
        let window = t.window.load(Ordering::Relaxed);
        t.press_at(4, t.now.place(Some(window)), again(&[(b'M', true)]));
        let wanted = ["press m+", "4: to the end, whole, lost []"];
        assert_eq!(t.until(4), wanted, "{how}");
    }
}

#[test]
fn the_rest_is_not_typed_into_another_window_or_field() {
    for how in ["window", "field"] {
        let t = refusing(false, &[1]);
        let gate = t.gate.lock().unwrap();
        t.press(1, fix_and_keys());
        // Kept before the person left as well.
        t.press(2, again(&[(b'N', false), (b'B', true)]));
        assert_eq!(
            t.said.recv_timeout(Duration::from_secs(5)).unwrap(),
            "press < да v+ v-"
        );
        go_elsewhere(&t, how);
        drop(gate);
        let wanted = ["lost", "1: no end, lost [да v+ v-]"];
        assert_eq!(t.until(1), wanted, "{how}");
        let wanted = ["press n-", "lost", "2: to the end, lost [b+]"];
        assert_eq!(t.until(2), wanted, "{how}");
    }
}

/// A key held goes down again and again before it goes up.
#[test]
fn a_key_that_went_down_is_let_go_however_often_it_was_repeated() {
    let held = || again(&[(b'C', true), (b'C', true), (b'C', false)]);
    // Only the first went, and the person is elsewhere.
    for how in ["window", "field", "newer"] {
        let t = refusing(false, &[1]);
        let gate = t.gate.lock().unwrap();
        t.press(1, held());
        assert_eq!(
            t.said.recv_timeout(Duration::from_secs(5)).unwrap(),
            "press c+ c+ c-"
        );
        match how {
            "newer" => t.now.types(),
            _ => go_elsewhere(&t, how),
        }
        drop(gate);
        let end = "1: to the end, lost [c+]";
        assert_eq!(t.until(1), ["press c-", "lost", end], "{how}");
    }
    // Nor does the system take the rest.
    let heard = told_of(&[1, 0, 0, 0], held());
    let end = ["press c-", "lost", "1: to the end, lost [c+]"];
    assert_eq!(heard[4..], end);
    // It went down with keys before these: those the hook let by, or this thread pressed.
    for by_hook in [true, false] {
        let t = refusing(false, &[]);
        let mut before = vec![];
        if by_hook {
            before.push(b'C'.into());
        } else {
            t.press(1, again(&[(b'C', true)]));
            t.until(1);
        }
        let place = t.now.place(Some(7));
        t.now.moves();
        t.jobs
            .send(Job::Press(Batch {
                number: 2,
                place,
                keys: again(&[(b'C', true), (b'C', false)]),
                left: vec![],
                held: before,
            }))
            .unwrap();
        let wanted = ["press c-", "lost", "2: to the end, lost [c+]"];
        assert_eq!(t.until(2), wanted);
    }
}

#[test]
fn keys_for_a_place_left_are_not_typed_and_those_after_them_are() {
    let t = refusing(false, &[]);
    let send = |number, left, keys| {
        let batch = Batch {
            number,
            place: t.now.place(Some(7)),
            keys,
            left,
            held: vec![],
        };
        t.jobs.send(Job::Press(batch)).unwrap();
        t.until(number)
    };
    let left = || again(&[(b'N', false), (b'V', true), (b'V', false)]);
    let wanted = ["press n- b+", "lost", "1: to the end, lost [v+ v-]"];
    assert_eq!(send(1, left(), again(&[(b'B', true)])), wanted);
    let wanted = ["press n-", "lost", "2: to the end, lost [v+ v-]"];
    assert_eq!(send(2, left(), vec![]), wanted);
    // Nothing is lost with a key only let go.
    let wanted = ["press n-", "3: to the end, whole, lost []"];
    assert_eq!(send(3, again(&[(b'N', false)]), vec![]), wanted);
}

#[test]
fn keys_given_back_at_the_end_are_pressed_again_too() {
    let t = refusing(false, &[0, 0]);
    t.press(0, again(&[(b'V', true)]));
    drop(t.jobs);
    let wanted = [
        "press v+",
        "press v+",
        "press v+",
        "0: to the end, whole, lost []",
    ];
    assert_eq!(until_told(&t.said, "0: "), wanted);
}

// ------------------------------------------------------------------ the hook, when keys are lost

impl Bench {
    /// The next job with keys, which the thread has and does not press yet; and all before it.
    fn job(&mut self) -> Batch {
        loop {
            match self.jobs.try_recv().expect("keys") {
                Job::Press(batch) => return batch,
                job => self.carry_out(job),
            }
        }
    }
}

#[test]
fn the_hook_goes_on_after_keys_that_are_lost() {
    for click in [false, true] {
        let mut d = Bench::new(&[]);
        d.type_keys("ghbdtn ");
        while d.hear() {}
        // The question about the field, and the fix itself.
        d.password = true;
        let (number, lost) = loop {
            d.type_keys("v");
            while d.hear() {}
            let Batch { number, keys, .. } = d.job();
            if keys.len() > 1 {
                break (number, keys);
            }
        };
        let gone = Went {
            lost,
            ..Went::default()
        };
        // Kept behind them.
        d.type_keys("b");
        while d.hear() {}
        if click {
            // Into another field, and typed there before the thread has answered.
            d.click(tyts_platform::Pointer::LeftDown);
            d.type_keys("h");
            while d.hear() {}
        }
        d.send(Task::Pressed(number, gone));
        d.settle();
        let there = d.text().strip_prefix("ghbdtn").unwrap().to_owned();
        assert_eq!(there, if click { "h" } else { "b" });
        // Words are fixed as before.
        d.no_key_is_left_down();
        d.password = false;
        d.send(Task::Forget);
        d.screen().text.clear();
        d.type_text("ghbdtn ");
        assert_eq!(d.text(), "привет ", "click {click}");
        d.no_key_is_left_down();
    }
}

impl Bench {
    /// Where the keys of the next job are to go, and all before it is done. They wait themselves,
    /// or are pressed.
    fn place(&mut self, pressed: bool) -> Place {
        let batch = self.job();
        let place = batch.place.clone();
        if pressed {
            self.carry_out(Job::Press(batch));
        }
        place
    }

    fn click(&mut self, kind: tyts_platform::Pointer) {
        let at_ms = self.now;
        let (x, y) = (1, 1);
        self.listener.hear(HookEvent::Pointer { kind, x, y, at_ms });
    }
}

#[test]
fn keys_know_the_window_they_are_for() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    let place = d.place(false);
    assert_eq!(place.window, Some(7));
    assert!(!place.is_left());
}

#[test]
fn a_click_leaves_the_field_that_keys_waiting_are_for() {
    use tyts_platform::Pointer;
    for (kind, leaves) in [
        (Pointer::LeftDown, true),
        (Pointer::Other, true),
        (Pointer::LeftUp, false),
    ] {
        let mut d = Bench::new(&[(Action::Switch, "F8")]);
        d.tap(F8);
        while d.hear() {}
        let place = d.place(true);
        d.click(kind);
        assert_eq!(place.is_left(), leaves);
        // Keys decided on after it are for where the person is.
        d.settle();
        d.tap(F8);
        while d.hear() {}
        assert!(!d.place(true).is_left());
    }
}

#[test]
fn a_question_about_a_field_leaves_the_one_before() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    let place = d.place(true);
    // Typed as meant, right after the switch.
    d.type_text("vbh");
    assert!(!place.is_left());
    // "hello" in the wrong layout: before it is fixed the typist asks what the field is.
    d.type_text(" hello ");
    assert!(d.text().ends_with("hello "), "{}", d.text());
    assert!(place.is_left());
}

#[test]
fn only_keys_that_go_by_are_newer() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    let place = d.place(false);
    // Kept until the switch is made.
    d.type_keys("v");
    while d.hear() {}
    assert_eq!(d.text(), "");
    assert!(!place.is_overtaken());
    d.send(Task::Pause(true));
    d.type_keys("b");
    while d.hear() {}
    assert!(place.is_overtaken());
}

#[test]
fn keys_nobody_kept_are_newer_too() {
    let at_ms = 20_000;
    let foreign = |down| HookEvent::Foreign {
        vk: b'X'.into(),
        down,
        at_ms,
    };
    // Of another program; and any at all, when the hook was away for a while.
    for (event, newer) in [
        (foreign(true), true),
        (foreign(false), false),
        (HookEvent::Restarted, true),
    ] {
        let mut d = Bench::new(&[(Action::Switch, "F8")]);
        d.tap(F8);
        while d.hear() {}
        let place = d.place(false);
        d.listener.hear(event);
        assert_eq!(place.is_overtaken(), newer);
    }
}

#[test]
fn clicks_are_seen_by_the_thread_of_the_typist_before() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.tap(F8);
    while d.hear() {}
    let place = d.place(false);
    d.send(Task::End);
    d.begin();
    assert!(!place.is_left());
    d.click(tyts_platform::Pointer::LeftDown);
    assert!(place.is_left());
}

/// From the hook to the program, with a Tab into the next field between.
#[test]
fn keys_given_back_do_not_follow_a_tab_into_a_password() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn v");
    while d.hear() {}
    // Given back, and the thread that presses is not there yet.
    d.send(Task::Pause(true));
    d.password = true;
    d.tap(TAB);
    while d.hear() {}
    let jobs = d.jobs.try_iter();
    let given = jobs.filter_map(|job| match job {
        Job::Press(batch) => Some(batch),
        _ => None,
    });
    let given: Vec<Batch> = given.collect();
    assert_eq!(given.len(), 1);
    let t = refusing(false, &[]);
    for mut batch in given {
        // Newer keys are still kept, however slow the test is.
        batch.place.until += Duration::from_secs(10);
        let number = batch.number;
        t.jobs.send(Job::Press(batch)).unwrap();
        let heard = t.until(number);
        // The space that ended the word comes back as a text, and its way up as a key: with nothing
        // down it is let go for nothing, and that types nothing.
        let end = format!("{number}: to the end, lost [  v+ v-]");
        assert_eq!(heard, ["press \u{20}-", "lost", &end]);
    }
}

#[test]
fn keys_kept_before_the_person_went_elsewhere_are_typed_nowhere() {
    for how in ["click", "window"] {
        let mut d = Bench::new(&[]);
        // The fix waits for the thread, and "v" for the fix.
        d.type_keys("ghbdtn v");
        d.press(b'N'.into(), true);
        while d.hear() {}
        assert_eq!(d.text(), "ghbdtn");
        match how {
            "click" => d.click(tyts_platform::Pointer::LeftDown),
            _ => d.screen().window = 8,
        }
        d.press(b'N'.into(), false);
        // A space again: it is not the one that ended the word.
        d.type_keys("h h");
        d.settle();
        assert_eq!(d.text(), "ghbdtnh h", "{how}");
        d.no_key_is_left_down();
        // Words are fixed there as anywhere.
        d.screen().window = 7;
        d.screen().text.clear();
        d.type_text(" ghbdtn ");
        assert_eq!(d.text(), " привет ", "{how}");
    }
}

#[test]
fn the_thread_knows_what_the_person_holds() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdt");
    let n = b'N'.into();
    d.press(n, true);
    d.type_keys(" ");
    while d.hear() {}
    d.send(Task::Pause(true));
    assert_eq!(d.job().held, [n]);
}

/// Nobody goes elsewhere here, and so nothing may be taken for left.
#[test]
fn plain_typing_leaves_no_field() {
    let mut d = Bench::new(&[(Action::Switch, "F8"), (Action::Fix, "F9")]);
    for _ in 0..3 {
        d.type_text("ghbdtn vbh hello ghbdtn ");
        d.tap(F8);
        d.type_keys("vbh ghbdtn ");
        d.settle();
        d.tap(F9);
        d.type_keys("hello ");
        d.settle();
        d.now += 1200;
        d.send(Task::Tick);
        d.settle();
    }
    assert_eq!(d.stale, 0);
}

// ------------------------------------------------------------------ switched off and on again

#[test]
fn late_answers_to_the_typist_before_change_nothing() {
    let mut d = Bench::new(&[]);
    d.type_text("ghbdtn");
    d.send(Task::End);
    d.settle();
    d.begin();
    d.screen().text.clear();
    // A field for a password now: the typist asks, and is not answered yet.
    d.password = true;
    d.type_keys("ghbdtn ");
    while d.hear() {}
    let question = loop {
        match d.jobs.try_recv().expect("a question") {
            Job::Ask(question) => break question,
            job => d.carry_out(job),
        }
    };
    d.send_late(Task::Field(question, Field::Plain));
    d.send_late(Task::Due);
    d.send_late(Task::Tick);
    d.send_late(Task::Converted(Some(RU as u16), true));
    assert!(d.due.try_recv().is_err(), "it was not asked");
    d.settle();
    d.send(Task::Field(question, Field::Password));
    d.settle();
    d.type_text("vbh ");
    assert_eq!(d.text(), "ghbdtn vbh ");
    assert_eq!(d.screen().layout, EN);
    assert_eq!(d.told.len(), 0, "nothing is learned of a password");
    d.no_key_is_left_down();
}

#[test]
fn keys_of_the_typist_before_come_before_those_of_the_new_one() {
    let mut d = Bench::new(&[(Action::Switch, "F8")]);
    d.type_keys("ghbdtn vb");
    while d.hear() {}
    // Off and on at once: the thread of the first has it all still to do.
    d.send(Task::End);
    let (jobs, _due) = d.begin();
    let press = |d: &mut Bench| {
        for job in jobs.try_iter().collect::<Vec<_>>() {
            if let Job::Press(batch) = job {
                let number = batch.number;
                let went = d.pass_on(batch);
                d.send_late(Task::Pressed(number, went));
            }
        }
    };
    press(&mut d);
    // A key of its own is pressed before the mark of the first is heard.
    d.type_keys("h");
    d.settle();
    press(&mut d);
    d.settle();
    assert_eq!(d.text(), "ghbdtn vbh");
    d.type_text(" ");
    d.screen().text.clear();
    d.tap(F8);
    d.type_keys("vbh ");
    d.settle();
    assert_eq!(d.text(), "мир ");
    d.no_key_is_left_down();
}

#[test]
fn what_broke_stays_so_when_switched_off_and_on() {
    let mut d = Bench::new(&[]);
    d.type_keys("ghbdtn vb");
    while d.hear() {}
    d.screen().breaks = true;
    d.settle();
    assert_eq!(d.fixing(), Some(Fixing::Broken));
    d.send(Task::End);
    d.settle();
    d.begin();
    assert_eq!(d.fixing(), None, "it does not work again");
    d.screen().text.clear();
    d.type_text("ghbdtn ");
    assert_eq!(d.text(), "ghbdtn ");
    d.no_key_is_left_down();
}

#[test]
fn the_main_thread_remembers_what_broke_and_starts_no_other() {
    let (_dir, mut state, mut layouts) = main_part();
    state.settings.auto_fix = true;
    layouts.hear_fixing(Fixing::Waits);
    layouts.hear_fixing(Fixing::Broken);
    layouts.hear_fixing(Fixing::Works);
    assert_eq!(layouts.fixing, Fixing::Broken);
    // The hook is gone.
    let keys = crate::keys::Keys::new(channel().0);
    layouts.tune(&state, &keys, false);
    assert_eq!(layouts.fixing, Fixing::Broken);
}
