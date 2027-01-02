//! What Tyts does with each key and click while a person types.
//!
//! It keeps the keys typed since the last click (never what they spell in a log or a file), and:
//! - a word typed in the wrong layout is erased and typed again in the right one when it ends,
//!   with the short words just before it that were meant there too; a stray capital is set right;
//! - the fix key takes such a fix back, or types the words at the end of what was typed again in
//!   another layout, or asks for the selection to be converted;
//! - the switch key moves the window in front to another layout;
//! - it learns from the person: a word fixed by hand, a word of theirs typed right again and again.
//!
//! Nothing here waits or touches the system: what is to be done is given back as [`Do`], carried
//! out in order by another thread, and what is seen of the system comes through [`Desk`]. While a
//! fix is on its way the person's keys are kept and pressed again after it (`hold`), or they would
//! land among the letters being erased.
//!
//! Every `at_ms` is of one clock, the hook's.

mod auto;
mod fixkey;
mod hold;
mod learn;
mod run;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tyts_core::Verdict;

use crate::table::is_letter;
use crate::{KeyTable, Lexicon, Reading, Stroke, learnable};
use crate::{convert_text, next_layout, type_in};
use auto::AutoFixed;
pub use fixkey::convert_selection;
use fixkey::{Converting, Cycling};
pub use hold::HOLD_MS;
use hold::Hold;
use learn::{Erased, Lesson, Question};
use run::{Run, Typed};

/// What is seen of the system without waiting.
pub trait Desk {
    fn front(&self) -> Front;
    /// The layout of the window in front, by its number among the keyboards; `None`: one Tyts was
    /// not told of.
    fn layout(&self) -> Option<u16>;
    fn caps(&self) -> bool;
    /// Whether a program fills the screen: a game, a presentation.
    fn full_screen(&self) -> bool;
}

/// The window in front.
#[derive(Clone, PartialEq, Eq)]
pub struct Front {
    pub window: u64,
    /// The program's name, in lower case.
    pub program: String,
}

/// A layout the system has.
#[derive(Clone)]
pub struct Keyboard {
    pub id: String,
    pub lang: String,
    pub table: KeyTable,
}

/// What the person set.
#[derive(Clone, Default)]
pub struct Rules {
    /// Words are fixed as one types.
    pub auto_fix: bool,
    /// So are two capitals at a word's start.
    pub two_caps: bool,
    /// And a word typed with Caps Lock left on.
    pub caps_lock: bool,
    /// Words in capitals are left as typed.
    pub keep_caps: bool,
    /// A word is fixed after a second without a key too, not only when it ends.
    pub on_pause: bool,
    pub learn: bool,
    /// Nothing is done while a program fills the screen.
    pub quiet_full_screen: bool,
    /// Programs, in lower case, where only the fix key works.
    pub left_out: Vec<String>,
    /// Words left as typed.
    pub keep: Vec<String>,
    /// The layouts the keys go through, by id, in order. None of them there: the layouts of the
    /// person's languages, when two or more are; else all.
    pub cycle: Vec<String>,
    /// The person's languages, their own first.
    pub languages: Vec<String>,
}

/// A word of the person's: as typed, in lower case, and the language it goes into or belongs to.
/// No `Debug` here and below: these are the person's words.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Learned {
    pub word: String,
    pub lang: String,
}

/// What was learned before.
#[derive(Clone, Default)]
pub struct Known {
    /// Words fixed whatever they are.
    pub always: Vec<Learned>,
    /// The person's own words.
    pub words: Vec<Learned>,
    /// How many times a word was typed right so far, by its fingerprint.
    pub tally: HashMap<String, u32>,
    pub salt: String,
}

/// Something to press, marked as Tyts's.
#[derive(Clone, PartialEq, Eq)]
pub enum Press {
    /// A key, down and up, with no modifier.
    Key(u16),
    Text(String),
    /// A key of the person's that was kept; the hook hears it again, as a replayed one.
    Again {
        vk: u16,
        down: bool,
    },
    /// Caps Lock turned over.
    CapsLock,
}

/// Something to do, in the order given.
#[derive(Clone, PartialEq, Eq)]
pub enum Do {
    Switch {
        window: u64,
        to: u16,
    },
    /// Pressed as one piece, a mark after it; when the hook hears the mark, `pressed` is called.
    /// An empty one is the mark alone.
    Press(Vec<Press>),
    /// Is the field with the keyboard a password? The answer goes to `field`, with this number.
    AskField(u32),
    /// Call `due` once the hook has answered.
    Later,
    /// Convert the selection (`convert_selection`), select it again, and tell `converted`.
    ConvertSelection {
        cycle: Vec<u16>,
        now: Option<u16>,
    },
    Tell(Told),
}

/// Something to remember, or for the log (counts only there).
#[derive(Clone, PartialEq, Eq)]
pub enum Told {
    /// A fix was taken back: the word is kept as typed from now on.
    Kept(String),
    FixedByHand(Learned),
    /// A word of the person's was typed right once more; the word itself when that was enough.
    Tally {
        hash: String,
        count: u32,
        word: Option<Learned>,
    },
    /// A learned fix that would spoil a word is forgotten.
    Unlearn(String),
    /// A fix by hand was not learned: it made no word of a word, or the field may be a password.
    NotLearned,
    /// The window kept its layout when asked for another.
    SwitchIgnored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Password,
    Plain,
    /// It would not say, or not in time.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    LeftDown,
    LeftUp,
    /// Another button went down.
    Other,
}

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0d;
const VK_CAPS: u16 = 0x14;
const VK_DELETE: u16 = 0x2e;
const VK_A: u16 = 0x41;

/// Caps Lock is looked at again when last seen longer ago: the system may turn it off by itself.
const CAPS_FRESH_MS: u64 = 1000;
/// A window may go on naming its old layout for a while: the new one is trusted this long.
const SWITCH_TRUST_MS: u64 = 3000;
/// A word stopped at this long is fixed, when that is on.
const PAUSE_MS: u64 = 1000;
const DOUBLE_CLICK_MS: u64 = 500;
/// A click moved further than this is a drag.
const CLICK_PX: u32 = 4;

/// Keys that move the text cursor, PageUp to Down, and Delete.
fn moves(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | VK_DELETE)
}

/// Keys that type nothing, which programs press so that Alt or Win opens no menu.
fn types_nothing(vk: u16) -> bool {
    matches!(vk, 0x07 | 0xe8 | 0xff)
}

fn is_shift(vk: u16) -> bool {
    matches!(vk, 0xa0 | 0xa1)
}

fn is_ctrl(vk: u16) -> bool {
    matches!(vk, 0xa2 | 0xa3)
}

/// Alt and Win.
fn is_menu(vk: u16) -> bool {
    matches!(vk, 0xa4 | 0xa5 | 0x5b | 0x5c)
}

fn is_modifier(vk: u16) -> bool {
    is_shift(vk) || is_ctrl(vk) || is_menu(vk)
}

/// What was done last: the fix key goes by it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Last {
    Typed,
    Selected,
    #[default]
    Other,
}

/// A layout asked of a window, trusted until the window names it too, or until then.
struct Expected {
    window: u64,
    layout: u16,
    until: u64,
}

struct Click {
    x: i32,
    y: i32,
    at: u64,
    double: bool,
}

#[derive(Default)]
pub struct Typist {
    keyboards: Vec<Keyboard>,
    lexicons: HashMap<String, Lexicon>,
    rules: Rules,
    /// The layouts the keys go through.
    cycle: Vec<u16>,
    keep: HashSet<String>,
    always: HashMap<String, String>,
    own: Vec<Learned>,
    tally: HashMap<String, u32>,
    salt: String,

    /// What is to be done, gathered during one call.
    out: Vec<Do>,
    hold: Hold,
    run: Run,
    /// Keys held, the modifiers among them.
    held: Vec<u16>,
    last: Last,
    /// The person just switched the layout: the next word is as they meant it.
    trust_next: bool,
    /// The layout the last key was typed in, in which window.
    last_layout: Option<(u64, Option<u16>)>,
    /// The layout Tyts switched to by itself, until the next key: it is no switch of the person's.
    own_switch: Option<u16>,
    expected: Option<Expected>,
    /// The person's last switch: in which window, and the layout before it.
    switched: Option<(u64, u16)>,
    /// Caps Lock as last seen, or turned since, and when; `None`: to be looked at again.
    caps: bool,
    caps_at: Option<u64>,
    click: Option<Click>,
    /// When a key was last typed, and whether the word stopped at there is still to be looked at.
    typed_at: u64,
    pause_due: bool,

    auto_fixed: Option<AutoFixed>,
    cycling: Option<Cycling>,
    converting: Option<Converting>,

    /// What the field said; `None`: not asked in this run, or no answer yet.
    secret: Option<Field>,
    question: Option<Question>,
    lessons: Vec<Lesson>,
    erased: Option<Erased>,
    /// Backspaces go on.
    erasing: bool,
    candidate: Option<Learned>,
}

impl Typist {
    fn take(&mut self) -> Vec<Do> {
        std::mem::take(&mut self.out)
    }

    // ------------------------------------------------------------ settings

    /// The layouts, what the person set and what was learned before. When the layouts are others
    /// than before, what was typed is forgotten and a fix on its way is called off, as by `forget`.
    pub fn configure(&mut self, keyboards: Vec<Keyboard>, rules: Rules, known: Known) -> Vec<Do> {
        let same = keyboards
            .iter()
            .map(|k| &k.id)
            .eq(self.keyboards.iter().map(|k| &k.id));
        if !same {
            self.forget_typed();
        }
        self.keyboards = keyboards;
        self.keep = rules.keep.iter().map(|w| w.to_lowercase()).collect();
        self.always = known.always.into_iter().map(|l| (l.word, l.lang)).collect();
        self.own = known.words;
        self.tally = known.tally;
        self.salt = known.salt;
        self.rules = rules;
        self.cycle = self.cycle_of_rules();
        self.apply_learned();
        self.take()
    }

    /// The word lists, by language, in place of those before. None while nothing is to be fixed.
    pub fn set_lexicons(&mut self, lexicons: Vec<(String, Lexicon)>) -> Vec<Do> {
        self.lexicons = lexicons.into_iter().collect();
        self.apply_learned();
        self.take()
    }

    fn cycle_of_rules(&self) -> Vec<u16> {
        let all = || (0u16..).zip(&self.keyboards);
        let chosen: Vec<u16> = self
            .rules
            .cycle
            .iter()
            .filter_map(|id| all().find(|(_, k)| k.id == *id).map(|(l, _)| l))
            .collect();
        if !chosen.is_empty() {
            return chosen;
        }
        let spoken = |k: &Keyboard| self.rules.languages.contains(&k.lang);
        let theirs: Vec<u16> = all().filter(|(_, k)| spoken(k)).map(|(l, _)| l).collect();
        if theirs.len() >= 2 {
            theirs
        } else {
            all().map(|(l, _)| l).collect()
        }
    }

    /// The person's own words go into the lists. A learned fix that would spoil a word (learned
    /// before `learnable` held such back) is forgotten.
    fn apply_learned(&mut self) {
        for (lang, lexicon) in &mut self.lexicons {
            let own = self.own.iter().filter(|l| l.lang == *lang);
            lexicon.set_own(&own.map(|l| l.word.clone()).collect::<Vec<_>>());
        }
        let mut spoiling: Vec<String> = self
            .always
            .iter()
            .filter(|(word, lang)| self.spoils(word, lang))
            .map(|(word, _)| word.clone())
            .collect();
        spoiling.sort_unstable();
        for word in spoiling {
            self.always.remove(&word);
            self.out.push(Do::Tell(Told::Unlearn(word)));
        }
    }

    fn spoils(&self, word: &str, lang: &str) -> bool {
        let keyboard = |l: u16| self.keyboards.get(usize::from(l)).map(|k| (l, k));
        let layouts: Vec<(u16, &Keyboard)> =
            self.cycle.iter().filter_map(|&l| keyboard(l)).collect();
        let types = |k: &Keyboard| {
            word.chars()
                .all(|c| !is_letter(c) || k.table.key_of(c).is_some())
        };
        let typing: Vec<_> = layouts
            .iter()
            .filter(|(_, k)| k.lang != lang && types(k))
            .collect();
        let knows = |k: &Keyboard| {
            self.lexicons
                .get(&k.lang)
                .is_some_and(|l| l.rank(word).is_some())
        };
        let from = typing.iter().find(|(_, k)| knows(k)).or(typing.first());
        let to = layouts.iter().find(|(_, k)| k.lang == lang);
        let (Some((from, typed)), Some((to, there))) = (from, to) else {
            return false;
        };
        let reading = |layout: u16, lang: &str, text: String| Reading {
            layout,
            lang: lang.to_owned(),
            text,
        };
        let there = reading(*to, lang, convert_text(word, &typed.table, &there.table));
        !learnable(
            &reading(*from, &typed.lang, word.to_owned()),
            &there,
            &self.lexicons,
        )
    }

    // ------------------------------------------------------------ keys

    /// A key of the person's went down or up. `replayed`: it was kept, and is pressed again now.
    /// A key Tyts itself pressed never comes here, one of another program goes to `foreign_key`.
    pub fn key(
        &mut self,
        vk: u16,
        down: bool,
        replayed: bool,
        at_ms: u64,
        desk: &impl Desk,
    ) -> (Verdict, Vec<Do>) {
        let kept = self.hold.keeps(replayed);
        if down && !replayed && !kept && self.hold.behind() {
            self.lose_track();
        }
        let taken = if kept {
            self.hold.keep(vk, down, replayed);
            true
        } else {
            (!down && self.goes_up_late(vk, replayed, at_ms)) || self.hear(vk, down, at_ms, desk)
        };
        if replayed {
            self.heard_again(vk, down, taken);
        }
        if kept {
            self.give_up_waiting(at_ms);
        }
        let verdict = if taken { Verdict::Take } else { Verdict::Pass };
        (verdict, self.take())
    }

    /// True: the key is not to reach the program.
    fn hear(&mut self, vk: u16, down: bool, at: u64, desk: &impl Desk) -> bool {
        let repeat = self.held.contains(&vk);
        if !down {
            self.held.retain(|&k| k != vk);
            return false;
        }
        if types_nothing(vk) {
            return false;
        }
        if !repeat {
            self.held.push(vk);
        }
        if is_modifier(vk) {
            return false;
        }
        self.switched = None;
        if self.quiet(desk) {
            self.start_over(Last::Other);
            return false;
        }
        if vk == VK_CAPS {
            // The system turns it as the key goes down; looked at now, it would not be yet.
            if !repeat {
                self.caps = !self.caps;
                self.caps_at = Some(at);
            }
            return false;
        }
        self.typing(vk, at, desk)
    }

    fn holds(&self, is: fn(u16) -> bool) -> bool {
        self.held.iter().any(|&vk| is(vk))
    }

    /// A key that is no modifier: typing, a move, a shortcut. True: it is not to reach the program.
    fn typing(&mut self, vk: u16, at: u64, desk: &impl Desk) -> bool {
        let shift = self.holds(is_shift);
        let ctrl = self.holds(is_ctrl);
        if ctrl || self.holds(is_menu) {
            // Ctrl+A selects, and Ctrl+Shift with a move (a word, to the line's end).
            let alone = ctrl && !self.holds(is_menu);
            let selects = if shift {
                moves(vk) && vk != VK_DELETE
            } else {
                vk == VK_A
            };
            self.start_over(if alone && selects {
                Last::Selected
            } else {
                Last::Other
            });
            return false;
        }
        if moves(vk) {
            let selects = shift && vk != VK_DELETE;
            self.start_over(if selects { Last::Selected } else { Last::Other });
            return false;
        }
        if vk == VK_BACK {
            self.backspace(at);
            return false;
        }
        let front = desk.front();
        if front.window != self.run.window {
            self.start_over(Last::Other);
            self.run.window = front.window;
            self.erased = None;
        }
        if self
            .caps_at
            .is_none_or(|seen| at.saturating_sub(seen) > CAPS_FRESH_MS)
        {
            self.caps = desk.caps();
            self.caps_at = Some(at);
        }
        let layout = self.layout_now(&front, at, desk);
        self.notice_switch(front.window, layout);
        let Some(stroke) = layout.map(|layout| Stroke {
            vk,
            shift,
            caps: self.caps,
            layout,
        }) else {
            self.start_over(Last::Other);
            return false;
        };
        if vk == VK_RETURN || vk == VK_TAB {
            let fixed = self.word_ends((stroke, None), &front, at, desk);
            self.start_over(Last::Other);
            return fixed;
        }
        let Some(c) = self.typed_by(&stroke, stroke.layout) else {
            self.start_over(Last::Other);
            return false;
        };
        let end = self.ends_word(&stroke, c);
        if self.hold.mixed {
            self.hold.mixed = !end || self.hold.behind();
            self.start_over(Last::Other);
            return false;
        }
        if end && self.word_ends((stroke, Some(c)), &front, at, desk) {
            return true;
        }
        self.erasing = false;
        if !end {
            self.confirm_candidate();
        }
        self.settle_cycling();
        self.auto_fixed = None;
        self.run.push(Typed { stroke, end });
        self.last = Last::Typed;
        self.typed_at = at;
        self.pause_due = !end;
        false
    }

    /// Backspace erases, a fixed word's letters too: its ending may be what is wrong. The fix key
    /// is what takes a fix back.
    fn backspace(&mut self, at: u64) {
        self.candidate = None;
        self.cycling = None;
        self.auto_fixed = None;
        self.pause_due = false;
        if let Some(gone) = self.run.keys.pop() {
            self.erased_key(gone, at);
        }
        self.run.boundary = self.run.boundary.min(self.run.len());
    }

    /// A word ends with this key: it is learned from, and fixed when typed in the wrong layout or
    /// with a stray capital. True when it is fixed.
    fn word_ends(
        &mut self,
        ending: auto::Ending,
        front: &Front,
        at: u64,
        desk: &impl Desk,
    ) -> bool {
        self.erasing = false;
        self.settle_switch(front, desk);
        let start = self.run.word_start();
        if start == self.run.len() {
            return false;
        }
        let as_meant = std::mem::take(&mut self.trust_next);
        self.learn_retyped(start, front, at, desk);
        if self.rules.auto_fix
            && !as_meant
            && !self.left_out(front)
            && self.auto_fix(start, Some(ending), front, at, desk)
        {
            return true;
        }
        self.note_candidate(start, front, at, desk);
        false
    }

    /// A key another program pressed: a macro tool, another switcher. A modifier counts as held;
    /// anything typed means the keys kept no longer match the text, so a fix waiting is called off.
    pub fn foreign_key(&mut self, vk: u16, down: bool, at_ms: u64) -> Vec<Do> {
        if types_nothing(vk) {
            return Vec::new();
        }
        if !down {
            self.held.retain(|&k| k != vk);
        } else if is_modifier(vk) {
            if !self.held.contains(&vk) {
                self.held.push(vk);
            }
        } else {
            self.call_off(at_ms);
            self.start_over(Last::Other);
        }
        self.take()
    }

    /// A mouse button. The next letters go somewhere else, so a fix waiting is called off.
    pub fn pointer(&mut self, p: Pointer, x: i32, y: i32, at_ms: u64) -> Vec<Do> {
        let near = |c: &Click| x.abs_diff(c.x) <= CLICK_PX && y.abs_diff(c.y) <= CLICK_PX;
        match p {
            Pointer::LeftDown => {
                let double = self
                    .click
                    .as_ref()
                    .is_some_and(|c| near(c) && at_ms.saturating_sub(c.at) <= DOUBLE_CLICK_MS);
                self.call_off(at_ms);
                self.start_over(if double { Last::Selected } else { Last::Other });
                self.click = Some(Click {
                    x,
                    y,
                    at: at_ms,
                    double,
                });
            }
            // A drag, a double or triple click, and a click with Shift select.
            Pointer::LeftUp => {
                let shift = self.holds(is_shift);
                if self
                    .click
                    .as_ref()
                    .is_some_and(|c| c.double || !near(c) || shift)
                {
                    self.last = Last::Selected;
                }
            }
            Pointer::Other => {
                self.call_off(at_ms);
                self.start_over(Last::Other);
            }
        }
        self.switched = None;
        self.take()
    }

    /// A new run: what is typed next has nothing to do with the keys before.
    fn start_over(&mut self, last: Last) {
        // The word before goes on as it was: one of the person's typed right.
        self.confirm_candidate();
        self.settle_cycling();
        self.run.clear();
        self.caps_at = None;
        self.auto_fixed = None;
        self.secret = None;
        self.pause_due = false;
        self.last = last;
    }

    /// The hook began anew, or Tyts is paused: what is kept is given back, and all that was typed
    /// or held is forgotten.
    pub fn forget(&mut self) -> Vec<Do> {
        self.forget_typed();
        self.held.clear();
        self.take()
    }

    fn forget_typed(&mut self) {
        self.let_go();
        self.candidate = None;
        self.cycling = None;
        self.converting = None;
        self.erased = None;
        self.lessons.clear();
        self.click = None;
        self.switched = None;
        self.expected = None;
        self.own_switch = None;
        self.last_layout = None;
        self.trust_next = false;
        self.start_over(Last::Other);
    }

    // ------------------------------------------------------------ reading the keys

    fn table(&self, layout: u16) -> Option<&KeyTable> {
        self.keyboards.get(usize::from(layout)).map(|k| &k.table)
    }

    fn typed_by(&self, s: &Stroke, layout: u16) -> Option<char> {
        self.table(layout)?.char_of(s.vk, s.shift, s.caps)
    }

    /// How the keys read in a layout.
    fn reading(&self, strokes: &[Stroke], layout: u16) -> Reading {
        let keyboard = self.keyboards.get(usize::from(layout));
        let (lang, text) = keyboard.map_or_else(Default::default, |k| {
            (
                k.lang.clone(),
                type_in(strokes, &k.table, |l| self.table(l)),
            )
        });
        Reading { layout, lang, text }
    }

    /// How they read in each layout of the cycle but `own`.
    fn other_readings(&self, strokes: &[Stroke], own: u16) -> Vec<Reading> {
        let others = self.cycle.iter().filter(|&&l| l != own);
        others.map(|&l| self.reading(strokes, l)).collect()
    }

    /// A space, or a sign that is no letter in any layout of the cycle: "!", "-", "/" (which is "." in
    /// Russian), but not ".", which is "ю".
    fn ends_word(&self, stroke: &Stroke, c: char) -> bool {
        let in_word =
            |c: char| is_letter(c) || c.is_numeric() || matches!(c, '\'' | '’' | 'ʼ' | '`');
        c.is_whitespace()
            || !self
                .cycle
                .iter()
                .any(|&l| self.typed_by(stroke, l).is_some_and(in_word))
    }

    fn is_letter_key(&self, s: &Stroke) -> bool {
        let mut layouts = std::iter::once(&s.layout).chain(&self.cycle);
        layouts.any(|&l| self.typed_by(s, l).is_some_and(is_letter))
    }

    // ------------------------------------------------------------ the layout in front

    fn left_out(&self, front: &Front) -> bool {
        self.rules.left_out.contains(&front.program)
    }

    fn quiet(&self, desk: &impl Desk) -> bool {
        self.rules.quiet_full_screen && desk.full_screen()
    }

    /// The person's switch key (`to`: a layout's own key; `None`: the next round the cycle).
    pub fn switch(&mut self, to: Option<u16>, at_ms: u64, desk: &impl Desk) -> Vec<Do> {
        let front = desk.front();
        if self.quiet(desk) || self.left_out(&front) || self.hold.waits() {
            return Vec::new();
        }
        let now = self.layout_now(&front, at_ms, desk);
        let to = to.or_else(|| next_layout(&self.cycle, now));
        if let Some(to) = to.filter(|&to| Some(to) != now && self.table(to).is_some()) {
            self.switched = now.map(|before| (front.window, before));
            self.switch_window(front.window, to, at_ms);
            if front.window == self.run.window {
                self.mark_switch();
            }
        }
        self.take()
    }

    /// The switch key was the first tap of a double with a meaning of its own: the switch is taken
    /// back.
    pub fn unswitch(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do> {
        if let Some((window, before)) = self.switched.take()
            && desk.front().window == window
        {
            self.switch_window(window, before, at_ms);
            self.trust_next = false;
        }
        self.take()
    }

    fn expect(&mut self, window: u64, layout: u16, at: u64) {
        self.expected = Some(Expected {
            window,
            layout,
            until: at + SWITCH_TRUST_MS,
        });
    }

    /// The layout the window in front types in: the one Tyts just asked it for, until the system
    /// agrees; else the system's answer.
    fn layout_now(&mut self, front: &Front, at: u64, desk: &impl Desk) -> Option<u16> {
        let named = desk.layout();
        let Some(e) = self
            .expected
            .take_if(|e| e.window != front.window || Some(e.layout) == named || at >= e.until)
        else {
            return self.expected.as_ref().map_or(named, |e| Some(e.layout));
        };
        if e.window == front.window && Some(e.layout) != named {
            self.switch_failed(e.layout, named);
        }
        named
    }

    /// A switch the window in front has not made by a word's end: the keys since were typed in the
    /// layout the system names, and the next word is nobody's switch to trust.
    fn settle_switch(&mut self, front: &Front, desk: &impl Desk) {
        if let Some(e) = self.expected.take_if(|e| e.window == front.window) {
            let named = desk.layout();
            if named != Some(e.layout) {
                self.switch_failed(e.layout, named);
            }
        }
    }

    fn switch_failed(&mut self, wanted: u16, named: Option<u16>) {
        self.trust_next = false;
        self.out.push(Do::Tell(Told::SwitchIgnored));
        if let Some(named) = named {
            for key in &mut self.run.keys[self.run.boundary..] {
                if key.stroke.layout == wanted {
                    key.stroke.layout = named;
                }
            }
        }
    }

    /// A key typed in another layout than the last one in this window, and not one Tyts switched
    /// to by itself: the person switched. The words before are as they meant them, and so is the
    /// next one.
    fn notice_switch(&mut self, window: u64, layout: Option<u16>) {
        let own = std::mem::take(&mut self.own_switch);
        let last = self.last_layout.replace((window, layout));
        if last.is_some_and(|(w, l)| w == window && l != layout) && own != layout {
            self.mark_switch();
        }
    }

    fn mark_switch(&mut self) {
        self.run.boundary = self.run.len();
        self.trust_next = true;
    }

    // ------------------------------------------------------------ the clock

    /// The clock, every 100 ms: a field that never answered, keys kept too long, a word left
    /// standing a second.
    pub fn tick(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do> {
        self.count_overdue();
        // A fix that waited for the field is given time to be typed.
        if !self.field_timed_out(at_ms) {
            self.give_up_waiting(at_ms);
        }
        let paused = at_ms.saturating_sub(self.typed_at) >= PAUSE_MS;
        if self.pause_due && paused && !self.hold.keeps(false) {
            self.pause_due = false;
            self.fix_on_pause(at_ms, desk);
        }
        self.take()
    }

    /// A word stopped at is fixed as at its end, but nothing is pressed after it.
    fn fix_on_pause(&mut self, at: u64, desk: &impl Desk) {
        let front = desk.front();
        if !self.rules.auto_fix
            || !self.rules.on_pause
            || self.trust_next
            || front.window != self.run.window
            || self.left_out(&front)
            || self.quiet(desk)
        {
            return;
        }
        let last = self.run.words().pop();
        if let Some(word) = last.filter(|w| w.end == self.run.len()) {
            self.auto_fix(word.start, None, &front, at, desk);
        }
    }
}
