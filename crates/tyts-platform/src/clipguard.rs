//! Tyts borrows the clipboard to paste a phrase. The guard keeps what the person had there and
//! puts it back after, so nothing of Tyts's is left.
//!
//! One snapshot serves a run of actions close together: a second one would otherwise keep Tyts's
//! own text as "what was there". It goes back only while the clipboard still holds Tyts's doing:
//! a copy the person made meanwhile stays.
//!
//! So Tyts writes only over a change it knows, and looks at its number right before, on every
//! try. A Mac has no way to look and to write in one step: a copy made in that instant is lost.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

/// Changes of Tyts's own this many back are still known as its own.
const REMEMBERED: usize = 32;
/// Waits between tries while another program holds the clipboard: 930 ms in all.
const RETRY_MS: [u64; 5] = [30, 60, 120, 240, 480];
/// The same on quitting, which should not be felt: 210 ms in all.
const QUIT_RETRY_MS: [u64; 3] = [30, 60, 120];
/// The person copied something while Tyts was borrowing the clipboard: borrowed anew so many
/// times in all.
const BORROWS: u32 = 3;
/// A program that has read the pasted text finishes its paste within this.
pub const AFTER_READ_MS: u64 = 150;
/// The paste went nowhere: back after this at most.
pub const READ_WAIT_MS: u64 = 2500;

/// It could not go back: tried again after this.
const LATER_MS: u64 = 1000;

/// The system's clipboard.
pub trait Clipboard {
    type Saved;
    /// The number of the latest change.
    fn sequence(&self) -> i64;
    /// What is there, and the number of the change that put it there.
    fn snapshot(&mut self) -> Result<(Self::Saved, i64), Trouble>;
    /// In place of the change `over` alone. Gives the number of its own change, as `write_text`
    /// does: the person may copy something right after, and that is not Tyts's.
    fn restore(&mut self, saved: &Self::Saved, over: i64) -> Result<i64, Trouble>;
    fn write_text(&mut self, text: &str, to: To, over: i64) -> Result<i64, Trouble>;
    fn wait(&mut self, time: Duration);
}

/// What a text is put on the clipboard to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// To be pasted: only promised, and handed over when a program reads it. Marked for
    /// clipboard programs to leave out.
    Paste,
    /// To be there for a moment, marked too.
    Pass,
    /// To stay, as the person's own copy.
    Stay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Another program holds the clipboard: worth trying again.
    Held,
    /// The same, but the clipboard is already emptied, by the change of this number.
    Emptied(i64),
    /// Someone else has changed the clipboard: it is left as it is.
    Changed,
    /// The system does not let Tyts read it.
    Refused,
    /// Something there cannot be read, so it could not go back.
    Unreadable,
}

pub struct Guard<C: Clipboard> {
    clipboard: C,
    saved: Option<Saved<C::Saved>>,
    ours: VecDeque<i64>,
    paste: Option<Paste>,
    /// When what the person had goes back.
    due: Option<u64>,
    /// The putting back waits for the paste to be read.
    awaits_read: bool,
}

struct Saved<S> {
    content: S,
    sequence: i64,
}

/// The text written to paste.
#[derive(Default)]
struct Paste {
    pressed: bool,
    read: bool,
    /// The processes that asked for it before Ctrl+V.
    watchers: HashSet<u32>,
}

/// All times are of one clock, ms.
impl<C: Clipboard> Guard<C> {
    pub fn new(clipboard: C) -> Guard<C> {
        Guard {
            clipboard,
            saved: None,
            ours: VecDeque::new(),
            paste: None,
            due: None,
            awaits_read: false,
        }
    }

    pub fn clipboard(&self) -> &C {
        &self.clipboard
    }

    /// Before Tyts changes the clipboard: keeps what is there, unless what an earlier action
    /// kept still waits to go back.
    pub fn hold(&mut self) -> Result<(), Trouble> {
        self.cancel();
        if self.replaceable().is_some() {
            return Ok(());
        }
        // The person has copied something since: that is what goes back now.
        self.saved = None;
        let mut left = BORROWS;
        loop {
            left -= 1;
            match self.tried(&RETRY_MS, |guard| guard.clipboard.snapshot()) {
                Ok((content, sequence)) => {
                    self.saved = Some(Saved { content, sequence });
                    return Ok(());
                }
                Err(Trouble::Changed) if left > 0 => {}
                Err(trouble) => return Err(trouble),
            }
        }
    }

    /// Whether a run of Tyts's actions has the clipboard.
    pub fn holding(&self) -> bool {
        self.saved.is_some()
    }

    /// After `hold`. `paste`: to be pasted, which Tyts then presses (`pasted`). After an error
    /// `put_back`.
    pub fn write(&mut self, text: &str, paste: bool) -> Result<(), Trouble> {
        // Known before writing: a program may ask for the text while it is being announced.
        self.paste = paste.then(Paste::default);
        let to = if paste { To::Paste } else { To::Pass };
        let mut left = BORROWS;
        loop {
            left -= 1;
            let written = self.tried(&RETRY_MS, |guard| {
                let over = guard.replaceable().ok_or(Trouble::Changed)?;
                guard.clipboard.write_text(text, to, over)
            });
            match written {
                Ok(sequence) => {
                    self.own(sequence);
                    return Ok(());
                }
                Err(Trouble::Changed) if left > 0 => self.hold()?,
                Err(trouble) => return Err(trouble),
            }
        }
    }

    /// The person's own copy: in place of whatever is there, and what was kept never goes back
    /// over it. After an error that is still kept.
    pub fn copy(&mut self, text: &str) -> Result<(), Trouble> {
        let mut left = BORROWS;
        loop {
            left -= 1;
            let copied = self.tried(&RETRY_MS, |guard| {
                let over = guard.clipboard.sequence();
                guard.clipboard.write_text(text, To::Stay, over)
            });
            match copied {
                Ok(_) => {
                    self.paste = None;
                    self.forget();
                    return Ok(());
                }
                Err(Trouble::Changed) if left > 0 => {}
                Err(trouble) => return Err(trouble),
            }
        }
    }

    /// Ctrl+V was pressed for the text written: the next read of it is the paste.
    pub fn pasted(&mut self) {
        if let Some(paste) = &mut self.paste {
            paste.pressed = true;
        }
    }

    /// A program asks for the text written to paste: `reader`, when it is known, and `front`,
    /// the process in front. Whether it gets it. Before Ctrl+V nobody is pasting: the reader
    /// watches the clipboard and ignores the marks asking it not to. It gets nothing then and
    /// later, unless it is the program in front.
    pub fn read(&mut self, reader: Option<u32>, front: Option<u32>, now: u64) -> bool {
        let gets = self.lets_read(reader, front);
        if gets {
            self.was_read(now);
        }
        gets
    }

    /// The first half of `read`, for a system where the text is still to be handed over.
    pub fn lets_read(&mut self, reader: Option<u32>, front: Option<u32>) -> bool {
        // A text promised outside a paste is given to anyone.
        let Some(paste) = &mut self.paste else {
            return true;
        };
        if !paste.pressed {
            paste.watchers.extend(reader);
            return false;
        }
        reader == front || !reader.is_some_and(|r| paste.watchers.contains(&r))
    }

    /// The second half: the text is handed over.
    pub fn was_read(&mut self, now: u64) {
        if let Some(paste) = &mut self.paste
            && !paste.read
        {
            paste.read = true;
            if self.awaits_read {
                self.awaits_read = false;
                self.due = Some(now + AFTER_READ_MS);
            }
        }
    }

    /// Whether the text written to paste has been handed over.
    pub fn is_read(&self) -> bool {
        self.paste.as_ref().is_some_and(|paste| paste.read)
    }

    /// The clipboard as it is now is Tyts's doing: a copy it pressed in another program.
    pub fn claim(&mut self) {
        self.own(self.clipboard.sequence());
    }

    /// Whether the clipboard's latest change is Tyts's.
    pub fn is_ours(&self) -> bool {
        self.own_change().is_some()
    }

    /// The clipboard's latest change, if it is Tyts's.
    fn own_change(&self) -> Option<i64> {
        let latest = self.clipboard.sequence();
        self.ours.contains(&latest).then_some(latest)
    }

    /// The clipboard's latest change, if nothing is lost when it is written over: what it
    /// brought is kept, or it is Tyts's own.
    fn replaceable(&self) -> Option<i64> {
        let latest = self.clipboard.sequence();
        let saved = self.saved.as_ref()?;
        (saved.sequence == latest || self.ours.contains(&latest)).then_some(latest)
    }

    /// What the person had goes back in `ms`; without it, a moment after the pasted text is
    /// read, or at once when nothing was written to paste. Unless another action holds it first.
    pub fn release(&mut self, ms: Option<u64>, now: u64) {
        let unread = self.paste.as_ref().map(|paste| !paste.read);
        let wait = ms.unwrap_or(match unread {
            None => 0,
            Some(false) => AFTER_READ_MS,
            Some(true) => READ_WAIT_MS,
        });
        self.due = Some(now + wait);
        self.awaits_read = ms.is_none() && unread == Some(true);
    }

    /// When `tick` has something to do.
    pub fn due(&self) -> Option<u64> {
        self.due
    }

    pub fn tick(&mut self, now: u64) -> Result<(), Trouble> {
        if self.due.is_some_and(|due| now >= due) {
            self.put_back()
                .inspect_err(|_| self.due = Some(now + LATER_MS))?;
        }
        Ok(())
    }

    /// Forgets what was kept: the clipboard stays as it is.
    pub fn forget(&mut self) {
        self.cancel();
        self.saved = None;
    }

    /// Puts back what the person had, if the clipboard still holds Tyts's doing. After an error
    /// it is still kept.
    pub fn put_back(&mut self) -> Result<(), Trouble> {
        self.put_back_within(&RETRY_MS)
    }

    /// On quitting: what waits to go back goes back now.
    pub fn flush(&mut self) {
        // There is no one to tell, and no time to try more.
        let _ = self.put_back_within(&QUIT_RETRY_MS);
    }

    fn put_back_within(&mut self, pauses: &[u64]) -> Result<(), Trouble> {
        let Some(saved) = self.take() else {
            return Ok(());
        };
        let restored = self.tried(pauses, |guard| {
            let over = guard.own_change().ok_or(Trouble::Changed)?;
            guard.clipboard.restore(&saved.content, over)
        });
        match restored {
            Ok(sequence) => self.own(sequence),
            // Their new copy stays, and what was before it is not needed any more.
            Err(Trouble::Changed) => {}
            Err(trouble) => {
                self.saved = Some(saved);
                return Err(trouble);
            }
        }
        Ok(())
    }

    /// What was kept, when it should go back: not when nothing changed, nor when the latest
    /// change is not Tyts's.
    fn take(&mut self) -> Option<Saved<C::Saved>> {
        self.cancel();
        self.paste = None;
        let saved = self.saved.take()?;
        let changed = self.clipboard.sequence() != saved.sequence;
        (changed && self.is_ours()).then_some(saved)
    }

    fn tried<T>(
        &mut self,
        pauses: &[u64],
        mut work: impl FnMut(&mut Self) -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        let mut pauses = pauses.iter();
        loop {
            let trouble = match work(self) {
                Ok(done) => return Ok(done),
                Err(trouble) => trouble,
            };
            match trouble {
                Trouble::Held => {}
                Trouble::Emptied(sequence) => self.own(sequence),
                Trouble::Changed | Trouble::Refused | Trouble::Unreadable => return Err(trouble),
            }
            let Some(&ms) = pauses.next() else {
                return Err(trouble);
            };
            self.clipboard.wait(Duration::from_millis(ms));
        }
    }

    fn own(&mut self, sequence: i64) {
        self.ours.push_back(sequence);
        if self.ours.len() > REMEMBERED {
            self.ours.pop_front();
        }
    }

    fn cancel(&mut self) {
        self.due = None;
        self.awaits_read = false;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    /// A clipboard of one text, counting its changes as the system does.
    #[derive(Clone, Default)]
    struct Fake(Rc<State>);

    #[derive(Default)]
    struct State {
        text: RefCell<String>,
        sequence: Cell<i64>,
        busy: Cell<u32>,
        /// So many writes fail after they have emptied the clipboard.
        breaks: Cell<u32>,
        writes: Cell<u32>,
        waited: Cell<u64>,
        /// The person copies this right after the next writing of Tyts's.
        follows: RefCell<Option<String>>,
        /// The person copies these: one during each reading, each preparing of a write, each
        /// pause between tries.
        in_reading: RefCell<Vec<String>>,
        in_preparing: RefCell<Vec<String>>,
        in_pause: RefCell<Vec<String>>,
        unreadable: Cell<bool>,
        /// What the latest text was written to do.
        to: Cell<Option<To>>,
    }

    impl Fake {
        fn change(&self, text: &str) -> i64 {
            *self.0.text.borrow_mut() = text.into();
            self.0.sequence.set(self.0.sequence.get() + 1);
            self.0.sequence.get()
        }

        fn text(&self) -> String {
            self.0.text.borrow().clone()
        }

        fn copied(&self, copies: &RefCell<Vec<String>>) {
            if let Some(copy) = copies.borrow_mut().pop() {
                self.change(&copy);
            }
        }

        fn write(&self, text: &str, over: i64) -> Result<i64, Trouble> {
            self.copied(&self.0.in_preparing);
            if self.sequence() != over {
                return Err(Trouble::Changed);
            }
            if self.0.busy.get() > 0 {
                self.0.busy.set(self.0.busy.get() - 1);
                return Err(Trouble::Held);
            }
            if self.0.breaks.get() > 0 {
                self.0.breaks.set(self.0.breaks.get() - 1);
                return Err(Trouble::Emptied(self.change("")));
            }
            self.0.writes.set(self.0.writes.get() + 1);
            let ours = self.change(text);
            if let Some(theirs) = self.0.follows.borrow_mut().take() {
                self.change(&theirs);
            }
            Ok(ours)
        }
    }

    impl Clipboard for Fake {
        type Saved = String;

        fn sequence(&self) -> i64 {
            self.0.sequence.get()
        }

        fn snapshot(&mut self) -> Result<(String, i64), Trouble> {
            if self.0.unreadable.get() {
                return Err(Trouble::Refused);
            }
            let read = (self.text(), self.sequence());
            self.copied(&self.0.in_reading);
            if self.sequence() != read.1 {
                return Err(Trouble::Changed);
            }
            Ok(read)
        }

        fn restore(&mut self, saved: &String, over: i64) -> Result<i64, Trouble> {
            self.write(saved, over)
        }

        fn write_text(&mut self, text: &str, to: To, over: i64) -> Result<i64, Trouble> {
            self.0.to.set(Some(to));
            self.write(text, over)
        }

        fn wait(&mut self, time: Duration) {
            self.0
                .waited
                .set(self.0.waited.get() + time.as_millis() as u64);
            self.copied(&self.0.in_pause);
        }
    }

    fn start() -> (Fake, Guard<Fake>) {
        let clip = Fake::default();
        clip.change("mine");
        (clip.clone(), Guard::new(clip))
    }

    // The 13 cases of clipguard.test.ts.

    #[test]
    fn what_the_person_had_comes_back_after_a_paste() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", false).unwrap();
        assert_eq!(clip.text(), "translation");
        guard.release(Some(500), 0);
        guard.tick(499).unwrap();
        assert_eq!(clip.text(), "translation");
        guard.tick(500).unwrap();
        assert_eq!(clip.text(), "mine");
        assert!(guard.is_ours());
    }

    #[test]
    fn two_actions_close_together_keep_the_first_snapshot() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("ghbdtn", false).unwrap();
        guard.release(Some(500), 0);
        guard.tick(200).unwrap();
        guard.hold().unwrap();
        guard.write("привет", false).unwrap();
        guard.release(Some(500), 200);
        guard.tick(500).unwrap();
        assert_eq!(clip.text(), "привет");
        guard.tick(700).unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_copy_the_person_makes_meanwhile_stays() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", false).unwrap();
        guard.release(Some(500), 0);
        clip.change("their new copy");
        guard.tick(500).unwrap();
        assert_eq!(clip.text(), "their new copy");
        assert!(!guard.is_ours());
    }

    #[test]
    fn nothing_copied_writes_nothing() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.release(Some(0), 0);
        guard.tick(0).unwrap();
        assert_eq!(clip.0.writes.get(), 0);
        assert!(!guard.holding());
    }

    #[test]
    fn a_copy_tyts_pressed_is_claimed_and_taken_back() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        clip.change("the selection");
        guard.claim();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_clipboard_another_program_holds_is_tried_again() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        clip.0.busy.set(2);
        guard.write("translation", false).unwrap();
        assert_eq!(clip.text(), "translation");
        clip.0.busy.set(2);
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_paste_goes_back_a_moment_after_it_is_read_however_long_it_takes() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        guard.pasted();
        guard.release(None, 0);
        guard.tick(1500).unwrap();
        assert_eq!(clip.text(), "translation");
        assert!(guard.read(None, None, 1500));
        guard.tick(1500 + AFTER_READ_MS - 1).unwrap();
        assert_eq!(clip.text(), "translation");
        guard.tick(1500 + AFTER_READ_MS).unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_paste_read_before_the_release_goes_back_a_moment_after_the_release() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("https://example.com", true).unwrap();
        guard.pasted();
        assert!(guard.read(None, None, 0));
        guard.release(None, 100);
        guard.tick(100 + AFTER_READ_MS).unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_paste_never_read_goes_back_after_the_longest_wait() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        // A clipboard program, before Ctrl+V: it does not count.
        assert!(!guard.read(None, None, 0));
        guard.pasted();
        guard.release(None, 0);
        guard.tick(READ_WAIT_MS - 1).unwrap();
        assert_eq!(clip.text(), "translation");
        guard.tick(READ_WAIT_MS).unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_program_watching_the_clipboard_gets_nothing_unless_it_is_pasted_into() {
        let (clip, mut guard) = start();
        let (viber, editor) = (Some(18196), Some(4104));
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        assert!(!guard.read(viber, editor, 0));
        assert!(!guard.read(None, editor, 0));
        guard.pasted();
        guard.release(None, 0);
        assert!(!guard.read(viber, editor, 0));
        assert!(guard.read(editor, editor, 0));
        guard.tick(AFTER_READ_MS).unwrap();
        assert_eq!(clip.text(), "mine");

        // Pasting into Viber itself.
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        assert!(!guard.read(viber, viber, 1000));
        guard.pasted();
        assert!(guard.read(viber, viber, 1000));
    }

    #[test]
    fn nothing_written_to_paste_goes_back_at_once() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("a marker", false).unwrap();
        guard.release(None, 7);
        assert_eq!(guard.due(), Some(7));
        guard.tick(7).unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn a_copy_made_while_the_paste_is_awaited_stays() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        guard.pasted();
        guard.release(None, 0);
        // Their copy takes the promise away: no read comes.
        clip.change("their new copy");
        guard.tick(READ_WAIT_MS).unwrap();
        assert_eq!(clip.text(), "their new copy");
    }

    #[test]
    fn on_quitting_what_waits_goes_back_at_once_and_dropped_nothing_does() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", false).unwrap();
        guard.release(Some(500), 0);
        guard.flush();
        assert_eq!(clip.text(), "mine");
        assert_eq!(guard.due(), None);
        guard.tick(500).unwrap();
        assert_eq!(clip.0.writes.get(), 2);

        guard.hold().unwrap();
        clip.change("a snip");
        guard.forget();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "a snip");
        assert!(!guard.holding());
    }

    // Not in the old Tyts.

    #[test]
    fn a_copy_made_right_after_tyts_wrote_is_not_taken_for_its_own() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        *clip.0.follows.borrow_mut() = Some("their new copy".into());
        guard.write("translation", true).unwrap();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
    }

    #[test]
    fn a_clipboard_held_too_long_is_told_after_930_ms_and_stays_as_it_was() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        clip.0.busy.set(6);
        assert_eq!(guard.write("translation", true), Err(Trouble::Held));
        assert_eq!(clip.0.waited.get(), 930);
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "mine");
        assert_eq!(clip.0.writes.get(), 0);
    }

    #[test]
    fn a_writing_that_breaks_half_way_does_not_lose_what_the_person_had() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        clip.0.breaks.set(6);
        assert!(guard.write("translation", true).is_err());
        assert_eq!(clip.text(), "");
        // The first try to put it back breaks too.
        clip.0.breaks.set(1);
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "mine");
    }

    #[test]
    fn what_could_not_go_back_is_kept_and_goes_back_later() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", false).unwrap();
        guard.release(Some(500), 0);
        clip.0.busy.set(6);
        assert_eq!(guard.tick(500), Err(Trouble::Held));
        assert_eq!(clip.text(), "translation");
        assert_eq!(guard.due(), Some(500 + LATER_MS));
        guard.tick(500 + LATER_MS).unwrap();
        assert_eq!(clip.text(), "mine");
        assert_eq!(guard.due(), None);
    }

    #[test]
    fn a_clipboard_tyts_may_not_read_is_not_borrowed_and_not_waited_for() {
        let (clip, mut guard) = start();
        clip.0.unreadable.set(true);
        assert_eq!(guard.hold(), Err(Trouble::Refused));
        assert!(!guard.holding());
        assert_eq!(clip.0.waited.get(), 0);
        assert_eq!(clip.text(), "mine");
    }

    // The person's own copy through Tyts.

    #[test]
    fn a_copy_through_tyts_stays_and_is_what_goes_back_next_time() {
        let (clip, mut guard) = start();
        // What was there waits to go back.
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        assert_eq!(clip.0.to.get(), Some(To::Paste));
        guard.pasted();
        guard.release(None, 0);
        assert!(guard.read(None, None, 0));
        guard.copy("a phrase").unwrap();
        assert_eq!(clip.0.to.get(), Some(To::Stay));
        assert_eq!(guard.due(), None);
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "a phrase");
        assert!(!guard.is_ours());

        guard.hold().unwrap();
        guard.write("one more", true).unwrap();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "a phrase");
    }

    #[test]
    fn a_copy_through_tyts_is_tried_again_and_a_failed_one_loses_nothing() {
        let (clip, mut guard) = start();
        clip.0.busy.set(2);
        guard.copy("a phrase").unwrap();
        assert_eq!(clip.text(), "a phrase");

        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        clip.0.breaks.set(6);
        assert!(guard.copy("one more").is_err());
        assert!(guard.holding());
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "a phrase");
    }

    #[test]
    fn a_copy_through_tyts_comes_after_one_made_at_that_moment() {
        let (clip, mut guard) = start();
        *clip.0.in_preparing.borrow_mut() = copies(&["their new copy"]);
        guard.copy("a phrase").unwrap();
        assert_eq!(clip.text(), "a phrase");
    }

    // A copy of the person's is never written over once it can be seen.

    fn copies(texts: &[&str]) -> Vec<String> {
        texts.iter().rev().map(|t| t.to_string()).collect()
    }

    #[test]
    fn a_copy_made_between_two_pastes_is_what_goes_back() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("one", true).unwrap();
        guard.pasted();
        guard.release(None, 0);
        assert!(guard.read(None, None, 0));
        clip.change("their new copy");
        guard.hold().unwrap();
        guard.write("two", true).unwrap();
        assert_eq!(clip.text(), "two");
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
    }

    #[test]
    fn a_copy_made_while_the_clipboard_is_read_is_what_goes_back() {
        let (clip, mut guard) = start();
        *clip.0.in_reading.borrow_mut() = copies(&["their new copy"]);
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
        // It was seen at once, not after a pause.
        assert_eq!(clip.0.waited.get(), 0);
    }

    #[test]
    fn a_copy_made_while_the_text_is_prepared_is_what_goes_back() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        *clip.0.in_preparing.borrow_mut() = copies(&["their new copy"]);
        guard.write("translation", true).unwrap();
        assert_eq!(clip.text(), "translation");
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
    }

    #[test]
    fn a_clipboard_that_keeps_changing_is_given_up() {
        let (clip, mut guard) = start();
        *clip.0.in_reading.borrow_mut() = copies(&["1", "2", "3", "4"]);
        assert_eq!(guard.hold(), Err(Trouble::Changed));
        assert_eq!(clip.text(), "3");

        let (clip, mut guard) = start();
        guard.hold().unwrap();
        *clip.0.in_preparing.borrow_mut() = copies(&["1", "2", "3", "4"]);
        assert_eq!(guard.write("translation", true), Err(Trouble::Changed));
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "3");
        assert_eq!(clip.0.writes.get(), 0);
    }

    #[test]
    fn a_copy_made_between_two_tries_of_the_writing_is_what_goes_back() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        clip.0.breaks.set(1);
        *clip.0.in_pause.borrow_mut() = copies(&["their new copy"]);
        guard.write("translation", true).unwrap();
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
    }

    #[test]
    fn a_copy_made_between_two_tries_of_the_putting_back_stays() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        clip.0.breaks.set(1);
        *clip.0.in_pause.borrow_mut() = copies(&["their new copy"]);
        guard.put_back().unwrap();
        assert_eq!(clip.text(), "their new copy");
        assert!(!guard.holding());
    }

    #[test]
    fn on_quitting_it_is_tried_a_few_times_and_not_for_long() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        clip.0.busy.set(2);
        clip.0.breaks.set(1);
        guard.flush();
        assert_eq!(clip.text(), "mine");
        assert_eq!(clip.0.waited.get(), 210);

        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        clip.0.waited.set(0);
        clip.0.busy.set(99);
        guard.flush();
        assert_eq!(clip.0.waited.get(), 210);
    }

    #[test]
    fn a_copy_made_between_two_tries_on_quitting_stays() {
        let (clip, mut guard) = start();
        guard.hold().unwrap();
        guard.write("translation", true).unwrap();
        clip.0.breaks.set(1);
        *clip.0.in_pause.borrow_mut() = copies(&["their new copy"]);
        guard.flush();
        assert_eq!(clip.text(), "their new copy");
    }
}
