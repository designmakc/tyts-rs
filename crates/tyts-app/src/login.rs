//! Whether Tyts opens at login: the row on the page "General".
//!
//! Only the system knows, and it may take its time or ask another process, so it is asked on
//! threads of their own. Nothing here is kept in the settings.

use std::sync::{Mutex, PoisonError};
use std::thread;

use tyts_platform::{AtLogin, at_login, mend_at_login, set_at_login};

use crate::later;

/// What is wanted of the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    Mend,
    Look,
    Turn(bool),
}

/// What the system says after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Told {
    pub state: Option<AtLogin>,
    pub done: bool,
}

/// What the person sees of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub on: bool,
    /// The system has answered.
    pub known: bool,
    /// Not to be pressed now.
    pub waits: bool,
    /// A key of tyts-core, or nothing.
    pub about: &'static str,
    pub failed: bool,
}

/// The person asks the system. The number is for the answer.
type Ask = Box<dyn Fn(u64, Want)>;

pub struct Login {
    ask: Ask,
    /// Of what was asked last; an answer to anything before it comes too late.
    number: u64,
    looks: bool,
    /// The window has opened since, so it is to be read once more after the answer.
    again: bool,
    turns: Option<bool>,
    /// None: the system has not answered yet.
    state: Option<Option<AtLogin>>,
    failed: bool,
    /// What the person has turned off in the system, Tyts may turn on again.
    unblocks: bool,
}

impl Default for Login {
    /// Asks nobody.
    fn default() -> Login {
        Login {
            ask: Box::new(|_, _| {}),
            number: 0,
            looks: false,
            again: false,
            turns: None,
            state: None,
            failed: false,
            unblocks: cfg!(windows),
        }
    }
}

impl Login {
    /// Once at each start of Tyts: what an earlier one has left is put right.
    pub fn start(ask: impl Fn(u64, Want) + 'static) -> Login {
        ask(0, Want::Mend);
        Login {
            ask: Box::new(ask),
            ..Login::default()
        }
    }

    fn want(&mut self, want: Want) {
        self.number += 1;
        self.looks = want == Want::Look;
        self.again = false;
        (self.ask)(self.number, want);
    }

    fn is_asking(&self) -> bool {
        self.looks || self.turns.is_some()
    }

    /// The window opens: the person may have changed it in the system, even since it was asked last.
    pub fn look(&mut self) {
        if self.is_asking() {
            self.again = true;
        } else {
            self.want(Want::Look);
        }
    }

    /// While the page sends the person to the system, they may be back any moment.
    pub fn look_if_blocked(&mut self) {
        if self.state == Some(Some(AtLogin::Blocked)) && !self.is_asking() {
            self.want(Want::Look);
        }
    }

    /// What a press would do. None: nothing.
    fn next(&self) -> Option<bool> {
        if self.turns.is_some() {
            return None;
        }
        match self.state?? {
            AtLogin::Off => Some(true),
            AtLogin::On => Some(false),
            AtLogin::Blocked => self.unblocks.then_some(true),
        }
    }

    pub fn press(&mut self) {
        if let Some(on) = self.next() {
            self.failed = false;
            self.turns = Some(on);
            self.want(Want::Turn(on));
        }
    }

    /// Whether something else is to be shown.
    pub fn told(&mut self, number: u64, told: Told) -> bool {
        if number != self.number {
            return false;
        }
        let before = self.row();
        self.looks = false;
        self.state = Some(told.state);
        if let Some(on) = self.turns.take() {
            self.failed = !told.done;
            tyts_core::log!(
                "opening at login, asked to be {on}: done {}, now {:?}",
                told.done,
                told.state
            );
        }
        if self.again {
            self.want(Want::Look);
        }
        self.row() != before
    }

    /// The window closes.
    pub fn forget(&mut self) {
        self.failed = false;
    }

    pub fn row(&self) -> Row {
        let on = self.state == Some(Some(AtLogin::On));
        Row {
            on: self.turns.unwrap_or(on),
            known: self.state.is_some(),
            waits: self.next().is_none(),
            about: match self.state {
                Some(None) => "settings.atLoginUnknown",
                Some(Some(AtLogin::Blocked)) if self.unblocks => "settings.atLoginOff",
                Some(Some(AtLogin::Blocked)) => "settings.atLoginOffMac",
                _ => "",
            },
            failed: self.failed,
        }
    }
}

/// The system, or what stands for it in a test.
#[derive(Clone, Copy)]
struct System {
    state: fn() -> Option<AtLogin>,
    set: fn(bool) -> bool,
    mend: fn(),
}

const SYSTEM: System = System {
    state: at_login,
    set: set_at_login,
    mend: mend_at_login,
};

/// Asks the system, and answers in the main thread.
pub fn ask(number: u64, want: Want) {
    ask_of(SYSTEM, want, move |told| {
        later(move |app| app.login_told(number, told));
    });
}

fn ask_of(system: System, want: Want, answer: impl FnOnce(Told) + Send + 'static) {
    /// One at a time: a mending reads and then writes, and must not turn on again what is being
    /// turned off.
    static ONE: Mutex<()> = Mutex::new(());
    thread::spawn(move || {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let done = match want {
            Want::Mend => return (system.mend)(),
            Want::Look => true,
            Want::Turn(on) => (system.set)(on),
        };
        let state = (system.state)();
        answer(Told { state, done });
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use AtLogin::{Blocked, Off, On};

    pub type Asked = Rc<RefCell<Vec<(u64, Want)>>>;

    /// Its system is the test.
    pub fn by_hand() -> (Login, Asked) {
        let asked = Asked::default();
        let asks = asked.clone();
        let login = Login::start(move |number, want| asks.borrow_mut().push((number, want)));
        assert_eq!(asked.take(), [(0, Want::Mend)]);
        (login, asked)
    }

    pub fn says(state: Option<AtLogin>) -> Told {
        Told { state, done: true }
    }

    /// One the system has said this of.
    pub fn known(state: Option<AtLogin>, windows: bool) -> Login {
        let (mut login, asked) = by_hand();
        login.unblocks = windows;
        login.look();
        let (number, _) = asked.take()[0];
        assert!(login.told(number, says(state)));
        login
    }

    #[test]
    fn nothing_is_said_before_the_system_answers() {
        let (mut login, asked) = by_hand();
        login.look();
        login.press();
        assert_eq!(asked.take(), [(1, Want::Look)]);
        let row = login.row();
        assert!(!row.on && !row.known && row.waits && !row.failed);
        assert_eq!(row.about, "");
    }

    #[test]
    fn each_state_has_its_row() {
        for (state, windows, on, waits, about) in [
            (Some(Off), false, false, false, ""),
            (Some(On), false, true, false, ""),
            (Some(Blocked), true, false, false, "settings.atLoginOff"),
            (Some(Blocked), false, false, true, "settings.atLoginOffMac"),
            (None, false, false, true, "settings.atLoginUnknown"),
            (None, true, false, true, "settings.atLoginUnknown"),
        ] {
            let expected = Row {
                on,
                known: true,
                waits,
                about,
                failed: false,
            };
            let row = known(state, windows).row();
            assert_eq!(row, expected, "{state:?} {windows}");
        }
    }

    #[test]
    fn a_press_turns_it_to_the_other_side() {
        for (state, windows, turn) in [
            (Some(Off), false, Some(true)),
            (Some(On), false, Some(false)),
            (Some(Blocked), true, Some(true)),
            (Some(Blocked), false, None),
            (None, true, None),
        ] {
            let mut login = known(state, windows);
            let asked = Asked::default();
            let asks = asked.clone();
            login.ask = Box::new(move |_, want| asks.borrow_mut().push((0, want)));
            login.press();
            let wants: Vec<_> = asked.take().into_iter().map(|a| a.1).collect();
            let expected: Vec<_> = turn.map(Want::Turn).into_iter().collect();
            assert_eq!(wants, expected, "{state:?} {windows}");
        }
    }

    /// The row shows what the system says after the press, not what was wanted.
    #[test]
    fn after_a_press_the_system_has_the_last_word() {
        let (mut login, asked) = by_hand();
        login.look();
        assert!(login.told(1, says(Some(Off))));
        login.press();
        login.press();
        assert_eq!(asked.take(), [(1, Want::Look), (2, Want::Turn(true))]);
        let row = login.row();
        assert!(row.on && row.waits, "it is being turned on");

        let refused = Told {
            state: Some(Off),
            done: false,
        };
        assert!(login.told(2, refused));
        let row = login.row();
        assert!(!row.on && !row.waits && row.failed);

        login.press();
        assert!(!login.row().failed, "the next try is another one");
        assert!(login.told(3, says(Some(Blocked))));
        assert!(!login.row().on && !login.row().failed);
    }

    #[test]
    fn a_refusal_is_told_until_the_window_closes() {
        let mut login = known(Some(On), false);
        login.press();
        let refused = Told {
            state: Some(On),
            done: false,
        };
        assert!(login.told(login.number, refused));
        login.look();
        login.told(login.number, says(Some(On)));
        assert!(login.row().failed && login.row().on);
        login.forget();
        assert!(!login.row().failed);
    }

    #[test]
    fn an_answer_that_is_late_changes_nothing() {
        let mut login = known(Some(Off), false);
        login.look();
        let late = login.number;
        login.press();
        assert!(!login.told(late, says(Some(Off))));
        assert!(login.row().on && login.row().waits);
        assert!(login.told(login.number, says(Some(On))));
        assert!(!login.told(late, says(Some(Off))));
        assert!(login.row().on && !login.row().waits);
    }

    /// What was asked before the window opened again may be old by then.
    #[test]
    fn a_window_opened_while_the_system_is_read_has_it_read_once_more() {
        let (mut login, asked) = by_hand();
        login.look();
        login.forget();
        login.look();
        login.look();
        assert_eq!(asked.take(), [(1, Want::Look)]);
        assert!(login.told(1, says(Some(Off))));
        assert_eq!(asked.take(), [(2, Want::Look)]);
        assert!(!login.row().waits, "the first answer is shown meanwhile");
        assert!(login.told(2, says(Some(On))));
        assert!(login.row().on);
        assert_eq!(asked.take(), []);
    }

    #[test]
    fn a_window_opened_while_it_is_turned_has_it_read_once_more() {
        for done in [true, false] {
            let (mut login, asked) = by_hand();
            login.look();
            login.told(1, says(Some(Off)));
            login.press();
            login.forget();
            login.look();
            assert_eq!(asked.take(), [(1, Want::Look), (2, Want::Turn(true))]);
            let state = Some(if done { On } else { Off });
            assert!(login.told(2, Told { state, done }));
            assert_eq!(asked.take(), [(3, Want::Look)]);
            assert_eq!((login.row().on, login.row().failed), (done, !done));
            // The refusal is told still, whatever the system says now.
            login.told(3, says(Some(Blocked)));
            assert_eq!(login.row().failed, !done);
            assert!(!login.row().on);
            assert_eq!(asked.take(), []);
        }
    }

    /// It reads after the change, and so after the window has opened.
    #[test]
    fn a_press_is_reading_enough() {
        let mut login = known(Some(Off), false);
        login.look();
        login.look();
        login.press();
        let turn = login.number;
        assert!(login.told(turn, says(Some(On))));
        assert_eq!(login.number, turn);
    }

    #[test]
    fn the_looks_while_it_is_blocked_do_not_follow_one_another() {
        let mut login = known(Some(Blocked), false);
        login.look_if_blocked();
        login.look_if_blocked();
        let look = login.number;
        login.told(look, says(Some(Blocked)));
        assert_eq!(login.number, look);
    }

    #[test]
    fn only_what_is_turned_off_in_the_system_is_looked_at_again() {
        for state in [None, Some(Off), Some(On), Some(Blocked)] {
            let mut login = known(state, false);
            let before = login.number;
            login.look_if_blocked();
            login.look_if_blocked();
            let looks = login.number - before;
            assert_eq!(looks, u64::from(state == Some(Blocked)), "{state:?}");
        }
    }

    fn answer_of(system: System, want: Want) -> Receiver<Told> {
        let (tell, told) = channel();
        ask_of(system, want, move |t| tell.send(t).unwrap());
        told
    }

    #[test]
    fn the_system_is_asked_on_another_thread_and_read_after_every_change() {
        static DONE: Mutex<Vec<(&str, bool)>> = Mutex::new(Vec::new());
        fn done(what: &'static str) {
            // The threads of tests have names, and those made here have none.
            let other = thread::current().name().is_none();
            DONE.lock().unwrap().push((what, other));
        }
        let system = System {
            state: || {
                done("state");
                Some(Off)
            },
            set: |on| {
                done(if on { "on" } else { "off" });
                on
            },
            mend: || done("mend"),
        };
        let wait = Duration::from_secs(5);
        let told = |want| answer_of(system, want).recv_timeout(wait);
        assert_eq!(told(Want::Look), Ok(says(Some(Off))));
        assert_eq!(told(Want::Turn(true)), Ok(says(Some(Off))));
        let refused = Told {
            state: Some(Off),
            done: false,
        };
        assert_eq!(told(Want::Turn(false)), Ok(refused));
        // Nobody is told of a mending.
        assert!(told(Want::Mend).is_err());
        let expected = ["state", "on", "state", "off", "state", "mend"];
        assert_eq!(*DONE.lock().unwrap(), expected.map(|what| (what, true)));
    }
}
