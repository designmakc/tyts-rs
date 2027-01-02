use std::collections::VecDeque;

use tyts_core::{Binding, Edge, Hotkey, Input, Matcher};

use super::*;
use crate::Learning;
use crate::fixture::{EN, LEXICONS, RU, UK, lang, strokes, table, word_list};

const BACK: u16 = 0x08;
const RETURN: u16 = 0x0d;
const CAPS: u16 = 0x14;
const PAUSE: u16 = 0x13;
const SHIFT: u16 = 0xa0;
const CTRL: u16 = 0xa2;
const RCTRL: u16 = 0xa3;
const LEFT: u16 = 0x25;
const HOME: u16 = 0x24;

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Fix,
    Switch,
    To(u16),
    /// Another action, whose key is a double tap of the switch key.
    Else,
}

/// The program in front: what is seen of it, and its text.
struct Screen {
    text: String,
    layout: Option<u16>,
    window: u64,
    program: &'static str,
    caps: bool,
    full: bool,
    shift: bool,
    /// How many more times the system names the layout before the last switch.
    late: std::cell::Cell<u32>,
    before: Option<u16>,
    /// The window keeps its layout whatever it is asked.
    stuck: bool,
}

impl Desk for Screen {
    fn front(&self) -> Front {
        Front {
            window: self.window,
            program: self.program.to_owned(),
        }
    }

    fn layout(&self) -> Option<u16> {
        if self.late.get() > 0 {
            self.late.set(self.late.get() - 1);
            return self.before;
        }
        self.layout
    }

    fn caps(&self) -> bool {
        self.caps
    }

    fn full_screen(&self) -> bool {
        self.full
    }
}

impl Screen {
    fn hear(&mut self, vk: u16, down: bool) {
        if vk == SHIFT {
            self.shift = down;
        }
        if !down {
            return;
        }
        match vk {
            BACK => {
                self.text.pop();
            }
            RETURN => self.text.push('\n'),
            CAPS => self.caps = !self.caps,
            _ => {
                let layout = self.layout.unwrap();
                self.text
                    .extend(table(layout).char_of(vk, self.shift, self.caps));
            }
        }
    }
}

/// Something in the stream of what is pressed, before the hook.
enum Event {
    Person(u16, bool),
    Ours(Press),
    /// The end of a `Do::Press`.
    Mark,
    /// A fix is typed from here on; the text there was when it was decided.
    Fix(String),
}

/// A program typed into through the typist: the stream of what is pressed, the hook at its end,
/// and another thread that carries out what the typist asks for.
struct Bench {
    typist: Typist,
    matcher: Matcher<Act>,
    screen: Screen,
    now: u64,
    /// Between two keys going down or up.
    pace: u64,
    stream: VecDeque<Event>,
    asked: VecDeque<Do>,
    /// The questions about the field still to be answered.
    questions: Vec<u32>,
    password: bool,
    told: Vec<Told>,
    selections: Vec<(Vec<u16>, Option<u16>)>,
    /// Everything is carried out as soon as it is asked for; else by `settle`.
    auto: bool,
    /// The marks never reach the hook.
    no_marks: bool,
    /// Keys kept, and keys pressed again.
    kept: Vec<(u16, bool)>,
    again: Vec<(u16, bool)>,
    /// The text there was when the fix waiting was decided.
    decided: Option<String>,
    /// How many fixes were typed.
    fixes: u32,
}

struct Setup {
    keys: Vec<(&'static str, Act)>,
    rules: Rules,
    known: Known,
}

impl Setup {
    fn cycle(mut self, cycle: &[u16]) -> Setup {
        self.rules.cycle = cycle.iter().map(|&l| lang(l).to_owned()).collect();
        self
    }

    fn languages(mut self, languages: &[u16]) -> Setup {
        self.rules.languages = languages.iter().map(|&l| lang(l).to_owned()).collect();
        self
    }

    fn rules(mut self, set: impl FnOnce(&mut Rules)) -> Setup {
        set(&mut self.rules);
        self
    }

    fn keys(mut self, keys: &[(&'static str, Act)]) -> Setup {
        self.keys = keys.to_vec();
        self
    }

    fn known(mut self, always: &[(&str, u16)], words: &[(&str, u16)]) -> Setup {
        let learned = |list: &[(&str, u16)]| list.iter().map(|&(w, l)| word(w, l)).collect();
        self.known.always = learned(always);
        self.known.words = learned(words);
        self
    }

    fn desk(self) -> Bench {
        self.desk_with(&[EN, RU, UK])
    }

    fn desk_with(self, lists: &[u16]) -> Bench {
        let binding = |&(key, action): &(&str, Act)| Binding {
            action,
            hotkey: Hotkey::parse(key).unwrap(),
            hold: false,
        };
        let mut bench = Bench {
            typist: Typist::default(),
            matcher: Matcher::new(self.keys.iter().map(binding).collect()),
            screen: Screen {
                text: String::new(),
                layout: Some(EN),
                window: 1,
                program: "notepad.exe",
                caps: false,
                full: false,
                shift: false,
                late: 0.into(),
                before: None,
                stuck: false,
            },
            now: 10_000,
            pace: 30,
            stream: VecDeque::new(),
            asked: VecDeque::new(),
            questions: Vec::new(),
            password: false,
            told: Vec::new(),
            selections: Vec::new(),
            auto: true,
            no_marks: false,
            kept: Vec::new(),
            again: Vec::new(),
            decided: None,
            fixes: 0,
        };
        let done = bench.typist.configure(keyboards(), self.rules, self.known);
        bench.ask(done);
        let lists = lists
            .iter()
            .map(|&l| (lang(l).to_owned(), LEXICONS[lang(l)].clone()));
        let done = bench.typist.set_lexicons(lists.collect());
        bench.ask(done);
        bench.settle();
        bench
    }
}

fn keyboards() -> Vec<Keyboard> {
    [EN, RU, UK]
        .map(|l| Keyboard {
            id: lang(l).to_owned(),
            lang: lang(l).to_owned(),
            table: table(l).clone(),
        })
        .to_vec()
}

fn word(word: &str, language: u16) -> Learned {
    Learned {
        word: word.to_owned(),
        lang: lang(language).to_owned(),
    }
}

/// English and Russian, nothing on but what is always on.
fn setup() -> Setup {
    Setup {
        keys: Vec::new(),
        rules: Rules {
            two_caps: true,
            caps_lock: true,
            quiet_full_screen: true,
            ..Rules::default()
        },
        known: Known {
            salt: "test".to_owned(),
            ..Known::default()
        },
    }
    .cycle(&[EN, RU])
}

/// Words are fixed as one types.
fn fixing() -> Setup {
    setup().rules(|r| r.auto_fix = true)
}

/// Pause is the fix key.
fn by_key() -> Setup {
    setup().keys(&[("Pause", Act::Fix)])
}

fn learning(setup: Setup) -> Setup {
    setup.rules(|r| r.learn = true)
}

impl Bench {
    fn layout(mut self, layout: u16) -> Bench {
        self.screen.layout = Some(layout);
        self
    }

    fn caps(mut self) -> Bench {
        self.screen.caps = true;
        self
    }

    fn program(mut self, program: &'static str) -> Bench {
        self.screen.program = program;
        self
    }

    fn password(mut self) -> Bench {
        self.password = true;
        self
    }

    fn by_hand(mut self) -> Bench {
        self.auto = false;
        self
    }

    // ------------------------------------------------------------ the hook

    fn hear(&mut self, event: Event) {
        self.hear_one(event);
        self.see_decided();
    }

    /// Nothing reaches the field from the decision to fix until the fix is typed.
    fn see_decided(&mut self) {
        if !self.typist.hold.waits() {
            self.decided = None;
        } else if self.decided.is_none() {
            // The layout may not be what the typist was told, the keys are.
            let keys = self.typist.hold.erases();
            let types = |s: &Stroke, c| {
                [EN, RU, UK]
                    .iter()
                    .any(|&l| table(l).char_of(s.vk, s.shift, s.caps) == Some(c))
            };
            let there = self.screen.text.chars().rev().zip(keys.iter().rev());
            let same = there.filter(|&(c, s)| types(s, c)).count();
            assert!(same == keys.len(), "the typist lost track of the text");
            self.decided = Some(self.screen.text.clone());
        }
    }

    fn hear_one(&mut self, event: Event) {
        match event {
            Event::Fix(text) => {
                self.fixes += 1;
                assert!(
                    self.screen.text == text,
                    "a fix erases what is not its word"
                );
            }
            Event::Person(vk, down) => self.hook(vk, down, false),
            Event::Ours(Press::Again { vk, down }) => {
                self.again.push((vk, down));
                self.hook(vk, down, true);
            }
            Event::Ours(Press::Key(vk)) => self.screen.hear(vk, true),
            Event::Ours(Press::Text(text)) => self.screen.text.push_str(&text),
            Event::Ours(Press::CapsLock) => self.screen.hear(CAPS, true),
            Event::Mark => {
                let done = self.typist.pressed(self.now);
                self.ask(done);
            }
        }
    }

    /// As the listener is to do it: a key to be kept goes to the typist at once, any other through
    /// Tyts's keys first.
    fn hook(&mut self, vk: u16, down: bool, replayed: bool) {
        if self.typist.holding(replayed) {
            self.kept.push((vk, down));
            let (verdict, done) = self.typist.key(vk, down, replayed, self.now, &self.screen);
            assert_eq!(verdict, Verdict::Take);
            return self.ask(done);
        }
        let (mut verdict, edges) = self.matcher.feed(Input::Key { vk, down }, self.now);
        if verdict != Verdict::Take {
            let done;
            (verdict, done) = self.typist.key(vk, down, replayed, self.now, &self.screen);
            if verdict == Verdict::Pass {
                self.screen.hear(vk, down);
            } else if !down {
                self.kept.push((vk, down));
            }
            self.ask(done);
        }
        // After the typist: a switch keeps every key that follows, but not the one that made it.
        for (action, edge) in edges {
            if edge == Edge::Pressed {
                self.act(action);
            }
        }
    }

    fn act(&mut self, action: Act) {
        let done = match action {
            Act::Fix => self.typist.fix(self.now, &self.screen),
            Act::Switch => self.typist.switch(None, self.now, &self.screen),
            Act::To(layout) => self.typist.switch(Some(layout), self.now, &self.screen),
            Act::Else => self.typist.unswitch(self.now, &self.screen),
        };
        self.ask(done);
    }

    // ------------------------------------------------------------ the other thread

    fn ask(&mut self, done: Vec<Do>) {
        self.asked.extend(done);
    }

    fn carry_out(&mut self, what: Do) {
        match what {
            Do::Switch { to, .. } => {
                if !self.screen.stuck {
                    self.screen.layout = Some(to);
                }
            }
            Do::Press(keys) => {
                if keys.iter().any(|key| matches!(key, Press::Key(BACK)))
                    && let Some(text) = self.decided.take()
                {
                    self.stream.push_back(Event::Fix(text));
                }
                self.stream.extend(keys.into_iter().map(Event::Ours));
                if !self.no_marks {
                    self.stream.push_back(Event::Mark);
                }
            }
            Do::AskField(number) => self.questions.push(number),
            // At once, before what is asked for already.
            Do::Later => {
                for what in self.typist.due(self.now, &self.screen) {
                    self.carry_out(what);
                }
            }
            Do::ConvertSelection { cycle, now } => self.selections.push((cycle, now)),
            Do::Tell(told) => self.told.push(told),
        }
    }

    fn answer(&mut self, number: u32, answer: Field) {
        let done = self.typist.field(number, answer, self.now);
        self.ask(done);
    }

    /// Everything asked for and pressed, to the end.
    fn settle(&mut self) {
        loop {
            if let Some(event) = self.stream.pop_front() {
                self.hear(event);
            } else if let Some(what) = self.asked.pop_front() {
                self.carry_out(what);
            } else if !self.questions.is_empty() {
                let number = self.questions.remove(0);
                self.answer(
                    number,
                    if self.password {
                        Field::Password
                    } else {
                        Field::Plain
                    },
                );
            } else {
                return;
            }
        }
    }

    /// What was asked for so far, the field left without an answer.
    fn carry_out_all(&mut self) {
        while let Some(what) = self.asked.pop_front() {
            self.carry_out(what);
        }
    }

    fn pump(&mut self) {
        while let Some(event) = self.stream.pop_front() {
            self.hear(event);
        }
    }

    fn after(&mut self) {
        if self.auto {
            self.settle();
        }
    }

    // ------------------------------------------------------------ the person

    fn tick(&mut self, ms: u64) {
        self.now += ms;
        let done = self.typist.tick(self.now, &self.screen);
        self.ask(done);
        self.see_decided();
        self.after();
    }

    fn event(&mut self, vk: u16, down: bool) {
        self.now += self.pace;
        self.stream.push_back(Event::Person(vk, down));
        self.pump_person();
        self.after();
    }

    /// Without `auto` the hook still hears the person at once.
    fn pump_person(&mut self) {
        if !self.auto {
            self.pump();
        }
    }

    fn tap(&mut self, vk: u16) {
        self.event(vk, true);
        self.event(vk, false);
    }

    /// The keys that type `text` in layout `lang`, pressed whatever the window's layout is.
    fn keys_in(&mut self, text: &str, layout: u16) {
        for s in strokes(text, layout) {
            if s.shift {
                self.event(SHIFT, true);
            }
            self.tap(s.vk);
            if s.shift {
                self.event(SHIFT, false);
            }
        }
    }

    fn keys(&mut self, text: &str) {
        self.keys_in(text, EN);
    }

    fn pointer(&mut self, p: Pointer, x: i32) {
        self.now += 30;
        let done = self.typist.pointer(p, x, 0, self.now);
        self.ask(done);
        self.after();
    }

    fn click(&mut self) {
        self.pointer(Pointer::LeftDown, 0);
        self.pointer(Pointer::LeftUp, 0);
    }

    fn drag(&mut self) {
        self.pointer(Pointer::LeftDown, 0);
        self.pointer(Pointer::LeftUp, 80);
    }

    fn foreign(&mut self, vk: u16) {
        for down in [true, false] {
            let done = self.typist.foreign_key(vk, down, self.now);
            self.ask(done);
        }
        self.after();
    }

    /// The person switches by the system's own means, which names the old layout `late` more times.
    fn switch_by_system(&mut self, layout: u16, late: u32) {
        self.screen.before = self.screen.layout;
        self.screen.layout = Some(layout);
        self.screen.late.set(late);
    }

    fn converted(&mut self, selected: bool) {
        let done = self
            .typist
            .converted(None, selected, self.now, &self.screen);
        self.ask(done);
        self.after();
    }

    #[track_caller]
    fn shows(&self, text: &str) {
        assert_eq!(self.screen.text, text);
    }

    #[track_caller]
    fn shows_in(&self, text: &str, layout: u16) {
        assert_eq!(
            (self.screen.text.as_str(), self.screen.layout),
            (text, Some(layout))
        );
    }

    /// Each key kept was pressed again, once for each time it was kept.
    #[track_caller]
    fn gave_back_all(&self) {
        let (mut kept, mut again) = (self.kept.clone(), self.again.clone());
        kept.sort_unstable();
        again.sort_unstable();
        assert_eq!(kept, again);
    }

    fn was_told(&self, told: Told) -> bool {
        self.told.contains(&told)
    }

    fn fixed_by_hand(&self) -> Vec<(&str, &str)> {
        let words = self.told.iter().filter_map(|t| match t {
            Told::FixedByHand(l) => Some((l.word.as_str(), l.lang.as_str())),
            _ => None,
        });
        words.collect()
    }

    /// Each count told of a word on its way to being learned, and the word at the end.
    fn tallies(&self) -> Vec<(u32, Option<&str>)> {
        let words = self.told.iter().filter_map(|t| match t {
            Told::Tally { count, word, .. } => {
                Some((*count, word.as_ref().map(|w| w.word.as_str())))
            }
            _ => None,
        });
        words.collect()
    }

    fn not_learned(&self) -> usize {
        self.told.iter().filter(|t| **t == Told::NotLearned).count()
    }
}

// ---------------------------------------------------------------- fixing as one types

#[test]
fn a_word_in_the_wrong_layout_is_typed_again_in_the_right_one() {
    let mut desk = fixing().desk();
    desk.keys("ghbdtn vbh ");
    desk.shows_in("привет мир ", RU);
}

#[test]
fn backspace_after_a_fix_only_erases() {
    let mut desk = fixing().desk();
    desk.keys("ghbdtn ");
    desk.tap(BACK);
    desk.tap(BACK);
    desk.shows_in("приве", RU);
    assert!(desk.told.is_empty());
}

#[test]
fn right_words_and_programs_left_out_are_not_touched() {
    let mut desk = fixing().desk();
    desk.keys("hello world. ");
    desk.shows("hello world. ");
    let mut code = fixing()
        .rules(|r| r.left_out = vec!["code.exe".into()])
        .desk()
        .program("code.exe");
    code.keys("ghbdtn ");
    code.shows("ghbdtn ");
}

#[test]
fn a_sign_that_ends_the_word_is_typed_in_the_new_layout_and_enter_ends_it_too() {
    let mut desk = fixing().desk();
    desk.keys("ghbdtn?");
    desk.shows("привет,");
    let mut enter = fixing().desk();
    enter.keys("ghbdtn");
    enter.tap(RETURN);
    enter.shows("привет\n");
}

#[test]
fn a_short_word_goes_with_the_word_fixed_after_it_and_a_common_one_stays() {
    let mut desk = fixing().desk();
    desk.keys("z rfr ");
    desk.shows("я как ");
    let mut ru = fixing().desk().layout(RU);
    ru.keys_in("в ыщьу ", RU);
    ru.shows("в some ");
}

#[test]
fn two_capitals_and_a_word_with_caps_lock_left_on_are_set_right() {
    let mut two = fixing().desk();
    two.keys("HEllo IDs GHbdtn ");
    two.shows("Hello IDs Привет ");
    let mut caps = fixing().desk().caps();
    caps.keys("Ghbdtn ");
    caps.shows("Привет ");
    assert!(!caps.screen.caps);
    let mut off = fixing().rules(|r| r.two_caps = false).desk();
    off.keys("HEllo ");
    off.shows("HEllo ");
}

#[test]
fn with_caps_lock_left_on_only_a_word_of_the_lists_is_set_right() {
    let mut term = fixing().desk().caps();
    term.keys("Srgb Ios ");
    term.shows("sRGB iOS ");
    assert!(term.screen.caps);
    let mut word = fixing().desk().layout(RU).caps();
    word.keys_in("Привет ", RU);
    word.shows("Привет ");
    assert!(!word.screen.caps);
}

#[test]
fn the_fix_key_after_a_stray_capital_brings_the_word_back_and_caps_lock_with_it() {
    let mut desk = by_key()
        .rules(|r| r.auto_fix = true)
        .desk()
        .layout(RU)
        .caps();
    desk.keys_in("Привет ", RU);
    desk.tap(PAUSE);
    desk.shows("пРИВЕТ ");
    assert!(desk.screen.caps);
}

#[test]
fn a_capital_inside_is_fixed_only_into_a_word_the_person_taught() {
    let mut taught = fixing().known(&[], &[("srgb", EN)]).desk().layout(RU);
    taught.keys("sRGB ");
    taught.shows("sRGB ");
    let mut not = fixing().desk().layout(RU);
    not.keys("sRGB ");
    not.shows("ыКПИ ");
}

#[test]
fn words_in_capitals_are_kept_when_asked() {
    let mut fixed = fixing().desk();
    fixed.keys("GHBDTN ");
    fixed.shows("ПРИВЕТ ");
    let mut kept = fixing().rules(|r| r.keep_caps = true).desk();
    kept.keys("GHBDTN ghbdtn ");
    kept.shows("GHBDTN привет ");
    // Caps Lock left on is no word in capitals: Shift for the first letter gives it away.
    let mut slip = fixing().rules(|r| r.keep_caps = true).desk().caps();
    slip.keys("Ghbdtn ");
    slip.shows("Привет ");
    let mut caps = fixing().rules(|r| r.keep_caps = true).desk().caps();
    caps.keys("ghbdtn ");
    caps.shows("GHBDTN ");
}

#[test]
fn the_first_word_after_the_person_switched_is_left_as_typed() {
    let mut desk = fixing().desk().layout(RU);
    desk.keys_in("привет ", RU);
    desk.switch_by_system(EN, 0);
    desk.keys("ghbdtn ghbdtn ");
    desk.shows("привет ghbdtn привет ");
}

#[test]
fn a_switch_the_window_ignored_is_no_switch() {
    let mut desk = fixing()
        .keys(&[("LeftControl", Act::Switch)])
        .desk()
        .layout(RU);
    desk.keys_in("привет ", RU);
    desk.screen.stuck = true;
    desk.tap(CTRL);
    assert_eq!(desk.screen.layout, Some(RU));
    desk.keys_in("цштвщцы ", RU);
    desk.shows("привет windows ");
    assert!(desk.was_told(Told::SwitchIgnored));
}

#[test]
fn nothing_is_fixed_in_a_password_field_nor_on_a_full_screen() {
    let mut secret = fixing().desk().password();
    secret.keys("ghbdtn vbh ");
    secret.shows("ghbdtn vbh ");
    let mut game = fixing()
        .keys(&[("LeftControl", Act::Switch), ("Pause", Act::Fix)])
        .desk();
    game.screen.full = true;
    game.keys("ghbdtn ");
    game.tap(CTRL);
    game.tap(PAUSE);
    game.shows_in("ghbdtn ", EN);
}

#[test]
fn on_a_pause_a_word_like_none_of_its_language_is_fixed() {
    let mut desk = fixing().rules(|r| r.on_pause = true).desk();
    desk.keys("ghbdtn");
    desk.tick(900);
    desk.shows("ghbdtn");
    desk.tick(200);
    desk.shows("привет");
    desk.keys_in(" мир ", RU);
    desk.shows("привет мир ");
    let mut half = fixing().rules(|r| r.on_pause = true).desk();
    half.keys("hel");
    half.tick(1100);
    half.shows("hel");
}

#[test]
fn keys_typed_while_a_fix_is_on_its_way_come_after_it() {
    let mut desk = fixing().desk();
    desk.keys("ghbdtn");
    let mut desk = desk.by_hand();
    desk.keys(" d");
    desk.shows("ghbdtn");
    desk.settle();
    desk.shows("привет в");
}

// ---------------------------------------------------------------- short words, apostrophes, three layouts

#[test]
fn i_dont_typed_in_russian_with_a_space_enter_or_on_a_pause() {
    let mut desk = fixing().desk().layout(RU);
    desk.keys("I Don't ");
    desk.shows_in("I Don't ", EN);
    let mut enter = fixing().desk().layout(RU);
    enter.keys("I Don't");
    enter.tap(RETURN);
    enter.shows("I Don't\n");
    let mut pause = fixing().rules(|r| r.on_pause = true).desk().layout(RU);
    pause.keys("Don't");
    pause.tick(1100);
    pause.shows("Don't");
}

#[test]
fn contractions_and_signs_after_them() {
    for text in ["Don't! ", "it's ", "I'm ", "hello. ", "hello, ", "hello?"] {
        let mut desk = fixing().desk().layout(RU);
        desk.keys(text);
        desk.shows(text);
    }
}

#[test]
fn ukrainian_with_an_apostrophe_typed_in_english() {
    let mut desk = fixing().cycle(&[EN, UK]).desk();
    desk.keys("g`znm ");
    desk.shows_in("п'ять ", UK);
}

#[test]
fn a_letter_goes_with_the_word_after_it_when_meant_there() {
    let mut a = fixing().desk().layout(RU);
    a.keys("a the ");
    a.shows("a the ");
    let mut ru = fixing().desk().layout(RU);
    ru.keys_in("в и ", RU);
    ru.keys("the ");
    ru.shows("в и the ");
}

#[test]
fn a_sign_key_alone_goes_along_when_it_is_a_word_there() {
    let mut ru = fixing().desk();
    ru.keys("z , cltkfk ");
    ru.shows("я б сделал ");
    let mut uk = fixing().cycle(&[EN, UK]).desk();
    uk.keys("' wt ");
    uk.shows("є це ");
}

#[test]
fn a_letter_alone_stays_until_a_word_after_it_is_fixed() {
    let mut desk = fixing().desk();
    desk.keys("z");
    desk.tap(RETURN);
    desk.shows("z\n");
}

#[test]
fn the_fix_key_on_one_letter_goes_round_the_layouts() {
    let mut two = by_key().desk();
    two.keys("z");
    two.tap(PAUSE);
    two.shows("я");
    two.tap(PAUSE);
    two.shows("z");
    let mut three = by_key().cycle(&[EN, RU, UK]).desk();
    three.keys("s");
    for text in ["ы", "і", "s"] {
        three.tap(PAUSE);
        three.shows(text);
    }
}

#[test]
fn a_letter_erased_inside_the_word() {
    let mut desk = fixing().desk();
    desk.keys("ghbdtm");
    desk.tap(BACK);
    desk.keys("n ");
    desk.shows("привет ");
}

#[test]
fn mail_typed_right_stays() {
    let mut desk = fixing().desk();
    desk.keys("user@mail.ru ");
    desk.shows("user@mail.ru ");
}

#[test]
fn ukrainian_with_caps_lock_left_on_or_two_capitals() {
    let mut caps = fixing().cycle(&[EN, UK]).desk().layout(UK).caps();
    caps.keys_in("Привіт ", UK);
    caps.shows("Привіт ");
    assert!(!caps.screen.caps);
    let mut two = fixing().cycle(&[EN, UK]).desk().layout(UK);
    two.keys_in("ПРивіт ", UK);
    two.shows("Привіт ");
}

#[test]
fn with_three_layouts_a_shared_word_goes_into_the_persons_own() {
    for (own, keys, text, layout) in [
        (RU, "yf ", "на ", RU),
        (UK, "yf ", "на ", UK),
        (RU, "ghbdsn ", "привіт ", UK),
    ] {
        let mut desk = fixing().cycle(&[EN, RU, UK]).languages(&[own, EN]).desk();
        desk.keys(keys);
        desk.shows_in(text, layout);
    }
}

#[test]
fn two_capitals_stay_and_the_fix_key_takes_them() {
    let all = by_key().rules(|r| r.auto_fix = true).cycle(&[EN, RU, UK]);
    let mut desk = all.languages(&[UK, EN]).desk();
    desk.keys("NB ");
    desk.shows("NB ");
    desk.tap(PAUSE);
    desk.shows("ТИ ");
}

// ---------------------------------------------------------------- the fix key

/// `typed` in English, then the fix key.
#[track_caller]
fn fixed_by_key(typed: &str, text: &str) {
    let mut desk = by_key().desk();
    desk.keys(typed);
    desk.tap(PAUSE);
    desk.shows_in(text, RU);
}

#[test]
fn the_fix_key_converts_all_the_words_typed_wrong() {
    fixed_by_key("ghbdtn vbh lheu ", "привет мир друг ");
}

#[test]
fn a_word_right_as_typed_before_them_stays() {
    fixed_by_key("hello vbh", "hello мир");
}

#[test]
fn the_fix_key_never_reaches_over_a_switch_of_the_persons() {
    let mut desk = setup()
        .keys(&[("Pause", Act::Fix), ("LeftControl", Act::Switch)])
        .desk();
    desk.keys("ghbdtn ");
    desk.tap(CTRL);
    desk.tap(CTRL);
    desk.keys("vbh");
    desk.tap(PAUSE);
    desk.shows("ghbdtn мир");
}

#[test]
fn short_words_go_with_the_word_after_them() {
    fixed_by_key("z rfr", "я как");
    fixed_by_key("vs ltkftv", "мы делаем");
}

#[test]
fn with_no_layouts_chosen_the_keys_go_through_the_persons_languages() {
    let cycle = |cycle: &[u16], languages: &[u16]| {
        setup()
            .cycle(cycle)
            .languages(languages)
            .desk()
            .typist
            .cycle
    };
    assert_eq!(cycle(&[], &[RU, EN]), [EN, RU]);
    // One language's layout alone is no cycle.
    assert_eq!(cycle(&[], &[RU]), [EN, RU, UK]);
    assert_eq!(cycle(&[UK, EN], &[RU, EN]), [UK, EN]);
}

#[test]
fn the_fix_key_again_goes_round_back_to_the_word_as_typed() {
    let mut desk = by_key().cycle(&[EN, RU, UK]).desk();
    desk.keys("I said lheu");
    desk.tap(PAUSE);
    desk.shows_in("I said друг", RU);
    desk.tap(PAUSE);
    assert_eq!(desk.screen.layout, Some(UK));
    desk.tap(PAUSE);
    desk.shows_in("I said lheu", EN);
}

#[test]
fn the_fix_key_takes_the_layout_that_makes_a_word() {
    let mut desk = by_key().cycle(&[EN, RU, UK]).desk();
    desk.keys("ghbdsn");
    desk.tap(PAUSE);
    desk.shows_in("привіт", UK);
}

#[test]
fn no_word_in_any_layout_goes_into_the_next() {
    fixed_by_key("hello", "руддщ");
}

#[test]
fn a_word_with_digits_or_a_kept_one_is_converted_when_asked() {
    fixed_by_key("ghbdtn1", "привет1");
    let mut kept = by_key().rules(|r| r.keep = vec!["ghbdtn".into()]).desk();
    kept.keys("ghbdtn");
    kept.tap(PAUSE);
    kept.shows("привет");
}

#[test]
fn a_click_starts_over_and_a_selection_is_to_be_converted() {
    let mut desk = by_key().desk();
    desk.keys("ghbdtn");
    desk.click();
    desk.tap(PAUSE);
    desk.shows("ghbdtn");
    desk.drag();
    desk.tap(PAUSE);
    assert_eq!(desk.selections, [(vec![EN, RU], Some(EN))]);
}

#[test]
fn a_double_click_selects() {
    let mut desk = by_key().desk();
    desk.click();
    desk.click();
    desk.tap(PAUSE);
    assert_eq!(desk.selections.len(), 1);
}

#[test]
fn words_typed_then_selected_from_the_keyboard_are_not_typed_again() {
    let mut desk = by_key().desk();
    desk.keys("ghbdtn vbh");
    desk.event(SHIFT, true);
    desk.tap(LEFT);
    desk.event(SHIFT, false);
    desk.tap(PAUSE);
    desk.shows("ghbdtn vbh");
    assert_eq!(desk.selections, [(vec![EN, RU], Some(EN))]);
}

#[test]
fn a_selection_by_ctrl_and_shift_or_the_fix_key_with_shift_still_down() {
    let mut desk = by_key().desk();
    desk.keys("ghbdtn vbh");
    desk.event(CTRL, true);
    desk.event(SHIFT, true);
    desk.tap(LEFT);
    desk.event(SHIFT, false);
    desk.event(CTRL, false);
    desk.tap(PAUSE);
    desk.shows("ghbdtn vbh");
    assert_eq!(desk.selections.len(), 1);
    let mut held = setup().keys(&[("Shift+Pause", Act::Fix)]).desk();
    held.keys("ghbdtn");
    held.event(SHIFT, true);
    held.tap(HOME);
    held.tap(PAUSE);
    held.event(SHIFT, false);
    assert_eq!(held.selections.len(), 1);
}

#[test]
fn the_fix_key_pressed_while_the_selection_is_converted_goes_on_after() {
    let mut desk = by_key().desk();
    desk.drag();
    desk.tap(PAUSE);
    desk.tap(PAUSE);
    assert_eq!(desk.selections.len(), 1);
    desk.converted(true);
    assert_eq!(desk.selections.len(), 2);
    desk.converted(true);
    assert_eq!(desk.selections.len(), 2);
    desk.tap(PAUSE);
    assert_eq!(desk.selections.len(), 3);
    // Not selected again: a press made meanwhile is dropped, and so is the next.
    desk.tap(PAUSE);
    desk.converted(false);
    desk.tap(PAUSE);
    assert_eq!(desk.selections.len(), 3);
}

#[test]
fn right_after_a_fix_by_itself_the_fix_key_takes_it_back() {
    let mut desk = by_key().rules(|r| r.auto_fix = true).desk();
    desk.keys("ghbdtn ");
    desk.tap(PAUSE);
    desk.shows_in("ghbdtn ", EN);
    assert!(desk.was_told(Told::Kept("ghbdtn".into())));
    desk.keys("ghbdtn ");
    desk.shows("ghbdtn ghbdtn ");
}

#[test]
fn signs_alone_go_into_the_layout_that_reads_them_otherwise() {
    let mut desk = by_key().desk();
    desk.keys("&&&&");
    desk.tap(PAUSE);
    desk.shows_in("????", RU);
    desk.tap(PAUSE);
    desk.shows_in("&&&&", EN);
}

#[test]
fn signs_after_a_word_go_alone_with_the_spaces_after_them() {
    fixed_by_key("hello &&&& ", "hello ???? ");
}

#[test]
fn signs_a_word_touches_go_with_the_word() {
    fixed_by_key("ghbdtn&", "привет?");
}

#[test]
fn a_layout_that_reads_the_signs_alike_is_passed() {
    let mut desk = by_key().cycle(&[EN, RU, UK]).desk().layout(RU);
    desk.keys_in("????", RU);
    desk.tap(PAUSE);
    desk.shows_in("&&&&", EN);
}

#[test]
fn signs_every_layout_reads_alike_stay() {
    let mut desk = by_key().desk();
    desk.keys("!!!!");
    desk.tap(PAUSE);
    desk.shows_in("!!!!", EN);
}

#[test]
fn the_fix_key_works_in_a_program_left_out_and_teaches_nothing_there() {
    let out = learning(setup()).rules(|r| r.left_out = vec!["code.exe".into()]);
    let keys = [("Pause", Act::Fix), ("LeftControl", Act::Switch)];
    let mut desk = out.keys(&keys).desk().program("code.exe");
    desk.tap(CTRL);
    assert_eq!(desk.screen.layout, Some(EN));
    desk.keys("lheu");
    desk.tap(PAUSE);
    desk.keys_in(" и", RU);
    desk.shows("друг и");
    assert!(desk.told.is_empty());
}

// ---------------------------------------------------------------- learning

#[test]
fn a_word_fixed_by_the_key_is_told_once_typing_goes_on() {
    let mut desk = learning(by_key()).desk();
    desk.keys("lheu");
    desk.tap(PAUSE);
    assert!(desk.told.is_empty());
    desk.keys_in(" и", RU);
    assert_eq!(desk.fixed_by_hand(), [("lheu", "ru")]);
}

#[test]
fn a_word_erased_and_typed_again_in_another_layout_is_a_fix_by_hand() {
    let mut desk = learning(fixing()).desk();
    desk.keys("vs ");
    for _ in 0..3 {
        desk.tap(BACK);
    }
    desk.switch_by_system(RU, 0);
    desk.keys_in("мы ", RU);
    assert_eq!(desk.fixed_by_hand(), [("vs", "ru")]);
}

#[test]
fn a_word_typed_right_three_times_is_learned_and_fixed_into_after() {
    let mut desk = learning(fixing()).desk();
    desk.keys("altype altype altype x ");
    assert_eq!(desk.tallies(), [(1, None), (2, None), (3, Some("altype"))]);
    // The first word after the person switched is theirs as typed; the next one is fixed.
    desk.switch_by_system(RU, 0);
    desk.keys_in("привет фдензу ", RU);
    desk.shows("altype altype altype x привет altype ");
}

#[test]
fn the_fingerprint_is_the_one_of_the_old_learning_file() {
    let mut desk = learning(fixing()).desk();
    desk.keys("altype x");
    // printf 'test\nen\naltype' | shasum -a 256
    let hash = "ebec36fe89dc74b6".to_owned();
    assert!(desk.was_told(Told::Tally {
        hash,
        count: 1,
        word: None
    }));
}

#[test]
fn nothing_is_learned_in_a_password_field_not_even_a_fingerprint() {
    let mut desk = learning(fixing()).desk().password();
    desk.keys("altype altype altype x ");
    assert!(desk.told.is_empty());
}

#[test]
fn a_password_typed_and_left_teaches_nothing_when_the_next_field_is_plain() {
    let mut desk = learning(fixing()).desk().by_hand();
    desk.keys("altype ");
    desk.carry_out_all();
    // The answer is about the field the word was typed in, though it comes after the click.
    desk.click();
    let first = desk.questions.remove(0);
    desk.keys("altype ");
    desk.answer(first, Field::Password);
    desk.settle();
    desk.keys("x ");
    desk.settle();
    assert_eq!(desk.tallies(), [(1, None)]);
}

#[test]
fn a_field_that_does_not_answer_in_time_teaches_nothing_and_is_still_fixed() {
    let mut desk = learning(fixing()).desk().by_hand();
    for _ in 0..3 {
        desk.keys("qzxvbkt ");
        desk.tick(400);
    }
    desk.keys("ghbdtn ");
    desk.carry_out_all();
    desk.pump();
    desk.shows("qzxvbkt qzxvbkt qzxvbkt привет ");
    assert!(desk.told.is_empty());
}

#[test]
fn an_answer_that_comes_late_teaches_nothing_though_no_tick_came() {
    for (wait, taught) in [(300, true), (301, false)] {
        let mut desk = learning(setup()).desk().by_hand();
        desk.pace = 1;
        for _ in 0..3 {
            desk.keys("qzxvbkt");
            desk.keys(" ");
            desk.carry_out_all();
            // Asked once, as the first word ended; the answer is about the whole run.
            for number in std::mem::take(&mut desk.questions) {
                let since = desk.typist.question.as_ref().unwrap().since();
                desk.now = since + wait;
                desk.answer(number, Field::Plain);
            }
        }
        desk.keys("a");
        desk.settle();
        assert_eq!(!desk.told.is_empty(), taught, "after {wait} ms");
    }
}

#[test]
fn an_answer_after_the_field_was_given_up_on_teaches_nothing_from_then_on() {
    for answer in [Field::Plain, Field::Password] {
        let mut desk = learning(setup()).desk().by_hand();
        desk.keys("qzxvbkt ");
        desk.carry_out_all();
        let number = desk.questions.remove(0);
        for _ in 0..5 {
            desk.tick(100);
        }
        desk.answer(number, answer);
        for _ in 0..4 {
            desk.keys("qzxvbkt ");
        }
        desk.settle();
        assert!(desk.told.is_empty());
    }
}

#[test]
fn a_field_that_cannot_tell_teaches_nothing() {
    let mut desk = learning(fixing()).desk().by_hand();
    desk.keys("altype altype altype x ");
    desk.carry_out_all();
    let number = desk.questions.remove(0);
    desk.answer(number, Field::Unknown);
    desk.settle();
    assert!(desk.told.is_empty());
}

#[test]
fn nothing_is_learned_in_a_terminal_or_a_password_manager_but_fixing_goes_on() {
    for program in [
        "windowsterminal.exe",
        "conhost.exe",
        "keepass.exe",
        "iterm2",
    ] {
        let mut desk = learning(fixing()).desk().program(program);
        desk.keys("altype altype altype x ghbdtn ");
        assert!(desk.told.is_empty());
        desk.shows("altype altype altype x привет ");
    }
}

#[test]
fn the_fix_key_on_a_word_typed_right_teaches_nothing() {
    let mut desk = learning(by_key()).desk().layout(RU);
    desk.keys_in("привет", RU);
    desk.tap(PAUSE);
    desk.keys(" x");
    desk.shows("ghbdtn x");
    assert!(desk.told == [Told::NotLearned]);
}

#[test]
fn a_learned_fix_that_makes_no_word_of_a_word_is_forgotten() {
    let mut desk = learning(fixing())
        .known(&[("привет", EN), ("ghbdtn", RU)], &[])
        .desk();
    assert!(desk.told == [Told::Unlearn("привет".into())]);
    desk.screen.layout = Some(RU);
    desk.keys_in("привет ", RU);
    desk.shows("привет ");
}

#[test]
fn a_common_word_fixed_by_hand_is_not_learned() {
    let mut desk = learning(by_key()).desk();
    for _ in 0..2 {
        desk.screen.layout = Some(RU);
        desk.keys_in("вы", RU);
        desk.tap(PAUSE);
        desk.keys(" x ");
    }
    desk.shows("ds x ds x ");
    assert!(desk.fixed_by_hand().is_empty());
    assert_eq!(desk.not_learned(), 2);
}

#[test]
fn a_common_word_erased_and_typed_again_is_not_learned_either() {
    let mut desk = learning(fixing()).desk().layout(RU);
    desk.keys_in("вы", RU);
    desk.tap(BACK);
    desk.tap(BACK);
    desk.screen.layout = Some(EN);
    desk.keys("ds x ");
    assert!(desk.fixed_by_hand().is_empty());
    assert_eq!(desk.not_learned(), 1);
}

#[test]
fn learned_fixes_of_common_words_are_forgotten_at_the_start() {
    let always = [
        ("и", EN),
        ("вы", EN),
        ("ns", RU),
        ("z", RU),
        ("b", RU),
        ("ф", EN),
        ("пшерги", EN),
    ];
    let mut desk = learning(fixing())
        .cycle(&[EN, RU, UK])
        .known(&always, &[])
        .desk();
    assert_eq!(desk.told.len(), 2);
    assert!(
        ["и", "вы"]
            .iter()
            .all(|w| desk.was_told(Told::Unlearn(w.to_string())))
    );
    desk.screen.layout = Some(RU);
    desk.keys_in("кошки и собаки чтобы вы проверили ", RU);
    desk.shows("кошки и собаки чтобы вы проверили ");
}

#[test]
fn a_fix_by_hand_in_a_field_that_would_not_say_is_not_learned() {
    let mut desk = learning(by_key()).desk().by_hand();
    desk.keys("lheu");
    desk.tap(PAUSE);
    desk.carry_out_all();
    desk.pump();
    desk.keys_in(" и", RU);
    let number = desk.questions.remove(0);
    desk.answer(number, Field::Unknown);
    desk.settle();
    desk.shows("друг и");
    assert!(desk.told == [Told::NotLearned]);
}

#[test]
fn a_word_learned_to_fix_always_is_fixed_even_when_a_word_as_typed() {
    let mut desk = fixing().known(&[("vs", RU)], &[]).desk();
    desk.keys("vs ");
    desk.shows("мы ");
}

#[test]
fn nothing_is_learned_when_that_is_off_or_there_are_no_lists() {
    let mut off = fixing().desk();
    off.keys("altype altype altype x ");
    assert!(off.told.is_empty());
    let mut bare = learning(by_key()).desk_with(&[]);
    bare.keys("lheu");
    bare.tap(PAUSE);
    bare.keys_in(" и", RU);
    // Without lists the key still goes on to the next layout.
    bare.shows("друг и");
    assert!(bare.told.is_empty() && bare.typist.question.is_none());
}

/// What the typist told is learned, and it is told of that in turn, as after a new start.
fn learn(desk: &mut Bench, learning: &mut Learning, keep: &mut Vec<String>) -> bool {
    let mut changed = false;
    for told in std::mem::take(&mut desk.told) {
        changed |= learning.hear(&told, keep, 100);
    }
    let rules = Rules {
        keep: keep.clone(),
        ..desk.typist.rules.clone()
    };
    let done = desk.typist.configure(keyboards(), rules, learning.known());
    desk.ask(done);
    desk.settle();
    changed
}

#[test]
fn a_word_fixed_by_hand_twice_is_fixed_by_itself_until_that_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let (mut learning, _) = Learning::load(dir.path().join("learning.json"), 100);
    let keep = &mut Vec::new();
    // No word in either layout, so not fixed by itself.
    let mut desk = self::learning(fixing().keys(&[("Pause", Act::Fix)])).desk();
    for time in 1..=2 {
        desk.screen.layout = Some(EN);
        desk.click();
        desk.keys("cfqpth");
        desk.tap(PAUSE);
        desk.keys_in(" я ", RU);
        assert_eq!(learn(&mut desk, &mut learning, keep), time == 2);
    }
    let fresh = |desk: &mut Bench| {
        desk.click();
        desk.screen.text.clear();
        desk.screen.layout = Some(EN);
        // The first word after a switch is left as typed whatever it is.
        desk.keys("hello cfqpth ");
    };
    fresh(&mut desk);
    desk.shows_in("hello сайзер ", RU);
    desk.tap(PAUSE);
    desk.shows_in("hello cfqpth ", EN);
    assert!(learn(&mut desk, &mut learning, keep));
    assert_eq!(*keep, ["cfqpth"]);
    fresh(&mut desk);
    desk.shows_in("hello cfqpth ", EN);
}

#[test]
fn a_word_of_the_persons_is_learned_across_new_starts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("learning.json");
    for time in 1..=3 {
        let (mut learning, _) = Learning::load(file.clone(), 100);
        let mut desk = self::learning(fixing()).desk();
        learn(&mut desk, &mut learning, &mut Vec::new());
        desk.keys("altype x ");
        let changed = learn(&mut desk, &mut learning, &mut Vec::new());
        assert_eq!(changed, time == 3);
        learning.save().unwrap();
        let written = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            written.contains("altype"),
            time == 3,
            "only its fingerprint until then"
        );
    }
}

#[test]
fn what_was_learned_outlives_new_settings_and_new_lists() {
    let known = || Known {
        words: vec![word("qzxvbkt", EN)],
        ..Known::default()
    };
    let mut desk = fixing().desk().layout(RU);
    desk.keys("qzxvbkt ");
    desk.shows("йячмиле ");
    let rules = fixing().rules;
    let done = desk.typist.configure(keyboards(), rules, known());
    desk.ask(done);
    desk.keys("qzxvbkt ");
    desk.shows("йячмиле qzxvbkt ");
    let lists = [EN, RU].map(|l| (lang(l).to_owned(), LEXICONS[lang(l)].clone()));
    let done = desk.typist.set_lexicons(lists.into());
    desk.ask(done);
    desk.now += 3000;
    desk.switch_by_system(RU, 0);
    desk.keys("x qzxvbkt ");
    desk.shows("йячмиле qzxvbkt ч qzxvbkt ");
}

// ---------------------------------------------------------------- the switch key

#[test]
fn a_layouts_own_key_goes_to_that_layout_again_or_not() {
    let keys = [("LeftControl", Act::To(EN)), ("RightControl", Act::To(RU))];
    let mut desk = setup().keys(&keys).desk();
    desk.tap(RCTRL);
    assert_eq!(desk.screen.layout, Some(RU));
    desk.now += 600;
    desk.tap(RCTRL);
    assert_eq!(desk.screen.layout, Some(RU));
    desk.tap(CTRL);
    assert_eq!(desk.screen.layout, Some(EN));
}

#[test]
fn a_program_left_out_ignores_the_switch_key() {
    let out = setup().rules(|r| r.left_out = vec!["code.exe".into()]);
    let mut desk = out
        .keys(&[("Pause", Act::Switch)])
        .desk()
        .program("code.exe");
    desk.tap(PAUSE);
    assert_eq!(desk.screen.layout, Some(EN));
    desk.screen.program = "notepad.exe";
    desk.tap(PAUSE);
    assert_eq!(desk.screen.layout, Some(RU));
}

#[test]
fn the_second_tap_of_a_double_takes_the_switch_back() {
    let keys = [("LeftControl", Act::Switch), ("LeftControl*2", Act::Else)];
    let mut desk = fixing().keys(&keys).desk();
    desk.tap(CTRL);
    assert_eq!(desk.screen.layout, Some(RU));
    desk.tap(CTRL);
    assert_eq!(desk.screen.layout, Some(EN));
    // Nobody's switch: the word after it is fixed as ever.
    desk.keys("ghbdtn ");
    desk.shows("привет ");
    // Two taps far apart are two switches.
    let mut slow = setup().keys(&keys).desk();
    slow.tap(CTRL);
    slow.now += 600;
    slow.tap(CTRL);
    assert_eq!(slow.screen.layout, Some(EN));
    assert!(slow.typist.trust_next || slow.typist.run.window != slow.screen.window);
}

#[test]
fn a_letter_typed_right_after_the_switch_key_waits_for_the_switch() {
    let mut desk = setup()
        .keys(&[("LeftControl", Act::Switch)])
        .desk()
        .by_hand();
    desk.tap(CTRL);
    desk.keys("g");
    desk.shows("");
    desk.settle();
    desk.shows_in("п", RU);
}

// ---------------------------------------------------------------- the layout and Caps Lock as the system has them

#[test]
fn typed_right_while_the_system_names_the_old_layout_nothing_is_touched() {
    let mut desk = fixing().keys(&[("LeftControl", Act::Switch)]).desk();
    desk.keys("R3 ");
    desk.tap(CTRL);
    desk.screen.before = Some(EN);
    desk.screen.late.set(20);
    desk.keys_in("нравится ", RU);
    desk.shows_in("R3 нравится ", RU);
}

#[test]
fn a_switch_made_elsewhere_and_named_late_leaves_the_word_on_screen() {
    let mut desk = fixing().desk();
    desk.keys("R3 ");
    desk.switch_by_system(RU, 8);
    desk.keys_in("нравится ", RU);
    desk.shows("R3 нравится ");
}

#[test]
fn the_fix_key_keeps_the_case_on_screen_with_caps_lock_on_and_off() {
    fixed_by_key("Rkfcc", "Класс");
    let mut on = by_key().desk().caps();
    on.keys("Rkfcc");
    on.shows("rKFCC");
    on.tap(PAUSE);
    on.shows("кЛАСС");
}

#[test]
fn caps_lock_turned_off_without_its_key_is_noticed() {
    let mut desk = by_key().desk().caps();
    desk.keys("a");
    desk.screen.caps = false;
    desk.now += 1500;
    desk.click();
    desk.screen.text.clear();
    desk.keys("Rkfcc");
    desk.tap(PAUSE);
    desk.shows("Класс");
}

#[test]
fn caps_lock_turned_by_its_key_counts_at_once() {
    let mut desk = by_key().desk();
    desk.keys("r");
    desk.tap(CAPS);
    desk.keys("kfcc");
    desk.shows("rKFCC");
    desk.tap(PAUSE);
    desk.shows("кЛАСС");
}

#[test]
fn the_fix_key_takes_the_last_word_only() {
    fixed_by_key("R3 yhfdbncz", "R3 нравится");
}

#[test]
fn a_layout_tyts_was_not_told_of_is_typed_in_untouched() {
    let mut desk = by_key().rules(|r| r.auto_fix = true).desk();
    desk.keys("gh");
    let shown = desk.screen.text.clone();
    desk.screen.layout = None;
    let (verdict, done) = desk.typist.key(0x42, true, false, desk.now, &desk.screen);
    assert_eq!((verdict, done.len()), (Verdict::Pass, 0));
    assert!(desk.typist.fix(desk.now, &desk.screen).is_empty());
    desk.shows(&shown);
}

// ---------------------------------------------------------------- a Mac's layouts

#[test]
fn ghbdtn_typed_in_abc_becomes_russian_on_the_layouts_of_a_mac() {
    let mut keyboards: Vec<Keyboard> = Vec::new();
    let mut keys = Vec::new();
    let list = include_str!("../../tests/mac-layouts.txt");
    for line in list.lines().skip(1).chain(["end\t"]) {
        let parts: Vec<&str> = line.split('\t').collect();
        if let [vk, plain, shifted] = parts[..] {
            let vk = u16::from_str_radix(vk, 16).unwrap();
            keys.push(((vk, false), plain.chars().next().unwrap()));
            keys.push(((vk, true), shifted.chars().next().unwrap()));
        } else {
            if let Some(last) = keyboards.last_mut() {
                last.table = KeyTable::new(std::mem::take(&mut keys));
            }
            let [id, lang] = parts[..] else { panic!() };
            keyboards.push(Keyboard {
                id: id.into(),
                lang: lang.into(),
                table: KeyTable::default(),
            });
        }
    }
    keyboards.pop();
    let mut desk = fixing().desk();
    let languages = ["uk", "ru", "en"].map(String::from).into();
    let rules = Rules {
        auto_fix: true,
        languages,
        ..Rules::default()
    };
    assert_eq!(
        desk.typist
            .configure(keyboards, rules, Known::default())
            .len(),
        0
    );
    assert_eq!(desk.typist.cycle.len(), 3);
    // A Mac's order: ABC, Ukrainian, Russian; the fixture's tables are not used to type it out.
    let mut pressed = Vec::new();
    for c in *b"GHBDTN " {
        for down in [true, false] {
            desk.now += 40;
            pressed.extend(
                desk.typist
                    .key(c.into(), down, false, desk.now, &desk.screen)
                    .1,
            );
        }
    }
    let Some(&Do::AskField(number)) = pressed.first() else {
        panic!()
    };
    let _ = desk.typist.field(number, Field::Plain, desk.now);
    let done = desk.typist.due(desk.now, &desk.screen);
    let typed = done
        .iter()
        .any(|d| matches!(d, Do::Press(keys) if keys.contains(&Press::Text("привет ".into()))));
    assert!(typed);
}

// ---------------------------------------------------------------- the selection's text

#[test]
fn a_selection_goes_into_the_next_layout_from_the_one_it_was_typed_in() {
    let all = [EN, RU, UK];
    let convert = |text: &str, cycle: &[u16], now: Option<u16>| {
        convert_selection(text, &keyboards(), cycle, now)
    };
    let to = |text: &str, layout: u16| Some((text.to_owned(), layout));
    assert_eq!(
        convert("Ghbdtn? vbh!", &[EN, RU], Some(EN)),
        to("Привет, мир!", RU)
    );
    assert_eq!(convert("руддщ", &[EN, RU], Some(EN)), to("hello", EN));
    // Signs: past a layout that reads them alike.
    assert_eq!(convert("????", &all, Some(RU)), to("&&&&", EN));
    assert_eq!(convert("!!!!", &all, Some(RU)), None);
    assert_eq!(convert("ghbdtn", &[EN], Some(EN)), None);
    assert_eq!(convert("", &all, Some(EN)), None);
    assert_eq!(convert("你好", &all, None), None);
}

#[test]
fn after_a_conversion_the_window_goes_into_its_layout_and_the_next_word_is_fixed() {
    let mut desk = by_key().rules(|r| r.auto_fix = true).desk();
    desk.drag();
    desk.tap(PAUSE);
    let done = desk
        .typist
        .converted(Some(RU), true, desk.now, &desk.screen);
    desk.ask(done);
    desk.settle();
    assert_eq!(desk.screen.layout, Some(RU));
    desk.keys_in("руддщ ", RU);
    desk.shows("hello ");
}

// ---------------------------------------------------------------- keys kept while a fix is on its way

/// "ghbdtn", its space and "dbh" typed, nothing carried out yet: a fix waits.
fn waiting() -> Bench {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn dbh");
    desk.shows("ghbdtn");
    desk
}

#[test]
fn a_field_that_never_answers_lets_the_keys_go_in_order() {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn dbh");
    let since = desk.now - 7 * 30;
    while desk.screen.text != "привет вир" {
        desk.tick(100);
        desk.carry_out_all();
        desk.pump();
        assert!(desk.now - since <= 500);
    }
}

#[test]
fn a_fix_never_called_for_lets_the_keys_go_in_order() {
    let mut desk = waiting();
    let since = desk.now - 7 * 30;
    desk.carry_out_all();
    desk.answer(desk.questions[0], Field::Plain);
    // `Later` is lost.
    desk.asked.clear();
    while desk.typist.holding(false) {
        desk.tick(100);
        assert!(desk.now - since <= 500);
    }
    desk.settle();
    desk.shows_in("ghbdtn dbh", EN);
    // It came after all: nothing is typed.
    assert!(desk.typist.due(desk.now, &desk.screen).is_empty());
    desk.gave_back_all();
}

#[test]
fn a_mark_never_heard_lets_the_keys_go_once_and_in_order() {
    let mut desk = fixing().desk().by_hand();
    desk.no_marks = true;
    desk.keys("ghbdtn");
    desk.keys(" ");
    desk.settle();
    desk.shows("привет ");
    // Typed already, the mark lost: these wait in vain.
    desk.keys("dbh");
    desk.shows("привет ");
    let since = desk.now - 6 * 30;
    while desk.typist.holding(false) {
        desk.tick(100);
        assert!(desk.now - since <= 500);
    }
    desk.settle();
    desk.shows_in("привет вир", RU);
    desk.gave_back_all();
    // Typing goes on as ever.
    desk.keys_in("ус ", RU);
    desk.shows("привет вирус ");
    // The marks are taken for lost in the end, and words are fixed again from
    // the next on.
    desk.no_marks = false;
    for _ in 0..60 {
        desk.tick(100);
    }
    desk.keys_in("дом руддщ ", RU);
    desk.settle();
    desk.shows_in("привет вирус дом hello ", EN);
}

/// The thread that types stalls until the keys are let go.
fn stall(desk: &mut Bench) {
    assert!(matches!(desk.asked.back(), Some(Do::Later)));
    while desk.typist.holding(false) {
        desk.tick(100);
    }
}

#[test]
fn a_fix_that_is_late_is_not_typed() {
    let mut desk = waiting();
    desk.carry_out_all();
    desk.answer(desk.questions[0], Field::Plain);
    desk.keys("ec");
    stall(&mut desk);
    desk.settle();
    desk.shows_in("ghbdtn dbhec", EN);
    desk.gave_back_all();
    // The next word is fixed as ever.
    desk.keys(" ");
    desk.settle();
    desk.shows_in("ghbdtn вирус ", RU);
}

#[test]
fn a_fix_by_the_key_that_is_late_is_not_typed() {
    let mut desk = by_key().desk().by_hand();
    desk.keys("ghbdtn");
    desk.settle();
    desk.tap(PAUSE);
    desk.keys(" ");
    stall(&mut desk);
    desk.settle();
    desk.shows_in("ghbdtn ", EN);
    desk.gave_back_all();
    // The key pressed again fixes the word, not one taken for fixed.
    desk.tap(PAUSE);
    desk.settle();
    desk.shows_in("привет ", RU);
}

#[test]
fn a_second_fix_that_is_late_is_not_typed() {
    let mut desk = fixing().desk().by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn ");
    desk.keys_in("руддщ ч", RU);
    desk.carry_out_all();
    desk.answer(desk.questions[0], Field::Plain);
    desk.carry_out_all();
    while !desk.typist.hold.waits() {
        let event = desk.stream.pop_front().unwrap();
        desk.hear(event);
    }
    // Called for before the mark of the first is heard, so it waits for that.
    desk.carry_out_all();
    desk.pump();
    stall(&mut desk);
    desk.settle();
    desk.shows_in("привет руддщ ч", RU);
    desk.gave_back_all();
}

#[test]
fn no_fix_is_decided_while_keys_given_back_are_still_to_be_pressed() {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn dbc");
    // The thread that types stalls, and the person types on, a word to be fixed too.
    while desk.typist.holding(false) {
        desk.tick(100);
    }
    desk.keys("ghbdtn ");
    assert!(!desk.typist.hold.waits());
    desk.settle();
    desk.shows_in("ghbdtnghb dbcdtn ", EN);
    desk.gave_back_all();
    // Every key is there, and nothing was erased. Words are fixed again from the next on.
    desk.keys(" ghbdtn ");
    desk.settle();
    desk.shows_in("ghbdtnghb dbcdtn  привет ", RU);
}

#[test]
fn a_fix_that_is_late_is_not_typed_though_the_tick_is_late_too() {
    let mut desk = waiting();
    desk.carry_out_all();
    desk.answer(desk.questions[0], Field::Plain);
    desk.now += 600;
    desk.settle();
    desk.shows_in("ghbdtn dbh", EN);
    desk.gave_back_all();
}

/// What is left: the typing began in time, and the thread stalled in the middle of it.
#[test]
fn time_out_in_the_middle_of_the_typing_loses_and_doubles_no_key() {
    let mut desk = waiting();
    desk.carry_out_all();
    desk.answer(desk.questions[0], Field::Plain);
    desk.asked.clear();
    let typing = desk.typist.due(desk.now, &desk.screen);
    assert!(typing.iter().any(|d| matches!(d, Do::Press(_))));
    desk.keys("ec");
    desk.shows("ghbdtn");
    while desk.typist.holding(false) {
        desk.tick(100);
    }
    // Let go: what the person types now reaches the program before the fix does.
    desk.keys("x");
    desk.shows("ghbdtnx");
    for what in typing {
        desk.carry_out(what);
    }
    desk.settle();
    // The six keys erased are the last six there, not the word: "g" is left and "x" is gone. Every
    // key kept comes once, in order.
    desk.shows("gпривет вирус");
    desk.gave_back_all();
}

/// "ghbdtn" typed and ended by `end`, "dbh" after it, and the field silent until it is given up on.
fn silent_field(end: u16) -> Bench {
    let mut desk = fixing().desk().by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn");
    desk.tap(end);
    desk.keys("dbh");
    desk.carry_out_all();
    while !desk.asked.iter().any(|d| matches!(d, Do::Later)) {
        desk.tick(100);
    }
    assert!(desk.typist.hold.waits());
    desk
}

#[test]
fn a_field_that_says_late_it_is_a_password_is_not_fixed() {
    for (end, text) in [(0x20, "ghbdtn dbh"), (RETURN, "ghbdtn\ndbh")] {
        let mut desk = silent_field(end);
        desk.answer(desk.questions[0], Field::Password);
        assert!(!desk.typist.hold.waits());
        desk.settle();
        desk.shows_in(text, EN);
        desk.gave_back_all();
        assert_eq!(desk.fixes, 0);
    }
}

#[test]
fn nothing_later_is_fixed_in_a_field_that_said_late_it_is_a_password() {
    let mut desk = silent_field(0x20);
    desk.answer(desk.questions[0], Field::Password);
    desk.questions.clear();
    desk.settle();
    desk.keys(" ghbdtn ");
    desk.settle();
    desk.shows_in("ghbdtn dbh ghbdtn ", EN);
}

#[test]
fn a_password_field_calls_off_a_fix_that_waits_for_the_marks_too() {
    let mut desk = fixing().desk().by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn ");
    let (question, now) = (desk.typist.question.as_ref().unwrap(), desk.now);
    let number = question.number();
    while !desk.asked.iter().any(|d| matches!(d, Do::Later)) {
        desk.tick(100);
    }
    assert!(desk.now > now);
    // As when something pressed before is still on its way to the hook.
    desk.typist.hold.expect_mark();
    desk.carry_out_all();
    desk.keys("x");
    assert!(desk.typist.hold.waits());
    desk.answer(number, Field::Password);
    assert!(!desk.typist.hold.waits() && desk.typist.holding(false));
    desk.stream.push_back(Event::Mark);
    desk.pump();
    desk.settle();
    desk.shows_in("ghbdtn x", EN);
    desk.gave_back_all();
}

#[test]
fn a_key_given_back_late_is_not_left_held() {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn ");
    desk.event(CTRL, true);
    while desk.typist.holding(false) {
        desk.tick(100);
    }
    // Let go before it is pressed again: the program is to hear it go up after it went down.
    desk.event(CTRL, false);
    desk.settle();
    assert!(desk.typist.held.is_empty());
    desk.gave_back_all();
    // As ever from then on.
    desk.event(CTRL, true);
    desk.event(CTRL, false);
    assert!(desk.asked.is_empty() && desk.typist.held.is_empty());
}

#[test]
fn forgetting_gives_the_keys_back_at_every_stage() {
    // Before the field answered, before `due`, and after the presses were given.
    for stage in 0..3 {
        let mut desk = waiting();
        if stage > 0 {
            desk.carry_out_all();
            desk.answer(desk.questions[0], Field::Plain);
        }
        if stage > 1 {
            desk.settle();
            desk.keys_in(" руддщ", RU);
            desk.keys(" x");
            desk.carry_out_all();
            assert!(desk.typist.holding(false));
        }
        let done = desk.typist.forget();
        assert!(!desk.typist.holding(false) && !desk.typist.holding(true));
        desk.ask(done);
        desk.settle();
        desk.shows(if stage < 2 {
            "ghbdtn dbh"
        } else {
            "привет вир hello x"
        });
        desk.gave_back_all();
    }
}

#[test]
fn a_click_while_a_fix_waits_erases_nothing() {
    for answered in [false, true] {
        let mut desk = waiting();
        if answered {
            desk.carry_out_all();
            desk.answer(desk.questions[0], Field::Plain);
        }
        desk.pointer(Pointer::LeftDown, 0);
        desk.settle();
        desk.shows_in("ghbdtn dbh", EN);
        desk.gave_back_all();
    }
}

#[test]
fn another_window_in_front_while_a_fix_waits_erases_nothing() {
    let mut desk = waiting();
    desk.screen.window = 2;
    desk.settle();
    desk.shows_in("ghbdtn dbh", EN);
}

#[test]
fn a_key_of_another_program_calls_a_waiting_fix_off() {
    let mut desk = waiting();
    desk.foreign(0xe8);
    desk.foreign(SHIFT);
    assert!(desk.typist.hold.waits());
    desk.foreign(0x51);
    desk.settle();
    desk.shows_in("ghbdtn dbh", EN);
}

#[test]
fn keys_of_another_program_break_the_word_and_no_more() {
    let mut desk = by_key().rules(|r| r.auto_fix = true).desk();
    desk.keys("ghb");
    desk.foreign(0x51);
    desk.tap(PAUSE);
    desk.keys("dtn ghbdtn ");
    desk.shows("ghbdtn привет ");
}

#[test]
fn a_space_given_back_begins_a_second_fix_and_the_rest_waits_for_it() {
    let mut desk = fixing().desk().by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn ");
    desk.keys_in("руддщ вщп ", RU);
    desk.keys("ok ");
    desk.settle();
    desk.shows("привет hello dog ok ");
}

#[test]
fn a_second_fix_is_not_typed_before_the_keys_given_back_are_heard() {
    let mut desk = fixing().desk().by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn ");
    desk.keys_in("руддщ вщп ", RU);
    // The other thread is always ahead of the hook.
    while !desk.asked.is_empty() || !desk.stream.is_empty() || !desk.questions.is_empty() {
        desk.carry_out_all();
        for number in std::mem::take(&mut desk.questions) {
            desk.answer(number, Field::Plain);
        }
        if let Some(event) = desk.stream.pop_front() {
            desk.hear(event);
        }
    }
    desk.shows("привет hello dog ");
}

#[test]
fn a_letter_given_back_after_the_switch_key_waits_for_the_switch() {
    let mut desk = fixing()
        .keys(&[("LeftControl", Act::Switch)])
        .desk()
        .by_hand();
    desk.pace = 5;
    desk.keys("ghbdtn ");
    desk.tap(CTRL);
    desk.keys("g");
    desk.settle();
    desk.shows_in("привет g", EN);
}

#[test]
fn a_shortcut_pressed_while_a_fix_waits_comes_after_it() {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn ");
    desk.event(CTRL, true);
    desk.shows("ghbdtn");
    desk.settle();
    desk.shows("привет ");
    assert_eq!(desk.typist.held, [CTRL]);
}

#[test]
fn an_answer_about_the_field_before_does_not_count_for_the_next() {
    let mut desk = fixing().desk().by_hand();
    desk.keys("ghbdtn ");
    desk.carry_out_all();
    let first = desk.questions.remove(0);
    desk.click();
    desk.settle();
    desk.screen.text.clear();
    desk.password = true;
    desk.keys("ghbdtn ");
    desk.answer(first, Field::Plain);
    desk.settle();
    desk.shows("ghbdtn ");
}

#[test]
fn other_layouts_while_a_fix_waits_give_the_keys_back() {
    let mut desk = waiting();
    let same = desk
        .typist
        .configure(keyboards(), fixing().rules, Known::default());
    assert!(same.is_empty() && desk.typist.holding(false));
    let done = desk
        .typist
        .configure(keyboards()[..2].to_vec(), fixing().rules, Known::default());
    assert!(!desk.typist.holding(false));
    desk.ask(done);
    desk.settle();
    desk.shows("ghbdtn dbh");
}

// ---------------------------------------------------------------- typing at random

/// Numbers from a seed, the same each time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// About `count` keys: words of three languages in a layout picked at random, with capitals,
/// signs, Backspaces, the fix key and the switch key among them. Down and up, in order.
fn script(dice: &mut Dice, count: usize) -> Vec<(u16, bool)> {
    let words: Vec<Vec<String>> = [EN, RU, UK]
        .map(|l| {
            word_list(lang(l))
                .lines()
                .take(3000)
                .filter(|w| w.chars().all(|c| table(l).key_of(c).is_some()))
                .map(str::to_owned)
                .collect()
        })
        .into();
    let mut out = Vec::new();
    let tap = |vk: u16, out: &mut Vec<(u16, bool)>| out.extend([(vk, true), (vk, false)]);
    while out.len() < 2 * count {
        let language = dice.roll(3) as usize;
        let word = &words[language][dice.roll(2900) as usize];
        for (i, s) in strokes(word, language as u16).into_iter().enumerate() {
            let shift = i == 0 && dice.roll(6) == 0;
            if shift {
                out.push((SHIFT, true));
            }
            tap(s.vk, &mut out);
            if shift {
                out.push((SHIFT, false));
            }
            if dice.roll(40) == 0 {
                tap(BACK, &mut out);
            }
        }
        match dice.roll(24) {
            0 => tap(PAUSE, &mut out),
            1 | 2 => tap(CTRL, &mut out),
            3 => tap(RETURN, &mut out),
            4 => tap(0xbd, &mut out),
            _ => {}
        }
        tap(0x20, &mut out);
    }
    out
}

fn random_desk(auto_fix: bool, learn: bool) -> Bench {
    let keys = [("Pause", Act::Fix), ("LeftControl", Act::Switch)];
    let all = setup().rules(|r| (r.auto_fix, r.learn) = (auto_fix, learn));
    all.keys(if auto_fix { &keys } else { &[] })
        .cycle(&[EN, RU, UK])
        .languages(&[RU, EN])
        .desk()
}

/// How late the threads are, in milliseconds at most.
struct Lag {
    hook: u64,
    thread: u64,
    field: u64,
    /// One in so many marks and calls of `due` is lost; 0: none.
    lost: u64,
    /// One in so many times the thread stalls for 0.4 to 1 s; 0: never.
    stall: u64,
    /// The tick stalls with it.
    tick: bool,
}

/// Types the script with every thread on its own time.
fn race(desk: &mut Bench, script: &[(u16, bool)], dice: &mut Dice, lag: &Lag) {
    desk.auto = false;
    let start = desk.now;
    let mut at = start;
    let mut person: VecDeque<(u64, u16, bool)> = script
        .iter()
        .map(|&(vk, down)| {
            at += if down {
                15 + dice.roll(60)
            } else {
                5 + dice.roll(20)
            };
            (at, vk, down)
        })
        .collect();
    let (mut hook, mut thread, mut tick) = (start, start, start);
    let mut answers: VecDeque<(u64, u32)> = VecDeque::new();
    let end = at + if lag.stall > 0 { 20_000 } else { 3000 };
    while desk.now < end {
        desk.now += 1;
        let now = desk.now;
        while let Some((_, vk, down)) = person.pop_front_if(|p| p.0 <= now) {
            desk.stream.push_back(Event::Person(vk, down));
        }
        while hook <= now
            && let Some(event) = desk.stream.pop_front()
        {
            desk.hear(event);
            hook = now + dice.roll(lag.hook + 1);
        }
        while thread <= now
            && let Some(what) = desk.asked.pop_front()
        {
            let mut lost = || lag.lost > 0 && dice.roll(lag.lost) == 0;
            desk.no_marks = lost();
            if !matches!(what, Do::Later) || !lost() {
                desk.carry_out(what);
            }
            thread = now + dice.roll(lag.thread + 1);
            if lag.stall > 0 && dice.roll(lag.stall) == 0 {
                thread = now + 400 + dice.roll(600);
            }
        }
        for number in desk.questions.drain(..) {
            answers.push_back((now + dice.roll(lag.field + 1), number));
        }
        if let Some((_, number)) = answers.pop_front_if(|a| a.0 <= now) {
            desk.answer(number, Field::Plain);
        }
        if now >= tick + 100 && !(lag.tick && thread > now + lag.thread) {
            tick = now;
            desk.tick(0);
        }
    }
    assert!(desk.stream.is_empty() && desk.asked.is_empty());
    assert!(!desk.typist.holding(false));
    assert_eq!(desk.typist.held, Vec::<u16>::new());
    desk.gave_back_all();
}

/// The last one: a key pressed again goes up before it is pressed once more.
const SEEDS: [u64; 5] = [1, 2, 3, 4, 64];

#[test]
fn typed_at_random_without_fixing_the_text_is_what_was_typed() {
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let script = script(&mut dice, 2500);
        let mut plain = random_desk(false, false);
        for &(vk, down) in &script {
            plain.screen.hear(vk, down);
        }
        let mut desk = random_desk(false, false);
        race(
            &mut desk,
            &script,
            &mut dice,
            &Lag {
                hook: 2,
                thread: 8,
                field: 100,
                lost: 0,
                stall: 0,
                tick: false,
            },
        );
        assert_eq!(desk.screen.text, plain.screen.text);
        assert!(desk.kept.is_empty());
    }
}

#[test]
fn typed_at_random_the_fixes_are_the_same_however_late_the_threads_are() {
    let mut kept = 0;
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let script = script(&mut dice, 2500);
        let mut slow = random_desk(true, false);
        for &(vk, down) in &script {
            slow.event(vk, down);
        }
        let mut desk = random_desk(true, false);
        // By turns the other thread is behind the hook, and the hook behind it.
        let (hook, thread) = if seed % 2 == 0 { (3, 20) } else { (12, 1) };
        race(
            &mut desk,
            &script,
            &mut dice,
            &Lag {
                hook,
                thread,
                field: 150,
                lost: 0,
                stall: 0,
                tick: false,
            },
        );
        kept += desk.kept.len();
        let differ = desk.screen.text.split(' ').zip(slow.screen.text.split(' '));
        let first = differ.enumerate().find(|(_, (a, b))| a != b);
        assert_eq!(first, None);
        assert_eq!(desk.screen.text, slow.screen.text);
        assert_eq!(desk.screen.layout, slow.screen.layout);
    }
    assert!(kept > 100);
}

#[test]
fn typed_at_random_with_threads_that_stall_and_lose_things_every_key_comes_once() {
    let mut kept = 0;
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let script = script(&mut dice, 2500);
        let mut desk = random_desk(true, true);
        // `race` checks that each key kept was pressed again once, and that none is still kept.
        race(
            &mut desk,
            &script,
            &mut dice,
            &Lag {
                hook: 5,
                thread: 60,
                field: 600,
                lost: 9,
                stall: 0,
                tick: false,
            },
        );
        kept += desk.kept.len();
    }
    assert!(kept > 100);
}

#[test]
fn typed_at_random_with_a_thread_that_stalls_a_fix_is_whole_or_not_typed() {
    let (mut kept, mut fixes) = (0, 0);
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let script = script(&mut dice, 2500);
        let mut desk = random_desk(true, false);
        // `Event::Fix` checks that each fix erases its own word.
        race(
            &mut desk,
            &script,
            &mut dice,
            &Lag {
                hook: 5,
                thread: 20,
                field: 150,
                lost: 0,
                stall: 6,
                tick: seed % 2 == 0,
            },
        );
        kept += desk.kept.len();
        fixes += desk.fixes;
    }
    assert!(kept > 100 && fixes > 100);
}
