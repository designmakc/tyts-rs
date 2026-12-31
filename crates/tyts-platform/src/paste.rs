//! Typing a phrase into the program in front, through the clipboard.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::clipguard::Trouble;
use crate::sys;
use crate::{InFront, Snip, SnipError};

/// How long the modifier keys may stay held.
pub(crate) const LET_GO: Duration = Duration::from_millis(1500);
/// The person copied something right before Ctrl+V or ⌘V: the text is pasted anew so many times in
/// all.
pub(crate) const PASTES: u32 = 2;
/// From the call to the press at most, all tries and waits together: later the person is doing
/// something else. The clipboard may take long when its program does not give what it promised.
pub(crate) const PRESSED_BY: Duration = Duration::from_millis(3500);
/// From the call to the answer at most: the above, the wait for the read and the putting back.
pub(crate) const ANSWERED_BY: Duration = Duration::from_millis(8000);
/// From the call of `copy` to the last try to write at most: a paste before it may take most of
/// this. Sooner than `ANSWERED_BY`, so that no copy is made after the caller was told of none.
pub(crate) const COPIED_BY: Duration = Duration::from_millis(7000);
/// How long quitting waits for the clipboard to go back.
pub(crate) const LAST_WAIT: Duration = Duration::from_secs(1);

/// Ctrl+C or ⌘C is answered within this, or not at all.
pub(crate) const COPY_WAIT: Duration = Duration::from_millis(2000);
/// The paste over a selection is pressed within this after the look at it, or it is looked at
/// again: the person may have selected another thing by now.
pub(crate) const SHORT: Duration = Duration::from_millis(60);
/// So many looks at the most.
pub(crate) const LOOKS: u32 = 5;
/// A program may change the clipboard several times for one copy: it is whole after this quiet.
const QUIET: Duration = Duration::from_millis(60);
/// How often the clipboard is looked at.
pub(crate) const LOOK: Duration = Duration::from_millis(10);
/// How long the clipboard stays borrowed after `selected`, ms: `replace` soon after goes on with
/// it.
pub(crate) const GOES_ON_MS: u64 = 500;
/// A copy may come after all this long after it was given up, ms: it is Tyts's own then.
pub(crate) const LATE_COPY_MS: u64 = 1500;
/// The program gets the pasted text in before the arrows come.
pub(crate) const BEFORE_ARROWS: Duration = Duration::from_millis(60);
/// A longer text is not selected again: the arrows would take too long.
const RESELECT_MOST: usize = 400;

/// What Tyts presses, besides typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shortcut {
    Copy,
    Paste,
    /// Left so many times, then right with Shift.
    SelectBack(usize),
}

/// A copy that Tyts pressed, as seen by the clipboard's number.
pub(crate) struct Copying {
    pressed: Instant,
    latest: i64,
    /// When the number was last seen to change.
    changed: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    NotYet,
    Yes,
    Never,
}

impl Copying {
    pub fn new(sequence: i64, pressed: Instant) -> Copying {
        Copying {
            pressed,
            latest: sequence,
            changed: None,
        }
    }

    /// Something is on the clipboard already.
    pub fn has_begun(&self) -> bool {
        self.changed.is_some()
    }

    pub fn look(&mut self, sequence: i64, now: Instant) -> Copied {
        if sequence != self.latest {
            self.latest = sequence;
            self.changed = Some(now);
        }
        match self.changed {
            Some(at) if now - at >= QUIET || self.is_over(now) => Copied::Yes,
            None if now - self.pressed >= COPY_WAIT => Copied::Never,
            _ => Copied::NotYet,
        }
    }

    /// One that came at the last moment has had its quiet: there is no more time, not even for a
    /// clipboard that is never quiet or that others hold.
    pub fn is_over(&self, now: Instant) -> bool {
        now - self.pressed >= COPY_WAIT + QUIET
    }
}

/// Whether what comes to the clipboard may be the answer to Tyts's own press, and not the person's
/// copy: looked at as often as the clipboard, and after its number.
pub(crate) struct Answerer<F> {
    /// What was in front at the press.
    front: F,
    left: bool,
    /// ⌘ or Ctrl was pressed since. For good: the program may put the text there when the person
    /// has let the keys go.
    pressed: bool,
    /// ⌘ or Ctrl is held since before the press: with the key of the action, not to copy.
    held_before: bool,
}

impl<F: PartialEq> Answerer<F> {
    pub fn new(front: F, holds: bool) -> Answerer<F> {
        Answerer {
            front,
            left: false,
            pressed: false,
            held_before: holds,
        }
    }

    pub fn look(&mut self, front: F, holds: bool) {
        self.left |= front != self.front;
        self.held_before &= holds;
        self.pressed |= holds && !self.held_before;
    }

    /// The person has been somewhere else since, even if they are back.
    pub fn is_left(&self) -> bool {
        self.left
    }

    /// A copy that is there now is not the person's.
    pub fn answers(&self) -> bool {
        !self.left && !self.pressed
    }
}

/// Where a text is to go.
#[derive(Clone)]
pub(crate) enum Place {
    Window(InFront),
    #[cfg(test)]
    Made(Arc<dyn Fn() -> bool + Send + Sync>),
    /// Its program does not tell its window.
    #[cfg(all(test, target_os = "macos"))]
    Unnamed(Arc<dyn Fn() -> bool + Send + Sync>),
}

impl Place {
    /// Whether the keyboard is still there. To be asked right before the press.
    pub fn is_there(&self) -> bool {
        match self {
            Place::Window(window) => window.has_the_keyboard(),
            #[cfg(test)]
            Place::Made(is_there) => is_there(),
            #[cfg(all(test, target_os = "macos"))]
            Place::Unnamed(_) => false,
        }
    }

    /// The same, but by its program and what is on the screen when the program does not tell its
    /// window: enough to read what is selected there, and not to write over it.
    pub fn may_be_read(&self) -> bool {
        match self {
            Place::Window(window) => window.may_be_read(),
            #[cfg(test)]
            Place::Made(is_there) => is_there(),
            #[cfg(all(test, target_os = "macos"))]
            Place::Unnamed(is_there) => is_there(),
        }
    }

    fn give_back(&self) -> bool {
        match self {
            Place::Window(window) => window.give_back(),
            #[cfg(test)]
            Place::Made(_) => false,
            #[cfg(all(test, target_os = "macos"))]
            Place::Unnamed(_) => false,
        }
    }
}

/// A text selected in another program, and the window it is in. It stays good for `replace`
/// whatever else is selected or copied, and with another `Paster` too.
#[derive(Clone)]
pub struct Selection {
    pub(crate) text: String,
    /// `None` when the system does not say what is in front.
    pub(crate) place: Option<Place>,
}

impl Selection {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// As `InFront::give_back`, to the window of the selection. For the main thread.
    pub fn give_back(&self) -> bool {
        self.place.as_ref().is_some_and(Place::give_back)
    }

    /// As `InFront::has_the_keyboard`. When it stays `false`, `replace` gives `Moved`.
    pub fn has_the_keyboard(&self) -> bool {
        self.place.as_ref().is_some_and(Place::is_there)
    }
}

/// Without the text: it is the person's.
impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selection")
            .field("chars", &self.text.chars().count())
            .finish_non_exhaustive()
    }
}

/// A copy that was given up, and may still come.
pub(crate) struct Late<F> {
    /// The clipboard's number when it was given up.
    pub sequence: i64,
    pub until: Instant,
    pub answerer: Answerer<F>,
}

/// How many times an arrow is pressed to pass over the text; None when it is too long, or when
/// programs may not agree on the number: an arrow passes over a letter with its accent, and over
/// a character outside the BMP in some of them in two steps. Where text runs from the right, the
/// left arrow goes the other way.
pub(crate) fn arrows(text: &str) -> Option<usize> {
    let text = text.replace("\r\n", "\n");
    let unsure = |c: char| {
        matches!(
            u32::from(c),
            // Accents put on the letter before, and what is not seen.
            0xad | 0x300..=0x36f | 0x483..=0x489
            // Written from the right, or in signs that join: Hebrew to the Korean of single letters.
            | 0x590..=0x109f | 0x1100..=0x11ff | 0x1700..=0x18af | 0x1900..=0x1cff | 0x1dc0..=0x1dff
            | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0x20d0..=0x20ff
            | 0x302a..=0x302f | 0x3099..=0x309a | 0xa66f..=0xa69f | 0xa800..=0xabff | 0xd7b0..=0xf8ff
            | 0xfb1d..=0xfdff | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xfe70..=0xfeff
            // Outside the BMP.
            | 0x1_0000..
        )
    };
    let steps = text.chars().count();
    (1..=RESELECT_MOST)
        .contains(&steps)
        .then_some(steps)
        .filter(|_| !text.contains(unsure))
}

/// One call of `paste` or `copy`, as its thread knows it.
#[derive(Clone)]
pub(crate) struct Call {
    pub at: Instant,
    dropped: Arc<AtomicBool>,
}

impl Call {
    pub fn now() -> Call {
        Call {
            at: Instant::now(),
            dropped: Arc::default(),
        }
    }

    /// The caller has its answer: what is not done yet is not to be done.
    pub fn give_up(&self) {
        self.dropped.store(true, Ordering::Release);
    }

    pub fn is_wanted(&self, within: Duration) -> bool {
        !self.dropped.load(Ordering::Acquire) && self.at.elapsed() < within
    }
}

/// Pastes texts. It has a thread of its own, which owns the clipboard while that is borrowed.
/// Dropping it puts back at once what the person had there.
///
/// On a Mac the main thread must not block while `paste` runs: the program in front asks it for
/// the text, and until it answers that program hangs, for up to 2 minutes.
///
/// Nor may another thread of Tyts use a Mac's clipboard from the call of `paste` until what the
/// person had is back: AppKit has one object for it in a program, and may crash. That end is not
/// told, and no fixed time after `paste` is safe: the clipboard goes back 150 ms after the read at
/// the soonest, and later when it has to be tried again.
pub struct Paster {
    pasting: sys::Pasting,
    /// For `replace_selection`.
    selected: Mutex<Option<Selection>>,
}

impl Paster {
    pub fn start() -> Result<Paster, PasteError> {
        Ok(Paster {
            pasting: sys::Pasting::start()?,
            selected: Mutex::default(),
        })
    }

    /// Waits until the modifier keys are let go (up to 1.5 s), presses Ctrl+V or ⌘V and waits
    /// until the text is read. Keys held longer do not stop it.
    /// Not for the main thread, nor for the hook's.
    ///
    /// What the person had on the clipboard goes back by itself a moment later.
    pub fn paste(&self, text: &str) -> Result<Landed, PasteError> {
        self.pasting.paste(text)
    }

    /// As `paste`, but only into the window of `place`: looked at right before each press of Ctrl+V
    /// or ⌘V, after all the waiting. `Moved`, with nothing pressed and the clipboard given back,
    /// when the keyboard is in another window or the system does not say where it is.
    ///
    /// Another field or tab of the same window is not told apart. A window that comes forward in
    /// the instant between the look and the press cannot be seen.
    pub fn paste_into(&self, text: &str, place: &InFront) -> Result<Landed, PasteError> {
        self.pasting.paste_into(text, Place::Window(place.clone()))
    }

    /// Copies a text as the person would: without Tyts's marks, and to stay. A paste that has
    /// begun is finished first, and what was there before it does not go back over the copy.
    ///
    /// Not for the main thread: it waits for that paste, and on a Mac the paste may be waiting
    /// for the main thread.
    ///
    /// `Busy` after 8 s, and no copy is begun later than 7 s after the call: the person may have
    /// copied something else by then. One begun in time that the system holds up for longer than
    /// the second between may still be made after `Busy`: it cannot be called back.
    pub fn copy(&self, text: &str) -> Result<(), PasteError> {
        self.pasting.copy(text)
    }

    /// What is selected in the program in front; `None` when there is nothing, the program does not
    /// say in 2 s, or the person goes to another one or copies something themselves meanwhile.
    /// Waits for the modifier keys as `paste` does, and presses Ctrl+C or ⌘C. What the person had
    /// on the clipboard goes back by itself half a second later.
    ///
    /// Some programs copy the whole line when nothing is selected.
    ///
    /// Not for the main thread, nor for the hook's.
    pub fn selected(&self) -> Result<Option<Selection>, PasteError> {
        self.pasting.selected()
    }

    /// As `selected`, but only in the window of `place`: looked at right before Ctrl+C or ⌘C, after
    /// the modifier keys are let go. `Moved`, with nothing pressed, when the keyboard is in another
    /// window; `Moved` too when the person goes to another before the answer.
    ///
    /// Some programs of a Mac do not tell which their window is. What is on the screen then tells
    /// their windows apart, and the text is read all the same, but `replace` of it is `Moved`.
    pub fn selected_in(&self, place: &InFront) -> Result<Option<Selection>, PasteError> {
        self.pasting.selected_in(Place::Window(place.clone()))
    }

    /// Pastes a text in place of `was`, and selects it again.
    ///
    /// `Moved`, with nothing pasted and the clipboard given back, unless the keyboard is in that
    /// window and the same text is selected there. For that Tyts presses Ctrl+C or ⌘C once more
    /// right before each try, so a program with nothing selected any more is waited for 2 s. Also
    /// `Moved` when there was no time left to look, 3.5 s after the call.
    ///
    /// The same text selected in another place of that window is not told apart, and nor is what
    /// the mouse selects in the instant between the look and the press.
    ///
    /// Not for the main thread, nor for the hook's.
    pub fn replace(&self, text: &str, was: &Selection) -> Result<Replaced, PasteError> {
        self.pasting.replace(text, was)
    }

    /// `selected`, kept here for `replace_selection`.
    pub fn selection(&self) -> Result<Option<String>, PasteError> {
        let selected = self.selected();
        let mut kept = self.selected.lock().unwrap_or_else(PoisonError::into_inner);
        *kept = selected.as_ref().ok().cloned().flatten();
        selected.map(|selected| selected.map(|selected| selected.text))
    }

    /// `replace` of what `selection` gave last: whether it was selected again.
    pub fn replace_selection(&self, text: &str) -> Result<bool, PasteError> {
        let kept = self.selected.lock().unwrap_or_else(PoisonError::into_inner);
        let was = kept.clone().ok_or(PasteError::Moved)?;
        drop(kept);
        Ok(self.replace(text, &was)? == Replaced::Selected)
    }

    /// Lets the person select a piece of the screen with the system's own selection, for up to
    /// 2 minutes, and gives its picture. Whatever else is asked of the `Paster` meanwhile, or
    /// `cancel_snip`, closes the selection first and ends this with `Cancelled`: the person's
    /// words come before a picture.
    ///
    /// `NotAllowed` starts and asks nothing: see `Permission::ScreenRecording`. On Windows the
    /// picture comes through the clipboard, which goes back as it was. There Esc cannot be seen:
    /// the call goes on until its time is out or the person copies something else.
    ///
    /// Not for the main thread, nor for the hook's, nor for the one that pastes.
    pub fn snip(&self) -> Result<Snip, SnipError> {
        self.pasting.snip()
    }

    /// Ends the `snip` that is going on. Before quitting: a `Paster` lives until its `snip` is
    /// over.
    pub fn cancel_snip(&self) {
        self.pasting.cancel_snip();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landed {
    /// Some program took the text; it need not have put it anywhere. With the desktop in front
    /// on a Mac the text is read at once all the same, it seems by Finder.
    ///
    /// Also when Tyts cannot tell: another program had read the text before the paste, or the
    /// text could not be promised.
    Read,
    /// No one took the text in 2.5 s.
    NotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replaced {
    /// Pasted, and the keys that select it again were sent: what the program made of them cannot
    /// be known.
    Selected,
    /// Pasted, and not selected: it is longer than 400 characters or has some that an arrow may
    /// not pass over one by one, or the person went on.
    NotSelected,
    /// No one took the text in 2.5 s.
    NotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// Another program holds the clipboard, keeps changing it, or does not give what it promised
    /// there. What the person has there stays.
    Busy,
    /// See `Permission::Accessibility`. On a Mac also when it does not let Tyts read the
    /// clipboard: what the person had there would be lost.
    NotAllowed,
    /// The keyboard is not in the window the text is for, or what is selected there is not what is
    /// to be replaced, or that is not known: nothing is pasted.
    Moved,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

impl From<Trouble> for PasteError {
    fn from(trouble: Trouble) -> PasteError {
        match trouble {
            Trouble::Held
            | Trouble::Emptied(_)
            | Trouble::Changed
            | Trouble::Unreadable
            | Trouble::Late => PasteError::Busy,
            Trouble::Refused => PasteError::NotAllowed,
        }
    }
}

/// From the top left of the main screen, in the units the system places windows by: points on a Mac,
/// where screens of different scales have no common pixels, and pixels on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The window in front that is not Tyts's own: where the text goes.
///
/// It may lie almost or wholly outside the screens: a click on a Mac's desktop moves the windows
/// aside, and the front one of them is still given, though the text does not go there.
pub fn front_window() -> Option<Rect> {
    sys::front_window()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_wanted_until_its_time_is_out_or_it_is_given_up() {
        let mut call = Call::now();
        assert!(call.is_wanted(COPIED_BY));
        call.clone().give_up();
        assert!(!call.is_wanted(COPIED_BY));

        call = Call::now();
        call.at -= COPIED_BY;
        assert!(!call.is_wanted(COPIED_BY));
    }

    #[test]
    fn a_copy_is_whole_when_the_clipboard_has_been_quiet_for_a_moment() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let mut copying = Copying::new(5, began);
        for (sequence, ms, told) in [
            (5, 10, Copied::NotYet),
            (6, 20, Copied::NotYet),
            (6, 70, Copied::NotYet),
            (8, 75, Copied::NotYet),
            (8, 130, Copied::NotYet),
            (8, 135, Copied::Yes),
        ] {
            assert_eq!(copying.look(sequence, at(ms)), told, "{ms}");
        }
    }

    #[test]
    fn a_copy_is_given_up_after_two_seconds_and_a_restless_one_is_taken_as_it_is() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let mut copying = Copying::new(5, began);
        assert_eq!(copying.look(5, at(1999)), Copied::NotYet);
        assert_eq!(copying.look(5, at(2000)), Copied::Never);

        let mut copying = Copying::new(5, began);
        // Come at the last moment, it still has its quiet.
        assert_eq!(copying.look(6, at(1999)), Copied::NotYet);
        assert_eq!(copying.look(6, at(2010)), Copied::NotYet);
        assert_eq!(copying.look(6, at(2059)), Copied::Yes);

        let mut copying = Copying::new(0, began);
        let ends = (1..).find(|n| copying.look(*n, at(*n as u64 * 50)) == Copied::Yes);
        assert_eq!(ends, Some(42));
    }

    #[test]
    fn a_text_is_passed_over_by_as_many_arrows_as_it_has_characters() {
        assert_eq!(arrows("привіт, ґanok"), Some(13));
        assert_eq!(arrows("a\r\nb\nc\rd\t"), Some(8));
        assert_eq!(arrows(&"ї".repeat(400)), Some(400));
        assert_eq!(arrows(&"ї".repeat(401)), None);
        assert_eq!(arrows(""), None);
        for unsure in [
            "a😀",
            "и\u{306}",
            "👍🏽",
            "a\u{200d}b",
            "a\u{ad}b",
            "❤\u{fe0f}",
            "שלום",
            "سلام",
            "ที่",
        ] {
            assert_eq!(arrows(unsure), None, "{}", unsure.escape_unicode());
        }
    }

    #[test]
    fn a_selection_belongs_to_the_caller_and_does_not_show_its_text() {
        fn goes_anywhere<T: Clone + Send + Sync + 'static>(_: &T) {}
        let selection = Selection {
            text: "секрет".into(),
            place: None,
        };
        goes_anywhere(&selection);
        assert_eq!(format!("{selection:?}"), "Selection { chars: 6, .. }");
        assert_eq!(selection.text(), "секрет");
        assert!(!selection.has_the_keyboard() && !selection.give_back());
    }

    const _: () = assert!(COPIED_BY.as_millis() < ANSWERED_BY.as_millis());
}
