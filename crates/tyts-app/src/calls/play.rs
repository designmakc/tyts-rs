//! The sound of a call: its tracks read ahead, put together and handed to the player.
//!
//! The player asks for sound on the system's own thread, which must not wait: there is no lock, no memory taken and no
//! disk there, only a ring of numbers that a thread of ours fills.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use tyts_calls::TrackReader;

/// Samples in a second.
const RATE: u64 = 16_000;
/// Read at a time, and how much waits for the player at most.
const PIECE: u64 = RATE / 2;
const AHEAD: u64 = RATE + PIECE;
/// How often the thread looks whether there is room again.
const LOOKS: Duration = Duration::from_millis(50);

/// Fills what it is given and says how much of it; 0: the sound is over.
pub type More = Box<dyn FnMut(&mut [f32]) -> usize + Send>;
/// Starts the player. None: there is nothing to play with.
pub type Player = fn(More) -> Option<Voice>;

/// Plays until it is dropped.
pub struct Voice {
    /// Whether nothing more will be heard: all of it was, or the device is gone.
    pub is_silent: Box<dyn Fn() -> bool>,
    /// How many samples it takes before they are heard.
    pub ahead: u64,
}

#[cfg(test)]
pub fn no_player(_: More) -> Option<Voice> {
    None
}

/// What the system plays with. It opens on a thread of its own: that may take seconds.
#[derive(Default)]
struct Speaker {
    player: Option<tyts_platform::Player>,
    failed: bool,
    left: bool,
}

struct Held(Arc<Mutex<Speaker>>);

impl Held {
    fn speaker(&self) -> MutexGuard<'_, Speaker> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_silent(&self) -> bool {
        let speaker = self.speaker();
        let player = speaker.player.as_ref();
        speaker.failed || player.is_some_and(tyts_platform::Player::is_finished)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut speaker = self.speaker();
        speaker.left = true;
        speaker.player = None;
    }
}

/// On the system's default device.
pub fn aloud(more: More) -> Option<Voice> {
    let here = Held(Arc::default());
    let opens = here.0.clone();
    thread::spawn(move || {
        let player = tyts_platform::Player::start(more);
        // Only for a moment: it is the main thread that waits for it.
        let mut speaker = opens.lock().unwrap_or_else(PoisonError::into_inner);
        match player {
            Ok(player) if !speaker.left => speaker.player = Some(player),
            Ok(_) => {}
            Err(e) => {
                tyts_core::log!("the sound of a call is not played: {e:?}");
                speaker.failed = true;
            }
        }
    });
    Some(Voice {
        is_silent: Box::new(move || here.is_silent()),
        // See `tyts_platform::Player::start`.
        ahead: RATE * 3 / 10,
    })
}

struct Ring {
    /// The bits of the samples.
    samples: Box<[AtomicU32]>,
    /// How many were ever put in and taken out. Each is written by one thread alone.
    put: AtomicU64,
    taken: AtomicU64,
    /// Nothing more is to come.
    ended: AtomicBool,
    /// Because no track can be read.
    failed: AtomicBool,
    /// Nobody listens any more.
    left: AtomicBool,
}

impl Ring {
    fn new() -> Ring {
        Ring {
            samples: (0..AHEAD).map(|_| AtomicU32::new(0)).collect(),
            put: AtomicU64::new(0),
            taken: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            left: AtomicBool::new(false),
        }
    }

    fn room(&self) -> u64 {
        AHEAD - (self.put.load(Ordering::Relaxed) - self.taken.load(Ordering::Acquire))
    }

    /// There is room for them.
    fn put(&self, samples: &[f32]) {
        let put = self.put.load(Ordering::Relaxed);
        for (i, sample) in (put..).zip(samples) {
            self.samples[(i % AHEAD) as usize].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.put
            .store(put + samples.len() as u64, Ordering::Release);
    }

    /// For the player. What is late is silence, and the place in the call waits for it.
    fn take(&self, out: &mut [f32]) -> usize {
        // Before the count: what was put last is counted then.
        let ended = self.ended.load(Ordering::Acquire);
        let taken = self.taken.load(Ordering::Relaxed);
        let ready = self.put.load(Ordering::Acquire) - taken;
        let count = ready.min(out.len() as u64) as usize;
        for (i, sample) in (taken..).zip(&mut out[..count]) {
            *sample = f32::from_bits(self.samples[(i % AHEAD) as usize].load(Ordering::Relaxed));
        }
        self.taken.store(taken + count as u64, Ordering::Release);
        if ended {
            return count;
        }
        out[count..].fill(0.0);
        out.len()
    }

    fn is_over(&self) -> bool {
        self.ended.load(Ordering::Acquire)
            && self.taken.load(Ordering::Acquire) == self.put.load(Ordering::Acquire)
    }
}

/// Plays while it lives.
pub struct Playing {
    ring: Arc<Ring>,
    /// The sample it began with.
    from: u64,
    voice: Voice,
}

impl Playing {
    /// From the second `from` on. None: there is nothing to play with.
    pub fn start(tracks: Vec<PathBuf>, from: f64, player: Player) -> Option<Playing> {
        let from = (from.max(0.0) * RATE as f64).round() as u64;
        let ring = Arc::new(Ring::new());
        let asked = ring.clone();
        let voice = player(Box::new(move |out| asked.take(out)))?;
        let filled = ring.clone();
        thread::spawn(move || read(&tracks, from, &filled));
        Some(Playing { ring, from, voice })
    }

    /// The second of the call that is heard now.
    pub fn at(&self) -> f64 {
        let taken = self.ring.taken.load(Ordering::Acquire);
        self.from
            .saturating_add(taken.saturating_sub(self.voice.ahead)) as f64
            / RATE as f64
    }

    /// All of it was heard.
    pub fn is_over(&self) -> bool {
        self.ring.is_over() && (self.voice.is_silent)()
    }

    /// There is more of it, and nothing to hear it with, or it cannot be read.
    pub fn is_broken(&self) -> bool {
        let more = !self.ring.is_over() || self.ring.failed.load(Ordering::Acquire);
        more && (self.voice.is_silent)()
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.ring.left.store(true, Ordering::Release);
    }
}

/// A track that cannot be read is silent, and the other is heard.
fn read(tracks: &[PathBuf], mut at: u64, ring: &Ring) {
    let mut readers: Vec<TrackReader> = tracks
        .iter()
        .filter_map(|track| TrackReader::open(track).ok())
        .collect();
    while !ring.left.load(Ordering::Acquire) {
        if ring.room() < PIECE {
            thread::sleep(LOOKS);
            continue;
        }
        let mut pieces = Vec::new();
        readers.retain_mut(|reader| {
            let piece = reader.read(moment(at), moment(PIECE));
            piece.map(|piece| pieces.push(piece)).is_ok()
        });
        let sound = mixed(pieces);
        if sound.is_empty() {
            ring.failed.store(readers.is_empty(), Ordering::Release);
            break;
        }
        at += sound.len() as u64;
        ring.put(&sound);
    }
    ring.ended.store(true, Ordering::Release);
}

fn moment(samples: u64) -> Duration {
    // Whole, so that no sample is lost between two pieces.
    Duration::from_secs(samples / RATE)
        + Duration::from_nanos(samples % RATE * (1_000_000_000 / RATE))
}

/// As long as the longest.
fn mixed(pieces: Vec<Vec<f32>>) -> Vec<f32> {
    let mut all: Vec<f32> = Vec::new();
    for piece in pieces {
        if piece.len() > all.len() {
            all.resize(piece.len(), 0.0);
        }
        for (sum, sample) in all.iter_mut().zip(piece) {
            *sum = (*sum + sample).clamp(-1.0, 1.0);
        }
    }
    all
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::time::Instant;
    use tyts_calls::{TrackWriter, shrink};

    thread_local! {
        /// What the player of a test was given.
        static GIVEN: RefCell<Option<More>> = const { RefCell::new(None) };
        /// It has said all that it was given, or its device is gone.
        pub static SILENT: Cell<bool> = const { Cell::new(false) };
    }

    struct Closed;

    impl Drop for Closed {
        fn drop(&mut self) {
            GIVEN.take();
        }
    }

    /// Plays when `hear` says so.
    pub fn quiet_player(more: More) -> Option<Voice> {
        GIVEN.set(Some(more));
        SILENT.set(false);
        let closes = Closed;
        Some(Voice {
            is_silent: Box::new(move || {
                let _here = &closes;
                SILENT.get()
            }),
            ahead: 0,
        })
    }

    pub fn plays() -> bool {
        GIVEN.with_borrow(Option::is_some)
    }

    /// The next `count` samples, or those there are. The reading may be late, which is silence in the player.
    pub fn hear(playing: &Playing, count: usize) -> Vec<f32> {
        let until = Instant::now() + Duration::from_secs(20);
        let mut heard = Vec::new();
        while heard.len() < count {
            assert!(Instant::now() < until, "no sound comes");
            let before = playing.at();
            let mut out = vec![9.0; (count - heard.len()).min(441)];
            let given = GIVEN.with_borrow_mut(|more| more.as_mut().unwrap()(&mut out));
            if given == 0 {
                SILENT.set(true);
                break;
            }
            let real = ((playing.at() - before) * RATE as f64).round() as usize;
            assert!(out[real..given].iter().all(|s| *s == 0.0));
            heard.extend(&out[..real]);
            if real == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        heard
    }

    /// A track where the second `i` is as loud as `levels[i]`.
    pub fn track(dir: &Path, name: &str, levels: &[f32]) -> PathBuf {
        let file = dir.join(name);
        let mut track = TrackWriter::create(&file).unwrap();
        let sound: Vec<f32> = levels
            .iter()
            .flat_map(|level| vec![*level; RATE as usize])
            .collect();
        track.write(Duration::ZERO, &sound).unwrap();
        track.finish().unwrap();
        file
    }

    fn near(heard: &[f32], level: f32) {
        assert!(!heard.is_empty());
        let far = heard.iter().find(|s| (**s - level).abs() > 0.001);
        assert_eq!(far, None, "not {level}");
    }

    #[test]
    fn both_sides_are_heard_at_once_and_the_longer_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let mine = track(dir.path(), "a.wav", &[0.25, 0.75]);
        let theirs = track(dir.path(), "b.wav", &[0.5, 0.75, 0.125]);
        let playing = Playing::start(vec![mine, theirs], 0.0, quiet_player).unwrap();
        near(&hear(&playing, 16_000), 0.75);
        assert_eq!(playing.at(), 1.0);
        // Not past what a player can do.
        near(&hear(&playing, 16_000), 1.0);
        near(&hear(&playing, 99_999), 0.125);
        assert_eq!(playing.at(), 3.0);
        assert!(playing.is_over());
    }

    #[test]
    fn it_begins_where_it_was_asked_to_and_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.wav");
        let mut writer = TrackWriter::create(&file).unwrap();
        let steps: Vec<f32> = (0..60_000)
            .map(|i| (i % 30_000) as f32 / 32_768.0)
            .collect();
        writer.write(Duration::ZERO, &steps).unwrap();
        writer.finish().unwrap();
        let playing = Playing::start(vec![file], 0.3333, quiet_player).unwrap();
        let first = (0.3333f64 * 16_000.0).round() as usize;
        let heard = hear(&playing, 99_999);
        assert_eq!(heard.len(), 60_000 - first);
        for (heard, right) in heard.iter().zip(&steps[first..]) {
            assert!((heard - right).abs() < 0.0001);
        }
    }

    #[test]
    fn a_shrunk_track_and_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let small = track(dir.path(), "a.wav", &[0.5, 0.5]);
        shrink(&small).unwrap();
        let gone = dir.path().join("none.wav");
        let playing = Playing::start(vec![gone.clone(), small], 1.0, quiet_player).unwrap();
        let heard = hear(&playing, 99_999);
        assert_eq!(heard.len(), 16_000);
        assert!(heard[8000..].iter().all(|s| (s - 0.5).abs() < 0.05));

        assert!(playing.is_over() && !playing.is_broken());

        let playing = Playing::start(vec![gone], 0.0, quiet_player).unwrap();
        assert!(hear(&playing, 10).is_empty());
        assert!(playing.is_broken(), "nothing of it can be read");
    }

    /// The disk is gone while it is heard.
    #[test]
    fn tracks_that_can_no_longer_be_read_are_no_end_of_the_sound() {
        for has_other in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = track(dir.path(), "a.wav", &[0.5; 6]);
            let other = track(dir.path(), "b.wav", &[0.25; 5]);
            let mut tracks = vec![file.clone()];
            tracks.extend(has_other.then_some(other));
            let playing = Playing::start(tracks, 0.0, quiet_player).unwrap();
            hear(&playing, 100);
            let cut = std::fs::File::options().write(true).open(&file).unwrap();
            cut.set_len(1_000).unwrap();
            let heard = hear(&playing, 999_999).len() + 100;
            assert!(heard < 6 * 16_000);
            assert_eq!(playing.is_broken(), !has_other);
            if has_other {
                assert_eq!(heard, 5 * 16_000, "the other side is heard to its end");
            }
        }
    }

    #[test]
    fn a_place_that_cannot_be_is_the_beginning_or_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let file = track(dir.path(), "a.wav", &[0.5]);
        let of = |from| Playing::start(vec![file.clone()], from, quiet_player).unwrap();
        for from in [-3.0, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!(hear(&of(from), 99_999).len(), 16_000, "{from}");
        }
        for from in [1e9, 1e300, f64::INFINITY] {
            let playing = of(from);
            assert!(hear(&playing, 10).is_empty(), "{from}");
            assert!(playing.is_over() && !playing.is_broken(), "{from}");
            assert!(playing.at().is_finite());
        }
    }

    #[test]
    fn a_start_past_the_end_is_over_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = track(dir.path(), "a.wav", &[0.5]);
        let playing = Playing::start(vec![file], 7.0, quiet_player).unwrap();
        assert!(hear(&playing, 10).is_empty());
        assert!(playing.is_over());
    }

    /// The system's thread is never kept: what is not read yet is silence, and not the end.
    #[test]
    fn what_is_late_is_silence_and_the_place_waits() {
        let ring = Ring::new();
        let mut out = [9.0; 4];
        assert_eq!(ring.take(&mut out), 4);
        assert_eq!(out, [0.0; 4]);
        assert_eq!(ring.taken.load(Ordering::Relaxed), 0);
        ring.put(&[0.5; 6]);
        assert_eq!(ring.take(&mut out), 4);
        assert_eq!(ring.take(&mut out), 4);
        assert_eq!(out, [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(ring.taken.load(Ordering::Relaxed), 6);
        ring.put(&[0.25; 3]);
        ring.ended.store(true, Ordering::Release);
        assert!(!ring.is_over());
        assert_eq!(ring.take(&mut out), 3);
        assert_eq!(ring.take(&mut out), 0);
        assert!(ring.is_over());
    }

    #[test]
    fn dropped_it_is_silent_and_without_a_player_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = track(dir.path(), "a.wav", &[0.5; 5]);
        let playing = Playing::start(vec![file.clone()], 0.0, quiet_player).unwrap();
        let ring = playing.ring.clone();
        hear(&playing, 100);
        drop(playing);
        assert!(!plays());
        // The thread that reads ends too.
        let until = Instant::now() + Duration::from_secs(20);
        while Arc::strong_count(&ring) > 1 {
            assert!(Instant::now() < until, "still reads");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(Playing::start(vec![file], 0.0, no_player).is_none());
    }
}
