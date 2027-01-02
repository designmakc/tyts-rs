//! A fix on its way, and the person's keys kept until it is typed.
//!
//! The hook answers a key at once, and another thread presses what was decided; between the two the
//! person types on. So from the decision until the hook hears the mark at the end of what was
//! pressed, the person's keys are kept, and then pressed again. A key pressed again may itself end
//! a word and begin a second fix: those that come after it wait once more, before any newer one.
//! Nothing is kept longer than `HOLD_MS` and a tick: an answer, a call or a mark may never come.

use std::collections::VecDeque;

use super::run::Typed;
use super::{Desk, Do, Field, Last, Press, Typist, VK_BACK};

/// With a tick each 100 ms, half a second at most. What is pressed later may come after newer keys.
pub const HOLD_MS: u64 = 400;
/// Marks overdue for so many ticks are taken for lost.
const LOST_TICKS: u32 = 50;

#[derive(Default)]
pub(super) struct Hold {
    fix: Option<Waiting>,
    /// Presses given out whose mark is not heard yet.
    marks: u32,
    /// Marks of what was still being pressed when the keys were let go. Until they are heard, no
    /// fix is decided: it would erase what is still to come.
    overdue: u32,
    overdue_ticks: u32,
    /// See `lose_track`.
    pub mixed: bool,
    /// Nothing passes until the marks are heard, not even a key pressed again: the layout is
    /// being switched.
    wall: bool,
    /// Since when something is kept, or was last given back.
    since: u64,
    /// Keys to press again: first those that already were, then the person's new ones.
    again: VecDeque<Press>,
    fresh: VecDeque<Press>,
    /// Keys given back whose going down the hook has not heard again yet.
    away: Vec<u16>,
    /// Keys whose going down was pressed again and taken once more; their going up, pressed with
    /// it, is still on its way to the hook.
    retaken: Vec<u16>,
}

pub(super) struct Fix {
    pub erase: usize,
    pub text: String,
    /// The key that ended the word, when it types no character.
    pub key: Option<u16>,
    pub to: u16,
    pub window: u64,
    /// Caps Lock is turned first: off after a word typed with it left on, on again when that is
    /// taken back.
    pub turn_caps: bool,
    /// By itself, not by the fix key: never in a password field.
    pub auto: bool,
    /// What to press when it is called off: the key that ended the word, as typed.
    pub plain: Option<Press>,
    /// The keys of the run as they were before it, from this place on.
    pub before: (usize, Vec<Typed>),
    pub run: u64,
}

struct Waiting {
    fix: Fix,
    stage: Stage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// For the answer about the field.
    Field,
    /// For the hook to have answered.
    Hook,
    /// For the marks of what was pressed before.
    Marks,
}

impl Hold {
    /// Whether a key is to be kept; `replayed`: it was kept before, and pressed again.
    pub fn keeps(&self, replayed: bool) -> bool {
        self.fix.is_some() || self.wall || !self.again.is_empty() || (self.marks > 0 && !replayed)
    }

    /// Whether a fix is decided and not typed yet.
    pub fn waits(&self) -> bool {
        self.fix.is_some()
    }

    /// Whether something decided before is still being pressed, and no longer waited for.
    pub fn behind(&self) -> bool {
        self.overdue > 0
    }

    /// The keys the fix waiting takes for typed and is to erase.
    #[cfg(test)]
    pub fn erases(&self) -> Vec<crate::Stroke> {
        let fix = self.fix.as_ref().map(|w| &w.fix);
        let keys = fix
            .into_iter()
            .flat_map(|f| f.before.1.iter().take(f.erase));
        keys.map(|k| k.stroke).collect()
    }

    #[cfg(test)]
    pub fn expect_mark(&mut self) {
        self.marks += 1;
    }

    fn begin(&mut self, at: u64) {
        if !self.keeps(false) {
            self.since = at;
        }
    }

    pub fn keep(&mut self, vk: u16, down: bool, replayed: bool) {
        let queue = if replayed {
            &mut self.again
        } else {
            &mut self.fresh
        };
        queue.push_back(Press::Again { vk, down });
    }

    fn take_kept(&mut self) -> impl Iterator<Item = Press> {
        self.again.drain(..).chain(self.fresh.drain(..))
    }
}

impl Typist {
    /// Whether the next key is to be kept: it goes to `key` at once then, before Tyts's own keys
    /// are looked for. `replayed`: it is one pressed again (`Press::Again`).
    pub fn holding(&self, replayed: bool) -> bool {
        self.hold.keeps(replayed)
    }

    /// A fix is typed once the hook has answered, and, by itself, once the field is known to be no
    /// password.
    pub(super) fn schedule(&mut self, fix: Fix, at: u64) {
        self.hold.begin(at);
        let ask = fix.auto && self.secret.is_none();
        let secret = fix.auto && self.secret == Some(Field::Password);
        let stage = if ask { Stage::Field } else { Stage::Hook };
        self.hold.fix = Some(Waiting { fix, stage });
        if ask {
            self.ask(at);
        } else if secret {
            self.call_off(at);
        } else {
            self.out.push(Do::Later);
        }
    }

    /// The field that `run` was typed in answered: the fix that waited for it is typed, or not. It
    /// may have been given up on, but until the fix is typed a password calls it off.
    pub(super) fn field_known(&mut self, answer: Field, run: u64, at: u64) {
        let Some(waiting) = &mut self.hold.fix else {
            return;
        };
        if answer == Field::Password && waiting.fix.auto && waiting.fix.run == run {
            self.call_off(at);
        } else if waiting.stage == Stage::Field {
            waiting.stage = Stage::Hook;
            self.out.push(Do::Later);
        }
    }

    /// The thread that types is about to type the fix waiting, and does what is returned at once,
    /// before all else it was given. So a fix is typed in time or not at all: once the keys were
    /// let go it would erase what the person typed since.
    pub fn due(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do> {
        let called = |w: &mut Waiting| w.stage == Stage::Hook;
        // When no fix waits for this call, nothing: what is returned would overtake keys given back.
        if self.hold.fix.as_mut().is_some_and(called) {
            self.give_up_waiting(at_ms);
        }
        if let Some(mut waiting) = self.hold.fix.take_if(called) {
            if self.hold.marks > 0 {
                waiting.stage = Stage::Marks;
                self.hold.fix = Some(waiting);
            } else if desk.front().window == waiting.fix.window {
                self.type_fix(waiting.fix, at_ms);
            } else {
                self.take_back_fix(waiting.fix);
                self.give_back(at_ms);
            }
        }
        self.take()
    }

    /// The hook heard the mark at the end of a `Do::Press`. With the last one everything pressed
    /// before is heard: the fix is called for again, or the keys kept are given back.
    pub fn pressed(&mut self, at_ms: u64) -> Vec<Do> {
        if self.hold.overdue > 0 {
            self.hold.overdue -= 1;
        } else if self.hold.marks > 0 {
            self.hold.marks -= 1;
            if self.hold.marks == 0 {
                self.hold.wall = false;
                match &mut self.hold.fix {
                    Some(waiting) if waiting.stage == Stage::Marks => {
                        waiting.stage = Stage::Hook;
                        self.out.push(Do::Later);
                    }
                    Some(_) => {}
                    None => self.give_back(at_ms),
                }
            }
        }
        self.take()
    }

    /// Keys given back are pressed among others, where is not known: what was typed is forgotten,
    /// and nothing is fixed until a word begins after them.
    pub(super) fn lose_track(&mut self) {
        self.hold.mixed = true;
        self.start_over(Last::Other);
    }

    /// A tick: a mark that never comes is not waited for for ever.
    pub(super) fn count_overdue(&mut self) {
        self.hold.overdue_ticks += 1;
        if self.hold.overdue_ticks > LOST_TICKS {
            self.hold.overdue = 0;
        }
    }

    fn type_fix(&mut self, fix: Fix, at: u64) {
        // The layout first: the keys kept are typed in it.
        self.expect(fix.window, fix.to, at);
        self.own_switch = Some(fix.to);
        self.out.push(Do::Switch {
            window: fix.window,
            to: fix.to,
        });
        let mut keys = Vec::new();
        if fix.turn_caps {
            keys.push(Press::CapsLock);
            self.caps = !self.caps;
            self.caps_at = Some(at);
        }
        keys.extend(std::iter::repeat_n(Press::Key(VK_BACK), fix.erase));
        keys.push(Press::Text(fix.text));
        keys.extend(fix.key.map(Press::Key));
        keys.extend(self.hold.take_kept());
        self.press(keys, at);
    }

    fn press(&mut self, keys: Vec<Press>, at: u64) {
        self.hold.since = at;
        self.hold.marks += 1;
        let down = keys.iter().filter_map(|key| match key {
            Press::Again { vk, down: true } => Some(*vk),
            _ => None,
        });
        self.hold.away.extend(down);
        self.out.push(Do::Press(keys));
    }

    fn give_back(&mut self, at: u64) {
        let keys: Vec<Press> = self.hold.take_kept().collect();
        if !keys.is_empty() {
            self.press(keys, at);
        }
    }

    /// The fix waiting is not to be typed: the key that ended the word goes to the program as
    /// typed, then the keys kept.
    pub(super) fn call_off(&mut self, at: u64) {
        let Some(Waiting { fix, .. }) = self.hold.fix.take() else {
            return;
        };
        self.take_back_fix(fix);
        if self.hold.marks == 0 {
            self.give_back(at);
        }
    }

    /// Undoes what deciding the fix changed, and puts the key that ended the word before the kept.
    fn take_back_fix(&mut self, fix: Fix) {
        self.auto_fixed = None;
        self.cycling = None;
        self.own_switch = None;
        if fix.run == self.run.id {
            let (from, before) = fix.before;
            self.run.keys.splice(from.., before);
        }
        if let Some(plain) = fix.plain {
            self.hold.again.push_front(plain);
        }
    }

    /// The layout is asked for, and nothing passes until it is: a letter typed right after the
    /// switch key would come in the old one.
    pub(super) fn switch_window(&mut self, window: u64, to: u16, at: u64) {
        self.expect(window, to, at);
        self.out.push(Do::Switch { window, to });
        self.hold.begin(at);
        self.press(Vec::new(), at);
        self.hold.wall = true;
    }

    /// Something that never came: the keys go back to the person. A mark is no longer waited for,
    /// so what they type from now on may come before what is still to be pressed.
    pub(super) fn give_up_waiting(&mut self, at: u64) {
        if self.hold.keeps(false) && at.saturating_sub(self.hold.since) >= HOLD_MS {
            self.let_go();
        }
    }

    pub(super) fn let_go(&mut self) {
        if let Some(Waiting { fix, .. }) = self.hold.fix.take() {
            self.take_back_fix(fix);
            if self.hold.marks > 0 {
                self.lose_track();
            }
        }
        self.give_back(0);
        self.hold = Hold {
            overdue: self.hold.overdue + self.hold.marks,
            mixed: self.hold.mixed,
            away: std::mem::take(&mut self.hold.away),
            retaken: std::mem::take(&mut self.hold.retaken),
            ..Hold::default()
        };
    }

    /// A key given back is heard again, and passes or is taken once more.
    pub(super) fn heard_again(&mut self, vk: u16, down: bool, taken: bool) {
        self.hold.retaken.retain(|&k| k != vk);
        if down {
            if let Some(i) = self.hold.away.iter().position(|&k| k == vk) {
                self.hold.away.remove(i);
            }
            if taken {
                self.hold.retaken.push(vk);
            }
        }
    }

    /// A key goes up whose going down is still to be pressed again, as nothing is waited for any
    /// more: it goes up the same way, after that, or the program would take it for held from then
    /// on.
    pub(super) fn goes_up_late(&mut self, vk: u16, replayed: bool, at: u64) -> bool {
        let before = if replayed {
            &self.hold.retaken
        } else {
            &self.hold.away
        };
        let late = before.contains(&vk);
        if late {
            self.press(vec![Press::Again { vk, down: false }], at);
        }
        late
    }
}
