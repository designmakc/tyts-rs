//! What Tyts asks of the system, the same on Windows and a Mac.
//!
//! Keys are Windows virtual-key codes on both: on a Mac, Cmd is Control, Option is Alt
//! and Control is Super.

mod about;
mod awake;
// Each system uses a part of it, and copying a selection (a later stage) takes the rest.
#[allow(dead_code)]
mod clipguard;
mod field;
mod front;
mod held;
mod keep;
mod keyboards;
mod listen;
mod login;
mod marks;
mod microphone;
mod micusers;
mod ocr;
mod paste;
mod play;
mod quit;
mod rate;
mod screens;
mod snip;
mod space;
#[cfg(target_os = "macos")]
#[path = "mac/mod.rs"]
mod sys;
#[cfg(windows)]
#[path = "win/mod.rs"]
mod sys;
mod typing;

pub use about::{AboutSystem, about_system};
pub use awake::Awake;
pub use field::{FieldKind, ask_field};
pub use front::{InFront, pointer};
pub use keyboards::{Desktop, SystemKeyboard, keyboards};
pub use listen::{Listener, Sound, Source};
pub use login::{AtLogin, at_login, mend_at_login, set_at_login, started_at_login};
pub use microphone::{MicEnd, MicError, Microphone};
pub use micusers::microphone_users;
pub use ocr::{OcrError, SeenLine, read_picture_if_asked, recognize, recognize_while};
pub use paste::{Landed, PasteError, Paster, Rect, Replaced, Selection, front_window};
pub use play::Player;
pub use quit::on_quit;
pub use screens::{Screen, float_over, screens};
pub use snip::{Snip, SnipError};
pub use space::free_space;
pub use typing::{NotPressed, Stroke, TypeError, press};
pub use tyts_core::{Input, Verdict};

/// Every key and click of the person, heard before the program in front gets it.
///
/// Dropping it stops the hook. While it cannot work, input goes past Tyts.
///
/// The hook does not say when the person takes the permission back: it then removes itself
/// for good. So look at `is_finished` and `access(Permission::Accessibility)` from time to time;
/// once it is finished or not `Allowed`, drop the `Hook`, and start a new one when it is `Allowed`.
///
/// A known limit on Windows: it may take away, without a word, the hook of a program that answers
/// late. Typing goes on, but Tyts hears nothing until the computer wakes or is unlocked, or a new
/// `Hook` is started.
pub struct Hook {
    running: sys::Running,
}

impl Hook {
    /// `handler` runs on the hook's own thread, and all typing waits for it: it only decides
    /// and hands the work on. If it panics, the input goes on to the program.
    ///
    /// Not told: keys Tyts types itself.
    pub fn start(
        handler: impl FnMut(HookEvent) -> Verdict + Send + 'static,
    ) -> Result<Hook, HookError> {
        sys::start(handler).map(|running| Hook { running })
    }

    /// Whether it has stopped by itself: on a Mac when the permission was taken away, even if it
    /// is back by now. It will hear nothing more: drop it and start a new one.
    pub fn is_finished(&self) -> bool {
        self.running.is_finished()
    }

    /// For the threads that have something for the handler.
    pub fn waker(&self) -> Waker {
        Waker(self.running.waker())
    }
}

/// Calls the handler of a `Hook` on its own thread, with `HookEvent::Woken`, between two inputs.
///
/// It goes on working after `HookEvent::Restarted`. With its hook gone it does nothing: a new
/// `Hook` has another one.
#[derive(Clone)]
pub struct Waker(sys::Waker);

impl Waker {
    /// Waits for nothing. Several calls may make one event, but none is lost: what was sent to
    /// the handler before this call is there for it at the next `Woken`.
    pub fn wake(&self) {
        self.0.wake();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEvent {
    /// `at_ms` counts from an arbitrary moment and never goes back.
    Input { input: Input, at_ms: u64 },
    /// Input may have been missed: forget what is held (`Matcher::reset`). The answer is ignored.
    Restarted,
    /// A key of the person's that Tyts kept and has pressed again. `Take` keeps it once more.
    Replayed { input: Input, at_ms: u64 },
    /// A key another program sent. The answer is ignored.
    Foreign { vk: u16, down: bool, at_ms: u64 },
    /// A mouse button, whoever sent it, after its `Input` if it has one: the next key goes
    /// somewhere else. The wheel is not told here. The answer is ignored.
    ///
    /// `x`, `y`: from the top left of the main screen, in pixels on Windows, points on a Mac.
    Pointer {
        kind: Pointer,
        x: i32,
        y: i32,
        at_ms: u64,
    },
    /// All that Tyts has just typed is past the hook. The answer is ignored.
    Typed { at_ms: u64 },
    /// A `Waker` was called: there is something for the handler. The answer is ignored.
    Woken { at_ms: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    LeftDown,
    LeftUp,
    /// The right, the middle or a side button went down; not one that was kept.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookError {
    /// The person has not allowed it yet: see `Permission::Accessibility`.
    NotAllowed,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// To hear and keep keys. On a Mac it covers Input Monitoring too.
    Accessibility,
    Microphone,
    ScreenRecording,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    /// Also when it was never asked for, where the system does not tell the two apart:
    /// a Mac does only for the microphone, and not for the screen.
    Denied,
    NotAsked,
}

/// What the system lets Tyts do now. Asks the person nothing.
pub fn access(p: Permission) -> Access {
    sys::access(p)
}

/// Opens the page of the system's settings where the person can allow it. Only on their press:
/// a Mac may show its own question as well, which puts Tyts on that page's list.
pub fn open_access_settings(p: Permission) {
    sys::open_access_settings(p);
}

/// Asks the person for the microphone, with the system's own question, and tells the answer.
/// Asked once, a Mac gives the same answer from then on without a question; Windows has none
/// at all. `answered` may run on any thread.
pub fn ask_for_microphone(answered: impl FnOnce(bool) + Send + 'static) {
    sys::ask_for_microphone(answered);
}

/// Asks the person for the screen, with the system's own question. A Mac asks once; from then on
/// this does nothing, and only its settings help (`open_access_settings`). The answer is not told:
/// look at `access`, which may stay `Denied` until Tyts is started anew. Windows asks nothing.
pub fn ask_for_screen_recording() {
    sys::ask_for_screen_recording();
}
