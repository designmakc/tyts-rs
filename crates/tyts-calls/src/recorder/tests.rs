use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;

use tempfile::TempDir;

use super::*;
use crate::TrackReader;

/// How long a computer that has much else to do may take. Nothing here waits so long when all is well.
const SOON: Duration = Duration::from_secs(60);

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let from = Instant::now();
    while !done() {
        assert!(from.elapsed() < SOON, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// How a side opens.
#[derive(Clone, Copy)]
enum Opens {
    Well,
    Not(NoSource),
    /// When the bench lets it.
    Late,
}

/// A sound, and what holds the thread up while it takes it.
type Said = (Sound, Option<Held>);

/// Tells that the thread has come to it, and waits to be let go.
struct Held(Sender<()>, Receiver<()>);

struct Device(Arc<AtomicUsize>);

impl Drop for Device {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Bench {
    _dir: TempDir,
    calls: Arc<Calls>,
    recorder: Option<Recorder>,
    told: Receiver<(u64, Recorded)>,
    /// What the two devices speak into.
    lines: Arc<Mutex<[Option<SyncSender<Said>>; 2]>>,
    open: Arc<AtomicUsize>,
    free: Arc<AtomicU64>,
    late: Sender<()>,
    zero: Instant,
    /// The sides that open at once.
    well: Vec<Track>,
}

fn bench(opens: [Opens; 2]) -> Bench {
    bench_with(opens, u64::MAX, |_| {})
}

fn bench_with(opens: [Opens; 2], free: u64, spoil: impl FnOnce(&TempDir)) -> Bench {
    bench_of(Kind::Call, opens, free, spoil)
}

fn note(opens: Opens) -> Bench {
    // Opened, the other side would be on the disk too.
    bench_of(Kind::Note, [opens, Opens::Well], u64::MAX, |_| {})
}

fn bench_of(kind: Kind, opens: [Opens; 2], free: u64, spoil: impl FnOnce(&TempDir)) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    spoil(&dir);
    let calls = Arc::new(Calls::new(dir.path().join("calls")));
    let lines = Arc::<Mutex<[Option<SyncSender<Said>>; 2]>>::default();
    let open = Arc::<AtomicUsize>::default();
    let free = Arc::new(AtomicU64::new(free));
    let (late, waits) = channel::<()>();
    let waits = Mutex::new(waits);
    let (sender, told) = channel();
    let (to_lines, opened, left) = (Arc::clone(&lines), Arc::clone(&open), Arc::clone(&free));
    let recorder = Recorder::start(
        Arc::clone(&calls),
        Wanted {
            number: 5,
            kind,
            title: Some("t".into()),
            app: Some("Zoom"),
        },
        Lang::En,
        move |track, to| {
            match opens[track as usize] {
                Opens::Well => {}
                Opens::Not(why) => return Err(why),
                Opens::Late => {
                    let _ = waits.lock().unwrap().recv_timeout(SOON);
                }
            }
            opened.fetch_add(1, Ordering::SeqCst);
            to_lines.lock().unwrap()[track as usize] = Some(to);
            Ok(Device(Arc::clone(&opened)))
        },
        |(sound, held)| {
            if let Some(Held(come, go)) = held {
                come.send(()).unwrap();
                let _ = go.recv_timeout(SOON);
            }
            sound
        },
        move || Some(left.load(Ordering::SeqCst)),
        move |number, what| {
            let _ = sender.send((number, what));
        },
    );
    let sides = match kind {
        Kind::Note => &SIDES[..1],
        _ => &SIDES,
    };
    let well = |track: &Track| matches!(opens[*track as usize], Opens::Well);
    Bench {
        well: sides.iter().copied().filter(well).collect(),
        _dir: dir,
        calls,
        zero: recorder.zero,
        recorder: Some(recorder),
        told,
        lines,
        open,
        free,
        late,
    }
}

impl Bench {
    fn next(&self) -> Recorded {
        let (number, what) = self.told.recv_timeout(SOON).expect("nothing told");
        assert_eq!(number, 5);
        what
    }

    /// It begins with the first side that is open: here all are that open at once.
    fn began(&self) -> String {
        let id = match self.next() {
            Recorded::Began { id } => id,
            other => panic!("{other:?}"),
        };
        for track in &self.well {
            let file = self.calls.track(&id, *track).unwrap();
            wait_until("it is recorded", || file.exists());
        }
        id
    }

    fn ended(&self) -> Ended {
        loop {
            if let Recorded::Ended(ended) = self.next() {
                return ended;
            }
        }
    }

    /// `ms` of a sound of this loudness, from `at` ms after the start of the tracks.
    fn say(&self, track: Track, at: u64, ms: usize, loud: f32) {
        let line = self.lines.lock().unwrap()[track as usize].clone();
        let sound = Sound::Heard {
            at: self.zero + Duration::from_millis(at),
            samples: vec![loud; ms * 16],
        };
        line.expect("not open").send((sound, None)).unwrap();
    }

    /// The thread takes the sound and waits: what is said and ordered now, it finds together. Until this is dropped
    /// or sent into.
    fn hold(&self) -> Sender<()> {
        let ((come, came), (let_go, go)) = (channel(), channel());
        let line = self.lines.lock().unwrap()[0].clone().unwrap();
        let nothing = Sound::Heard {
            at: self.zero,
            samples: vec![],
        };
        line.send((nothing, Some(Held(come, go)))).unwrap();
        came.recv_timeout(SOON).unwrap();
        let_go
    }

    fn order(&self, order: Order) {
        self.recorder.as_ref().unwrap().order(|_| order);
    }

    fn at(&self, ms: u64) -> Instant {
        self.zero + Duration::from_millis(ms)
    }

    fn stop(&self, ms: u64) -> Ended {
        self.order(Order::Stop(self.at(ms)));
        self.ended()
    }

    /// Until all that was said is on the disk, and every order is followed.
    fn settle(&self) {
        let rounds = &self.recorder.as_ref().unwrap().rounds;
        // The round that goes on may have looked already; the next one takes everything, and ends as another begins.
        let end = rounds.load(Ordering::SeqCst) + 2;
        wait_until("all is taken", || rounds.load(Ordering::SeqCst) >= end);
    }

    /// Until the side is there, which opens late.
    fn opened(&self, track: Track) {
        wait_until("it opens", || {
            self.lines.lock().unwrap()[track as usize].is_some()
        });
    }

    /// The loudness of each 10 ms of a side.
    fn heard(&self, id: &str, track: Track) -> Vec<f32> {
        let mut track = TrackReader::open(&self.calls.track(id, track).unwrap()).unwrap();
        let sound = track
            .read(Duration::ZERO, Duration::from_secs(4000))
            .unwrap();
        sound.chunks(160).map(loudness).collect()
    }

    fn call(&self) -> crate::Call {
        let mut calls = self.calls.list();
        assert_eq!(calls.len(), 1);
        calls.remove(0)
    }
}

/// From and to, in steps of 10 ms: where this loudness is.
fn loud(heard: &[f32], loudness: f32) -> (usize, usize) {
    let is = |v: &&f32| (**v - loudness).abs() < 0.01;
    let first = heard.iter().position(|v| is(&v)).expect("not heard");
    let count = heard[first..].iter().take_while(is).count();
    (first, first + count)
}

fn saved(id: &str, why: Why) -> Ended {
    let id = id.to_string();
    Ended::Saved { id, why }
}

const BOTH: [Opens; 2] = [Opens::Well, Opens::Well];

#[test]
fn both_sides_go_to_the_disk_in_their_time() {
    let b = bench(BOTH);
    let id = b.began();
    b.say(Track::Microphone, 1000, 100, 0.5);
    b.say(Track::Computer, 1500, 100, 0.25);
    b.say(Track::Microphone, 3000, 100, 0.125);
    b.settle();
    assert_eq!(
        b.stop(5000),
        Ended::Saved {
            id: id.clone(),
            why: Why::Asked
        }
    );
    let (mine, theirs) = (
        b.heard(&id, Track::Microphone),
        b.heard(&id, Track::Computer),
    );
    let (first, second) = (loud(&mine, 0.5).0, loud(&mine, 0.125).0);
    assert_eq!(second - first, 200);
    assert_eq!(loud(&theirs, 0.25).0 - first, 50);
    // Both are as long as the recording.
    assert_eq!(mine.len(), theirs.len());
    let call = b.call();
    assert!(
        call.state == State::Waiting && call.app.as_deref() == Some("Zoom") && call.title == "t"
    );
    assert!((call.seconds - mine.len() as f64 / 100.0).abs() < 0.02);
    assert!(call.seconds > 4.5 && call.seconds < 5.1, "{}", call.seconds);
    assert_eq!(b.open.load(Ordering::SeqCst), 0);
}

#[test]
fn a_side_is_recorded_while_the_other_opens() {
    let b = bench([Opens::Well, Opens::Late]);
    let id = b.began();
    // More than waits in the channel at once.
    for i in 0..PORTIONS as u64 + 20 {
        b.say(Track::Microphone, i * 10, 10, 0.5);
    }
    b.settle();
    b.late.send(()).unwrap();
    b.opened(Track::Computer);
    b.say(Track::Computer, 2000, 100, 0.125);
    b.say(Track::Microphone, 2000, 100, 0.25);
    b.settle();
    assert_eq!(b.stop(3000), saved(&id, Why::Asked));
    let mine = b.heard(&id, Track::Microphone);
    assert_eq!(loud(&mine, 0.5), (0, PORTIONS + 20));
    assert_eq!(loud(&mine, 0.25), (200, 210));
    assert_eq!(loud(&b.heard(&id, Track::Computer), 0.125), (200, 210));
}

#[test]
fn a_side_that_opens_too_late_is_missing_and_closed() {
    let b = bench([Opens::Well, Opens::Late]);
    let id = b.began();
    let missing = Recorded::Missing(Track::Computer, NoSource::Failed);
    assert_eq!(b.next(), missing);
    assert!(b.zero.elapsed() >= OPENS);
    b.late.send(()).unwrap();
    b.opened(Track::Computer);
    wait_until("it closes", || b.open.load(Ordering::SeqCst) == 1);
    b.say(Track::Microphone, 5000, 100, 0.5);
    b.settle();
    assert_eq!(b.stop(6000), saved(&id, Why::Asked));
    assert_eq!(loud(&b.heard(&id, Track::Microphone), 0.5), (500, 510));
    assert!(!b.calls.track(&id, Track::Computer).unwrap().exists());
}

#[test]
fn when_no_side_opens_in_time_there_is_no_call() {
    let b = bench([Opens::Late, Opens::Late]);
    assert_eq!(
        b.next(),
        Recorded::Ended(Ended::NoSources([NoSource::Failed; 2]))
    );
    assert!(b.calls.list().is_empty());
}

#[test]
fn a_side_lost_while_the_other_opens_does_not_end_it() {
    let b = bench([Opens::Well, Opens::Late]);
    let id = b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    assert_eq!(b.next(), Recorded::Heard(Track::Microphone));
    drop(b.lines.lock().unwrap()[0].take());
    assert_eq!(b.next(), Recorded::Lost(Track::Microphone));
    b.late.send(()).unwrap();
    b.opened(Track::Computer);
    b.say(Track::Computer, 1000, 100, 0.25);
    assert_eq!(b.next(), Recorded::Heard(Track::Computer));
    assert_eq!(b.stop(2000), saved(&id, Why::Asked));
}

#[test]
fn stopped_while_the_other_side_opens_it_is_saved() {
    let b = bench([Opens::Well, Opens::Late]);
    let id = b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    assert_eq!(b.stop(1000), saved(&id, Why::Asked));
    assert_eq!(loud(&b.heard(&id, Track::Microphone), 0.5), (0, 10));
}

#[test]
fn nothing_said_after_the_stop_is_recorded() {
    let b = bench(BOTH);
    let id = b.began();
    // It comes before the thread hears of the stop, but was said after it.
    let held = b.hold();
    for track in SIDES {
        b.say(track, 1000, 100, 0.5);
        b.say(track, 1100, 100, 0.7);
    }
    b.order(Order::Stop(b.at(1100)));
    drop(held);
    assert_eq!(b.ended(), saved(&id, Why::Asked));
    for track in SIDES {
        let heard = b.heard(&id, track);
        assert_eq!(loud(&heard, 0.5).1, heard.len().min(110));
        assert!(heard.iter().all(|v| (v - 0.7).abs() > 0.01));
    }
}

#[test]
fn nothing_said_in_a_pause_is_recorded_whenever_it_comes() {
    let b = bench(BOTH);
    let id = b.began();
    let held = b.hold();
    for track in SIDES {
        b.say(track, 1000, 100, 0.5);
        b.say(track, 1100, 100, 0.7);
    }
    b.order(Order::Pause(b.at(1100)));
    drop(held);
    b.settle();
    // All of these at once, and a portion that spans the pause, its start and its end.
    b.order(Order::Resume(b.at(2000)));
    b.order(Order::Pause(b.at(2300)));
    b.order(Order::Resume(b.at(2350)));
    b.say(Track::Microphone, 2200, 300, 0.25);
    b.say(Track::Computer, 1900, 100, 0.7);
    b.settle();
    assert_eq!(b.stop(3000), saved(&id, Why::Asked));
    for track in SIDES {
        let heard = b.heard(&id, track);
        assert_eq!(loud(&heard, 0.5), (100, 110));
        assert!(heard.iter().all(|v| (v - 0.7).abs() > 0.01));
    }
    assert_eq!(loud(&b.heard(&id, Track::Microphone), 0.25), (130, 155));
}

#[test]
fn an_order_given_while_the_sound_is_taken_is_heard_before_it_is_written() {
    let b = bench(BOTH);
    let id = b.began();
    let ((come, came), (let_go, go)) = (channel(), channel());
    let line = b.lines.lock().unwrap()[1].clone().unwrap();
    let (at, samples) = (b.at(1000), vec![0.7; 1600]);
    line.send((Sound::Heard { at, samples }, Some(Held(come, go))))
        .unwrap();
    came.recv_timeout(SOON).unwrap();
    b.order(Order::Stop(b.at(1000)));
    let_go.send(()).unwrap();
    assert_eq!(b.ended(), saved(&id, Why::Asked));
    assert!(b.heard(&id, Track::Computer).iter().all(|v| *v < 0.01));
}

#[test]
fn the_moment_of_the_press_is_the_end() {
    for _ in 0..15 {
        let mut b = bench([Opens::Well, Opens::Not(NoSource::Failed)]);
        let id = b.began();
        let line = b.lines.lock().unwrap()[0].take().unwrap();
        let speaks = thread::spawn(move || {
            let start = Instant::now();
            for ms in 0.. {
                let at = start + Duration::from_millis(ms);
                thread::sleep(at.saturating_duration_since(Instant::now()));
                let samples = vec![0.5; 16];
                if line.send((Sound::Heard { at, samples }, None)).is_err() {
                    return;
                }
            }
        });
        thread::sleep(Duration::from_millis(230));
        b.recorder = None;
        let pressed = b.zero.elapsed();
        assert_eq!(b.ended(), saved(&id, Why::Asked));
        speaks.join().unwrap();
        let long = b.call().seconds;
        assert!(long < pressed.as_secs_f64() + 0.001, "{long} {pressed:?}");
    }
}

#[test]
fn a_disk_that_fails_at_the_very_end_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Calls::new(dir.path().join("calls"));
    let (_orders, receiver) = channel();
    let desk = Desk {
        calls: &calls,
        orders: &receiver,
        moment: &Mutex::new(()),
        sound: |sound: Sound| sound,
        free: &|| None,
        tell: &|_| {},
        rounds: &AtomicU64::new(0),
    };
    let call = calls.create(Kind::Call, "t", None).unwrap();
    let writer = TrackWriter::create(&calls.track(&call.id, Track::Microphone).unwrap());
    let mut writer = writer.unwrap();
    writer.write(Duration::ZERO, &[0.5; 16_000]).unwrap();
    let track = Track::Microphone;
    let taken = vec![Taken {
        track,
        writer,
        told: None,
    }];
    // Its silence is more than a file may hold.
    let forty_hours = Duration::from_secs(40 * 3600);
    let ended = desk.save(&call.id, taken, forty_hours, Why::Asked);
    assert_eq!(
        ended,
        saved(&call.id, Why::Disk(io::ErrorKind::FileTooLarge))
    );
    assert_eq!(calls.list()[0].seconds, 1.0);

    // A file that is only read takes neither the silence at the end nor, with that already there, its header.
    for (failing, good) in [(16_000, 32_000), (160_000, 32_000)] {
        let call = calls.create(Kind::Call, "t", None).unwrap();
        let side = |track, samples: Option<u64>| {
            let file = calls.track(&call.id, track).unwrap();
            let mut writer = TrackWriter::create(&file).unwrap();
            if let Some(samples) = samples {
                writer = TrackWriter::over(std::fs::File::open(&file).unwrap(), samples);
            } else {
                writer.write(Duration::ZERO, &vec![0.5; good]).unwrap();
            }
            Taken {
                track,
                writer,
                told: None,
            }
        };
        let taken = vec![
            side(Track::Microphone, Some(failing)),
            side(Track::Computer, None),
        ];
        let length = Duration::from_secs(5);
        let Ended::Saved { id, why } = desk.save(&call.id, taken, length, Why::Asked) else {
            panic!("not saved");
        };
        assert!(matches!(why, Why::Disk(_)), "{failing}: {why:?}");
        let saved = calls.list().into_iter().find(|c| c.id == id).unwrap();
        assert!(saved.state == State::Waiting);
        // As long as what is there, and the other side is put in order.
        let longest = (failing as f64 / 16_000.0).max(5.0);
        assert!((saved.seconds - longest).abs() < 0.01, "{}", saved.seconds);
        let computer = TrackReader::open(&calls.track(&id, Track::Computer).unwrap());
        assert_eq!(computer.unwrap().length(), length);
    }
}

#[test]
fn a_pause_is_cut_out_to_the_sample() {
    let b = bench(BOTH);
    let id = b.began();
    b.say(Track::Microphone, 500, 100, 0.5);
    b.settle();
    b.order(Order::Pause(b.at(1050)));
    // Half of it was heard before the pause, and comes after.
    b.say(Track::Microphone, 1000, 100, 0.25);
    b.say(Track::Microphone, 2000, 100, 0.7);
    b.settle();
    b.order(Order::Resume(b.at(11_050)));
    // Half of it was heard in the pause.
    b.say(Track::Microphone, 11_000, 100, 0.125);
    b.say(Track::Computer, 12_050, 100, 0.3);
    b.settle();
    b.stop(13_050);
    let mine = b.heard(&id, Track::Microphone);
    let start = loud(&mine, 0.5).0;
    let (from, to) = loud(&mine, 0.25);
    assert_eq!((from - start, to - from), (50, 5));
    let (from, to) = loud(&mine, 0.125);
    assert_eq!((from - start, to - from), (55, 5));
    assert!(mine.iter().all(|v| (v - 0.7).abs() > 0.01));
    assert_eq!(loud(&b.heard(&id, Track::Computer), 0.3).0 - start, 155);
    assert!((b.call().seconds - (start as f64 / 100.0 + 2.55)).abs() < 0.02);
}

#[test]
fn stopped_while_paused_it_is_as_long_as_before_the_pause() {
    let b = bench(BOTH);
    b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    b.settle();
    b.order(Order::Pause(b.at(2000)));
    b.stop(60_000);
    assert!(b.call().seconds < 2.1);
}

#[test]
fn stopped_while_it_begins_it_leaves_nothing_and_closes_what_opens_later() {
    for how in [Order::Stop(Instant::now()), Order::Discard] {
        let b = bench([Opens::Late, Opens::Late]);
        b.order(how);
        assert_eq!(b.next(), Recorded::Ended(Ended::Nothing));
        assert!(b.calls.list().is_empty());
        b.late.send(()).unwrap();
        b.late.send(()).unwrap();
        for track in SIDES {
            b.opened(track);
        }
        wait_until("they close", || b.open.load(Ordering::SeqCst) == 0);
    }
}

#[test]
fn a_side_that_does_not_open_is_named_and_the_other_is_recorded() {
    for (opens, track, why, other) in [
        (
            [Opens::Not(NoSource::NotAllowed), Opens::Well],
            Track::Microphone,
            NoSource::NotAllowed,
            Track::Computer,
        ),
        (
            [Opens::Well, Opens::Not(NoSource::NeedsNewer)],
            Track::Computer,
            NoSource::NeedsNewer,
            Track::Microphone,
        ),
    ] {
        let b = bench(opens);
        let id = b.began();
        assert_eq!(b.next(), Recorded::Missing(track, why));
        b.say(other, 100, 100, 0.5);
        assert_eq!(b.next(), Recorded::Heard(other));
        assert!(matches!(b.stop(1000), Ended::Saved { .. }));
        assert!(!b.calls.track(&id, track).unwrap().exists());
    }
}

#[test]
fn without_both_sides_no_call_appears() {
    let b = bench([
        Opens::Not(NoSource::Failed),
        Opens::Not(NoSource::NotAllowed),
    ]);
    let why = [NoSource::Failed, NoSource::NotAllowed];
    assert_eq!(b.ended(), Ended::NoSources(why));
    assert!(b.calls.list().is_empty());
}

#[test]
fn a_lost_side_leaves_the_other_and_without_both_it_ends_and_is_saved() {
    let b = bench(BOTH);
    let id = b.began();
    let line = |track: Track| b.lines.lock().unwrap()[track as usize].take().unwrap();
    line(Track::Computer).send((Sound::Lost, None)).unwrap();
    assert_eq!(b.next(), Recorded::Lost(Track::Computer));
    b.say(Track::Microphone, 200, 100, 0.5);
    assert_eq!(b.next(), Recorded::Heard(Track::Microphone));
    // A device that is gone without a word is lost too.
    drop(line(Track::Microphone));
    assert_eq!(b.next(), Recorded::Lost(Track::Microphone));
    let why = Why::SourcesLost;
    assert_eq!(b.next(), Recorded::Ended(Ended::Saved { id, why }));
}

#[test]
fn with_too_little_space_it_does_not_begin() {
    let b = bench_with(BOTH, TO_BEGIN - 1, |_| {});
    assert_eq!(b.next(), Recorded::Ended(Ended::NoSpace));
    assert_eq!(b.open.load(Ordering::SeqCst), 0);
    assert!(b.calls.list().is_empty());
    let b = bench_with(BOTH, TO_BEGIN, |_| {});
    b.began();
}

#[test]
#[ignore = "waits for the look at the disk: 10 s"]
fn when_the_space_ends_it_stops_and_is_saved() {
    let b = bench(BOTH);
    let id = b.began();
    b.free.store(TO_GO_ON - 1, Ordering::SeqCst);
    let (_, ended) = b.told.recv_timeout(SOON).unwrap();
    let why = Why::SpaceOver;
    assert_eq!(ended, Recorded::Ended(Ended::Saved { id, why }));
    assert!(b.call().state == State::Waiting);
}

#[test]
fn a_disk_that_does_not_take_the_call_is_said() {
    let b = bench_with(BOTH, u64::MAX, |dir| {
        // A file stands where the folder of the calls would be.
        std::fs::write(dir.path().join("calls"), "x").unwrap();
    });
    assert!(matches!(b.ended(), Ended::Disk(_)));
    assert_eq!(b.open.load(Ordering::SeqCst), 0);
}

#[test]
fn a_track_that_takes_no_more_ends_the_recording_and_it_is_saved() {
    let b = bench(BOTH);
    let id = b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    b.settle();
    // More than a file may hold: 40 hours later.
    b.say(Track::Microphone, 40 * 3_600_000, 100, 0.5);
    let why = Why::Disk(io::ErrorKind::FileTooLarge);
    assert_eq!(
        b.ended(),
        Ended::Saved {
            id: id.clone(),
            why
        }
    );
    assert_eq!(loud(&b.heard(&id, Track::Microphone), 0.5).0, 0);
}

#[test]
fn discarded_it_is_gone() {
    let b = bench(BOTH);
    b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    b.settle();
    b.order(Order::Discard);
    assert_eq!(b.ended(), Ended::Nothing);
    assert!(b.calls.list().is_empty());
    assert_eq!(b.open.load(Ordering::SeqCst), 0);
}

#[test]
fn dropped_it_stops_and_is_saved() {
    let mut b = bench(BOTH);
    let id = b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    b.recorder = None;
    let why = Why::Asked;
    assert_eq!(
        b.ended(),
        Ended::Saved {
            id: id.clone(),
            why
        }
    );
    // What came just before the end is there.
    assert_eq!(loud(&b.heard(&id, Track::Microphone), 0.5).0, 0);
}

#[test]
fn killed_at_any_moment_it_is_found_with_all_that_was_said() {
    let b = bench(BOTH);
    let id = b.began();
    b.say(Track::Microphone, 0, 100, 0.5);
    b.say(Track::Computer, 900, 100, 0.25);
    b.settle();
    // As the next start sees the folder, while this one still records.
    let copy = tempfile::tempdir().unwrap();
    let to = copy.path().join("calls").join(&id);
    std::fs::create_dir_all(&to).unwrap();
    for file in std::fs::read_dir(b.calls.folder(&id).unwrap()).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
    }
    let calls = Calls::new(copy.path().join("calls"));
    let mut queue = crate::Queue::start(&calls);
    assert_eq!(queue.take().unwrap().id, id);
    assert!((calls.list()[0].seconds - 1.0).abs() < 0.02);
}

#[test]
fn somebody_heard_is_told_once_a_second_and_a_hum_is_not() {
    let b = bench(BOTH);
    b.began();
    b.say(Track::Computer, 0, 100, HEARD / 2.0);
    b.settle();
    let from = Instant::now();
    for i in 1..5 {
        b.say(Track::Computer, i * 100, 100, 0.1);
    }
    b.say(Track::Microphone, 0, 100, 0.1);
    b.settle();
    b.order(Order::Stop(b.at(1000)));
    let mut heard = [0, 0];
    loop {
        match b.next() {
            Recorded::Heard(track) => heard[track as usize] += 1,
            Recorded::Ended(_) => break,
            other => panic!("{other:?}"),
        }
    }
    // On a computer that was held up here for a second it may be told again.
    let most = 1 + from.elapsed().as_secs();
    assert!(heard.iter().all(|n| (1..=most).contains(n)), "{heard:?}");
}

#[test]
fn of_a_note_there_is_one_side_and_its_loudness() {
    let b = note(Opens::Well);
    let id = b.began();
    b.say(Track::Microphone, 0, 200, 0.1);
    b.say(Track::Microphone, 200, 200, 0.0);
    b.settle();
    assert_eq!(b.open.load(Ordering::SeqCst), 1);
    b.order(Order::Stop(b.at(400)));
    let mut told = vec![];
    let ended = loop {
        match b.next() {
            Recorded::Ended(ended) => break ended,
            what => told.push(what),
        }
    };
    let [
        Recorded::Level(loud),
        Recorded::Heard(Track::Microphone),
        Recorded::Level(quiet),
    ] = told[..]
    else {
        panic!("{told:?}");
    };
    assert!((loud - 0.1).abs() < 0.001 && quiet == 0.0, "{loud} {quiet}");
    assert_eq!(ended, saved(&id, Why::Asked));
    let call = b.call();
    assert!(call.kind == Kind::Note && call.state == State::Waiting);
    assert!((call.seconds - 0.4).abs() < 0.001, "{}", call.seconds);
    let other = b.calls.track(&id, Track::Computer).unwrap();
    assert!(!other.exists());
}

#[test]
fn a_note_without_a_microphone_does_not_begin() {
    let b = note(Opens::Not(NoSource::NotAllowed));
    assert_eq!(b.ended(), Ended::NoSources([NoSource::NotAllowed; 2]));
    assert!(b.calls.list().is_empty());
}

#[test]
fn a_note_whose_microphone_is_gone_is_saved() {
    let b = note(Opens::Well);
    let id = b.began();
    b.say(Track::Microphone, 0, 200, 0.1);
    b.lines.lock().unwrap()[0] = None;
    assert_eq!(b.ended(), saved(&id, Why::SourcesLost));
}

#[test]
fn a_note_thrown_away_leaves_nothing() {
    let b = note(Opens::Well);
    b.began();
    b.say(Track::Microphone, 0, 200, 0.1);
    b.settle();
    b.order(Order::Discard);
    assert_eq!(b.ended(), Ended::Nothing);
    assert!(b.calls.list().is_empty());
}

#[test]
fn a_note_killed_at_any_moment_is_found() {
    let b = note(Opens::Well);
    let id = b.began();
    b.say(Track::Microphone, 0, 500, 0.1);
    b.settle();
    // As the next start of a Tyts that was killed.
    assert_eq!(b.calls.recover(), [id]);
    let call = b.call();
    assert!(call.state == State::Waiting && call.seconds == 0.5);
}

#[test]
fn ten_minutes_stay_in_step() {
    let b = bench(BOTH);
    let id = b.began();
    // The microphone gives 16 010 samples in a second of the clock, the computer speaks once in a minute.
    for i in 1..3000_u64 {
        let line = b.lines.lock().unwrap()[0].clone().unwrap();
        let at = b.at(i * 200);
        let samples = vec![0.01; if i % 5 == 0 { 3210 } else { 3200 }];
        line.send((Sound::Heard { at, samples }, None)).unwrap();
        if i % 300 == 0 {
            b.say(Track::Computer, i * 200, 100, 0.25);
        }
    }
    b.settle();
    b.stop(600_000);
    let theirs = b.heard(&id, Track::Computer);
    let first = theirs.iter().position(|v| *v > 0.2).unwrap();
    let last = theirs.iter().rposition(|v| *v > 0.2).unwrap();
    assert_eq!((first, last), (6000, 54_009));
    let mine = b.heard(&id, Track::Microphone).len();
    assert!(mine.abs_diff(60_000) <= 21, "{mine}");
}
