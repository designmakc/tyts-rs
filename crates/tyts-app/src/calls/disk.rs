//! What the page of the calls has done on the disk: all of it on one thread, in the order asked, so that no window
//! waits and no later writing is overtaken by an earlier one.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use tyts_calls::{Call, Calls, Format, Line, State, Track, render};
use tyts_core::{Lang, write_picked};
use tyts_platform::free_space;

/// What the person changes in a call.
#[derive(Clone, PartialEq)]
pub enum Change {
    Title(String),
    /// Empty: as Tyts calls that side.
    Name(Track, String),
    Notes(String),
    Line(LineAt, String),
}

/// Which line: its number, and what tells that it is still the same one.
#[derive(Clone, Copy, PartialEq)]
pub struct LineAt {
    pub number: usize,
    pub who: Track,
    pub start: f64,
}

pub enum Do {
    /// With `words` in them; all when there are none.
    List {
        turn: u64,
        words: String,
    },
    Open {
        turn: u64,
        id: String,
    },
    Save {
        turn: u64,
        id: String,
        change: Change,
    },
    Again {
        id: String,
    },
    Delete {
        id: String,
    },
    DeleteSound {
        id: String,
    },
    Text {
        turn: u64,
        id: String,
        lang: Lang,
    },
    /// Where the call is.
    Folder {
        id: String,
    },
    Export {
        id: String,
        format: Format,
        lang: Lang,
        file: PathBuf,
    },
    /// Makes a track of a transcribed call smaller, any but these. Whatever else is asked for stops it.
    Shrink {
        but: Vec<(String, Track)>,
        stop: Stop,
    },
}

/// Of a shrinking: asked for something else since, it stops.
pub struct Stop {
    asked: Arc<AtomicU64>,
    at: u64,
}

impl Stop {
    fn is_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst) != self.at
    }
}

/// What came of a shrinking.
pub enum Shrunk {
    /// There may be more of them.
    One,
    Stopped,
    /// There is nothing more to make smaller.
    Nothing,
    /// It is as it was.
    Failed(String, Track),
}

/// Why it is not done. Never what or where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The call is of a newer Tyts.
    Newer,
    /// There is no such call or line any more.
    Gone,
    /// The call is being recorded or transcribed, or waits for that.
    Busy,
    Disk(io::ErrorKind),
}

pub struct Opened {
    pub call: Call,
    pub lines: Vec<Line>,
    pub notes: String,
    /// The tracks there are.
    pub tracks: Vec<PathBuf>,
}

pub enum Told {
    List {
        turn: u64,
        calls: Vec<(Call, String)>,
    },
    Opened {
        turn: u64,
        opened: Result<Box<Opened>, Trouble>,
    },
    Saved {
        turn: u64,
        id: String,
        change: Change,
        saved: Result<(), Trouble>,
    },
    Again {
        id: String,
        done: Result<(), Trouble>,
    },
    Deleted {
        id: String,
        done: Result<(), Trouble>,
    },
    /// How many bytes that freed.
    SoundDeleted {
        id: String,
        done: Result<u64, Trouble>,
    },
    Text {
        turn: u64,
        text: Result<String, Trouble>,
    },
    /// None: there is none any more.
    Folder(Option<PathBuf>),
    Exported {
        id: String,
        file: PathBuf,
        done: Result<(), Trouble>,
    },
    Shrunk(Shrunk),
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        match e.kind() {
            io::ErrorKind::Unsupported => Trouble::Newer,
            io::ErrorKind::NotFound => Trouble::Gone,
            kind => Trouble::Disk(kind),
        }
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Newer => write!(f, "of a newer Tyts"),
            Trouble::Gone => write!(f, "gone"),
            Trouble::Busy => write!(f, "busy"),
            Trouble::Disk(kind) => write!(f, "{kind}"),
        }
    }
}

/// Dropped, it ends after what was asked.
pub struct Disk {
    asks: Sender<Do>,
    /// How many times a shrinking was to stop.
    asked: Arc<AtomicU64>,
}

impl Disk {
    pub fn start(calls: Arc<Calls>, tell: impl Fn(Told) + Send + 'static) -> Disk {
        let (asks, asked) = channel();
        thread::spawn(move || {
            for what in asked {
                tell(carry_out(&calls, what));
            }
        });
        Disk::to(asks)
    }

    /// To whom is asked: a test does without a thread.
    pub fn to(asks: Sender<Do>) -> Disk {
        let asked = Arc::default();
        Disk { asks, asked }
    }

    pub fn ask(&self, what: Do) {
        self.stop_shrinking();
        self.send(what);
    }

    /// After everything asked for before.
    pub fn shrink(&self, but: Vec<(String, Track)>) {
        let asked = Arc::clone(&self.asked);
        let at = asked.load(Ordering::SeqCst);
        let stop = Stop { asked, at };
        self.send(Do::Shrink { but, stop });
    }

    /// Nothing is waited for here: it stops within a piece of the sound.
    pub fn stop_shrinking(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
    }

    fn send(&self, what: Do) {
        // The thread ends only with this.
        let _ = self.asks.send(what);
    }
}

pub fn carry_out(calls: &Calls, what: Do) -> Told {
    let told = done(calls, what);
    let (what, why) = match &told {
        Told::Opened {
            opened: Err(why), ..
        } => ("opened", why),
        Told::Saved {
            saved: Err(why), ..
        } => ("changed", why),
        Told::Again { done: Err(why), .. } => ("transcribed again", why),
        Told::Deleted { done: Err(why), .. } => ("deleted", why),
        Told::SoundDeleted { done: Err(why), .. } => ("made silent", why),
        Told::Text { text: Err(why), .. } => ("copied", why),
        Told::Exported { done: Err(why), .. } => ("exported", why),
        _ => return told,
    };
    tyts_core::log!("a call was not {what}: {why}");
    told
}

fn done(calls: &Calls, what: Do) -> Told {
    match what {
        Do::List { turn, words } => Told::List {
            turn,
            calls: calls.find(&words),
        },
        Do::Open { turn, id } => Told::Opened {
            turn,
            opened: open(calls, &id).map(Box::new),
        },
        Do::Save { turn, id, change } => {
            let saved = save(calls, &id, &change);
            Told::Saved {
                turn,
                id,
                change,
                saved,
            }
        }
        Do::Again { id } => {
            let done = again(calls, &id);
            Told::Again { id, done }
        }
        Do::Delete { id } => {
            let done = calls.remove(&id).map_err(Trouble::from);
            Told::Deleted { id, done }
        }
        Do::DeleteSound { id } => {
            let done = calls.remove_sound(&id).map_err(Trouble::from);
            Told::SoundDeleted { id, done }
        }
        Do::Text { turn, id, lang } => Told::Text {
            turn,
            text: rendered(calls, &id, Format::Txt, lang)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        },
        Do::Folder { id } => Told::Folder(calls.folder(&id).ok()),
        Do::Export {
            id,
            format,
            lang,
            file,
        } => {
            let done = rendered(calls, &id, format, lang)
                .and_then(|bytes| write_picked(&file, &bytes).map_err(Trouble::from));
            Told::Exported { id, file, done }
        }
        Do::Shrink { but, stop } => Told::Shrunk(shrink(calls, &but, &stop)),
    }
}

fn shrink(calls: &Calls, but: &[(String, Track)], stop: &Stop) -> Shrunk {
    // To look for it takes longer the more calls there are.
    if stop.is_asked() {
        return Shrunk::Stopped;
    }
    let Some((id, track)) = calls.next_to_shrink(but) else {
        return Shrunk::Nothing;
    };
    match calls.shrink(&id, track, free_space, || !stop.is_asked()) {
        Ok(Some(freed)) => {
            tyts_core::log!("a track of a call takes {freed} bytes less");
            Shrunk::One
        }
        Ok(None) => Shrunk::Stopped,
        Err(e) => {
            tyts_core::log!("a track of a call is not made smaller: {:?}", e.kind());
            Shrunk::Failed(id, track)
        }
    }
}

fn open(calls: &Calls, id: &str) -> Result<Opened, Trouble> {
    let call = calls.list().into_iter().find(|call| call.id == id);
    let there = |track| calls.track(id, track).ok().filter(|file| file.is_file());
    Ok(Opened {
        call: call.ok_or(Trouble::Gone)?,
        lines: calls.lines(id)?,
        notes: calls.notes(id)?,
        tracks: [Track::Microphone, Track::Computer]
            .into_iter()
            .filter_map(there)
            .collect(),
    })
}

/// The lines are the person's only then. What the page knows may be of before.
fn settled(calls: &Calls, id: &str) -> Result<(), Trouble> {
    let call = calls.list().into_iter().find(|call| call.id == id);
    match call.ok_or(Trouble::Gone)?.state {
        State::Done | State::Failed => Ok(()),
        State::Recording | State::Waiting | State::Transcribing => Err(Trouble::Busy),
    }
}

fn again(calls: &Calls, id: &str) -> Result<(), Trouble> {
    settled(calls, id)?;
    calls.change(id, |call| call.state = State::Waiting)?;
    Ok(())
}

fn save(calls: &Calls, id: &str, change: &Change) -> Result<(), Trouble> {
    match change {
        Change::Title(title) => {
            calls.change(id, |call| call.title.clone_from(title))?;
        }
        Change::Name(track, name) => {
            let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
            calls.change(id, |call| call.names[*track as usize] = name)?;
        }
        Change::Notes(notes) => calls.save_notes(id, notes)?,
        Change::Line(at, text) => {
            settled(calls, id)?;
            let mut lines = calls.lines(id)?;
            let line = lines
                .get_mut(at.number)
                .filter(|line| line.who == at.who && line.start == at.start)
                .ok_or(Trouble::Gone)?;
            line.text.clone_from(text);
            line.edited = true;
            calls.save_lines(id, &lines)?;
        }
    }
    Ok(())
}

fn rendered(calls: &Calls, id: &str, format: Format, lang: Lang) -> Result<Vec<u8>, Trouble> {
    let Opened {
        call, lines, notes, ..
    } = open(calls, id)?;
    Ok(render(&call, &lines, &notes, format, lang))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc::channel;
    use tyts_calls::Kind;

    fn place() -> (tempfile::TempDir, Calls, String) {
        let dir = tempfile::tempdir().unwrap();
        let calls = Calls::new(dir.path().join("calls"));
        let id = calls.create(Kind::Call, "Herons", None).unwrap().id;
        let line = |who, start, text: &str| Line {
            who,
            start,
            end: start + 1.0,
            text: text.into(),
            edited: false,
        };
        let lines = [
            line(Track::Microphone, 0.0, "the reeds are high"),
            line(Track::Computer, 2.0, "so is the fog"),
        ];
        calls.save_lines(&id, &lines).unwrap();
        calls.change(&id, |call| call.state = State::Done).unwrap();
        (dir, calls, id)
    }

    fn at(number: usize, who: Track, start: f64) -> LineAt {
        LineAt { number, who, start }
    }

    #[test]
    fn each_change_is_on_the_disk_and_touches_nothing_else() {
        let (_dir, calls, id) = place();
        for change in [
            Change::Title("Cranes".into()),
            Change::Name(Track::Computer, " Olena ".into()),
            Change::Notes("ask about the lake".into()),
            Change::Line(at(1, Track::Computer, 2.0), "so was the fog".into()),
        ] {
            save(&calls, &id, &change).unwrap();
        }
        let opened = open(&calls, &id).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(opened.call.title, "Cranes");
        assert_eq!(opened.call.names, [None, Some("Olena".into())]);
        assert_eq!(opened.notes, "ask about the lake");
        assert_eq!(opened.lines[1].text, "so was the fog");
        assert!(opened.lines[1].edited && !opened.lines[0].edited);
        assert_eq!(opened.lines[0].text, "the reeds are high");
        assert!(opened.tracks.is_empty());
        save(&calls, &id, &Change::Name(Track::Computer, " ".into())).unwrap();
        assert_eq!(calls.list()[0].names, [None, None]);
    }

    fn with_tracks(calls: &Calls, id: &str) -> PathBuf {
        for side in [Track::Microphone, Track::Computer] {
            let file = calls.track(id, side).unwrap();
            let mut track = tyts_calls::TrackWriter::create(&file).unwrap();
            track
                .write(std::time::Duration::ZERO, &[0.5; 64_000])
                .unwrap();
            track.finish().unwrap();
        }
        calls.track(id, Track::Microphone).unwrap()
    }

    #[test]
    fn a_shrinking_stops_for_whatever_is_asked_after_it() {
        let (_dir, calls, id) = place();
        let mic = with_tracks(&calls, &id);
        let was = fs::read(&mic).unwrap();
        let (asks, asked) = channel();
        let disk = Disk::to(asks);
        let next = || {
            let mut told = asked.try_iter().map(|what| carry_out(&calls, what));
            let Some(Told::Shrunk(shrunk)) = told.next() else {
                panic!("nothing is shrunk");
            };
            let others = told.count();
            (shrunk, others)
        };
        disk.shrink(vec![]);
        disk.ask(Do::Folder { id: id.clone() });
        assert!(matches!(next(), (Shrunk::Stopped, 1)));
        disk.shrink(vec![]);
        disk.stop_shrinking();
        assert!(matches!(next(), (Shrunk::Stopped, 0)));
        assert_eq!(fs::read(&mic).unwrap(), was);
        // What was asked before is no hindrance.
        for _ in 0..2 {
            disk.shrink(vec![]);
            assert!(matches!(next().0, Shrunk::One));
        }
        assert!(fs::read(&mic).unwrap().len() < was.len() / 3);
        disk.shrink(vec![]);
        assert!(matches!(next().0, Shrunk::Nothing));
    }

    #[test]
    fn a_track_that_cannot_be_made_smaller_is_named_and_the_others_have_their_turn() {
        let (_dir, calls, id) = place();
        let mic = with_tracks(&calls, &id);
        fs::create_dir(mic.with_file_name("mic.wav.part")).unwrap();
        let (asks, asked) = channel();
        let disk = Disk::to(asks);
        let next = |but: &[(String, Track)]| {
            disk.shrink(but.to_vec());
            match carry_out(&calls, asked.recv().unwrap()) {
                Told::Shrunk(shrunk) => shrunk,
                _ => panic!("something else"),
            }
        };
        let Shrunk::Failed(whose, side) = next(&[]) else {
            panic!("it is in the way");
        };
        assert!(whose == id && side == Track::Microphone);
        let but = [(whose, side)];
        assert!(matches!(next(&but), Shrunk::One));
        assert!(matches!(next(&but), Shrunk::Nothing));
    }

    /// Transcribed again meanwhile, the call has other lines.
    #[test]
    fn a_line_that_is_another_now_is_left_alone() {
        let (_dir, calls, id) = place();
        for wrong in [
            at(1, Track::Computer, 2.5),
            at(1, Track::Microphone, 2.0),
            at(2, Track::Computer, 2.0),
        ] {
            let saved = save(&calls, &id, &Change::Line(wrong, "x".into()));
            assert_eq!(saved, Err(Trouble::Gone));
        }
        let lines = calls.lines(&id).map_err(|e| e.kind()).unwrap();
        assert!(lines.iter().all(|line| line.text != "x"));
    }

    #[test]
    fn a_call_goes_into_a_file_of_every_kind() {
        let (dir, calls, id) = place();
        for (format, name, has) in [
            (Format::Txt, "a.txt", "so is the fog"),
            (Format::Md, "a.md", "so is the fog"),
            (Format::Srt, "a.srt", "-->"),
            (Format::Vtt, "a.vtt", "WEBVTT"),
            (Format::Docx, "a.docx", "so is the fog"),
            (Format::Json, "a.json", "so is the fog"),
        ] {
            let (id, file) = (id.clone(), dir.path().join(name));
            let what = Do::Export {
                id,
                format,
                lang: Lang::En,
                file: file.clone(),
            };
            let Told::Exported { done, .. } = carry_out(&calls, what) else {
                panic!()
            };
            assert_eq!(done, Ok(()));
            let bytes = fs::read(&file).unwrap();
            assert!(String::from_utf8_lossy(&bytes).contains(has), "{name}");
        }
        // A file stands where a folder should.
        let file = dir.path().join("a.txt").join("b.txt");
        let what = Do::Export {
            id,
            format: Format::Txt,
            lang: Lang::En,
            file,
        };
        let Told::Exported { done, .. } = carry_out(&calls, what) else {
            panic!()
        };
        assert!(matches!(done, Err(Trouble::Disk(_) | Trouble::Gone)));
    }

    #[test]
    fn what_is_asked_is_done_in_order_and_a_dropped_disk_does_the_rest() {
        let (_dir, calls, id) = place();
        let calls = Arc::new(calls);
        let (tell, told) = channel();
        let disk = Disk::start(calls.clone(), move |told| tell.send(told).unwrap());
        for i in 0..50 {
            let change = Change::Notes(format!("note {i}"));
            disk.ask(Do::Save {
                turn: 1,
                id: id.clone(),
                change,
            });
        }
        drop(disk);
        assert_eq!(told.iter().count(), 50);
        assert_eq!(calls.notes(&id).unwrap(), "note 49");
    }

    #[test]
    fn a_trouble_says_nothing_of_the_call() {
        let (_dir, calls, id) = place();
        calls.remove(&id).unwrap();
        for change in [Change::Title("Cranes".into()), Change::Notes("lake".into())] {
            let why = save(&calls, &id, &change).unwrap_err();
            assert_eq!(why, Trouble::Gone);
            let told = format!("{why} {why:?}");
            assert!(!told.contains(&id) && !told.contains("lake"));
        }
    }
}
