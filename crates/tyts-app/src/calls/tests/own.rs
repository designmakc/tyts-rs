//! The person's own files and voice notes on the page. No microphone is opened: the queue is not there yet, or the
//! recording is only told of.

use super::*;
use crate::dictation::Phase;
use crate::keys::Heard;
use std::io::ErrorKind;
use tyts_calls::{MediaError, Note};

/// A file with so many seconds of a tone.
fn sound(place: &Place, name: &str, seconds: usize) -> PathBuf {
    let size = seconds * 32_000;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    for part in [16_u32, 1 | 1 << 16, 16_000, 32_000, 2 | 16 << 16] {
        bytes.extend(part.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend((size as u32).to_le_bytes());
    let tone = |i: usize| ((i as f32 * 0.17).sin() * 9000.0) as i16;
    bytes.extend((0..size / 2).flat_map(|i| tone(i).to_le_bytes()));
    let file = place.dir.path().join(name);
    fs::write(&file, bytes).unwrap();
    file
}

impl Whole {
    fn rows(&self) -> Vec<(String, files::Now)> {
        let rows = self.app.calls.page.files.rows();
        let name = |file: &Path| file.file_name().unwrap().to_string_lossy().into_owned();
        rows.map(|row| (name(row.file), row.now)).collect()
    }

    fn drop_files(&mut self, files: &[&PathBuf]) {
        let files = files.iter().map(|file| file.to_path_buf()).collect();
        self.app.asked(Asked::Files(files));
        self.finish();
    }

    /// The reading that was asked for, up to its answer.
    fn read(&self) -> crate::jobs::Answer {
        let mut jobs = self.jobs.borrow_mut();
        assert_eq!(jobs.len(), 1, "one is read at a time");
        let job = jobs.pop().unwrap();
        drop(jobs);
        job()
    }

    fn read_one(&mut self) {
        let answer = self.read();
        answer(&mut self.app);
        self.finish();
    }

    fn cancel(&mut self, name: &str) {
        let mut rows = self.app.calls.page.files.rows();
        let row = rows.find(|row| row.file.ends_with(name)).unwrap();
        let number = row.number as i32;
        drop(rows);
        self.ask(CallsWish::DropFile, number, "");
        self.finish();
    }

    /// The titles of the files in the library, and their states.
    fn library(&self) -> Vec<(String, State)> {
        let calls = self.place.calls.list().into_iter();
        let files = calls.filter(|call| call.kind == Kind::File);
        let mut files: Vec<_> = files.map(|call| (call.title, call.state)).collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }
}

fn waits(title: &str) -> (String, State) {
    (title.into(), State::Waiting)
}

#[test]
fn several_files_are_read_one_by_one_and_wait_to_be_transcribed() {
    let mut whole = Whole::new();
    let (a, b) = (
        sound(&whole.place, "Reeds.wav", 2),
        sound(&whole.place, "Fog.wav", 1),
    );
    let was = [fs::read(&a).unwrap(), fs::read(&b).unwrap()];
    whole.drop_files(&[&a, &b]);
    // The same one again is no other.
    whole.drop_files(&[&a]);
    // A call was open, and the files are seen in the list.
    assert!(!whole.app.calls.page.is_deep());
    let rows = [
        ("Reeds.wav", files::Now::Reads(0.0)),
        ("Fog.wav", files::Now::Waits),
    ];
    assert_eq!(whole.rows(), rows.map(|(name, now)| (name.to_owned(), now)));

    whole.read_one();
    assert_eq!(
        whole.rows(),
        [("Fog.wav".to_owned(), files::Now::Reads(0.0))]
    );
    let first = whole
        .app
        .calling
        .caller
        .transcribing()
        .unwrap()
        .0
        .to_owned();
    let titled = |id: &str| {
        let calls = whole.place.calls.list();
        calls.into_iter().find(|call| call.id == id).unwrap()
    };
    let call = titled(&first);
    assert_eq!(call.title, "Reeds");
    assert!((call.seconds - 2.0).abs() < 0.01 && !call.broken);
    // The next one is read while that one is transcribed.
    whole.read_one();
    assert_eq!(whole.rows(), []);
    assert_eq!(whole.library(), [waits("Fog"), waits("Reeds")]);
    assert_eq!(whole.app.calling.caller.transcribing().unwrap().0, first);
    assert_eq!([fs::read(&a).unwrap(), fs::read(&b).unwrap()], was);
}

#[test]
fn a_file_given_up_leaves_nothing() {
    let mut whole = Whole::new();
    let names = ["a.wav", "b.wav", "c.wav"];
    let files = names.map(|name| sound(&whole.place, name, 1));
    whole.drop_files(&files.each_ref());
    whole.cancel("b.wav");
    // The first one is not on the page any more, but the third waits until its reading has ended.
    whole.cancel("a.wav");
    assert_eq!(whole.rows(), [("c.wav".to_owned(), files::Now::Waits)]);
    // It is wanted again meanwhile.
    whole.drop_files(&[&files[0]]);
    whole.read_one();
    assert_eq!(whole.library(), []);
    whole.read_one();
    whole.read_one();
    assert!(whole.jobs.borrow().is_empty());
    assert_eq!(whole.library(), [waits("a"), waits("c")]);
}

/// The answer was on its way when the person gave the file up.
#[test]
fn a_file_given_up_when_it_is_read_goes_too() {
    let mut whole = Whole::new();
    let file = sound(&whole.place, "a.wav", 1);
    whole.drop_files(&[&file]);
    let answer = whole.read();
    assert_eq!(whole.library(), [waits("a")]);
    whole.cancel("a.wav");
    answer(&mut whole.app);
    whole.finish();
    assert_eq!(whole.library(), []);
    assert!(whole.app.calling.caller.transcribing().is_none());
    assert!(file.is_file());
}

impl Whole {
    /// The sizes of the tracks of the call.
    fn sizes(&self) -> [u64; 2] {
        [Track::Microphone, Track::Computer].map(|side| {
            let file = self.place.calls.track(&self.id, side).unwrap();
            fs::metadata(file).unwrap().len()
        })
    }

    /// Whether the disk is asked now to make a track smaller, and nobody has stopped that since.
    fn shrinks(&mut self) -> bool {
        let mut told = self.done();
        let shrunk = told.iter().any(|told| match told {
            Told::Shrunk(Shrunk::One) => true,
            Told::Shrunk(Shrunk::Stopped) => false,
            Told::Shrunk(_) => panic!("there are some left"),
            _ => false,
        });
        // The answers have not come yet.
        self.late.append(&mut told);
        shrunk
    }
}

const PLAIN: u64 = 44 + 3 * 32_000;

#[test]
fn the_tracks_of_a_transcribed_call_are_made_smaller_one_after_another_and_are_heard() {
    let mut whole = Whole::with_plain_tracks();
    assert_eq!(whole.sizes(), [PLAIN; 2]);
    whole.app.update();
    assert!(whole.shrinks());
    assert!(whole.sizes()[1] == PLAIN && whole.sizes()[0] < PLAIN / 3);
    // One at a time: nothing is asked before it is told of.
    whole.app.update();
    assert!(!whole.shrinks());
    whole.hears_late();
    whole.finish();
    assert!(whole.sizes()[1] < PLAIN / 3);
    assert!(!whole.app.calls.shrinking.left, "it does not look for ever");
    whole.app.update();
    assert!(whole.done().is_empty());
    // They play as before.
    whole.open(&whole.id.clone());
    whole.ask(CallsWish::Play, 0, "");
    let playing = whole.app.calls.page.playing.as_ref().unwrap();
    let heard = hear_sound(playing, 99_999);
    assert_eq!(heard.len(), 48_000);
    assert!(heard[8_000..].iter().all(|s| (s - 0.5).abs() < 0.05));
}

type Step = fn(&mut Whole);

#[test]
fn no_track_is_made_smaller_while_tyts_has_something_else_to_do() {
    draw_to_memory();
    let busy: [(&str, Step, Step); 4] = [
        ("a phrase is said", Whole::begins, |whole| {
            whole.app.heard(Heard::Escape);
        }),
        (
            "a call is heard",
            |whole| whole.ask(CallsWish::Play, 0, ""),
            |whole| whole.ask(CallsWish::Play, 0, ""),
        ),
        (
            "something is recorded",
            |whole| {
                whole.app.calling.caller = crate::call::Caller::new(true);
                let now = Instant::now();
                let caller = &mut whole.app.calling.caller;
                let _ = caller.ready(tyts_calls::Queue::default(), now);
                caller.key(now);
                caller.programs(1, &[], now);
                whole.app.update();
            },
            |whole| {
                let caller = &mut whole.app.calling.caller;
                *caller = crate::call::Caller::new(true);
                let _ = caller.ready(tyts_calls::Queue::default(), Instant::now());
                whole.app.update();
            },
        ),
        (
            "a call is transcribed",
            |whole| {
                let id = whole.place.add("Boats", &[]);
                whole.place.change(&id, |call| call.state = State::Waiting);
                whole.app.again_call(&id);
            },
            |whole| {
                let ended = Ok(tyts_calls::End::Stopped);
                whole.app.call_transcribed(ended);
            },
        ),
    ];
    for (what, begin, end) in busy {
        // Begun before.
        let mut whole = Whole::with_plain_tracks();
        whole.app.update();
        begin(&mut whole);
        assert!(!whole.shrinks(), "{what}: it goes on");
        assert_eq!(whole.sizes(), [PLAIN; 2], "{what}");
        whole.hears_late();
        assert!(!whole.shrinks(), "{what}: it begins");
        whole.hears_late();
        end(&mut whole);
        assert!(whole.shrinks(), "{what}: never again");
    }
}

#[test]
fn a_call_that_is_transcribed_now_is_made_smaller_and_what_failed_is_not_tried_for_ever() {
    let mut whole = Whole::with_plain_tracks();
    let file = whole
        .place
        .calls
        .track(&whole.id, Track::Microphone)
        .unwrap();
    fs::create_dir(file.with_file_name("mic.wav.part")).unwrap();
    whole.app.update();
    whole.finish();
    assert!(whole.sizes()[1] < PLAIN / 3 && whole.sizes()[0] == PLAIN);
    assert!(!whole.app.calls.shrinking.left);
    let id = whole.place.add("Boats", &["the oars are wet"]);
    let from = track(whole.place.dir.path(), "c", &[0.25; 3]);
    let to = whole.place.calls.track(&id, Track::Microphone).unwrap();
    fs::rename(from, &to).unwrap();
    whole.app.update();
    assert!(whole.done().is_empty(), "nobody has told of it");
    let ended = Ok(tyts_calls::End::Done { skipped: 0 });
    whole.app.call_transcribed(ended);
    whole.finish();
    assert!(fs::metadata(to).unwrap().len() < PLAIN / 3);
    assert_eq!(whole.sizes()[0], PLAIN);
}

#[test]
fn a_call_is_deleted_or_transcribed_again_at_once_though_it_is_being_made_smaller() {
    for what in [CallsWish::Delete, CallsWish::Again] {
        let mut whole = Whole::with_plain_tracks();
        whole.app.update();
        whole.ask(what, 0, "");
        if whole.app.calls.page.asks.is_some() {
            whole.ask(CallsWish::Agree, 0, "");
        }
        assert!(!whole.shrinks());
        if what == CallsWish::Again {
            assert_eq!(whole.sizes(), [PLAIN; 2]);
            assert!(whole.place.calls.list()[0].state == State::Waiting);
        } else {
            assert!(whole.place.calls.list().is_empty());
        }
    }
}

#[test]
fn while_tyts_waits_to_end_no_track_is_made_smaller() {
    draw_to_memory();
    let mut whole = Whole::with_plain_tracks();
    whole.app.update();
    whole.waits_for_the_disk();
    assert!(!whole.shrinks(), "it stops");
    whole.hears_late();
    whole.app.update();
    assert!(!whole.shrinks(), "and no other begins");
}

#[test]
fn the_end_of_tyts_does_not_wait_for_a_track() {
    draw_to_memory();
    let mut whole = Whole::with_plain_tracks();
    whole.app.update();
    assert!(whole.app.calls.shrinking.asked);
    whole.quit();
    assert!(whole.leaves());
    assert!(!whole.shrinks(), "it stops too");
    whole.hears_late();
    assert!(!whole.shrinks(), "and no other begins");
    assert_eq!(whole.sizes(), [PLAIN; 2]);
}

/// Else the next start of Tyts would transcribe it.
#[test]
fn tyts_does_not_end_before_a_file_given_up_is_deleted() {
    draw_to_memory();
    for quits_first in [true, false] {
        let mut whole = Whole::new();
        let file = sound(&whole.place, "a.wav", 1);
        whole.drop_files(&[&file]);
        let answer = whole.read();
        if quits_first {
            whole.quit();
            answer(&mut whole.app);
        } else {
            whole.cancel("a.wav");
            answer(&mut whole.app);
            whole.quit();
        }
        // The disk is slow.
        assert_eq!(whole.library(), [waits("a")]);
        assert_eq!(whole.app.jobs.quits, Quits::Waits);
        assert!(!whole.leaves());
        whole.finish();
        assert_eq!(whole.library(), []);
        assert!(whole.leaves());
    }
}

#[test]
fn a_file_that_is_not_deleted_in_time_keeps_tyts_no_longer() {
    draw_to_memory();
    let mut whole = Whole::new();
    let file = sound(&whole.place, "a.wav", 1);
    whole.drop_files(&[&file]);
    let answer = whole.read();
    whole.quit();
    answer(&mut whole.app);
    assert!(!whole.leaves());
    whole.app.waited();
    assert!(whole.leaves());
}

#[test]
fn why_a_file_is_not_read_stands_until_the_person_has_seen_it() {
    let mut whole = Whole::new();
    let film = whole.place.dir.path().join("Herons.avi");
    fs::write(&film, b"RIFF\x20\0\0\0AVI LIST no sound that Tyts knows").unwrap();
    let gone = whole.place.dir.path().join("Gone.mp3");
    let silent = sound(&whole.place, "Silent.wav", 0);
    let folder = whole.place.dir.path().join("Folder");
    fs::create_dir(&folder).unwrap();
    whole.drop_files(&[&film, &gone, &silent, &folder]);
    for _ in 0..4 {
        whole.read_one();
    }
    let failed = |name: &str, why| (name.to_owned(), files::Now::Failed(why));
    let rows = whole.rows();
    assert_eq!(rows[0], failed("Herons.avi", MediaError::Unknown));
    assert_eq!(
        rows[1],
        failed("Gone.mp3", MediaError::Disk(ErrorKind::NotFound))
    );
    assert_eq!(rows[2], failed("Silent.wav", MediaError::NoSound));
    assert!(
        matches!(rows[3].1, files::Now::Failed(_)),
        "{:?}",
        rows[3].1
    );
    assert_eq!(whole.library(), []);

    // One is tried again, another one is seen.
    sound(&whole.place, "Gone.mp3", 1);
    whole.drop_files(&[&gone]);
    whole.read_one();
    whole.cancel("Herons.avi");
    let left: Vec<_> = whole.rows().into_iter().map(|row| row.0).collect();
    assert_eq!(left, ["Silent.wav", "Folder"]);
    assert_eq!(whole.library(), [waits("Gone")]);
}

#[test]
fn every_reason_has_its_phrase() {
    let full = MediaError::Disk(ErrorKind::StorageFull);
    let reasons = [
        MediaError::NoSound,
        MediaError::Unknown,
        MediaError::NoDecoder,
        full,
        MediaError::Disk(ErrorKind::PermissionDenied),
    ];
    for lang in [Lang::En, Lang::Uk, Lang::Ru] {
        let said = reasons.map(|why| say(why_not_read(why), lang));
        for (i, text) in said.iter().enumerate() {
            assert!(!text.starts_with("files."), "{text}");
            assert!(!said[..i].contains(text), "{text}");
        }
    }
    assert_eq!(
        say(why_not_read(MediaError::NoDecoder), Lang::En),
        "Tyts cannot read this kind of sound. Convert the file to MP3 or M4A (stereo) and try again."
    );
}

#[test]
fn quitting_stops_the_reading_and_leaves_nothing_of_it() {
    draw_to_memory();
    let mut whole = Whole::new();
    let files = ["a.wav", "b.wav"].map(|name| sound(&whole.place, name, 2));
    whole.drop_files(&files.each_ref());
    whole.quit();
    whole.finish();
    assert_eq!(
        whole.app.jobs.quits,
        Quits::Waits,
        "until the disk is clean"
    );
    assert_eq!(whole.rows(), []);
    whole.read_one();
    whole.log_is_read();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
    assert!(whole.jobs.borrow().is_empty());
    assert_eq!(whole.library(), []);
}

#[test]
fn a_reading_that_does_not_end_does_not_keep_tyts() {
    let mut whole = Whole::new();
    let file = sound(&whole.place, "a.wav", 1);
    whole.drop_files(&[&file]);
    whole.quit();
    whole.finish();
    whole.log_is_read();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    whole.app.waited();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
}

/// What the last end of Tyts left is cleared away first: a file half read then would go with it.
#[test]
fn no_file_is_read_before_the_calls_are_in_order() {
    let mut whole = Whole::new();
    whole.app.calling.caller = crate::call::Caller::new(true);
    let file = sound(&whole.place, "a.wav", 1);
    whole.drop_files(&[&file]);
    assert!(whole.jobs.borrow().is_empty());
    assert_eq!(whole.rows(), [("a.wav".to_owned(), files::Now::Waits)]);
    whole.place.calls.create(Kind::File, "half", None).unwrap();
    let queue = tyts_calls::Queue::start(&whole.app.calls.calls);
    let _ = whole.app.calling.caller.ready(queue, Instant::now());
    whole.app.read_next();
    whole.read_one();
    assert_eq!(whole.library(), [waits("a")]);
}

#[test]
fn a_file_being_read_is_not_in_the_list_yet() {
    let (mut place, id) = Place::with_call();
    let file = place.calls.create(Kind::File, "Fog", None).unwrap().id;
    place.wish(CallsWish::Arrived);
    assert_eq!(place.titles(), ["Herons"]);
    place.change(&file, |call| {
        call.state = State::Done;
        call.broken = true;
        call.seconds = 760.4;
    });
    place.wish(CallsWish::Arrived);
    assert_eq!(place.titles().len(), 2);
    let listed = place.page.list.iter().flatten();
    for (call, _) in listed {
        let (text, wrong) = status(&place.page, call, Lang::Ru);
        assert!(!wrong);
        if call.id == id {
            assert_eq!(text, "");
        } else {
            assert_eq!(text, "Файл обрывается, расшифровано до 12:40");
        }
    }
}

#[test]
fn the_names_of_files_are_in_no_debug() {
    let asked = Asked::Files(vec!["/Users/olena/heron.mp3".into(), "b".into()]);
    assert_eq!(format!("{asked:?}"), "Files(2)");
}

fn panel(kind: Kind, stage: PanelStage, seconds: u64) -> Panel {
    Panel {
        kind,
        stage,
        seconds,
        live: stage == PanelStage::Recording,
        note: Note::Nothing,
    }
}

fn note(seconds: u64) -> Option<(Panel, f32)> {
    Some((panel(Kind::Note, PanelStage::Recording, seconds), 0.12))
}

#[test]
fn a_note_is_recorded_from_the_page() {
    draw_to_memory();
    let mut whole = Whole::new();
    // Without the queue it only waits, so nobody asks for the microphone.
    whole.app.calling.caller = crate::call::Caller::new(false);
    whole.ask(CallsWish::RecordNote, 0, "");
    let stage = |whole: &Whole| whole.app.calls.page.note().map(|(panel, _)| panel.stage);
    assert_eq!(stage(&whole), Some(PanelStage::Starting));
    assert_eq!(whole.app.calling.told, Some(Kind::Note));
    assert!(whole.app.calling.caller.shown(Instant::now()).is_none());
    // The dictation goes on beside it.
    whole.app.heard(Heard::Pressed(Action::Dictate, 1));
    assert_ne!(whole.app.state.dictation.phase(), Phase::Idle);
    assert_eq!(stage(&whole), Some(PanelStage::Starting));
    // So little of it is not asked about.
    whole.ask(CallsWish::DropNote, 0, "");
    assert_eq!(stage(&whole), None);
    assert_eq!(whole.app.calling.told, None);
    // The buttons of a note do nothing to a call.
    let mut caller = crate::call::Caller::new(true);
    caller.key(Instant::now());
    caller.programs(1, &[], Instant::now());
    whole.app.calling.caller = caller;
    for what in [
        CallsWish::DropNote,
        CallsWish::FinishNote,
        CallsWish::AgreeToDrop,
    ] {
        whole.ask(what, 0, "");
        assert!(whole.app.calling.caller.busy());
    }
}

#[test]
fn a_long_note_is_dropped_only_when_the_person_says_yes() {
    let mut place = Place::new();
    place.page.record(note(59));
    assert!(place.page.drops_note());
    place.page.record(note(60));
    assert!(!place.page.drops_note());
    // The time goes on, and the question stands.
    place.page.record(note(61));
    assert!(place.page.asks_to_drop);
    place.wish(CallsWish::KeepNote);
    assert!(!place.page.asks_to_drop);
    assert!(!place.page.drops_note());
    // It ended in another way, and the next one is not asked about.
    place.page.record(None);
    place.page.record(note(3));
    assert!(!place.page.asks_to_drop);
}

/// The page is told of the time now and then, and a minute may be over since.
#[test]
fn a_minute_of_a_note_is_asked_about_though_the_page_shows_less() {
    let mut whole = Whole::new();
    let began = Instant::now() - Duration::from_secs(61);
    let caller = &mut whole.app.calling.caller;
    *caller = crate::call::Caller::new(true);
    let _ = caller.ready(tyts_calls::Queue::default(), began);
    caller.note(began);
    caller.may_start(1);
    let id = whole.id.clone();
    caller.told(1, Recorded::Began { id }, began);
    assert_eq!(caller.recorded(Instant::now()).unwrap().0.seconds, 61);
    whole.app.calls.page.record(note(59));
    whole.ask(CallsWish::DropNote, 0, "");
    assert!(whole.app.calls.page.asks_to_drop);
    let stage = |whole: &Whole| {
        let recorded = whole.app.calling.caller.recorded(Instant::now());
        recorded.map(|(panel, _)| panel.stage)
    };
    assert_eq!(stage(&whole), Some(PanelStage::Recording));
    whole.ask(CallsWish::AgreeToDrop, 0, "");
    assert_ne!(stage(&whole), Some(PanelStage::Recording));
}

fn with_files(files: &[(&str, Option<Result<f64, MediaError>>)]) -> Place {
    let (mut place, _) = Place::with_call();
    place.add("Boats", &["the oars are wet"]);
    let paths = files.iter().map(|(name, _)| Path::new("/films").join(name));
    let page = &mut place.page;
    page.files.add(paths.collect());
    let mut reads = None;
    for (i, (_, now)) in files.iter().enumerate() {
        let number = i as u64 + 1;
        match now {
            Some(Err(why)) => {
                page.files.over(number, Err(*why));
            }
            Some(Ok(share)) => reads = Some((number, *share)),
            None => {}
        }
    }
    if let Some((number, share)) = reads {
        page.files.next();
        page.files.progress(number, share);
    }
    place
}

#[test]
fn the_page_shows_the_note_and_the_files_and_their_buttons_work() {
    let place = with_files(&[
        ("Old.avi", Some(Err(MediaError::Unknown))),
        ("Reeds.mp4", Some(Ok(0.404))),
        ("Fog.mp3", None),
    ]);
    let mut d = Desk::new(place, 860, 560);
    let rows = d.view().get_files();
    let rows: Vec<_> = rows
        .iter()
        .map(|row| (row.name, row.status, row.wrong))
        .collect();
    let line = |name: &str, status: &str, wrong| (name.into(), status.into(), wrong);
    assert_eq!(rows[1], line("Reeds.mp4", "Reading: 40%", false));
    assert_eq!(rows[2], line("Fog.mp3", "Waiting its turn", false));
    assert!(rows[0].2 && rows[0].1.starts_with("Tyts cannot read this file"));
    // After the menu and the settings.
    d.tabs(MENU + 1);
    let next = |d: &mut Desk, what, number| {
        d.tabs(1);
        assert_eq!(d.asks(Key::Return), [wish(what, number, "")]);
    };
    next(&mut d, CallsWish::PickFiles, 0);
    next(&mut d, CallsWish::RecordNote, 0);
    for number in 1..=3 {
        next(&mut d, CallsWish::DropFile, number);
    }

    d.place = with_files(&[]);
    d.place.page.record(note(75));
    d.settle();
    assert_eq!(d.view().get_note_time(), "1:15");
    assert!((d.view().get_note_level() - 0.48).abs() < 0.01);
    let quiet = d.drawn();
    assert!(!d.place.page.drops_note());
    assert!(d.drawn() != quiet, "it asks");
    d.tabs(MENU + 1);
    next(&mut d, CallsWish::PickFiles, 0);
    // Not a second note.
    d.tabs(1);
    assert_eq!(d.asks(Key::Return), []);
    next(&mut d, CallsWish::DropNote, 0);
    next(&mut d, CallsWish::FinishNote, 0);
    next(&mut d, CallsWish::AgreeToDrop, 0);
    next(&mut d, CallsWish::KeepNote, 0);
    assert!(d.drawn() == quiet, "it asks no more");

    // Nor one beside a call.
    d.place
        .page
        .record(Some((panel(Kind::Call, PanelStage::Recording, 3), 0.0)));
    d.settle();
    assert!(d.view().get_recorded() && !d.view().get_note());
    d.tabs(MENU + 2);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::PickFiles, 0, "")]);
    d.tabs(1);
    assert_eq!(d.asks(Key::Return), []);
}

#[test]
fn many_files_leave_room_for_the_list() {
    let names: Vec<_> = (0..40).map(|i| format!("{i}.mp3")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), None)).collect();
    let mut d = Desk::new(with_files(&files), 720, 440);
    d.find(CallsWish::Open, 0, 300);
    d.place.wish(CallsWish::Back);
    d.settle();
    // The keyboard gets to those out of sight, and they come into it.
    d.tabs(MENU + 3);
    let first = d.drawn();
    d.tabs(29);
    assert!(d.drawn() != first);
    let last = d.asks(Key::Return);
    assert_eq!(last, [wish(CallsWish::DropFile, 29, "")]);
}

#[test]
fn files_over_the_window_are_told_of() {
    let mut d = Desk::new(with_files(&[]), 860, 560);
    let before = d.drawn();
    d.ui.set_drags(true);
    assert!(d.drawn() != before);
    d.ui.set_drags(false);
    assert!(d.drawn() == before);
}

fn own_pictures(theme: Theme, lang: Lang, width: u32, height: u32) {
    let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
    let some = [
        ("Old lecture.avi", Some(Err(MediaError::Unknown))),
        ("Interview.mkv", Some(Err(MediaError::NoDecoder))),
        (
            "A very long name of a film about the herons of the northern marshes.mp4",
            Some(Ok(0.4)),
        ),
        ("Fog.mp3", None),
        ("Reeds.m4a", None),
    ];
    let mut d = Desk::new(with_files(&[]), width, height);
    d.state.settings.theme = theme;
    d.state.settings.ui_language = lang;
    let save = |d: &mut Desk, name: &str| {
        let file = folder.join(format!("own-{lang:?}-{name}.png"));
        save_picture(&d.picture(), &file);
    };
    save(&mut d, "list");
    d.ui.set_drags(true);
    save(&mut d, "drop");
    d.ui.set_drags(false);
    d.place.page.record(note(75));
    save(&mut d, "note");
    d.place.page.drops_note();
    save(&mut d, "asks");
    d.place = with_files(&some);
    d.place.wish(CallsWish::Arrived);
    save(&mut d, "files");
    d.place.page.record(note(5));
    save(&mut d, "both");
    d.place = Place::new();
    d.place.wish(CallsWish::Arrived);
    save(&mut d, "empty");
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn own_pictures_ru() {
    own_pictures(Theme::Light, Lang::Ru, 860, 560);
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn own_pictures_uk() {
    own_pictures(Theme::Dark, Lang::Uk, 720, 440);
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn own_pictures_en() {
    own_pictures(Theme::Light, Lang::En, 720, 560);
}
