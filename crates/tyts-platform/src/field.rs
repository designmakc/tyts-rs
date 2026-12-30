//! Whether the keyboard is in a password field.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread;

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
    static ASKER: LazyLock<Asker> = LazyLock::new(|| Asker::start(sys::field_kind));
    ASKER.ask(Box::new(answered));
}

type Answered = Box<dyn FnOnce(FieldKind) + Send>;

struct Asker {
    tell: Mutex<Sender<Answered>>,
    busy: Arc<AtomicBool>,
}

impl Asker {
    fn start(ask: impl Fn() -> FieldKind + Send + 'static) -> Asker {
        let (tell, questions) = channel::<Answered>();
        let busy = Arc::new(AtomicBool::new(false));
        let done = busy.clone();
        // Without the thread the questions go nowhere, and `ask` answers itself.
        let _ = thread::Builder::new()
            .name("tyts-field".into())
            .spawn(move || {
                for answered in questions {
                    let kind = catch_unwind(AssertUnwindSafe(&ask)).unwrap_or(FieldKind::Unknown);
                    // Before the answer: that may bring the next question.
                    done.store(false, Ordering::Release);
                    let _ = catch_unwind(AssertUnwindSafe(|| answered(kind)));
                }
            });
        Asker {
            tell: Mutex::new(tell),
            busy,
        }
    }

    fn ask(&self, answered: Answered) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return answered(FieldKind::Unknown);
        }
        let tell = self.tell.lock().unwrap_or_else(PoisonError::into_inner);
        let sent = tell.send(answered);
        drop(tell);
        if let Err(refused) = sent {
            self.busy.store(false, Ordering::Release);
            (refused.0)(FieldKind::Unknown);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use super::*;

    fn ask(asker: &Asker) -> Receiver<(FieldKind, bool)> {
        let (tell, told) = channel();
        let caller = thread::current().id();
        asker.ask(Box::new(move |kind| {
            let _ = tell.send((kind, thread::current().id() == caller));
        }));
        told
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn it_is_asked_on_a_thread_of_its_own() {
        let asker = Asker::start(|| FieldKind::Password);
        for _ in 0..3 {
            let answer = ask(&asker).recv_timeout(SOON);
            assert_eq!(answer, Ok((FieldKind::Password, false)));
        }
    }

    #[test]
    fn a_question_during_another_is_not_waited_for() {
        let (go_on, waits) = channel::<()>();
        let asker = Asker::start(move || {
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
        let asker = Asker::start(|| panic!("a test"));
        for _ in 0..2 {
            let answer = ask(&asker).recv_timeout(SOON);
            assert_eq!(answer, Ok((FieldKind::Unknown, false)));
        }
        let asker = Asker::start(|| FieldKind::Plain);
        asker.ask(Box::new(|_| panic!("a test")));
        let answered = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            ask(&asker).recv_timeout(SOON) == Ok((FieldKind::Plain, false))
        });
        assert!(answered);
    }
}
