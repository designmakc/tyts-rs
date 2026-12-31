//! Whether the keyboard is in a password field.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread;

#[cfg(any(windows, test))]
use crate::PasteError;
#[cfg(windows)]
use crate::paste::Place;
use crate::sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Password,
    Plain,
    /// The program in front does not say, or not in time.
    Unknown,
}

/// Asks the program in front, on a thread of its own: it may take a quarter of a second, and
/// longer if that program hangs. While an earlier question waits, the answer to a new one is
/// `Unknown` at once, on the caller's own thread.
///
/// On a Mac every field is a password while any program has the system's secure input on.
pub fn ask_field(answered: impl FnOnce(FieldKind) + Send + 'static) {
    static ASKER: LazyLock<Asker<(), FieldKind>> =
        LazyLock::new(|| Asker::start(|()| sys::field_kind(), || FieldKind::Unknown));
    ASKER.ask((), Box::new(answered));
}

/// Asks the field with the keyboard for the text selected in it, in the same way but on another
/// thread. None is also no answer, and a password field. `Moved` when the keyboard is not in
/// `place` by then.
#[cfg(windows)]
pub(crate) fn ask_selection(place: Place) -> std::sync::mpsc::Receiver<Selected> {
    static ASKER: LazyLock<Asker<Place, Selected>> =
        LazyLock::new(|| Asker::start(|place| sys::selected_text(&place), || Ok(None)));
    let (tell, told) = channel();
    let answered = move |text| {
        let _ = tell.send(text); // no one waits any more
    };
    ASKER.ask(place, Box::new(answered));
    told
}

#[cfg(any(windows, test))]
pub(crate) type Selected = Result<Option<String>, PasteError>;

/// Finds the field with the keyboard and reads its text, each only while the person `is_there`. The
/// field of another window is not read, and a text is not told when they have left meanwhile.
#[cfg(any(windows, test))]
pub(crate) fn read_there<F>(
    is_there: impl Fn() -> bool,
    field: impl FnOnce() -> Option<F>,
    text: impl FnOnce(F) -> Option<String>,
) -> Selected {
    let still = || {
        if is_there() {
            Ok(())
        } else {
            Err(PasteError::Moved)
        }
    };
    still()?;
    let field = field();
    still()?;
    let text = field.and_then(text);
    still()?;
    Ok(text)
}

type Answered<T> = Box<dyn FnOnce(T) + Send>;

/// `Q`: what is asked about.
struct Asker<Q, T> {
    tell: Mutex<Sender<(Q, Answered<T>)>>,
    busy: Arc<AtomicBool>,
    unknown: fn() -> T,
}

impl<Q: Send + 'static, T: 'static> Asker<Q, T> {
    /// `unknown`: the answer when there is none.
    fn start(ask: impl Fn(Q) -> T + Send + 'static, unknown: fn() -> T) -> Asker<Q, T> {
        let (tell, questions) = channel::<(Q, Answered<T>)>();
        let busy = Arc::new(AtomicBool::new(false));
        let done = busy.clone();
        // Without the thread the questions go nowhere, and `ask` answers itself.
        let _ = thread::Builder::new()
            .name("tyts-field".into())
            .spawn(move || {
                for (about, answered) in questions {
                    let answer =
                        catch_unwind(AssertUnwindSafe(|| ask(about))).unwrap_or_else(|_| unknown());
                    // Before the answer: that may bring the next question.
                    done.store(false, Ordering::Release);
                    let _ = catch_unwind(AssertUnwindSafe(|| answered(answer)));
                }
            });
        Asker {
            tell: Mutex::new(tell),
            busy,
            unknown,
        }
    }

    fn ask(&self, about: Q, answered: Answered<T>) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return answered((self.unknown)());
        }
        let tell = self.tell.lock().unwrap_or_else(PoisonError::into_inner);
        let sent = tell.send((about, answered));
        drop(tell);
        if let Err(refused) = sent {
            self.busy.store(false, Ordering::Release);
            let (_, answered) = refused.0;
            answered((self.unknown)());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use super::*;

    fn start(ask: impl Fn() -> FieldKind + Send + 'static) -> Asker<(), FieldKind> {
        Asker::start(move |()| ask(), || FieldKind::Unknown)
    }

    fn ask(asker: &Asker<(), FieldKind>) -> Receiver<(FieldKind, bool)> {
        let (tell, told) = channel();
        let caller = thread::current().id();
        let answered = move |kind| {
            let _ = tell.send((kind, thread::current().id() == caller));
        };
        asker.ask((), Box::new(answered));
        told
    }

    /// What was done, by a person who leaves before the step of this number. A step is a look at
    /// where they are, or a question.
    fn read(leaves: u32) -> (Selected, Vec<&'static str>) {
        let (steps, done) = (Cell::new(0), RefCell::new(vec![]));
        let step = || steps.replace(steps.get() + 1);
        let told = read_there(
            || step() < leaves,
            || {
                step();
                done.borrow_mut().push("field");
                Some(7)
            },
            |field| {
                step();
                done.borrow_mut().push("text");
                (field == 7).then(|| "text".into())
            },
        );
        (told, done.into_inner())
    }

    #[test]
    fn the_field_of_another_window_is_not_read() {
        assert_eq!(read(9), (Ok(Some("text".into())), vec!["field", "text"]));
        assert_eq!(read(0), (Err(PasteError::Moved), vec![]));
        // While the field was being looked for: it may be that of the other window.
        for leaves in [1, 2] {
            assert_eq!(read(leaves), (Err(PasteError::Moved), vec!["field"]));
        }
        for leaves in [3, 4] {
            let told = (Err(PasteError::Moved), vec!["field", "text"]);
            assert_eq!(read(leaves), told);
        }
    }

    #[test]
    fn no_field_is_no_text() {
        let told = read_there(|| true, || None::<()>, |()| Some("text".into()));
        assert_eq!(told, Ok(None));
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn it_is_asked_on_a_thread_of_its_own() {
        let asker = start(|| FieldKind::Password);
        for _ in 0..3 {
            let answer = ask(&asker).recv_timeout(SOON);
            assert_eq!(answer, Ok((FieldKind::Password, false)));
        }
    }

    #[test]
    fn a_question_during_another_is_not_waited_for() {
        let (go_on, waits) = channel::<()>();
        let asker = start(move || {
            waits.recv().unwrap();
            FieldKind::Plain
        });
        let first = ask(&asker);
        assert_eq!(ask(&asker).try_recv(), Ok((FieldKind::Unknown, true)));
        assert!(first.try_recv().is_err());
        go_on.send(()).unwrap();
        assert_eq!(first.recv_timeout(SOON), Ok((FieldKind::Plain, false)));
        // And the next one is asked again.
        go_on.send(()).unwrap();
        assert_eq!(
            ask(&asker).recv_timeout(SOON),
            Ok((FieldKind::Plain, false))
        );
    }

    #[test]
    fn a_panic_is_no_answer_and_does_not_end_the_asking() {
        let asker = start(|| panic!("a test"));
        for _ in 0..2 {
            let answer = ask(&asker).recv_timeout(SOON);
            assert_eq!(answer, Ok((FieldKind::Unknown, false)));
        }
        let asker = start(|| FieldKind::Plain);
        asker.ask((), Box::new(|_| panic!("a test")));
        let answered = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            ask(&asker).recv_timeout(SOON) == Ok((FieldKind::Plain, false))
        });
        assert!(answered);
    }
}
