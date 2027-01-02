//! A recorded call into who said what, piece by piece, so that it can stop anywhere and go on later.

use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;
use std::{fmt, io};

use tyts_core::Lang;
use tyts_speech::{RATE, Speech, SpeechError, Word};

use crate::echo::mute_echo;
use crate::store::is_time;
use crate::{Calls, Draft, Kind, Said, State, Track, TrackReader, meeting, solo};

/// How much of a track is in memory at once, and how much is done again after a stop.
const PIECE: Duration = Duration::from_secs(300);
/// The shortest pause a piece may end in: 0.3 s.
const QUIET: usize = RATE as usize * 3 / 10;

/// How transcribing ended when nothing went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// `skipped`: stretches of speech, up to 30 s each, that the model could not do.
    Done { skipped: u32 },
    /// `go_on` said so. The next `transcribe` goes on from here.
    Stopped,
}

/// Why a call has no text. Never holds what was said nor what the call is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallError {
    /// Neither side has a track.
    NoSound,
    /// The model fails.
    Speech,
    /// The files of the call cannot be read or written.
    Disk(io::ErrorKind),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::NoSound => write!(f, "the call has no sound"),
            CallError::Speech => write!(f, "the speech model fails"),
            CallError::Disk(why) => write!(f, "files of the call: {why}"),
        }
    }
}

impl std::error::Error for CallError {}

impl From<io::Error> for CallError {
    fn from(e: io::Error) -> CallError {
        CallError::Disk(e.kind())
    }
}

/// Transcribes a call that is no longer being recorded, or goes on where it was stopped. The call is `Transcribing`
/// meanwhile, and then `Done`, `Waiting` after a stop, or `Failed`; a stop or a failure keeps what is ready.
///
/// `among`, `words`: as in [`Speech::phrase`]. `right`: puts the person's words and corrections into a line.
///
/// `go_on` is told the share done, 0 to 1, after every stretch of speech up to 30 s. Dictation that comes meanwhile is
/// to be served inside it, however long that takes, and the answer is still `true`. `false` is for leaving Tyts and for
/// cancelling only: up to 5 minutes of sound are then done anew the next time, and with a stop at every phrase the work
/// would never move on.
pub fn transcribe(
    calls: &Calls,
    id: &str,
    speech: &Speech,
    among: &[Lang],
    words: &[&str],
    right: impl Fn(&str) -> String,
    go_on: impl FnMut(f64) -> bool,
) -> Result<End, CallError> {
    let hear = |sound: &[f32]| {
        let pieces = speech.phrase(sound, among, words)?;
        Ok(pieces.into_iter().flat_map(|p| p.words).collect())
    };
    run(calls, id, |sound| speech.pieces(sound), hear, right, go_on)
}

/// `transcribe` with a model of any kind: `split` finds the speech, each stretch up to 30 s, and `hear` its words.
fn run(
    calls: &Calls,
    id: &str,
    split: impl Fn(&[f32]) -> Vec<Range<usize>>,
    hear: impl Fn(&[f32]) -> Result<Vec<Word>, SpeechError>,
    right: impl Fn(&str) -> String,
    go_on: impl FnMut(f64) -> bool,
) -> Result<End, CallError> {
    let kind = calls.change(id, |c| c.state = State::Transcribing)?.kind;
    let ended = listen(calls, id, kind, split, hear, go_on).and_then(|draft| {
        let Some(draft) = draft else {
            return Ok(End::Stopped);
        };
        let skipped = draft.skipped;
        let [mine, theirs] = draft.words;
        let mut lines = match kind {
            Kind::Call => meeting(mine, theirs),
            Kind::File | Kind::Note => solo(mine),
        };
        for line in &mut lines {
            line.text = right(&line.text);
        }
        calls.save_lines(id, &lines)?;
        Ok(End::Done { skipped })
    });
    let state = match ended {
        Ok(End::Done { .. }) => State::Done,
        Ok(End::Stopped) => State::Waiting,
        Err(_) => State::Failed,
    };
    let changed = calls.change(id, |c| c.state = state);
    let end = ended?;
    changed?;
    Ok(end)
}

/// The words of both tracks; None when stopped.
fn listen(
    calls: &Calls,
    id: &str,
    kind: Kind,
    split: impl Fn(&[f32]) -> Vec<Range<usize>>,
    hear: impl Fn(&[f32]) -> Result<Vec<Word>, SpeechError>,
    mut go_on: impl FnMut(f64) -> bool,
) -> Result<Option<Draft>, CallError> {
    let mut tracks = [open(calls, id, Track::Microphone)?, None];
    if kind == Kind::Call {
        tracks[1] = open(calls, id, Track::Computer)?;
    }
    if tracks.iter().all(Option::is_none) {
        return Err(CallError::NoSound);
    }
    // All the places are in samples: in seconds a place may be a little before the end for ever.
    let lengths = tracks
        .each_ref()
        .map(|t| t.as_ref().map_or(0, |t| samples(t.length())));
    let total = time(lengths[0] + lengths[1]).as_secs_f64();

    let (mut draft, done) = believed(calls.draft(id)?, lengths);
    let mut faulted = false;
    for side in 0..tracks.len() {
        let [mic, computer] = &mut tracks;
        let (track, others) = if side == 0 {
            (mic, computer.as_mut())
        } else {
            (computer, None)
        };
        let (Some(track), mut others) = (track, others) else {
            continue;
        };
        let (mut from, length) = (done[side], lengths[side]);
        let before = if side == 0 { 0 } else { lengths[0] };
        let mut tell = |at: usize| go_on((time(before + at).as_secs_f64() / total).min(1.0));

        while from < length {
            let mut sound = track.read(time(from), PIECE)?;
            let theirs = others
                .as_mut()
                .map(|t| t.read(time(from), PIECE))
                .transpose()?;
            // A fault while looking for the speech costs the piece.
            let speech = catch_unwind(AssertUnwindSafe(|| {
                if let Some(theirs) = theirs {
                    mute_echo(&mut sound, &theirs, &split(&theirs));
                }
                split(&sound)
            }));
            let (speech, end) = match speech {
                Ok(speech) if from + sound.len() < length => {
                    let end = cut_at_silence(&speech, sound.len());
                    (speech, end)
                }
                Ok(speech) => (speech, sound.len()),
                Err(_) if faulted => return Err(CallError::Speech),
                Err(_) => {
                    faulted = true;
                    draft.skipped = draft.skipped.saturating_add(1);
                    (Vec::new(), sound.len())
                }
            };
            for stretch in speech.into_iter().filter(|s| s.end <= end) {
                let until = from + stretch.end;
                let start = time(from + stretch.start).as_secs_f64();
                match catch_unwind(AssertUnwindSafe(|| hear(&sound[stretch]))) {
                    Ok(Ok(words)) => {
                        faulted = false;
                        draft.words[side].extend(words.into_iter().map(|w| Said {
                            word: w.text,
                            start: start + f64::from(w.start),
                            end: start + f64::from(w.end),
                        }));
                    }
                    Ok(Err(_)) => draft.skipped = draft.skipped.saturating_add(1),
                    // tinyasr keeps nothing of a pass that broke off, so one fault is the stretch's. Two in a row
                    // are the model's.
                    Err(_) if faulted => return Err(CallError::Speech),
                    Err(_) => {
                        faulted = true;
                        draft.skipped = draft.skipped.saturating_add(1);
                    }
                }
                if !tell(until) {
                    return Ok(None);
                }
            }
            // Nothing more to read is the end, whatever the length.
            from = if sound.is_empty() { length } else { from + end };
            draft.done[side] = time(from).as_secs_f64();
            calls.save_draft(id, &draft)?;
            if !tell(from) {
                return Ok(None);
            }
        }
    }
    if draft.skipped > 0 && draft.words.iter().all(Vec::is_empty) {
        // The next time from the start, not from this nothing.
        calls.save_draft(id, &nothing_yet())?;
        return Err(CallError::Speech);
    }
    Ok(Some(draft))
}

/// None when there is no such track, or the file is not one of Tyts's. A disk that cannot be read is an error: the
/// call must not look like one where that side was silent.
fn open(calls: &Calls, id: &str, track: Track) -> io::Result<Option<TrackReader>> {
    match TrackReader::open(&calls.track(id, track)?) {
        Ok(track) => Ok(Some(track)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn nothing_yet() -> Draft {
    Draft {
        words: [Vec::new(), Vec::new()],
        done: [0.0; 2],
        skipped: 0,
    }
}

/// The draft as far as it can be true, and the sample each track is done up to. The file may hold anything: a side with an
/// impossible time starts over.
fn believed(draft: Option<Draft>, lengths: [usize; 2]) -> (Draft, [usize; 2]) {
    let mut draft = draft.unwrap_or_else(nothing_yet);
    let mut done = [0; 2];
    for side in 0..2 {
        let end = time(lengths[side]).as_secs_f64();
        let place = Duration::try_from_secs_f64(draft.done[side]).ok();
        let place = place.map(samples).filter(|place| *place <= lengths[side]);
        let possible =
            |w: &Said| 0.0 <= w.start && w.start <= w.end && w.start <= end && is_time(w.end);
        match place {
            Some(place) if draft.words[side].iter().all(possible) => done[side] = place,
            _ => draft.words[side].clear(),
        }
    }
    (draft, done)
}

/// The nearest whole sample.
fn samples(time: Duration) -> usize {
    let samples = (time.as_nanos() * u128::from(RATE) + 500_000_000) / 1_000_000_000;
    usize::try_from(samples).unwrap_or(usize::MAX)
}

/// How long so many samples last.
fn time(samples: usize) -> Duration {
    Duration::from_nanos(samples as u64 * (1_000_000_000 / u64::from(RATE)))
}

/// Where a piece of `length` samples ends: in the middle of its last pause of 0.3 s or more (after the last speech, 1 s
/// before the end at most), so that no word is split. Without such a pause, where the last stretch begins.
fn cut_at_silence(speech: &[Range<usize>], length: usize) -> usize {
    let ends = std::iter::once(0).chain(speech.iter().map(|s| s.end));
    let starts = speech.iter().map(|s| s.start).chain([length]);
    let pause = ends.zip(starts).filter(|(a, b)| a + QUIET <= *b).last();
    match (pause, speech.last()) {
        (Some((a, b)), _) if b == length => a.midpoint(b).max(b.saturating_sub(RATE as usize)),
        (Some((a, b)), _) => a.midpoint(b),
        (None, Some(last)) if last.start > 0 => last.start,
        _ => length,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fs;

    use super::*;
    use crate::TrackWriter;

    const SECOND: usize = RATE as usize;

    /// A track of speech, each stretch as loud as its number: (number, from, to), in seconds.
    fn sound(seconds: usize, speech: &[(u8, usize, usize)]) -> Vec<f32> {
        let mut sound = vec![0.0; seconds * SECOND];
        for (number, from, to) in speech {
            sound[from * SECOND..to * SECOND].fill(f32::from(*number) / 128.0);
        }
        sound
    }

    /// Where the sound is not silent, up to 30 s each.
    fn split(sound: &[f32]) -> Vec<Range<usize>> {
        let mut spans: Vec<Range<usize>> = Vec::new();
        for at in (0..sound.len()).step_by(SECOND) {
            let end = (at + SECOND).min(sound.len());
            match spans.last_mut() {
                _ if sound[at] == 0.0 => {}
                Some(last)
                    if last.end == at
                        && last.len() < 30 * SECOND
                        && sound[last.start] == sound[at] =>
                {
                    last.end = end;
                }
                _ => spans.push(at..end),
            }
        }
        spans
    }

    /// The number of the stretch, said in its first second.
    fn hear(sound: &[f32]) -> Result<Vec<Word>, SpeechError> {
        Ok(vec![Word {
            text: format!("w{}.", (sound[0] * 128.0).round()),
            start: 0.25,
            end: 1.0,
        }])
    }

    struct Made {
        _dir: tempfile::TempDir,
        calls: Calls,
        id: String,
    }

    fn call(kind: Kind, mic: Option<Vec<f32>>, computer: Option<Vec<f32>>) -> Made {
        let dir = tempfile::tempdir().unwrap();
        let calls = Calls::new(dir.path().join("calls"));
        let id = calls.create(kind, "a title", None).unwrap().id;
        for (track, sound) in [(Track::Microphone, mic), (Track::Computer, computer)] {
            if let Some(sound) = sound {
                let mut file = TrackWriter::create(&calls.track(&id, track).unwrap()).unwrap();
                file.write(Duration::ZERO, &sound).unwrap();
                file.finish().unwrap();
            }
        }
        Made {
            _dir: dir,
            calls,
            id,
        }
    }

    impl Made {
        fn go(&self, go_on: impl FnMut(f64) -> bool) -> Result<End, CallError> {
            self.go_with(hear, go_on)
        }

        fn go_with(
            &self,
            hear: impl Fn(&[f32]) -> Result<Vec<Word>, SpeechError>,
            go_on: impl FnMut(f64) -> bool,
        ) -> Result<End, CallError> {
            run(&self.calls, &self.id, split, hear, str::to_owned, go_on)
        }

        fn state(&self) -> State {
            self.calls.list()[0].state
        }

        /// Who, when, what.
        fn lines(&self) -> Vec<(Track, f64, String)> {
            let lines = self.calls.lines(&self.id).unwrap();
            lines
                .into_iter()
                .map(|l| (l.who, l.start, l.text))
                .collect()
        }

        fn draft(&self) -> Option<Draft> {
            self.calls.draft(&self.id).unwrap()
        }
    }

    const DONE: Result<End, CallError> = Ok(End::Done { skipped: 0 });

    /// 11 minutes, three pieces, speech over the ends of the first two.
    fn long() -> Made {
        call(
            Kind::Call,
            Some(sound(660, &[(1, 10, 20), (2, 280, 320), (3, 650, 660)])),
            Some(sound(400, &[(4, 30, 40), (5, 200, 390)])),
        )
    }

    #[test]
    fn a_piece_ends_in_a_pause_never_inside_speech() {
        let s = SECOND;
        assert_eq!(
            cut_at_silence(&[0..100 * s, 102 * s..300 * s], 300 * s),
            101 * s
        );
        // Speech on to the end: the last pause before it.
        let speech = [0..50 * s, 51 * s..280 * s, 280 * s..300 * s];
        assert_eq!(cut_at_silence(&speech, 300 * s), 50 * s + s / 2);
        // A pause at the end: 1 s before the end at most.
        assert_eq!(
            cut_at_silence(std::slice::from_ref(&(0..100 * s)), 300 * s),
            299 * s
        );
        assert_eq!(cut_at_silence(&[], 300 * s), 299 * s);
        // No pause at all: where the last stretch begins.
        assert_eq!(cut_at_silence(&[0..30 * s, 30 * s..60 * s], 60 * s), 30 * s);
        // Too short a pause to be sure of.
        assert_eq!(
            cut_at_silence(&[0..30 * s, 30 * s + 100..60 * s], 60 * s),
            30 * s + 100
        );
    }

    #[test]
    fn both_sides_are_there_with_their_times() {
        let made = long();
        assert_eq!(made.go(|_| true), DONE);
        assert_eq!(made.state(), State::Done);
        assert!(made.draft().is_none());
        let lines = made.lines();
        // Every start is that of a stretch, wherever the pieces were cut.
        let starts: Vec<f64> = lines.iter().map(|l| l.1).collect();
        assert!(
            starts.contains(&10.25) && starts.contains(&30.25) && starts.contains(&650.25),
            "{starts:?}"
        );
        assert!(
            lines
                .iter()
                .any(|(who, _, text)| *who == Track::Computer && text.contains("w5."))
        );
        assert!(lines.iter().all(|(who, _, text)| (*who == Track::Computer)
            == (text.contains("w4") || text.contains("w5"))));
    }

    #[test]
    fn a_shrunk_call_is_transcribed_again() {
        let made = long();
        made.go(|_| true).unwrap();
        while let Some((id, track)) = made.calls.next_to_shrink(&[]) {
            made.calls
                .shrink(&id, track, |_| Some(u64::MAX), || true)
                .unwrap();
        }
        let file = made.calls.track(&made.id, Track::Microphone).unwrap();
        assert_eq!(fs::read(file).unwrap()[20], 0x11, "it is a small one");
        made.calls
            .change(&made.id, |c| c.state = State::Waiting)
            .unwrap();
        assert_eq!(made.go(|_| true), DONE);
        // The noise of it is something to this model, but not to a real one.
        let lines = made.lines();
        for word in ["w1.", "w2.", "w3.", "w4.", "w5."] {
            assert!(lines.iter().any(|line| line.2.contains(word)), "{word}");
        }
    }

    #[test]
    fn a_stop_anywhere_does_not_change_the_text() {
        let made = long();
        let mut times = 0;
        made.go(|_| {
            times += 1;
            true
        })
        .unwrap();
        let whole = made.lines();
        for stop in 1..=times {
            made.calls.save_lines(&made.id, &[]).unwrap();
            let mut asked = 0;
            let stopped = made.go(|_| {
                asked += 1;
                asked < stop
            });
            assert_eq!(stopped, Ok(End::Stopped), "{stop}");
            assert_eq!(made.state(), State::Waiting);
            assert!(made.lines().is_empty());
            assert_eq!(made.go(|_| true), DONE);
            assert!(made.lines() == whole, "{stop}");
        }
    }

    #[test]
    fn what_is_ready_is_not_done_again() {
        let made = long();
        made.go(|share| share < 0.5).unwrap();
        let ready = made.draft().unwrap().done[0];
        assert!(ready > 200.0, "{ready}");
        let again = RefCell::new(Vec::new());
        let hear_again = |sound: &[f32]| {
            again.borrow_mut().push((sound[0] * 128.0).round() as u8);
            hear(sound)
        };
        made.go_with(hear_again, |_| true).unwrap();
        assert!(!again.borrow().contains(&1), "{again:?}");
    }

    #[test]
    fn dictation_inside_go_on_changes_nothing() {
        let (quick, slow) = (long(), long());
        quick.go(|_| true).unwrap();
        // The same model hears a phrase in between, and it takes its time.
        let done = slow.go(|_| {
            std::thread::sleep(Duration::from_millis(30));
            hear(&[0.5; 100]).is_ok()
        });
        assert_eq!(done, DONE);
        assert!(slow.lines() == quick.lines());
    }

    #[test]
    fn the_share_grows_to_one() {
        let made = long();
        let mut last = 0.0;
        made.go(|share| {
            assert!(share >= last && share <= 1.0, "{share} after {last}");
            last = share;
            true
        })
        .unwrap();
        assert_eq!(last, 1.0);
    }

    #[test]
    fn no_more_than_five_minutes_are_in_memory() {
        let made = long();
        let most = Cell::new(0);
        let split_seen = |sound: &[f32]| {
            most.set(most.get().max(sound.len()));
            split(sound)
        };
        run(
            &made.calls,
            &made.id,
            split_seen,
            hear,
            str::to_owned,
            |_| true,
        )
        .unwrap();
        assert_eq!(most.get(), 300 * SECOND);
    }

    #[test]
    fn silence_and_empty_tracks_are_a_call_without_words() {
        for (mic, computer) in [(sound(400, &[]), vec![]), (vec![], vec![])] {
            let made = call(Kind::Call, Some(mic), Some(computer));
            assert_eq!(made.go(|_| true), DONE);
            assert_eq!(made.state(), State::Done);
            assert!(made.lines().is_empty());
        }
    }

    #[test]
    fn one_side_is_enough_and_none_is_an_error() {
        let one = || Some(sound(5, &[(1, 1, 3)]));
        let made = call(Kind::Call, None, one());
        assert_eq!(made.go(|_| true), DONE);
        assert!(made.lines() == [(Track::Computer, 1.25, "w1.".into())]);

        // What is no track of Tyts's is no side.
        let made = call(Kind::Call, one(), None);
        fs::write(
            made.calls.track(&made.id, Track::Computer).unwrap(),
            "not a sound",
        )
        .unwrap();
        assert_eq!(made.go(|_| true), DONE);
        assert!(made.lines() == [(Track::Microphone, 1.25, "w1.".into())]);

        let made = call(Kind::Call, None, None);
        assert_eq!(made.go(|_| true), Err(CallError::NoSound));
        assert_eq!(made.state(), State::Failed);
    }

    #[test]
    fn a_track_that_cannot_be_read_is_not_a_call_without_that_side() {
        let made = long();
        // The disk fails in the middle: the track is shorter than it was when it was opened.
        let computer = made.calls.track(&made.id, Track::Computer).unwrap();
        let failed = made.go(|share| {
            if share > 0.7 {
                let file = fs::OpenOptions::new().write(true).open(&computer).unwrap();
                file.set_len(44 + 2 * 310 * SECOND as u64).unwrap();
            }
            true
        });
        assert_eq!(failed, Err(CallError::Disk(io::ErrorKind::UnexpectedEof)));
        assert_eq!(made.state(), State::Failed);
        assert!(made.lines().is_empty());
        assert_eq!(made.draft().unwrap().done[0], 660.0);
    }

    #[test]
    fn a_file_has_one_track_and_all_its_words() {
        let speech = || Some(sound(5, &[(1, 1, 3)]));
        for kind in [Kind::File, Kind::Note] {
            // A computer's track is not a file's: its words are no echo.
            let made = call(kind, speech(), speech());
            assert_eq!(made.go(|_| true), DONE);
            assert!(made.lines() == [(Track::Microphone, 1.25, "w1.".into())]);
        }
    }

    /// Fails on the stretches of `bad` numbers.
    fn failing(bad: &[u8], sound: &[f32], how: fn()) -> Result<Vec<Word>, SpeechError> {
        if bad.contains(&((sound[0] * 128.0).round() as u8)) {
            how();
            return Err(SpeechError::Language("ru".into()));
        }
        hear(sound)
    }

    #[test]
    fn a_stretch_the_model_cannot_do_costs_only_itself() {
        for how in [(|| ()) as fn(), || panic!("a fault")] {
            let track = sound(60, &[(1, 1, 3), (2, 10, 12), (3, 20, 22)]);
            let made = call(Kind::Call, Some(track), None);
            let end = made.go_with(|s| failing(&[2], s, how), |_| true);
            assert_eq!(end, Ok(End::Done { skipped: 1 }));
            let texts: Vec<String> = made.lines().into_iter().map(|l| l.2).collect();
            assert_eq!(texts, ["w1.", "w3."]);
        }
    }

    #[test]
    fn a_model_that_keeps_faulting_is_not_asked_on() {
        let track = sound(60, &[(1, 1, 3), (2, 10, 12), (3, 20, 22), (4, 30, 32)]);
        let made = call(Kind::Call, Some(track), None);
        let asked = Cell::new(0);
        let hear = |s: &[f32]| {
            asked.set(asked.get() + 1);
            failing(&[2, 3], s, || panic!("a fault"))
        };
        assert_eq!(made.go_with(hear, |_| true), Err(CallError::Speech));
        assert_eq!(asked.get(), 3);
        assert_eq!(made.state(), State::Failed);
        assert_eq!(made.go(|_| true), DONE);
        assert_eq!(made.lines().len(), 4);
    }

    #[test]
    fn a_call_the_model_could_not_do_at_all_is_not_done_and_can_be_tried_again() {
        let made = call(Kind::Call, Some(sound(20, &[(1, 1, 3), (2, 10, 12)])), None);
        let end = made.go_with(|s| failing(&[1, 2], s, || ()), |_| true);
        assert_eq!(end, Err(CallError::Speech));
        assert_eq!(made.state(), State::Failed);
        assert_eq!(made.go(|_| true), DONE);
        assert_eq!(made.lines().len(), 2);
    }

    #[test]
    fn a_correction_of_two_words_works() {
        let two = |_: &[f32]| {
            let word = |text: &str, start| Word {
                text: text.into(),
                start,
                end: start + 0.5,
            };
            Ok(vec![word("visual", 0.0), word("studio", 0.5)])
        };
        let made = call(Kind::Call, Some(sound(5, &[(1, 1, 3)])), None);
        let right = |text: &str| text.replace("visual studio", "Visual Studio");
        run(&made.calls, &made.id, split, two, right, |_| true).unwrap();
        assert!(made.lines() == [(Track::Microphone, 1.0, "Visual Studio".into())]);
    }

    #[test]
    fn a_title_given_meanwhile_stays() {
        let made = long();
        made.go(|_| {
            made.calls
                .change(&made.id, |c| c.title = "new".into())
                .unwrap();
            true
        })
        .unwrap();
        assert!(made.calls.list()[0].title == "new" && made.state() == State::Done);
    }

    #[test]
    fn a_draft_too_large_to_read_starts_over() {
        let (good, made) = (long(), long());
        good.go(|_| true).unwrap();
        let file = made.calls.folder(&made.id).unwrap().join("draft.json");
        let large = fs::File::create(file).unwrap();
        large.set_len(crate::store::LARGEST + 1).unwrap();
        assert_eq!(made.go(|_| true), DONE);
        assert!(made.lines() == good.lines());
    }

    #[test]
    fn a_draft_that_cannot_be_true_is_not_believed() {
        for done in [-1.0, 1e300, 401.0] {
            let made = call(Kind::Call, Some(sound(5, &[(1, 1, 3)])), None);
            let words = [
                vec![Said {
                    word: "x".into(),
                    start: 0.0,
                    end: 1.0,
                }],
                vec![],
            ];
            let draft = Draft {
                words,
                done: [done, 0.0],
                skipped: 0,
            };
            made.calls.save_draft(&made.id, &draft).unwrap();
            assert_eq!(made.go(|_| true), DONE);
            assert!(made.lines() == [(Track::Microphone, 1.25, "w1.".into())]);
        }
    }

    #[test]
    fn a_draft_done_almost_to_the_end_ends() {
        let length = 5.0;
        for before in [1e-9, 1e-5, 1.0 / 16_000.0, 0.001] {
            let made = call(Kind::Call, Some(sound(5, &[(1, 1, 3)])), None);
            let draft = Draft {
                done: [length - before, 0.0],
                ..nothing_yet()
            };
            made.calls.save_draft(&made.id, &draft).unwrap();
            let mut asked = 0;
            let end = made.go(|_| {
                asked += 1;
                assert!(asked < 10, "{before}: it never ends");
                true
            });
            assert_eq!(end, DONE, "{before}");
        }
    }

    #[test]
    fn as_many_skipped_as_can_be_counted_are_no_fault() {
        let made = call(Kind::Call, Some(sound(20, &[(1, 1, 3), (2, 10, 12)])), None);
        let draft = Draft {
            skipped: u32::MAX,
            ..nothing_yet()
        };
        made.calls.save_draft(&made.id, &draft).unwrap();
        let end = made.go_with(|s| failing(&[2], s, || ()), |_| true);
        assert_eq!(end, Ok(End::Done { skipped: u32::MAX }));
    }

    #[test]
    fn a_side_with_impossible_numbers_starts_over_and_the_other_does_not() {
        let word = |start, end| Said {
            word: "x".into(),
            start,
            end,
        };
        let good = || vec![word(0.5, 1.0)];
        let (nan, endless) = (f64::NAN, f64::INFINITY);
        let done = [nan, endless, -endless, -1.0, -1e-9, 5.001, 1e300].map(|done| (done, good()));
        let words = [
            (nan, 1.0),
            (0.5, nan),
            (0.5, endless),
            (0.5, 1e300),
            (-0.1, 1.0),
            (1.0, 0.5),
            (6.0, 7.0),
        ];
        let words = words.map(|(start, end)| (2.0, vec![word(start, end)]));
        for (i, (done, words)) in done.into_iter().chain(words).enumerate() {
            let draft = Draft {
                words: [words, good()],
                done: [done, 3.0],
                skipped: 7,
            };
            let (draft, done) = believed(Some(draft), [5 * SECOND, 5 * SECOND]);
            assert!(draft.words[0].is_empty() && draft.words[1] == good(), "{i}");
            assert_eq!((done, draft.skipped), ([0, 3 * SECOND], 7), "{i}");
        }
    }

    #[test]
    fn a_call_that_is_not_there_is_an_error() {
        let made = long();
        made.calls.remove(&made.id).unwrap();
        assert_eq!(
            made.go(|_| true),
            Err(CallError::Disk(io::ErrorKind::NotFound))
        );
    }
}
