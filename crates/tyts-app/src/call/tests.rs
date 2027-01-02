use super::*;
use std::fmt;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tempfile::TempDir;
use tyts_calls::{Calls, Kind, NoSource, Note, State, Track, Why};

const SECOND: Duration = Duration::from_secs(1);

impl fmt::Debug for Does {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Does::AskMicrophone(number) => write!(f, "ask {number}"),
            Does::Start(wanted) => write!(f, "start {} {:?}", wanted.number, wanted.app),
            Does::Pause => write!(f, "pause"),
            Does::Resume => write!(f, "resume"),
            Does::Stop => write!(f, "stop"),
            Does::Discard => write!(f, "discard"),
            Does::LookForProgram(number) => write!(f, "look {number}"),
            Does::ConsentSeen => write!(f, "consent"),
            Does::Transcribe(job) => write!(f, "transcribe {}", job.id),
            Does::Remove(id) => write!(f, "remove {id}"),
            Does::Missed(_) => write!(f, "missed"),
            Does::Changed(id) => write!(f, "changed {id}"),
            Does::Quit => write!(f, "quit"),
        }
    }
}

fn said(does: &[Does]) -> Vec<String> {
    does.iter().map(|d| format!("{d:?}")).collect()
}

struct Desk {
    _folder: TempDir,
    calls: Calls,
    caller: Caller,
    now: Instant,
}

impl Desk {
    /// The queue is not ready yet.
    fn early(consent_seen: bool) -> Desk {
        let folder = tempfile::tempdir().unwrap();
        Desk {
            calls: Calls::new(folder.path().join("calls")),
            _folder: folder,
            caller: Caller::new(consent_seen),
            now: Instant::now(),
        }
    }

    fn new() -> Desk {
        let mut d = Desk::early(true);
        assert!(d.ready().is_empty());
        d
    }

    /// It records call "a" with the number 1.
    fn recording() -> Desk {
        let mut d = Desk::new();
        assert_eq!(d.key(&[]), ["ask 1"]);
        assert_eq!(said(&d.caller.may_start(1)), ["start 1 None"]);
        assert_eq!(d.began(1, "a"), ["changed a"]);
        d
    }

    fn ready(&mut self) -> Vec<String> {
        let queue = Queue::start(&self.calls);
        said(&self.caller.ready(queue, self.now))
    }

    /// The key, and the answer who holds the microphone.
    fn key(&mut self, programs: &[&str]) -> Vec<String> {
        let does = said(&self.caller.key(self.now));
        let number = self.caller.looked;
        if does != [format!("look {number}")] {
            return does;
        }
        said(&self.caller.programs(number, &users(programs), self.now))
    }

    fn began(&mut self, number: u64, id: &str) -> Vec<String> {
        self.told(number, Recorded::Began { id: id.into() })
    }

    fn saved(&mut self, number: u64, id: &str, why: Why) -> Vec<String> {
        let id = id.into();
        self.told(number, Recorded::Ended(Ended::Saved { id, why }))
    }

    fn told(&mut self, number: u64, what: Recorded) -> Vec<String> {
        said(&self.caller.told(number, what, self.now))
    }

    fn stage(&self) -> Option<PanelStage> {
        match self.caller.shown(self.now)? {
            Shown::Call { panel, .. } => Some(panel.stage),
            Shown::MayQuit => None,
        }
    }

    fn note(&self) -> Option<Note> {
        match self.caller.shown(self.now)? {
            Shown::Call { panel, .. } => Some(panel.note),
            Shown::MayQuit => None,
        }
    }

    /// "Quit", when it is not asked again.
    fn keeps_open(&mut self) -> bool {
        let does = self.caller.may_quit(self.now);
        assert!(does.as_ref().is_none_or(Vec::is_empty));
        does.is_some()
    }

    fn asks_to_quit(&self) -> bool {
        self.caller.shown(self.now) == Some(Shown::MayQuit)
    }

    fn waiting(&self) -> String {
        let call = self.calls.create(Kind::Call, "", None).unwrap();
        let waits = |c: &mut tyts_calls::Call| c.state = State::Waiting;
        self.calls.change(&call.id, waits).unwrap().id
    }
}

fn users(programs: &[&str]) -> Vec<MicUser> {
    let user = |name: &&str| MicUser {
        pid: 0,
        name: (*name).into(),
        titles: vec![],
    };
    programs.iter().map(user).collect()
}

#[test]
fn the_key_records_and_stops_and_the_call_is_transcribed() {
    let mut d = Desk::recording();
    assert!(d.caller.busy() && d.caller.awake());
    assert_eq!(d.caller.recording(), Some("a"));
    assert_eq!(d.stage(), Some(PanelStage::Recording));
    // Nobody is asked anything to stop.
    assert_eq!(said(&d.caller.key(d.now)), ["stop"]);
    assert_eq!(d.stage(), Some(PanelStage::Saving));
    assert_eq!(d.saved(1, "a", Why::Asked), ["transcribe a", "changed a"]);
    assert!(!d.caller.busy() && !d.caller.awake());
    assert_eq!(d.caller.shown(d.now), None);
    assert_eq!(d.caller.transcribing(), Some(("a", 0.0)));
    assert_eq!(said(&d.caller.progress(0.5)), ["changed a"]);
    assert_eq!(d.caller.transcribing(), Some(("a", 0.5)));
    assert_eq!(said(&d.caller.transcribed()), ["changed a"]);
    assert_eq!(d.caller.transcribing(), None);
}

#[test]
fn a_recording_is_named_by_the_one_call_program_at_the_microphone() {
    for (programs, start) in [
        (&["zoom.us", "Safari"][..], r#"start 1 Some("Zoom")"#),
        (&["zoom.us", "Discord"], "start 1 None"),
        (&["Safari"], "start 1 None"),
    ] {
        let mut d = Desk::new();
        assert_eq!(d.key(programs), ["ask 1"]);
        assert_eq!(said(&d.caller.may_start(1)), [start]);
    }
}

#[test]
fn a_late_word_of_the_program_begins_nothing_more() {
    let mut d = Desk::new();
    assert_eq!(said(&d.caller.key(d.now)), ["look 1"]);
    let mut answer = |number| said(&d.caller.programs(number, &[], d.now));
    // The time is over; then the system answers too.
    assert_eq!(answer(1), ["ask 1"]);
    assert!(answer(1).is_empty());

    // Pressed twice: nothing is recorded, and the answer to the first is not taken for a third's.
    let mut d = Desk::new();
    assert_eq!(said(&d.caller.key(d.now)), ["look 1"]);
    assert!(d.caller.key(d.now).is_empty());
    assert!(d.caller.programs(1, &[], d.now).is_empty());
    assert_eq!(said(&d.caller.key(d.now)), ["look 2"]);
    assert!(d.caller.programs(1, &[], d.now).is_empty());
    assert_eq!(said(&d.caller.programs(2, &[], d.now)), ["ask 1"]);
}

#[test]
fn the_first_recording_waits_for_the_consent() {
    let mut d = Desk::early(false);
    d.ready();
    assert!(d.key(&["zoom.us"]).is_empty());
    assert_eq!(d.stage(), Some(PanelStage::Consent));
    assert!(!d.caller.busy());
    assert!(d.caller.answer(false, d.now).is_empty());
    assert_eq!(d.caller.shown(d.now), None);

    d.key(&["zoom.us"]);
    assert_eq!(said(&d.caller.answer(true, d.now)), ["consent", "ask 1"]);
    assert_eq!(said(&d.caller.may_start(1)), [r#"start 1 Some("Zoom")"#]);
}

#[test]
fn a_recording_waits_until_the_calls_are_put_in_order() {
    let mut d = Desk::early(true);
    assert!(d.key(&[]).is_empty());
    assert_eq!(d.stage(), Some(PanelStage::Starting));
    assert_eq!(d.ready(), ["ask 1"]);
    assert_eq!(said(&d.caller.may_start(1)), ["start 1 None"]);
    assert!(d.caller.may_start(1).is_empty(), "once");
}

#[test]
fn one_stopped_before_it_began_never_begins() {
    for is_ready in [false, true] {
        let mut d = Desk::early(true);
        if is_ready {
            d.ready();
        }
        d.key(&[]);
        assert!(d.caller.key(d.now).is_empty());
        assert!(!d.caller.busy());
        assert_eq!(d.caller.shown(d.now), None);
        assert!(is_ready || d.ready().is_empty());
        // The person answers the system only now.
        assert!(d.caller.may_start(1).is_empty());
        assert_eq!(d.key(&[]), ["ask 2"]);
        assert_eq!(said(&d.caller.may_start(2)), ["start 2 None"]);
    }
}

#[test]
fn what_was_left_at_the_last_end_is_transcribed_in_its_order() {
    let mut d = Desk::early(true);
    let (first, second) = (d.waiting(), d.waiting());
    assert_eq!(d.ready(), [format!("transcribe {first}")]);
    let next = [format!("changed {first}"), format!("transcribe {second}")];
    assert_eq!(said(&d.caller.transcribed()), next);
}

#[test]
fn a_recording_does_not_wait_for_the_call_being_transcribed() {
    let mut d = Desk::early(true);
    let old = d.waiting();
    d.ready();
    assert_eq!(d.key(&[]), ["ask 1"]);
    assert_eq!(said(&d.caller.may_start(1)), ["start 1 None"]);
    d.began(1, "a");
    d.caller.stop(d.now);
    assert_eq!(d.saved(1, "a", Why::Asked), ["changed a"]);
    // And the next one begins at once.
    assert_eq!(d.key(&[]), ["ask 2"]);
    let next = [format!("changed {old}"), "transcribe a".into()];
    assert_eq!(said(&d.caller.transcribed()), next);
}

#[test]
fn a_call_is_stopped_before_it_is_deleted() {
    // Recorded.
    let mut d = Desk::recording();
    assert_eq!(said(&d.caller.delete("a", d.now)), ["discard"]);
    let nothing = Recorded::Ended(Ended::Nothing);
    assert_eq!(d.told(1, nothing), ["changed a"]);
    // The recorder had saved it already.
    let mut d = Desk::recording();
    d.caller.delete("a", d.now);
    assert_eq!(d.saved(1, "a", Why::Asked), ["remove a", "changed a"]);

    // Transcribed.
    let mut d = Desk::early(true);
    let id = d.waiting();
    let queue = Queue::start(&d.calls);
    let does = d.caller.ready(queue, d.now);
    let [Does::Transcribe(job)] = &does[..] else {
        panic!("{does:?}");
    };
    assert!(d.caller.delete(&id, d.now).is_empty());
    assert!(job.cancel.load(Ordering::SeqCst));
    assert_eq!(said(&d.caller.transcribed()), [format!("remove {id}")]);

    // Neither.
    let mut d = Desk::new();
    assert_eq!(said(&d.caller.delete("b", d.now)), ["remove b"]);
}

#[test]
fn what_is_wanted_of_a_call_before_the_queue_is_there_is_done_then() {
    let mut d = Desk::early(true);
    let (gone, failed) = (d.waiting(), d.waiting());
    let fails = |c: &mut tyts_calls::Call| c.state = State::Failed;
    d.calls.change(&failed, fails).unwrap();
    assert!(d.caller.delete(&gone, d.now).is_empty());
    assert!(d.caller.again(&failed).is_empty());
    let does = [
        format!("remove {gone}"),
        format!("changed {failed}"),
        format!("transcribe {failed}"),
    ];
    assert_eq!(d.ready(), does);
}

#[test]
fn a_call_is_transcribed_again() {
    let mut d = Desk::new();
    let id = d.waiting();
    let does = said(&d.caller.again(&id));
    assert_eq!(does, [format!("changed {id}"), format!("transcribe {id}")]);
}

#[test]
fn a_call_is_recorded_by_itself_unless_something_is_in_the_way() {
    let mut d = Desk::new();
    let zoom = users(&["zoom.us"]);
    assert!(!d.caller.watches());
    d.caller.settings(CallAuto::Record, &[], d.now);
    assert!(d.caller.watches());
    let mut look = |after: u32, blocked| {
        let now = d.now + after * SECOND;
        said(&d.caller.look(Some(&zoom), blocked, now))
    };
    assert!(look(0, None).is_empty());
    assert!(look(10, Some("a phrase is said")).is_empty());
    assert_eq!(look(15, None), ["ask 1"]);
    // Turned off, no one is looked for.
    let mut d = Desk::new();
    d.caller.settings(CallAuto::Ask, &[], d.now);
    d.caller.settings(CallAuto::Off, &[], d.now);
    assert!(!d.caller.watches());
}

#[test]
fn nothing_begins_by_itself_while_tyts_quits() {
    let mut d = Desk::new();
    let zoom = users(&["zoom.us"]);
    d.caller.settings(CallAuto::Record, &[], d.now);
    d.caller.look(Some(&zoom), None, d.now);
    d.caller.leave();
    let later = d.now + 15 * SECOND;
    assert!(d.caller.look(Some(&zoom), None, later).is_empty());
    assert!(!d.caller.busy());
}

#[test]
fn quitting_asks_while_a_call_is_recorded() {
    let mut d = Desk::new();
    assert!(!d.keeps_open(), "there is no recording");

    let mut d = Desk::recording();
    d.caller.hide(d.now);
    assert!(d.keeps_open());
    assert!(d.asks_to_quit());
    // Not to quit.
    assert!(d.caller.quit(false, d.now).is_empty());
    assert_eq!(d.stage(), Some(PanelStage::Recording));

    d.keeps_open();
    assert!(!d.caller.waits_to_quit());
    assert_eq!(said(&d.caller.quit(true, d.now)), ["stop"]);
    assert!(d.caller.waits_to_quit() && d.keeps_open());
    assert_eq!(d.stage(), Some(PanelStage::Saving));
    // Transcribed or not, it is on the disk.
    let does = d.saved(1, "a", Why::Asked);
    assert_eq!(does, ["transcribe a", "quit", "changed a"]);
    assert!(!d.keeps_open());
}

#[test]
fn quitting_waits_for_the_last_word_only_so_long() {
    let mut d = Desk::recording();
    assert!(d.caller.waited().is_empty());
    d.keeps_open();
    assert!(d.caller.waited().is_empty(), "the person has not answered");
    d.caller.quit(true, d.now);
    assert_eq!(said(&d.caller.waited()), ["quit"]);
    assert!(!d.keeps_open());
    let does = d.saved(1, "a", Why::Asked);
    assert_eq!(does, ["transcribe a", "changed a"], "it quits once");
}

#[test]
fn a_recording_that_is_saved_or_not_begun_is_not_asked_about_for_long() {
    // Being saved: Tyts quits after it without a question.
    let mut d = Desk::recording();
    d.caller.stop(d.now);
    d.caller.hide(d.now);
    assert!(d.keeps_open() && d.caller.waits_to_quit());
    assert!(!d.asks_to_quit());
    assert!(d.saved(1, "a", Why::Asked).contains(&"quit".into()));
    // Waiting to begin.
    let mut d = Desk::early(true);
    d.key(&[]);
    assert!(d.keeps_open() && d.asks_to_quit());
    assert_eq!(said(&d.caller.quit(true, d.now)), ["quit"]);
    assert!(d.ready().is_empty() && d.caller.may_start(1).is_empty());
    // Paused.
    let mut d = Desk::recording();
    assert_eq!(said(&d.caller.pause(d.now)), ["pause"]);
    assert!(!d.caller.awake());
    assert!(d.keeps_open() && d.asks_to_quit());
    assert_eq!(said(&d.caller.quit(true, d.now)), ["stop"]);
}

#[test]
fn a_recording_that_ends_by_itself_takes_the_question_away() {
    let mut d = Desk::recording();
    d.keeps_open();
    assert_eq!(
        d.saved(1, "a", Why::SpaceOver),
        ["transcribe a", "changed a"]
    );
    assert_eq!(d.note(), Some(Note::SpaceOver));
    assert!(d.caller.quit(true, d.now).is_empty(), "a late answer");
    assert!(!d.keeps_open());
}

#[test]
fn tyts_that_leaves_begins_no_more_work() {
    let mut d = Desk::early(true);
    let id = d.waiting();
    let queue = Queue::start(&d.calls);
    let does = d.caller.ready(queue, d.now);
    let [Does::Transcribe(job)] = &does[..] else {
        panic!("{does:?}");
    };
    d.caller.leave();
    assert!(job.cancel.load(Ordering::SeqCst));
    d.waiting();
    assert_eq!(said(&d.caller.transcribed()), [format!("changed {id}")]);

    // It leaves before the queue is there.
    let mut d = Desk::early(true);
    d.waiting();
    d.caller.leave();
    assert!(d.ready().is_empty());
}

#[test]
fn every_failure_is_told_and_the_next_recording_may_begin() {
    let sources = [NoSource::NotAllowed, NoSource::Failed];
    for (ended, note) in [
        (Ended::NoSources(sources), Note::NoSources(sources)),
        (Ended::NoSpace, Note::NoSpace),
        (Ended::Disk(std::io::ErrorKind::Other), Note::Disk),
    ] {
        let mut d = Desk::new();
        d.key(&[]);
        d.caller.may_start(1);
        assert!(d.told(1, Recorded::Ended(ended)).is_empty());
        assert_eq!((d.stage(), d.note()), (Some(PanelStage::Over), Some(note)));
        assert_eq!(d.key(&[]), ["ask 2"]);
        assert_eq!(said(&d.caller.may_start(2)), ["start 2 None"]);
    }
    let mut d = Desk::recording();
    d.told(1, Recorded::Missing(Track::Computer, NoSource::NotAllowed));
    let note = Note::NoComputer(NoSource::NotAllowed);
    assert_eq!(d.note(), Some(note));
}

#[test]
fn the_answer_to_an_earlier_question_begins_no_later_recording() {
    let mut d = Desk::new();
    assert_eq!(d.key(&[]), ["ask 1"]);
    d.caller.stop(d.now);
    assert_eq!(d.key(&[]), ["ask 2"]);
    assert!(d.caller.may_start(1).is_empty());
    assert_eq!(d.stage(), Some(PanelStage::Starting));
    assert_eq!(said(&d.caller.may_start(2)), ["start 2 None"]);
}

#[test]
fn to_quit_once_more_is_an_answer() {
    for pause in [false, true] {
        let mut d = Desk::recording();
        if pause {
            d.caller.pause(d.now);
        }
        assert!(d.keeps_open() && d.asks_to_quit());
        assert_eq!(said(&d.caller.may_quit(d.now).unwrap()), ["stop"]);
        assert!(d.caller.waits_to_quit());
        // And again: it is being saved already, and not for longer than it may take.
        assert!(d.keeps_open() && d.caller.waits_to_quit());
        assert_eq!(said(&d.caller.waited()), ["quit"]);
        assert!(!d.keeps_open());
    }
    // Nothing has begun yet.
    let mut d = Desk::early(true);
    d.key(&[]);
    assert!(d.keeps_open());
    assert_eq!(said(&d.caller.may_quit(d.now).unwrap()), ["quit"]);
    assert!(!d.keeps_open());
}

/// The note, and whether it can be hidden. None: there is no panel.
fn seen(d: &Desk) -> Option<(Note, bool)> {
    match d.caller.shown(d.now)? {
        Shown::Call { panel, hides } => Some((panel.note, hides)),
        Shown::MayQuit => None,
    }
}

#[test]
fn without_an_icon_the_line_of_a_recording_stays() {
    let mut d = Desk::recording();
    d.caller.hide(d.now);
    assert_eq!(seen(&d), None, "the icon tells of it");

    let mut d = Desk::new();
    d.caller.has_icon = false;
    d.key(&[]);
    assert_eq!(said(&d.caller.appeared()), ["ask 1"]);
    assert_eq!(seen(&d), Some((Note::Nothing, false)));
    d.caller.hide(d.now);
    assert_eq!(seen(&d), Some((Note::Nothing, false)));
    d.caller.may_start(1);
    d.began(1, "a");
    let failed = NoSource::Failed;
    d.told(1, Recorded::Missing(Track::Microphone, failed));
    assert_eq!(seen(&d), Some((Note::NoMicrophone(failed), true)));
    // The note alone goes.
    d.caller.hide(d.now);
    assert_eq!(d.stage(), Some(PanelStage::Recording));
    assert_eq!(seen(&d), Some((Note::Nothing, false)));
    // Something new is told, and "Open" shows all of it again.
    d.told(1, Recorded::Missing(Track::Computer, failed));
    assert_eq!(seen(&d), Some((Note::NoComputer(failed), true)));
    d.caller.hide(d.now);
    d.caller.show();
    assert_eq!(seen(&d), Some((Note::NoComputer(failed), true)));

    // What went wrong closes, and the next recording hides nothing.
    d.caller.hide(d.now);
    d.saved(1, "a", Why::SpaceOver);
    assert_eq!(seen(&d), Some((Note::SpaceOver, true)));
    d.caller.hide(d.now);
    assert_eq!(seen(&d), None);
}

#[test]
fn without_an_icon_the_seconds_left_do_not_bring_the_note_back() {
    let mut d = Desk::recording();
    d.caller.has_icon = false;
    let start = d.now;
    let mut at = |seconds, hide| {
        d.now = start + seconds * SECOND;
        d.caller.tick(d.now);
        if hide {
            d.caller.hide(d.now);
        }
        seen(&d).unwrap().0
    };
    assert_eq!(at(605, false), Note::StillThere { left: 55 });
    assert_eq!(at(606, true), Note::Nothing);
    assert_eq!(at(607, false), Note::Nothing);
}

#[test]
fn without_an_icon_a_recording_begins_only_under_a_panel_that_is_seen() {
    let mut d = Desk::early(true);
    d.caller.has_icon = false;
    d.key(&[]);
    assert!(d.ready().is_empty());
    assert!(d.caller.needs_panel(d.now));
    assert_eq!(said(&d.caller.appeared()), ["ask 1"]);
    assert!(d.caller.appeared().is_empty(), "once");
    assert_eq!(said(&d.caller.may_start(1)), ["start 1 None"]);
    d.began(1, "a");
    d.caller.stop(d.now);
    d.saved(1, "a", Why::Asked);

    // The next one waits for its own panel.
    d.caller.gone();
    assert!(d.key(&[]).is_empty());
    assert_eq!(said(&d.caller.appeared()), ["ask 2"]);

    // The queue comes last.
    let mut d = Desk::early(true);
    d.caller.has_icon = false;
    d.key(&[]);
    assert!(d.caller.appeared().is_empty());
    assert_eq!(d.ready(), ["ask 1"]);

    // The panel stands already, with the question.
    let mut d = Desk::early(false);
    d.caller.has_icon = false;
    d.ready();
    d.key(&[]);
    assert!(d.caller.appeared().is_empty());
    assert_eq!(said(&d.caller.answer(true, d.now)), ["consent", "ask 1"]);
}

#[test]
fn nothing_is_recorded_without_an_icon_and_a_panel() {
    // Not begun: it never begins, and that is told until a panel is seen.
    let mut d = Desk::new();
    d.caller.has_icon = false;
    d.key(&[]);
    assert!(d.caller.unseen(d.now).is_empty());
    assert!(!d.caller.busy() && d.caller.untold);
    assert!(d.caller.may_start(1).is_empty());
    d.key(&[]);
    assert!(d.caller.untold);
    assert_eq!(said(&d.caller.appeared()), ["ask 2"]);
    assert!(!d.caller.untold);

    // Going on, or paused: stopped and saved, and asked for once.
    for pause in [false, true] {
        let mut d = Desk::recording();
        d.caller.has_icon = false;
        if pause {
            d.caller.pause(d.now);
        }
        assert_eq!(said(&d.caller.unseen(d.now)), ["stop"]);
        assert!(d.caller.untold && !d.caller.needs_panel(d.now));
        assert!(d.caller.unseen(d.now).is_empty());
        let does = d.saved(1, "a", Why::Asked);
        assert_eq!(does, ["transcribe a", "changed a"]);
    }

    // A question nobody sees goes, and the key asks again.
    let mut d = Desk::early(false);
    d.caller.has_icon = false;
    d.ready();
    d.key(&[]);
    assert!(d.caller.unseen(d.now).is_empty());
    assert_eq!(d.caller.shown(d.now), None);
    d.key(&[]);
    assert_eq!(d.stage(), Some(PanelStage::Consent));
}

#[test]
fn a_call_that_could_not_be_told_of_does_not_begin_by_itself_again() {
    let mut d = Desk::new();
    d.caller.has_icon = false;
    let zoom = users(&["zoom.us"]);
    d.caller.settings(CallAuto::Record, &[], d.now);
    for seconds in (0..60).step_by(5) {
        let now = d.now + seconds * SECOND;
        assert!(d.caller.look(Some(&zoom), None, now).is_empty());
        assert_eq!(d.caller.busy(), seconds == 10);
        d.caller.unseen(now);
        assert!(!d.caller.busy());
    }
}

#[test]
fn with_an_icon_only_the_question_before_quitting_must_be_seen() {
    let mut d = Desk::recording();
    assert!(!d.caller.needs_panel(d.now));
    assert!(d.caller.unseen(d.now).is_empty());
    assert_eq!(d.stage(), Some(PanelStage::Recording));

    for has_icon in [true, false] {
        let mut d = Desk::recording();
        d.caller.has_icon = has_icon;
        d.keeps_open();
        assert!(d.caller.needs_panel(d.now));
        assert_eq!(said(&d.caller.unseen(d.now)), ["stop"]);
        assert!(d.caller.waits_to_quit());
        assert!(d.saved(1, "a", Why::Asked).contains(&"quit".into()));
    }
}

#[test]
fn a_note_goes_the_way_of_a_call_and_not_beside_one() {
    let mut d = Desk::new();
    let does = d.caller.note(d.now);
    assert_eq!(said(&does), ["ask 1"]);
    let does = d.caller.may_start(1);
    assert!(matches!(&does[..], [Does::Start(wanted)] if wanted.kind == Kind::Note));
    d.began(1, "a");
    d.told(1, Recorded::Level(0.3));
    let (panel, level) = d.caller.recorded(d.now).unwrap();
    assert_eq!((panel.kind, level), (Kind::Note, 0.3));
    assert!(d.caller.note(d.now).is_empty(), "one at a time");
    // The key stops it and begins no call.
    assert_eq!(d.key(&[]), ["stop"]);
    assert!(d.caller.note(d.now).is_empty(), "it is being saved");
    let does = d.saved(1, "a", Why::Asked);
    assert_eq!(does, ["transcribe a", "changed a"]);
    assert_eq!(d.caller.recorded(d.now), None);

    let mut d = Desk::recording();
    assert!(d.caller.note(d.now).is_empty());
    assert_eq!(d.caller.recorded(d.now).unwrap().0.kind, Kind::Call);

    // The key was pressed just before: the note is the later wish.
    let mut d = Desk::new();
    assert_eq!(said(&d.caller.key(d.now)), ["look 1"]);
    assert_eq!(said(&d.caller.note(d.now)), ["ask 1"]);
    assert!(d.caller.programs(1, &users(&["Zoom"]), d.now).is_empty());
    assert_eq!(d.caller.recorded(d.now).unwrap().0.kind, Kind::Note);
}

#[test]
fn the_panel_of_a_note_comes_when_there_is_something_to_say() {
    let note = |has_icon| {
        let mut d = Desk::new();
        d.caller.has_icon = has_icon;
        d.caller.note(d.now);
        d.caller.appeared();
        d.caller.may_start(1);
        d.began(1, "a");
        d
    };
    let mut d = note(true);
    assert_eq!(d.caller.shown(d.now), None);
    let start = d.now;
    d.now = start + 601 * SECOND;
    d.caller.tick(d.now);
    assert_eq!(d.note(), Some(Note::StillThere { left: 59 }));
    // Hidden, it goes on, and the page still knows of it.
    d.caller.hide(d.now);
    assert_eq!(d.caller.shown(d.now), None);
    assert!(d.caller.recorded(d.now).is_some());
    d.told(1, Recorded::Ended(Ended::NoSpace));
    assert_eq!(d.note(), Some(Note::NoSpace));

    let mut d = note(true);
    assert!(d.keeps_open() && d.asks_to_quit());
    assert_eq!(said(&d.caller.quit(true, d.now)), ["stop"]);
    assert!(d.saved(1, "a", Why::Asked).contains(&"quit".into()));

    // Nothing else tells of it.
    let d = note(false);
    assert_eq!(seen(&d), Some((Note::Nothing, false)));
    let mut d = Desk::new();
    d.caller.has_icon = false;
    assert!(d.caller.note(d.now).is_empty(), "the panel first");
    assert!(d.caller.needs_panel(d.now));
    d.caller.unseen(d.now);
    assert!(!d.caller.busy() && d.caller.untold);
}
