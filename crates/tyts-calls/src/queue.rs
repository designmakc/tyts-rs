//! Which calls wait to be transcribed, and which one is. The work is done elsewhere, where the speech model is.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Calls, State};

/// A call to transcribe now.
#[derive(Clone)]
pub struct Job {
    pub id: String,
    /// Once it is true, `go_on` of `transcribe` is to say `false`.
    pub cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<String>,
    now: Option<Now>,
    leaving: bool,
}

struct Now {
    job: Job,
    share: f64,
    /// The person deleted the call meanwhile.
    delete: bool,
}

impl Queue {
    /// What was left at the last end of the program, the oldest first. Before anything is recorded: a recording
    /// that was broken off is put in order here.
    pub fn start(calls: &Calls) -> Queue {
        let found = calls.recover();
        let mut queue = Queue::default();
        let calls = calls.list().into_iter().rev();
        for call in calls.filter(|call| call.state == State::Waiting) {
            queue.waiting.push_back(call.id);
        }
        // Another program may have had one just now, and then it is `Failed` in the list.
        for id in found.iter().rev() {
            queue.add(id);
        }
        queue
    }

    pub fn add(&mut self, id: &str) {
        if !self.has(id) {
            self.waiting.push_back(id.to_string());
        }
    }

    /// Transcribes a call once more.
    pub fn again(&mut self, calls: &Calls, id: &str) -> io::Result<()> {
        if !self.has(id) {
            calls.change(id, |call| call.state = State::Waiting)?;
            self.add(id);
        }
        Ok(())
    }

    /// The next one, when none is being transcribed.
    pub fn take(&mut self) -> Option<Job> {
        if self.leaving || self.now.is_some() {
            return None;
        }
        let job = Job {
            id: self.waiting.pop_front()?,
            cancel: Arc::default(),
        };
        self.now = Some(Now {
            job: job.clone(),
            share: 0.0,
            delete: false,
        });
        Some(job)
    }

    pub fn progress(&mut self, share: f64) {
        if let Some(now) = &mut self.now {
            now.share = share;
        }
    }

    /// The call being transcribed, and how much of it is done, 0 to 1.
    pub fn now(&self) -> Option<(&str, f64)> {
        self.now
            .as_ref()
            .map(|now| (now.job.id.as_str(), now.share))
    }

    /// `transcribe` has returned, whatever it said. The call to delete now, when the person wanted that.
    pub fn ended(&mut self) -> Option<String> {
        let now = self.now.take()?;
        now.delete.then_some(now.job.id)
    }

    /// The person deletes a call. True: it may be deleted at once. False: it is being transcribed; `ended` gives
    /// it when that is over.
    pub fn remove(&mut self, id: &str) -> bool {
        self.waiting.retain(|waiting| waiting != id);
        match &mut self.now {
            Some(now) if now.job.id == id => {
                now.delete = true;
                now.job.cancel.store(true, Ordering::SeqCst);
                false
            }
            _ => true,
        }
    }

    /// Tyts ends: what is not done goes on at the next start.
    pub fn leave(&mut self) {
        self.leaving = true;
        if let Some(now) = &self.now {
            now.job.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn has(&self, id: &str) -> bool {
        self.now.as_ref().is_some_and(|now| now.job.id == id)
            || self.waiting.iter().any(|waiting| waiting == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, Track, TrackWriter};
    use std::time::Duration;

    fn call(calls: &Calls, state: State) -> String {
        let id = calls.create(Kind::Call, "t", None).unwrap().id;
        let file = calls.track(&id, Track::Microphone).unwrap();
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &[0.1; 1600]).unwrap();
        drop(track);
        calls.change(&id, |call| call.state = state).unwrap();
        id
    }

    #[test]
    fn a_start_takes_up_what_was_left_from_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Calls::new(dir.path().join("calls"));
        let states = [
            State::Waiting,
            State::Done,
            State::Recording,
            State::Failed,
            State::Transcribing,
        ];
        let ids = states.map(|state| call(&calls, state));
        let mut queue = Queue::start(&calls);
        for id in [&ids[0], &ids[2], &ids[4]] {
            assert_eq!(&queue.take().unwrap().id, id);
            assert_eq!(queue.ended(), None);
        }
        assert!(queue.take().is_none());
    }

    #[test]
    fn one_at_a_time_and_each_once() {
        let mut queue = Queue::default();
        for id in ["a", "b", "a"] {
            queue.add(id);
        }
        assert_eq!(queue.take().unwrap().id, "a");
        queue.add("a");
        assert!(queue.take().is_none());
        queue.progress(0.5);
        assert_eq!(queue.now(), Some(("a", 0.5)));
        assert_eq!(queue.ended(), None);
        assert_eq!(queue.now(), None);
        assert_eq!(queue.ended(), None);
        assert_eq!(queue.take().unwrap().id, "b");
        assert_eq!(queue.now(), Some(("b", 0.0)));
        queue.ended();
        assert!(queue.take().is_none());
    }

    #[test]
    fn a_waiting_call_is_deleted_at_once_and_the_one_at_work_after_it_stops() {
        let mut queue = Queue::default();
        for id in ["a", "b", "c"] {
            queue.add(id);
        }
        let job = queue.take().unwrap();
        assert!(queue.remove("b") && queue.remove("elsewhere"));
        assert!(!job.cancel.load(Ordering::SeqCst));
        assert!(!queue.remove("a"));
        assert!(job.cancel.load(Ordering::SeqCst));
        assert_eq!(queue.ended().as_deref(), Some("a"));
        let job = queue.take().unwrap();
        assert_eq!(
            (job.id.as_str(), job.cancel.load(Ordering::SeqCst)),
            ("c", false)
        );
    }

    #[test]
    fn a_done_call_is_transcribed_again() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Calls::new(dir.path().join("calls"));
        let id = call(&calls, State::Done);
        let mut queue = Queue::start(&calls);
        assert!(queue.take().is_none());
        queue.again(&calls, &id).unwrap();
        assert!(calls.list()[0].state == State::Waiting);
        assert_eq!(queue.take().unwrap().id, id);
        // It is at work already: its state is not touched.
        calls
            .change(&id, |c| c.state = State::Transcribing)
            .unwrap();
        queue.again(&calls, &id).unwrap();
        assert!(calls.list()[0].state == State::Transcribing);
        assert!(queue.again(&calls, "2026-01-01_000000").is_err());
    }

    #[test]
    fn at_the_end_of_the_program_the_work_stops_and_nothing_is_deleted() {
        let mut queue = Queue::default();
        queue.add("a");
        queue.add("b");
        let job = queue.take().unwrap();
        queue.leave();
        assert!(job.cancel.load(Ordering::SeqCst));
        assert_eq!(queue.ended(), None);
        assert!(queue.take().is_none());
    }
}
