use super::*;

const ID: &str = "2026-01-01_120000";

struct Bench {
    desk: CallDesk,
    now: Instant,
}

/// The person knows about the consent.
fn bench() -> Bench {
    Bench {
        desk: CallDesk::new(true),
        now: Instant::now(),
    }
}

fn new_person() -> Bench {
    Bench {
        desk: CallDesk::new(false),
        ..bench()
    }
}

fn user(name: &str) -> MicUser {
    MicUser {
        pid: 7,
        name: name.into(),
        titles: Vec::new(),
    }
}

fn started(todo: &[CallDo]) -> &Wanted {
    let mut starts = todo.iter().filter_map(|d| match d {
        CallDo::Start(wanted) => Some(wanted),
        _ => None,
    });
    let start = starts.next().expect("no start");
    assert!(starts.next().is_none());
    start
}

impl Bench {
    fn pass(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
    }

    /// The seconds go by one after another.
    fn wait(&mut self, seconds: u64) -> Vec<CallDo> {
        let mut todo = Vec::new();
        for _ in 0..seconds {
            self.pass(1);
            todo.extend(self.desk.tick(self.now));
        }
        todo
    }

    fn told(&mut self, what: Recorded) -> Vec<CallDo> {
        self.desk.told(self.desk.number, what, self.now)
    }

    fn began(&mut self, missing: Option<(Track, NoSource)>) {
        let id = ID.to_string();
        assert_eq!(self.told(Recorded::Began { id }), []);
        if let Some((track, why)) = missing {
            assert_eq!(self.told(Recorded::Missing(track, why)), []);
        }
    }

    fn saved(&mut self, why: Why) -> Vec<CallDo> {
        let id = ID.to_string();
        self.told(Recorded::Ended(Ended::Saved { id, why }))
    }

    /// The person records.
    fn record(&mut self) {
        let todo = self.desk.toggle(None, self.now);
        assert_eq!(todo.len(), 1);
        started(&todo);
        self.began(None);
    }

    fn panel(&self) -> Panel {
        self.desk.panel(self.now).expect("no panel")
    }

    fn stage(&self) -> PanelStage {
        self.panel().stage
    }

    fn note(&self) -> Note {
        self.panel().note
    }

    fn hidden(&self) -> bool {
        self.desk.panel(self.now).is_none()
    }

    /// Looks every 5 s for this long.
    fn look(&mut self, users: &[MicUser], seconds: u64) -> Vec<CallDo> {
        let mut todo = Vec::new();
        for _ in 0..=seconds / 5 {
            todo.extend(self.desk.look(Some(users), None, self.now));
            self.pass(5);
        }
        todo
    }

    fn mode(&mut self, mode: CallAuto) -> Vec<CallDo> {
        self.desk.settings(mode, &[], self.now)
    }

    /// A recording that began with a call.
    fn itself(&mut self) {
        self.mode(CallAuto::Record);
        let todo = self.look(&[user("zoom.us")], 10);
        assert_eq!(started(&todo).app, Some("Zoom"));
        self.began(None);
    }
}

#[test]
fn a_recording_from_the_key_to_the_queue() {
    let mut b = bench();
    assert!(b.hidden() && !b.desk.busy() && !b.desk.awake() && b.desk.wake().is_none());
    let todo = b.desk.toggle(Some("Zoom"), b.now);
    let wanted = started(&todo);
    assert_eq!((wanted.app, &wanted.title), (Some("Zoom"), &None));
    let starting = Panel {
        kind: Kind::Call,
        stage: PanelStage::Starting,
        seconds: 0,
        live: false,
        note: Note::Nothing,
    };
    assert_eq!(b.panel(), starting);
    assert!(b.desk.busy() && b.desk.awake() && b.desk.recording().is_none());
    b.pass(3);
    b.began(None);
    assert_eq!(b.desk.recording(), Some(ID));
    b.wait(75);
    let recording = Panel {
        kind: Kind::Call,
        stage: PanelStage::Recording,
        seconds: 75,
        live: true,
        // Nothing was heard of the others.
        note: Note::Silent,
    };
    assert_eq!(b.panel(), recording);
    assert_eq!(b.desk.toggle(None, b.now), [CallDo::Stop]);
    b.pass(2);
    let saving = Panel {
        kind: Kind::Call,
        stage: PanelStage::Saving,
        seconds: 75,
        live: false,
        note: Note::Nothing,
    };
    assert_eq!(b.panel(), saving);
    assert!(b.desk.busy() && b.desk.wake().is_none());
    assert_eq!(b.saved(Why::Asked), [CallDo::Transcribe(ID.into())]);
    assert!(b.hidden() && !b.desk.busy());
}

#[test]
fn a_second_recording_does_not_begin_before_the_first_is_saved() {
    let mut b = bench();
    b.record();
    b.desk.stop(b.now);
    assert_eq!(b.desk.toggle(None, b.now), []);
    assert_eq!(
        (b.desk.stop(b.now), b.desk.discard(b.now)),
        (vec![], vec![])
    );
    b.mode(CallAuto::Record);
    let todo = b.look(&[user("zoom.us")], 30);
    assert!(todo.iter().all(|d| matches!(d, CallDo::Missed(_))));
    assert_eq!(b.stage(), PanelStage::Saving);
    let first = b.desk.number;
    b.saved(Why::Asked);
    b.record();
    // A late word of the first is nothing to the second.
    let late = Recorded::Ended(Ended::Nothing);
    assert_eq!(b.desk.told(first, late, b.now), []);
    assert_eq!(b.stage(), PanelStage::Recording);
}

#[test]
fn stopped_while_it_begins() {
    let mut b = bench();
    b.desk.toggle(None, b.now);
    assert_eq!(b.desk.toggle(None, b.now), [CallDo::Stop]);
    // The recorder had begun just before it heard of it.
    b.began(None);
    assert_eq!((b.stage(), b.panel().seconds), (PanelStage::Saving, 0));
    assert_eq!(b.told(Recorded::Ended(Ended::Nothing)), []);
    assert!(b.hidden() && !b.desk.busy());
}

#[test]
fn the_time_stands_in_a_pause() {
    let mut b = bench();
    b.record();
    assert_eq!(b.desk.resume(b.now), []);
    b.wait(10);
    assert_eq!(b.desk.pause(b.now), [CallDo::Pause]);
    assert_eq!(b.desk.pause(b.now), []);
    assert_eq!(b.wait(3600), []);
    let paused = Panel {
        kind: Kind::Call,
        stage: PanelStage::Paused,
        seconds: 10,
        live: false,
        note: Note::Nothing,
    };
    assert_eq!(b.panel(), paused);
    assert!(b.desk.busy() && !b.desk.awake() && b.desk.wake().is_none());
    assert_eq!(b.desk.resume(b.now), [CallDo::Resume]);
    // The hour of the pause was not silence.
    assert_eq!(b.wait(5), []);
    assert_eq!((b.panel().seconds, b.stage()), (15, PanelStage::Recording));
    b.desk.pause(b.now);
    assert_eq!(b.desk.stop(b.now), [CallDo::Stop]);
    assert_eq!(b.panel().seconds, 15);
}

#[test]
fn the_panel_wakes_when_its_second_changes() {
    let mut b = bench();
    b.record();
    let start = b.now;
    assert_eq!(b.desk.wake(), Some(start + SECOND));
    // Late, the next one is on time again.
    b.now += Duration::from_millis(1300);
    b.desk.tick(b.now);
    assert_eq!(b.desk.wake(), Some(start + SECOND * 2));
}

#[test]
fn after_ten_silent_minutes_it_asks_and_then_stops() {
    let mut b = bench();
    b.record();
    b.told(Recorded::Heard(Track::Computer));
    b.desk.hide();
    assert_eq!(b.wait(599), []);
    assert!(b.hidden());
    b.wait(1);
    assert_eq!(b.note(), Note::StillThere { left: 60 });
    b.wait(10);
    assert_eq!(b.note(), Note::StillThere { left: 50 });
    // Hidden again, it stays so.
    b.desk.hide();
    b.wait(5);
    assert!(b.hidden());
    b.desk.show();
    b.desk.go_on(b.now);
    assert_eq!(b.note(), Note::Nothing);
    b.wait(601);
    assert_eq!(b.note(), Note::StillThere { left: 59 });
    b.told(Recorded::Heard(Track::Microphone));
    assert_eq!(b.note(), Note::Nothing);
    assert_eq!(b.wait(660), [CallDo::Stop]);
    assert_eq!(b.saved(Why::Asked), [CallDo::Transcribe(ID.into())]);
}

#[test]
fn others_not_heard_in_the_first_minute() {
    let mut b = bench();
    b.record();
    b.desk.hide();
    b.told(Recorded::Heard(Track::Microphone));
    b.wait(59);
    assert!(b.hidden());
    b.wait(1);
    assert_eq!(b.note(), Note::Silent);
    b.told(Recorded::Heard(Track::Computer));
    assert_eq!(b.note(), Note::Nothing);
    // Heard once, their silence is their own.
    b.wait(300);
    assert_eq!(b.note(), Note::Nothing);
}

#[test]
fn a_side_that_is_missing_or_lost_is_said() {
    let mut b = bench();
    b.desk.toggle(None, b.now);
    b.began(Some((Track::Computer, NoSource::NeedsNewer)));
    b.wait(100);
    assert_eq!(b.note(), Note::NoComputer(NoSource::NeedsNewer));
    // The question is more important: nobody else would hear that the recording stops.
    b.wait(500);
    assert_eq!(b.note(), Note::StillThere { left: 60 });

    let mut b = bench();
    b.desk.toggle(None, b.now);
    b.began(Some((Track::Microphone, NoSource::NotAllowed)));
    assert_eq!(b.note(), Note::NoMicrophone(NoSource::NotAllowed));
    b.wait(60);
    assert_eq!(b.note(), Note::Silent);

    let mut b = bench();
    b.record();
    b.desk.hide();
    b.told(Recorded::Missing(Track::Computer, NoSource::NeedsNewer));
    assert_eq!(b.stage(), PanelStage::Recording);
    assert_eq!(b.note(), Note::NoComputer(NoSource::NeedsNewer));

    let mut b = bench();
    b.record();
    b.desk.hide();
    b.told(Recorded::Lost(Track::Computer));
    assert_eq!(b.note(), Note::NoComputer(NoSource::Failed));
    assert_eq!(b.stage(), PanelStage::Recording);
}

#[test]
fn what_went_wrong_stays_until_it_is_seen() {
    let both = [NoSource::Failed, NoSource::NotAllowed];
    for (ended, note) in [
        (Ended::NoSources(both), Note::NoSources(both)),
        (Ended::NoSpace, Note::NoSpace),
        (Ended::Disk(std::io::ErrorKind::NotFound), Note::Disk),
    ] {
        let mut b = bench();
        b.desk.toggle(None, b.now);
        b.desk.hide();
        assert_eq!(b.told(Recorded::Ended(ended)), []);
        assert_eq!((b.stage(), b.note()), (PanelStage::Over, note));
        assert!(!b.desk.busy());
        b.wait(3600);
        assert_eq!(b.stage(), PanelStage::Over);
        b.desk.hide();
        assert!(b.hidden());
        b.desk.show();
        assert!(b.hidden());
    }
    for (why, note) in [
        (Why::SpaceOver, Note::SpaceOver),
        (Why::SourcesLost, Note::SourcesLost),
        (Why::Disk(std::io::ErrorKind::Other), Note::Disk),
    ] {
        let mut b = bench();
        b.record();
        assert_eq!(b.saved(why), [CallDo::Transcribe(ID.into())]);
        assert_eq!((b.stage(), b.note()), (PanelStage::Over, note));
        // The next recording takes its place.
        b.record();
        assert_eq!(b.stage(), PanelStage::Recording);
    }
}

#[test]
fn the_first_recording_reminds_of_the_consent() {
    let mut b = new_person();
    assert_eq!(b.desk.toggle(Some("Zoom"), b.now), []);
    assert_eq!((b.stage(), b.desk.busy()), (PanelStage::Consent, false));
    assert_eq!(b.desk.toggle(None, b.now), []);
    assert_eq!(b.desk.answer(false, b.now), []);
    assert!(b.hidden());
    b.desk.toggle(None, b.now);
    b.desk.hide();
    assert_eq!(b.desk.answer(true, b.now), []);
    b.desk.toggle(Some("Zoom"), b.now);
    let todo = b.desk.answer(true, b.now);
    assert_eq!(todo[0], CallDo::ConsentSeen);
    assert_eq!(started(&todo).app, Some("Zoom"));
    b.desk.stop(b.now);
    b.told(Recorded::Ended(Ended::Nothing));
    // Once.
    b.record();
}

#[test]
fn a_call_that_would_start_by_itself_asks_the_first_time() {
    let mut b = new_person();
    b.mode(CallAuto::Record);
    assert_eq!(b.look(&[user("zoom.us")], 10), []);
    let asks = PanelStage::Asks {
        app: "Zoom",
        consent: true,
    };
    assert_eq!(b.stage(), asks);
    let todo = b.desk.answer(true, b.now);
    assert_eq!(todo[0], CallDo::ConsentSeen);
    started(&todo);
    b.began(None);
    assert_eq!(b.note(), Note::StartedItself);
    // While the consent is asked for by the key, no call begins.
    let mut b = new_person();
    b.mode(CallAuto::Record);
    b.desk.toggle(None, b.now);
    let todo = b.look(&[user("zoom.us")], 30);
    assert!(matches!(&todo[..], [CallDo::Missed(_)]));
    assert_eq!(b.stage(), PanelStage::Consent);
}

#[test]
fn a_call_is_asked_about_and_the_answer_holds() {
    let mut b = bench();
    b.mode(CallAuto::Ask);
    assert_eq!(b.look(&[user("zoom.us")], 10), []);
    let asks = PanelStage::Asks {
        app: "Zoom",
        consent: false,
    };
    assert_eq!((b.stage(), b.desk.busy()), (asks, false));
    assert_eq!(b.desk.answer(false, b.now), []);
    assert!(b.hidden());
    assert_eq!(b.look(&[user("zoom.us")], 60), []);
    assert!(b.hidden());
    // The next call, answered by nobody: the question goes with it.
    b.look(&[], 30);
    b.look(&[user("zoom.us")], 10);
    assert_eq!(b.stage(), asks);
    b.look(&[], 30);
    assert!(b.hidden());
    assert_eq!(b.desk.answer(true, b.now), []);
}

#[test]
fn a_question_goes_at_once_when_the_person_records_or_turns_it_off() {
    let mut b = bench();
    b.mode(CallAuto::Ask);
    b.look(&[user("zoom.us")], 10);
    let todo = b.desk.toggle(None, b.now);
    assert_eq!(started(&todo).app, Some("Zoom"));
    b.began(None);
    assert_eq!(b.desk.answer(true, b.now), []);
    // Begun by the person, it does not end with the call.
    assert_eq!(b.look(&[], 60), []);
    assert_eq!(b.stage(), PanelStage::Recording);

    let mut b = bench();
    b.mode(CallAuto::Ask);
    b.look(&[user("zoom.us")], 10);
    assert_eq!(b.mode(CallAuto::Off), []);
    assert!(b.hidden());
    assert_eq!(b.desk.answer(true, b.now), []);
}

#[test]
fn a_recording_that_began_itself_ends_with_the_call_even_paused_or_turned_off() {
    let mut b = bench();
    assert!(!b.desk.looks());
    b.itself();
    assert_eq!(b.note(), Note::StartedItself);
    b.wait(70);
    b.told(Recorded::Heard(Track::Computer));
    b.desk.pause(b.now);
    b.mode(CallAuto::Off);
    assert!(b.desk.looks());
    assert_eq!(b.look(&[], 30), [CallDo::Stop]);
    assert!(!b.desk.looks());
}

#[test]
fn shorter_than_a_minute_only_what_ended_by_itself_is_deleted() {
    let mut b = bench();
    b.itself();
    b.wait(10);
    assert_eq!(b.look(&[], 20), [CallDo::Discard]);
    assert_eq!(b.told(Recorded::Ended(Ended::Nothing)), []);
    assert!(b.hidden());

    let mut b = bench();
    b.itself();
    b.wait(10);
    assert_eq!(b.desk.stop(b.now), [CallDo::Stop]);

    let mut b = bench();
    b.itself();
    assert_eq!(b.desk.discard(b.now), [CallDo::Discard]);
    b.told(Recorded::Ended(Ended::Nothing));
    // Not again for the same call.
    assert_eq!(b.look(&[user("zoom.us")], 60), []);
}

#[test]
fn a_call_that_cannot_be_recorded_is_tried_once() {
    let mut b = bench();
    b.mode(CallAuto::Record);
    started(&b.look(&[user("zoom.us")], 10));
    b.told(Recorded::Ended(Ended::NoSpace));
    assert_eq!(b.look(&[user("zoom.us")], 60), []);
    assert_eq!(b.note(), Note::NoSpace);
}

#[test]
fn deleting_the_call_being_recorded_stops_it_first() {
    let mut b = bench();
    b.record();
    let other = "2025-01-01_120000";
    assert_eq!(
        b.desk.delete(other, b.now),
        [CallDo::Delete(other.to_string())]
    );
    assert_eq!(b.desk.delete(ID, b.now), [CallDo::Discard]);
    assert_eq!(b.told(Recorded::Ended(Ended::Nothing)), []);

    // It was being saved already.
    b.record();
    b.desk.stop(b.now);
    assert_eq!(b.desk.delete(ID, b.now), []);
    assert_eq!(b.saved(Why::Asked), [CallDo::Delete(ID.into())]);
    assert_eq!(b.desk.delete(ID, b.now), [CallDo::Delete(ID.into())]);
}

#[test]
fn a_note_begins_without_a_question_and_goes_into_the_queue() {
    let mut b = new_person();
    let todo = b.desk.note(b.now);
    assert_eq!(todo.len(), 1);
    let wanted = started(&todo);
    assert!(wanted.kind == Kind::Note && wanted.app.is_none() && wanted.title.is_none());
    b.began(None);
    assert_eq!(
        (b.panel().kind, b.stage()),
        (Kind::Note, PanelStage::Recording)
    );
    b.told(Recorded::Level(0.3));
    assert_eq!(b.desk.level(), 0.3);
    b.desk.pause(b.now);
    b.told(Recorded::Level(0.3));
    assert_eq!(b.desk.level(), 0.0);
    b.desk.resume(b.now);
    // Of others there are none, so they are not missed.
    for _ in 0..90 {
        b.wait(1);
        b.told(Recorded::Heard(Track::Microphone));
    }
    assert_eq!(b.note(), Note::Nothing);
    b.told(Recorded::Level(0.3));
    assert_eq!(b.desk.stop(b.now), [CallDo::Stop]);
    assert_eq!(b.desk.level(), 0.0);
    assert_eq!(b.saved(Why::Asked), [CallDo::Transcribe(ID.into())]);
    // The consent is still to be reminded of.
    b.desk.toggle(None, b.now);
    assert_eq!(b.stage(), PanelStage::Consent);
}

#[test]
fn a_note_and_a_call_are_not_recorded_at_once() {
    let mut b = bench();
    b.record();
    assert_eq!(b.desk.note(b.now), []);
    assert_eq!(b.panel().kind, Kind::Call);
    b.desk.stop(b.now);
    assert_eq!(b.desk.note(b.now), [], "it is being saved");
    b.saved(Why::Asked);

    b.mode(CallAuto::Record);
    b.desk.note(b.now);
    b.began(None);
    let todo = b.look(&[user("zoom.us")], 60);
    assert!(
        !todo.iter().any(|d| matches!(d, CallDo::Start(_))),
        "{todo:?}"
    );
    assert_eq!(b.panel().kind, Kind::Note);
    // The key of the calls ends it and saves it.
    assert_eq!(b.desk.toggle(None, b.now), [CallDo::Stop]);
}

#[test]
fn a_note_left_alone_asks_and_stops_and_its_trouble_is_its_own() {
    let mut b = bench();
    b.desk.note(b.now);
    b.began(None);
    assert_eq!(b.wait(601), []);
    assert!(matches!(b.note(), Note::StillThere { .. }));
    assert_eq!(b.wait(60), [CallDo::Stop]);
    b.saved(Why::SpaceOver);
    let over = b.panel();
    assert_eq!((over.kind, over.note), (Kind::Note, Note::SpaceOver));
}

#[test]
fn nothing_printed_names_the_call() {
    let mut b = bench();
    b.mode(CallAuto::Ask);
    b.look(&[user("zoom.us")], 10);
    let asks = format!("{:?}", b.panel());
    let todo = format!("{:?}", b.desk.answer(true, b.now));
    assert!(
        !asks.contains("Zoom") && !todo.contains("Zoom"),
        "{asks} {todo}"
    );
    let titled = Wanted {
        kind: Kind::Call,
        number: 1,
        title: Some("secret".into()),
        app: Some("Zoom"),
    };
    assert_eq!(format!("{:?}", CallDo::Start(titled)), "Start(Wanted(1))");
}
