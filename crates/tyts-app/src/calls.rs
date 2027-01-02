//! The page of the calls: the list, one call, and how calls are recorded.
//!
//! What the person writes is kept here until it is on the disk, whatever becomes of the page and the window. The titles,
//! the names and the texts are the person's: none is in the log, and nothing here that has one can be printed.

pub mod disk;
pub mod files;
pub mod play;

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use tyts_calls::{CALL_PROGRAMS, Call, Calls, Format, KEEP, Kind, Panel, PanelStage, State, Track};
use tyts_core::{CallAuto, Lang, Settings};

use crate::dictation::Phase;
use crate::general::{pick, show_in_folder};
use crate::jobs::Quits;
use crate::phrases::when_said;
use crate::window::{Asked, fill, say};
use crate::{
    App, AppWindow, CallLine, CallProgram, CallRow, CallsAsks, CallsPlace, CallsView, CallsWish,
    FileRow, later,
};
use disk::{Change, Disk, Do, LineAt, Opened, Shrunk, Told, Trouble};
use files::{Files, Now, why_not_read};
use play::{Player, Playing};

/// What is written is saved so long after the last letter.
const SAVED: Duration = Duration::from_secs(1);
/// What is looked for is looked for so long after the last letter.
const LOOKED: Duration = Duration::from_millis(200);
/// As much louder than it is as the badge shows it: see `Microphone::level`.
const LOUD: f32 = 4.0;
/// How often the place in the sound is shown.
const TICK: Duration = Duration::from_millis(100);

const FORMATS: [(Format, &str, &str); 6] = [
    (Format::Txt, "calls.formatTxt", "txt"),
    (Format::Md, "calls.formatMd", "md"),
    (Format::Docx, "calls.formatDocx", "docx"),
    (Format::Srt, "calls.formatSrt", "srt"),
    (Format::Vtt, "calls.formatVtt", "vtt"),
    (Format::Json, "calls.formatJson", "json"),
];

const AUTO: [CallAuto; 3] = [CallAuto::Off, CallAuto::Ask, CallAuto::Record];

/// What the page asks for, about which line or choice, and with what text.
#[derive(Clone, PartialEq)]
pub struct Wish {
    pub what: CallsWish,
    pub number: i32,
    pub text: String,
}

impl fmt::Debug for Wish {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {}", self.what, self.number)
    }
}

/// What is done with the calls outside of the page.
#[derive(Default)]
pub struct Work {
    /// The call being recorded.
    pub recording: Option<String>,
    /// The call being transcribed, and how much of it is.
    pub now: Option<(String, f64)>,
}

/// What of a call is written. A name is by `Track`, a line by its number.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Field {
    Title,
    Name(usize),
    Notes,
    Line(usize),
}

/// What the person wrote and the disk does not have.
struct Edit {
    text: String,
    /// Of a line: what it was.
    line: Option<(LineAt, String)>,
    /// It is on its way to the disk as it is, under this number.
    sent: Option<u64>,
    failed: Option<Trouble>,
}

/// What came of what was asked, until something else is.
#[derive(Clone, PartialEq)]
enum Outcome {
    Copied,
    NotCopied,
    /// Under this name.
    Exported(String),
    NotExported,
    /// The person's edits are not on the disk, so what is there is not what they see.
    NotCopiedUnsaved,
    NotExportedUnsaved,
    /// How many bytes that freed.
    SoundDeleted(u64),
    NotDeleted(Trouble),
    NotAgain(Trouble),
    NotPlayed,
}

struct Open {
    id: String,
    there: Option<Result<Box<Opened>, Trouble>>,
}

/// A question about one call, and no other.
struct Ask {
    what: CallsAsks,
    id: String,
}

/// What is being done with a call. Until it is over nothing else of the kind is.
struct Doing {
    what: CallsAsks,
    /// The disk has done it, and the call is not read again yet.
    done: bool,
}

/// What is to be made of a call as the person sees it.
struct Wanted {
    turn: u64,
    id: String,
    what: Make,
    /// The edits that are to be on the disk first, by their numbers.
    after: Vec<u64>,
}

enum Make {
    Copy(Lang),
    File(Format, Lang, PathBuf),
}

pub struct CallsPage {
    settings: bool,
    /// What is looked for.
    words: String,
    /// The number of the last asking of the disk; an answer to an earlier one is too late.
    turn: u64,
    list_turn: u64,
    open_turn: u64,
    /// None: not read.
    list: Option<Vec<(Call, String)>>,
    open: Option<Open>,
    edits: BTreeMap<(String, Field), Edit>,
    /// The line the person has just asked to correct.
    begun: Option<usize>,
    asks: Option<Ask>,
    outcome: Option<Outcome>,
    work: Work,
    player: Player,
    playing: Option<Playing>,
    /// Where it was stopped, in seconds.
    at: f64,
    /// The number of the copying waited for.
    copying: Option<u64>,
    /// The system's window for a file is open; its number.
    picking: Option<u64>,
    /// Tyts is asked to quit, and nothing was written since.
    ends: bool,
    /// The edits on their way to the disk, each with its number.
    flying: Vec<(u64, (String, Field))>,
    doing: BTreeMap<String, Doing>,
    wanted: Vec<Wanted>,
    /// The number of the copy that the disk makes, while the person waits for it.
    copy: Option<u64>,
    /// How many files the disk makes.
    makes: usize,
    /// The person's own, to be transcribed.
    pub files: Files,
    /// What is recorded now, a call or a note, and how loud a note is.
    recorded: Option<(Panel, f32)>,
    /// Whether the note is to go is asked.
    asks_to_drop: bool,
}

impl CallsPage {
    pub fn new(player: Player) -> CallsPage {
        CallsPage {
            settings: false,
            words: String::new(),
            turn: 0,
            list_turn: 0,
            open_turn: 0,
            list: None,
            open: None,
            edits: BTreeMap::new(),
            begun: None,
            asks: None,
            outcome: None,
            work: Work::default(),
            player,
            playing: None,
            at: 0.0,
            copying: None,
            picking: None,
            ends: false,
            flying: Vec::new(),
            doing: BTreeMap::new(),
            wanted: Vec::new(),
            copy: None,
            makes: 0,
            files: Files::default(),
            recorded: None,
            asks_to_drop: false,
        }
    }

    /// What the disk is to do for it.
    pub fn carry_out(&mut self, wish: Wish) -> Vec<Do> {
        let Wish { what, number, text } = wish;
        let line = usize::try_from(number).ok();
        match what {
            CallsWish::Arrived => {
                let again = self.open.as_ref().map(|open| open.id.clone());
                let mut does = vec![self.list()];
                does.extend(again.map(|id| self.read(&id)));
                return does;
            }
            CallsWish::Left => return self.stop(),
            CallsWish::Search => {
                self.words = text;
                return vec![self.list()];
            }
            CallsWish::Open => {
                self.asks = None;
                self.outcome = None;
                self.forget_copy();
                self.open = Some(Open {
                    id: text.clone(),
                    there: None,
                });
                return vec![self.read(&text)];
            }
            CallsWish::Back => {
                let mut does = self.stop();
                self.settings = false;
                self.open = None;
                does.push(self.list());
                return does;
            }
            CallsWish::Settings => self.settings = true,
            CallsWish::WriteTitle => self.write(Field::Title, text),
            CallsWish::WriteName => self.write(Field::Name(number.clamp(0, 1) as usize), text),
            CallsWish::WriteNotes => self.write(Field::Notes, text),
            CallsWish::Fix => self.start_fix(line),
            CallsWish::WriteLine => {
                self.begun = None;
                self.write_line(line, text);
            }
            CallsWish::SaveLine => {
                self.begun = None;
                self.write_line(line, text);
                return line.and_then(|i| self.save_line(i)).into_iter().collect();
            }
            CallsWish::StopFix if self.is_closed() => {}
            CallsWish::StopFix => {
                self.begun = None;
                let key = self.key(Field::Line(line.unwrap_or(usize::MAX)));
                self.edits.retain(|k, _| Some(k) != key.as_ref());
            }
            CallsWish::Play if self.playing.is_some() => self.pause(),
            CallsWish::Play => {
                if self.at >= self.length() {
                    self.at = 0.0;
                }
                self.play();
            }
            CallsWish::PlayLine => {
                let lines = self.there().map(|there| &there.lines);
                if let Some(line) = lines.zip(line).and_then(|(lines, i)| lines.get(i)) {
                    self.at = self.place(line.start);
                    self.play();
                }
            }
            CallsWish::Seek => {
                let plays = self.playing.is_some();
                self.pause();
                self.at = self.place(f64::from(number) / 1000.0);
                if plays {
                    self.play();
                }
            }
            CallsWish::Again if self.menu().contains(&what) => {
                self.outcome = None;
                self.ask(CallsAsks::Again);
                if !self.would_lose_edits() {
                    return self.agree();
                }
            }
            CallsWish::DeleteSound if self.menu().contains(&what) => {
                self.outcome = None;
                self.ask(CallsAsks::DeleteSound);
            }
            CallsWish::Delete if self.menu().contains(&what) => {
                self.outcome = None;
                self.ask(CallsAsks::Delete);
            }
            CallsWish::Again | CallsWish::DeleteSound | CallsWish::Delete => {}
            CallsWish::Agree => return self.agree(),
            CallsWish::Cancel => self.asks = None,
            CallsWish::KeepNote => self.asks_to_drop = false,
            // What is not only the page's: see `App::calls_asked`.
            CallsWish::PickFiles
            | CallsWish::DropFile
            | CallsWish::RecordNote
            | CallsWish::FinishNote
            | CallsWish::DropNote
            | CallsWish::AgreeToDrop
            | CallsWish::Copy
            | CallsWish::Export
            | CallsWish::ShowFolder
            | CallsWish::Auto
            | CallsWish::Program => {}
        }
        vec![]
    }

    /// The disk has answered. What it is to do next.
    fn hear(&mut self, told: Told) -> Vec<Do> {
        let mut does = self.heard(told);
        does.extend(self.make());
        does
    }

    fn heard(&mut self, told: Told) -> Vec<Do> {
        match told {
            Told::List { turn, calls } => {
                if turn == self.list_turn {
                    let mut calls = calls;
                    // It has a line of its own over the list.
                    calls.retain(|(call, _)| !is_being_read(call));
                    self.list = Some(calls);
                }
            }
            Told::Opened { turn, opened } => {
                if let Some(open) = self.open.as_mut().filter(|_| turn == self.open_turn) {
                    if self.doing.get(&open.id).is_some_and(|doing| doing.done) {
                        self.doing.remove(&open.id);
                    }
                    open.there = Some(opened);
                }
            }
            Told::Saved {
                turn,
                id,
                change,
                saved,
            } => self.saved(turn, id, change, saved),
            Told::Again { id, done: Ok(()) } => {
                self.edits
                    .retain(|(of, field), _| *of != id || !matches!(field, Field::Line(_)));
                self.over(&id);
                return self.calls_changed(&id);
            }
            Told::Again { id, done: Err(why) } => {
                self.doing.remove(&id);
                if self.is_open(&id) {
                    self.outcome = Some(Outcome::NotAgain(why));
                }
                if self.ends {
                    // The lines were waiting for this.
                    return self.send_all(|_| true);
                }
            }
            Told::Deleted { id, done: Err(why) } if why != Trouble::Gone => {
                self.doing.remove(&id);
                if self.is_open(&id) {
                    self.outcome = Some(Outcome::NotDeleted(why));
                }
                // What was written before waited for this.
                return if self.ends {
                    self.send_all(|_| true)
                } else {
                    self.save()
                };
            }
            // Gone already is as good.
            Told::Deleted { id, .. } => {
                self.doing.remove(&id);
                self.edits.retain(|(of, _), _| *of != id);
                if self.is_open(&id) {
                    self.open = None;
                    self.asks = None;
                    self.stop_sound();
                }
                return self.calls_changed(&id);
            }
            Told::SoundDeleted { id, done: Err(why) } => {
                self.doing.remove(&id);
                if self.is_open(&id) {
                    self.outcome = Some(Outcome::NotDeleted(why));
                }
            }
            Told::SoundDeleted {
                id,
                done: Ok(freed),
            } => {
                self.over(&id);
                if self.is_open(&id) {
                    self.outcome = Some(Outcome::SoundDeleted(freed));
                }
                return self.calls_changed(&id);
            }
            Told::Exported { id, file, done } => {
                self.makes = self.makes.saturating_sub(1);
                if !self.is_open(&id) {
                    return vec![];
                }
                self.outcome = Some(match done {
                    Ok(()) => {
                        let name = file.file_name().unwrap_or(file.as_os_str());
                        Outcome::Exported(name.to_string_lossy().into_owned())
                    }
                    Err(_) => Outcome::NotExported,
                });
            }
            // See `App::calls_told`.
            Told::Text { .. } | Told::Folder(_) | Told::Shrunk(_) => {}
        }
        vec![]
    }

    fn ask(&mut self, what: CallsAsks) {
        let id = self.open.as_ref().map(|open| open.id.clone());
        self.asks = id.map(|id| Ask { what, id });
    }

    fn asks(&self) -> CallsAsks {
        self.asks
            .as_ref()
            .map_or(CallsAsks::Nothing, |ask| ask.what)
    }

    /// Done on the disk. The page that is open goes by what was before until it is read again.
    fn over(&mut self, id: &str) {
        if self.is_open(id)
            && let Some(doing) = self.doing.get_mut(id)
        {
            doing.done = true;
        } else {
            self.doing.remove(id);
        }
    }

    /// The person copied something else, looks at something else, or quits.
    pub fn forget_copy(&mut self) {
        self.copy = None;
        self.copying = None;
        self.wanted
            .retain(|wanted| matches!(wanted.what, Make::File(..)));
    }

    /// The text of the copy is there. False: nobody waits for it any more.
    fn copy_made(&mut self, turn: u64, made: bool) -> bool {
        let waited = self.copy.take_if(|asked| *asked == turn).is_some();
        if waited && !made {
            self.outcome = Some(Outcome::NotCopied);
        }
        waited
    }

    /// Something is made of a call: first its edits get to the disk.
    fn want(&mut self, id: String, what: Make) -> Vec<Do> {
        // Its edits are not saved now, and the page says why.
        if self.locks(&(id.clone(), Field::Notes)) {
            return vec![];
        }
        self.outcome = None;
        let mut does = self.save();
        let mut last = BTreeMap::new();
        for (turn, (of, field)) in &self.flying {
            if *of == id {
                last.insert(*field, *turn);
            }
        }
        let turn = self.turn();
        if matches!(what, Make::Copy(_)) {
            self.forget_copy();
        }
        // A line that could not be saved is on the page, and is not sent again by itself.
        let mut edits = self.edits.iter();
        let lost = edits.any(|((of, _), edit)| *of == id && edit.failed.is_some());
        let wanted = Wanted {
            turn,
            id,
            what,
            after: last.into_values().collect(),
        };
        if lost {
            self.not_made(&wanted);
        } else {
            self.wanted.push(wanted);
        }
        does.extend(self.make());
        does
    }

    /// What waits for nothing any more.
    fn make(&mut self) -> Vec<Do> {
        let (ready, wait) = std::mem::take(&mut self.wanted)
            .into_iter()
            .partition(|wanted| wanted.after.is_empty());
        self.wanted = wait;
        let make = |Wanted { turn, id, what, .. }| match what {
            Make::Copy(lang) => {
                self.copy = Some(turn);
                Do::Text { turn, id, lang }
            }
            Make::File(format, lang, file) => {
                self.makes += 1;
                Do::Export {
                    id,
                    format,
                    lang,
                    file,
                }
            }
        };
        Vec::into_iter(ready).map(make).collect()
    }

    fn not_made(&mut self, wanted: &Wanted) {
        tyts_core::log!("nothing was made of a call: its edits are not saved");
        if self.is_open(&wanted.id) {
            self.outcome = Some(match wanted.what {
                Make::Copy(_) => Outcome::NotCopiedUnsaved,
                Make::File(..) => Outcome::NotExportedUnsaved,
            });
        }
    }

    /// A call was recorded, transcribed or changed in another way, not by the page.
    fn calls_changed(&mut self, id: &str) -> Vec<Do> {
        let mut does = Vec::new();
        if self.list.is_some() {
            does.push(self.list());
        }
        if self.is_open(id) {
            does.push(self.read(id));
        }
        does
    }

    fn work(&mut self, work: Work) {
        self.work = work;
        if self.work.recording.is_some() {
            self.pause();
        }
    }

    fn record(&mut self, recorded: Option<(Panel, f32)>) {
        self.recorded = recorded;
        self.asks_to_drop &= self.note().is_some();
    }

    /// The note that is recorded, and how loud it is.
    fn note(&self) -> Option<(&Panel, f32)> {
        let (panel, level) = self.recorded.as_ref()?;
        (panel.kind == Kind::Note).then_some((panel, *level))
    }

    /// "Cancel" at the note. False: there is so much of it that the person is asked first.
    fn drops_note(&mut self) -> bool {
        let long = |(panel, _): (&Panel, f32)| panel.seconds >= KEEP.as_secs();
        self.asks_to_drop = self.note().is_some_and(long);
        !self.asks_to_drop
    }

    /// A call or the settings are open over the list.
    fn is_deep(&self) -> bool {
        self.settings || self.open.is_some()
    }

    /// The call that is transcribed, as far as the page knows.
    pub fn transcribed(&self) -> Option<&str> {
        self.work.now.as_ref().map(|(id, _)| id.as_str())
    }

    /// True: the place in the sound is another.
    fn tick(&mut self) -> bool {
        let Some(playing) = &self.playing else {
            return false;
        };
        if playing.is_broken() {
            self.pause();
            self.outcome = Some(Outcome::NotPlayed);
            return true;
        }
        if playing.is_over() {
            self.stop_sound();
        }
        true
    }

    /// The window closes: what is not saved stays, and nothing else.
    fn close(&mut self) -> Vec<Do> {
        let does = self.stop();
        self.settings = false;
        self.words.clear();
        self.list = None;
        self.open = None;
        self.picking = None;
        does
    }

    /// Nobody looks at the page.
    fn stop(&mut self) -> Vec<Do> {
        self.stop_sound();
        self.asks = None;
        self.asks_to_drop = false;
        self.outcome = None;
        self.forget_copy();
        self.begun = None;
        self.save()
    }

    fn turn(&mut self) -> u64 {
        self.turn += 1;
        self.turn
    }

    fn list(&mut self) -> Do {
        self.list_turn = self.turn();
        Do::List {
            turn: self.list_turn,
            words: self.words.clone(),
        }
    }

    fn read(&mut self, id: &str) -> Do {
        self.open_turn = self.turn();
        Do::Open {
            turn: self.open_turn,
            id: id.into(),
        }
    }

    fn is_open(&self, id: &str) -> bool {
        self.open.as_ref().is_some_and(|open| open.id == id)
    }

    fn there(&self) -> Option<&Opened> {
        self.open.as_ref()?.there.as_ref()?.as_deref().ok()
    }

    /// As the page shows it, saved or not.
    fn text(&self, field: Field) -> &str {
        let edit = self.key(field).and_then(|key| self.edits.get(&key));
        if let Some(edit) = edit {
            return &edit.text;
        }
        let Some(there) = self.there() else { return "" };
        match field {
            Field::Title => &there.call.title,
            Field::Name(side) => there.call.names[side].as_deref().unwrap_or_default(),
            Field::Notes => &there.notes,
            Field::Line(i) => there.lines.get(i).map_or("", |line| &line.text),
        }
    }

    fn key(&self, field: Field) -> Option<(String, Field)> {
        Some((self.open.as_ref()?.id.clone(), field))
    }

    fn write(&mut self, field: Field, text: String) {
        let key = self.key(field).filter(|_| self.there().is_some());
        let Some(key) = key.filter(|key| !self.locks(key)) else {
            return;
        };
        self.ends = false;
        let edit = Edit {
            text,
            line: None,
            sent: None,
            failed: None,
        };
        self.edits.insert(key, edit);
    }

    /// The lines are the person's once all of them are there.
    fn editable(&self) -> bool {
        self.there()
            .is_some_and(|there| is_settled(&there.call, &self.work))
            && self.lines_locked().is_none()
    }

    /// What is being done with the open call that its lines do not outlive.
    fn lines_locked(&self) -> Option<CallsAsks> {
        let what = self.doing.get(&self.open.as_ref()?.id)?.what;
        matches!(what, CallsAsks::Again | CallsAsks::Delete).then_some(what)
    }

    /// The open call is being deleted: nothing of it is written any more.
    fn is_closed(&self) -> bool {
        self.lines_locked() == Some(CallsAsks::Delete)
    }

    fn locks(&self, (id, field): &(String, Field)) -> bool {
        self.doing.get(id).is_some_and(|doing| match doing.what {
            CallsAsks::Delete => true,
            CallsAsks::Again => matches!(field, Field::Line(_)),
            CallsAsks::DeleteSound | CallsAsks::Nothing => false,
        })
    }

    fn start_fix(&mut self, line: Option<usize>) {
        let Some(i) = line.filter(|_| self.editable()) else {
            return;
        };
        let Some(line) = self.there().and_then(|there| there.lines.get(i)) else {
            return;
        };
        let at = LineAt {
            number: i,
            who: line.who,
            start: line.start,
        };
        let was = line.text.clone();
        let key = self.key(Field::Line(i)).expect("its line is there");
        self.edits.entry(key).or_insert_with(|| Edit {
            text: was.clone(),
            line: Some((at, was)),
            sent: None,
            failed: None,
        });
        self.begun = Some(i);
    }

    fn write_line(&mut self, line: Option<usize>, text: String) {
        if self.is_closed() {
            return;
        }
        let key = line.and_then(|i| self.key(Field::Line(i)));
        if let Some(edit) = key.and_then(|key| self.edits.get_mut(&key)) {
            if edit.text != text {
                edit.text = text;
                edit.sent = None;
                edit.failed = None;
            }
            self.ends = false;
        }
    }

    fn save_line(&mut self, line: usize) -> Option<Do> {
        let key = self.key(Field::Line(line))?;
        self.send(key)
    }

    /// Everything written but the lines: those wait for the person.
    fn save(&mut self) -> Vec<Do> {
        self.send_all(|field| !matches!(field, Field::Line(_)))
    }

    fn send_all(&mut self, which: impl Fn(Field) -> bool) -> Vec<Do> {
        let keys = self.edits.keys().filter(|key| which(key.1)).cloned();
        let keys: Vec<_> = keys.collect();
        keys.into_iter().filter_map(|key| self.send(key)).collect()
    }

    fn send(&mut self, key: (String, Field)) -> Option<Do> {
        if self.locks(&key) {
            return None;
        }
        let flies = self.flying.iter().any(|(_, of)| *of == key);
        let turn = self.turn();
        let edit = self
            .edits
            .get_mut(&key)
            .filter(|edit| edit.sent.is_none())?;
        let text = match &edit.line {
            None => edit.text.clone(),
            Some((_, was)) => {
                let text = one_line(&edit.text);
                // What is on its way may be another text than the one that was.
                if text.is_empty() || text == *was && !flies {
                    self.edits.remove(&key);
                    return None;
                }
                edit.text.clone_from(&text);
                text
            }
        };
        edit.sent = Some(turn);
        edit.failed = None;
        let change = match key.1 {
            Field::Title => Change::Title(text),
            Field::Name(0) => Change::Name(Track::Microphone, text),
            Field::Name(_) => Change::Name(Track::Computer, text),
            Field::Notes => Change::Notes(text),
            Field::Line(_) => Change::Line(edit.line.as_ref()?.0, text),
        };
        self.flying.push((turn, key.clone()));
        Some(Do::Save {
            turn,
            id: key.0,
            change,
        })
    }

    fn saved(&mut self, turn: u64, id: String, change: Change, saved: Result<(), Trouble>) {
        self.flying.retain(|(of, _)| *of != turn);
        self.settle_wanted(turn, saved.is_ok());
        let (field, text) = match change {
            Change::Title(text) => (Field::Title, text),
            Change::Name(track, text) => (Field::Name(track as usize), text),
            Change::Notes(text) => (Field::Notes, text),
            Change::Line(at, text) => (Field::Line(at.number), text),
        };
        let key = (id, field);
        // Written on meanwhile, or again, it has another number or none.
        let mine = |edit: &&mut Edit| edit.sent == Some(turn);
        if let Some(edit) = self.edits.get_mut(&key).filter(mine) {
            match saved {
                Ok(()) => drop(self.edits.remove(&key)),
                Err(why) => {
                    edit.sent = None;
                    edit.failed = Some(why);
                }
            }
        }
        if saved.is_err() {
            return;
        }
        if let Some((_, was)) = self.edits.get_mut(&key).and_then(|edit| edit.line.as_mut()) {
            was.clone_from(&text);
        }
        let id = &key.0;
        if field == Field::Title {
            let listed = self.list.iter_mut().flatten();
            for (call, _) in listed.filter(|(call, _)| call.id == *id) {
                call.title.clone_from(&text);
            }
        }
        let open = self.open.as_mut().filter(|open| open.id == *id);
        let Some(Some(Ok(there))) = open.map(|open| &mut open.there) else {
            return;
        };
        match field {
            Field::Title => there.call.title = text,
            Field::Name(side) => there.call.names[side] = Some(text),
            Field::Notes => there.notes = text,
            Field::Line(i) => {
                if let Some(line) = there.lines.get_mut(i) {
                    line.text = text;
                    line.edited = true;
                }
            }
        }
    }

    /// What waited for this edit goes on, or is not to be.
    fn settle_wanted(&mut self, turn: u64, saved: bool) {
        for mut wanted in std::mem::take(&mut self.wanted) {
            if saved {
                wanted.after.retain(|of| *of != turn);
            } else if wanted.after.contains(&turn) {
                self.not_made(&wanted);
                continue;
            }
            self.wanted.push(wanted);
        }
    }

    /// Why something of the open call is not saved.
    fn trouble(&self) -> Option<Trouble> {
        let id = &self.open.as_ref()?.id;
        let mut edits = self.edits.iter().filter(|((of, _), _)| of == id);
        edits.find_map(|(_, edit)| edit.failed)
    }

    fn has_drafts(&self, id: &str) -> bool {
        let mut keys = self.edits.keys();
        keys.any(|(of, field)| of == id && matches!(field, Field::Line(_)))
    }

    fn would_lose_edits(&self) -> bool {
        let edited = |there: &Opened| there.lines.iter().any(|line| line.edited);
        self.there().is_some_and(edited)
            || self
                .open
                .as_ref()
                .is_some_and(|open| self.has_drafts(&open.id))
    }

    /// What else is done with the open call.
    fn menu(&self) -> Vec<CallsWish> {
        let Some(there) = self.there() else {
            return vec![];
        };
        let settled = is_settled(&there.call, &self.work);
        let mut menu = vec![CallsWish::ShowFolder];
        let open = self.open.as_ref();
        if open.is_some_and(|open| self.doing.contains_key(&open.id)) {
            return menu;
        }
        if settled && !there.tracks.is_empty() {
            menu.extend([CallsWish::Again, CallsWish::DeleteSound]);
        }
        if !is_recorded(&there.call, &self.work) {
            menu.push(CallsWish::Delete);
        }
        menu
    }

    /// The person said yes to what was asked.
    fn agree(&mut self) -> Vec<Do> {
        // What is asked may have become impossible meanwhile.
        let Some(Ask { what, id }) = self.asks.take().filter(|ask| self.is_open(&ask.id)) else {
            return vec![];
        };
        let (wish, does) = match what {
            CallsAsks::Again => (CallsWish::Again, Do::Again { id: id.clone() }),
            CallsAsks::DeleteSound => (CallsWish::DeleteSound, Do::DeleteSound { id: id.clone() }),
            CallsAsks::Delete => (CallsWish::Delete, Do::Delete { id: id.clone() }),
            CallsAsks::Nothing => return vec![],
        };
        if !self.menu().contains(&wish) {
            return vec![];
        }
        if what != CallsAsks::DeleteSound {
            self.begun = None;
        }
        if what != CallsAsks::Again {
            self.stop_sound();
        }
        self.doing.insert(id, Doing { what, done: false });
        vec![does]
    }

    /// A call nobody has open goes. Tyts does not end before it has: see `is_busy`.
    fn deletes(&mut self, id: &str) {
        let what = CallsAsks::Delete;
        self.doing.insert(id.into(), Doing { what, done: false });
    }

    /// Why the open call is not to be heard: a phrase.
    fn silent(&self) -> Option<&'static str> {
        let there = self.there()?;
        if self.work.recording.is_some() || there.call.state == State::Recording {
            Some("calls.playLater")
        } else if there.tracks.is_empty() {
            Some("calls.noSound")
        } else {
            None
        }
    }

    fn play(&mut self) {
        self.playing = None;
        let Some(there) = self.there().filter(|_| self.silent().is_none()) else {
            return;
        };
        self.playing = Playing::start(there.tracks.clone(), self.at, self.player);
        self.outcome = self.playing.is_none().then_some(Outcome::NotPlayed);
    }

    fn pause(&mut self) {
        self.at = self.at();
        self.playing = None;
    }

    fn stop_sound(&mut self) {
        self.playing = None;
        self.at = 0.0;
    }

    fn at(&self) -> f64 {
        self.playing.as_ref().map_or(self.at, Playing::at)
    }

    fn length(&self) -> f64 {
        // `max` makes 0 of what is no number too: the file may be damaged.
        self.there()
            .map_or(0.0, |there| there.call.seconds.max(0.0))
    }

    fn place(&self, seconds: f64) -> f64 {
        seconds.max(0.0).min(self.length())
    }

    /// The line that is heard, or would be.
    fn now_line(&self) -> Option<usize> {
        let at = self.at();
        if self.playing.is_none() && at == 0.0 {
            return None;
        }
        let lines = &self.there()?.lines;
        // A little over: the start of a line comes back from the samples a little earlier.
        lines
            .partition_point(|line| line.start <= at + 0.001)
            .checked_sub(1)
    }

    /// Tyts is asked to quit: everything written is to be saved first, a line not finished too.
    fn finish(&mut self) -> Vec<Do> {
        self.stop_sound();
        self.forget_copy();
        self.ends = true;
        self.files.leave();
        self.send_all(|_| true)
    }

    /// The disk is at something of the page's that is to be done before Tyts ends.
    pub fn is_busy(&self) -> bool {
        let mut doing = self.doing.values();
        self.files.is_reading()
            || !self.flying.is_empty()
            || self.makes > 0
            || doing.any(|doing| !doing.done)
    }

    /// How many edits would be lost if Tyts ended now.
    pub fn unsaved(&self) -> usize {
        // One given up may be on its way still.
        self.edits.len().max(self.flying.len())
    }
}

/// A file of the person's that is not all here yet.
fn is_being_read(call: &Call) -> bool {
    call.kind == Kind::File && call.state == State::Recording
}

fn is_recorded(call: &Call, work: &Work) -> bool {
    call.state == State::Recording || work.recording.as_ref() == Some(&call.id)
}

/// Nothing is done with it, and nothing waits to be.
fn is_settled(call: &Call, work: &Work) -> bool {
    matches!(call.state, State::Done | State::Failed)
        && !is_recorded(call, work)
        && work.now.as_ref().is_none_or(|(id, _)| *id != call.id)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name the system's window for saving begins with.
fn file_name(title: &str, ending: &str, otherwise: &str) -> String {
    /// Longer than any title of Tyts's, and short enough for every disk in every alphabet.
    const LONGEST: usize = 80;
    let allowed = |c: char| {
        if c.is_control() || "/\\:*?\"<>|".contains(c) {
            '.'
        } else {
            c
        }
    };
    let name: String = title.trim().chars().take(LONGEST).map(allowed).collect();
    // Windows drops these at the end.
    let name = name.trim_end_matches(['.', ' ']);
    // And these are devices there.
    let devices = ["con", "prn", "aux", "nul"];
    let lower = name.to_lowercase();
    let numbered = |of: &str| {
        let number = lower.strip_prefix(of);
        number.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    if name.is_empty() {
        format!("{otherwise}.{ending}")
    } else if devices.contains(&lower.as_str()) || numbered("com") || numbered("lpt") {
        format!("{name}_.{ending}")
    } else {
        format!("{name}.{ending}")
    }
}

fn set_auto(settings: &mut Settings, number: i32) {
    let auto = usize::try_from(number).ok().and_then(|i| AUTO.get(i));
    settings.call_auto = auto.copied().unwrap_or(settings.call_auto);
}

fn toggle_program(settings: &mut Settings, number: i32) {
    let Some(name) = usize::try_from(number)
        .ok()
        .and_then(|i| CALL_PROGRAMS.get(i))
    else {
        return;
    };
    let skip = &mut settings.call_auto_skip;
    let count = skip.len();
    skip.retain(|skipped| skipped != name);
    if skip.len() == count {
        skip.push((*name).into());
    }
}

/// The page, and what it needs of the program.
pub struct CallsDesk {
    pub page: CallsPage,
    calls: Arc<Calls>,
    /// Begun when it is first wanted.
    disk: Option<Disk>,
    ticks: Timer,
    saves: Timer,
    looks: Timer,
    pub shrinking: Shrinking,
}

/// The tracks of the transcribed calls are made smaller when Tyts has nothing else to do.
pub struct Shrinking {
    /// There may be some left.
    pub left: bool,
    /// The disk is asked, and has not answered.
    asked: bool,
    /// Not before Tyts is started again.
    failed: Vec<(String, Track)>,
}

impl CallsDesk {
    pub fn new(calls: Arc<Calls>, player: Player) -> CallsDesk {
        CallsDesk {
            page: CallsPage::new(player),
            calls,
            disk: None,
            ticks: Timer::default(),
            saves: Timer::default(),
            looks: Timer::default(),
            shrinking: Shrinking {
                left: true,
                asked: false,
                failed: vec![],
            },
        }
    }

    pub fn ask(&mut self, what: Do) {
        self.disk().ask(what);
    }

    fn disk(&mut self) -> &Disk {
        self.disk.get_or_insert_with(|| {
            Disk::start(self.calls.clone(), |told| {
                later(|app| app.calls_told(told));
            })
        })
    }
}

impl App {
    fn ask_calls(&mut self, does: Vec<Do>) {
        for what in does {
            match what {
                // It may be at work: that stops first.
                Do::Delete { id } => self.delete_call(&id),
                what => self.calls.ask(what),
            }
        }
    }

    pub fn calls_asked(&mut self, wish: Wish) {
        let lang = self.state.settings.ui_language;
        match wish.what {
            CallsWish::Auto => {
                return self.when_free(move |app| {
                    app.state.change(|s| set_auto(s, wish.number));
                    app.update();
                });
            }
            CallsWish::Program => {
                return self.when_free(move |app| {
                    app.state.change(|s| toggle_program(s, wish.number));
                    app.update();
                });
            }
            CallsWish::Search => {
                return self
                    .calls
                    .looks
                    .start(TimerMode::SingleShot, LOOKED, move || {
                        let wish = wish.clone();
                        later(|app| app.calls_wish(wish));
                    });
            }
            CallsWish::Copy => {
                let page = &mut self.calls.page;
                let id = page.open.as_ref().map(|open| open.id.clone());
                let does = id.map(|id| page.want(id, Make::Copy(lang)));
                self.ask_calls(does.unwrap_or_default());
            }
            CallsWish::ShowFolder => {
                let id = self.calls.page.open.as_ref().map(|open| open.id.clone());
                self.ask_calls(id.map(|id| Do::Folder { id }).into_iter().collect());
            }
            CallsWish::Export => self.export_call(wish.number, lang),
            CallsWish::PickFiles => self.pick_files(),
            CallsWish::DropFile => {
                let number = u64::try_from(wish.number).unwrap_or_default();
                self.calls.page.files.cancel(number);
            }
            CallsWish::RecordNote => self.record_note(),
            CallsWish::FinishNote => self.end_note(true),
            CallsWish::DropNote => {
                // The page was told of the time a while ago.
                let recorded = self.calling.caller.recorded(Instant::now());
                self.calls.page.record(recorded);
                if self.calls.page.drops_note() {
                    self.end_note(false);
                }
            }
            CallsWish::AgreeToDrop => self.end_note(false),
            CallsWish::WriteTitle | CallsWish::WriteName | CallsWish::WriteNotes => {
                self.calls.saves.start(TimerMode::SingleShot, SAVED, || {
                    later(|app| {
                        let does = app.calls.page.save();
                        app.ask_calls(does);
                    });
                });
                return self.calls_wish(wish);
            }
            _ => return self.calls_wish(wish),
        }
        self.show_calls();
    }

    fn calls_wish(&mut self, wish: Wish) {
        let does = self.calls.page.carry_out(wish);
        self.ask_calls(does);
        self.show_calls();
        if matches!(self.jobs.quits, Quits::Waits | Quits::Told) {
            if !self.calls.page.ends {
                // The person writes on, and does not want to quit any more.
                self.quit_no_more();
            }
            self.show();
        }
    }

    /// Makes the next track smaller, or stops that when there is something else to do. After whatever may
    /// change that.
    pub fn shrink_calls(&mut self) {
        let caller = &self.calling.caller;
        let is_free = caller.is_ready()
            && !caller.busy()
            && caller.transcribing().is_none()
            && self.state.dictation.phase() == Phase::Idle
            && self.calls.page.playing.is_none()
            && !self.calls.page.is_busy()
            && !self.quits_now();
        let CallsDesk {
            disk, shrinking, ..
        } = &mut self.calls;
        if shrinking.asked {
            if let (false, Some(disk)) = (is_free, disk) {
                disk.stop_shrinking();
            }
        } else if is_free && shrinking.left {
            shrinking.asked = true;
            let but = shrinking.failed.clone();
            self.calls.disk().shrink(but);
        }
    }

    fn shrunk(&mut self, how: Shrunk) {
        let shrinking = &mut self.calls.shrinking;
        shrinking.asked = false;
        match how {
            Shrunk::One | Shrunk::Stopped => {}
            Shrunk::Nothing => shrinking.left = false,
            Shrunk::Failed(id, track) => shrinking.failed.push((id, track)),
        }
        self.shrink_calls();
    }

    fn calls_told(&mut self, told: Told) {
        match told {
            // Nothing of it is on the page.
            Told::Shrunk(how) => return self.shrunk(how),
            Told::Text { turn, text } if !self.calls.page.copy_made(turn, text.is_ok()) => {}
            Told::Text { text: Err(_), .. } => {}
            Told::Text { text: Ok(text), .. } => {
                self.copying = (self.copying.0 + 1, None);
                self.calls.page.copying = Some(self.copying.0);
                self.worker.copy(self.copying.0, text);
            }
            Told::Folder(folder) => {
                if let Some(folder) = folder {
                    show_in_folder(folder);
                }
            }
            told => {
                let again = match &told {
                    Told::Again { id, done: Ok(()) } => Some(id.clone()),
                    _ => None,
                };
                let does = self.calls.page.hear(told);
                if let Some(id) = again {
                    self.again_call(&id);
                }
                self.ask_calls(does);
            }
        }
        self.quit_when_written();
        self.show_calls();
        if self.jobs.quits == Quits::Told {
            // It may be saved by now.
            self.show();
        }
    }

    /// Answers a copying of the page. False: it is of somebody else.
    pub fn calls_copied(&mut self, number: u64, done: bool) -> bool {
        let page = &mut self.calls.page;
        if page.copying.take_if(|asked| *asked == number).is_none() {
            return false;
        }
        page.outcome = Some(if done {
            Outcome::Copied
        } else {
            Outcome::NotCopied
        });
        self.show_calls();
        true
    }

    fn export_call(&mut self, number: i32, lang: Lang) {
        let format = usize::try_from(number).ok().and_then(|i| FORMATS.get(i));
        let page = &mut self.calls.page;
        let (Some(ui), Some((format, kind, ending))) = (&self.window, format) else {
            return;
        };
        let Some(id) = page.open.as_ref().map(|open| open.id.clone()) else {
            return;
        };
        if page.there().is_none() || page.picking.is_some() {
            return;
        }
        let turn = page.turn();
        page.picking = Some(turn);
        page.outcome = None;
        let name = file_name(page.text(Field::Title), ending, &say("call.panel", lang));
        pick(ui, say(kind, lang), ending, Some(name), move |file| {
            later(move |app| {
                let page = &mut app.calls.page;
                let picked = page.picking.take_if(|asked| *asked == turn);
                let Some(file) = file.filter(|_| picked.is_some()) else {
                    return;
                };
                app.export_to(id, *format, lang, file);
            });
        });
    }

    fn export_to(&mut self, id: String, format: Format, lang: Lang, file: PathBuf) {
        let does = self.calls.page.want(id, Make::File(format, lang, file));
        self.ask_calls(does);
        self.show_calls();
    }

    pub fn close_calls(&mut self) {
        self.calls.looks.stop();
        let does = self.calls.page.close();
        self.ask_calls(does);
        self.show_calls();
    }

    /// Before Tyts quits what is written is saved.
    pub fn finish_calls(&mut self) {
        let does = self.calls.page.finish();
        self.ask_calls(does);
        self.show_calls();
    }

    /// The page alone: the rest of the window is not changed by what is done on it.
    fn show_calls(&mut self) {
        if self.calls.page.playing.is_none() {
            self.calls.ticks.stop();
        } else if !self.calls.ticks.running() {
            self.calls.ticks.start(TimerMode::Repeated, TICK, || {
                later(|app| {
                    app.calls.page.tick();
                    if app.calls.page.playing.is_none() {
                        // Why not may be told in the rest of the page.
                        return app.show_calls();
                    }
                    if let Some(ui) = &app.window {
                        show_play(ui, &app.calls.page, app.state.settings.ui_language);
                    }
                });
            });
        }
        if let Some(ui) = &self.window {
            show(ui, &self.calls.page, &self.state.settings);
        }
        self.shrink_calls();
    }

    /// What is recorded now, or how it goes on.
    pub fn calls_recorded(&mut self, recorded: Option<(Panel, f32)>) {
        if self.calls.page.recorded != recorded {
            self.calls.page.record(recorded);
            self.show_recorded();
        }
    }

    /// What changes several times a second, without the rest of the page.
    fn show_recorded(&self) {
        if let Some(ui) = &self.window {
            show_recorded(ui, &self.calls.page, self.state.settings.ui_language);
        }
    }

    /// Of the recording and the transcribing.
    pub fn calls_work(&mut self, work: Work, changed: Option<&str>) {
        self.calls.page.work(work);
        let does = changed.map(|id| self.calls.page.calls_changed(id));
        self.ask_calls(does.unwrap_or_default());
        self.show_calls();
    }
}

pub fn listen(ui: &AppWindow, ask: impl Fn(Asked) + 'static) {
    ui.global::<CallsView>()
        .on_asked(move |what, number, text| {
            let text = text.into();
            ask(Asked::Calls(Wish { what, number, text }));
        });
}

pub fn show(ui: &AppWindow, page: &CallsPage, settings: &Settings) {
    let view = ui.global::<CallsView>();
    let lang = settings.ui_language;
    let say_if =
        |key: Option<&str>| SharedString::from(key.map(|key| say(key, lang)).unwrap_or_default());
    view.set_listed(page.list.is_some());
    let (now, zone) = (Timestamp::now(), TimeZone::system());
    let list = page.list.iter().flatten();
    let rows = list.map(|(call, found)| {
        let (status, wrong) = status(page, call, lang);
        CallRow {
            id: call.id.as_str().into(),
            title: named(&call.title, lang),
            about: about(call, now, &zone, lang).into(),
            status: status.into(),
            wrong,
            found: found.as_str().into(),
        }
    });
    renew(&view.get_rows(), rows.collect(), |m| view.set_rows(m));

    show_call(&view, page, lang);
    show_play(ui, page, lang);
    show_recorded(ui, page, lang);

    let (mut told, mut wrong) = page
        .outcome
        .as_ref()
        .map_or((String::new(), false), |outcome| tell(outcome, lang));
    if page.is_closed() {
        (told, wrong) = (say("calls.deleting", lang), false);
    }
    view.set_told(told.into());
    view.set_told_wrong(wrong);
    view.set_asks(page.asks());
    let menu = page.menu();
    let names = menu.iter().map(|wish| {
        SharedString::from(match wish {
            CallsWish::ShowFolder => say("calls.showInFolder", lang),
            CallsWish::Again => say("calls.again", lang),
            CallsWish::DeleteSound => say("calls.deleteSound", lang),
            _ => say("calls.delete", lang),
        })
    });
    renew(&view.get_menu(), names.collect(), |m| view.set_menu(m));
    renew(&view.get_menu_wishes(), menu, |m| view.set_menu_wishes(m));

    let auto = AUTO.iter().position(|auto| *auto == settings.call_auto);
    view.set_auto(auto.unwrap_or_default() as i32);
    let programs = CALL_PROGRAMS.iter().map(|name| CallProgram {
        name: (*name).into(),
        on: !settings
            .call_auto_skip
            .iter()
            .any(|skipped| skipped == name),
    });
    renew(&view.get_programs(), programs.collect(), |m| {
        view.set_programs(m);
    });
    view.set_browser_note(say_if(
        cfg!(target_os = "macos").then_some("call.browserNote"),
    ));

    // The last: what is on the page is made anew when this changes.
    view.set_opened(page.there().is_some());
    view.set_place(if page.settings {
        CallsPlace::Settings
    } else if page.open.is_some() {
        CallsPlace::Call
    } else {
        CallsPlace::List
    });
}

fn show_call(view: &CallsView, page: &CallsPage, lang: Lang) {
    let failed = matches!(
        &page.open,
        Some(Open {
            there: Some(Err(_)),
            ..
        })
    );
    let not_opened = if failed {
        say("calls.notOpened", lang)
    } else {
        String::new()
    };
    view.set_not_opened(not_opened.into());
    let trouble = page
        .trouble()
        .map(|why| why_not(why, "calls.notSaved", lang));
    view.set_not_saved(trouble.unwrap_or_default().into());
    let Some(there) = page.there() else {
        // An hour of talk is not kept for nobody.
        return renew(&view.get_lines(), vec![], |m| view.set_lines(m));
    };
    let call = &there.call;
    view.set_title(page.text(Field::Title).into());
    view.set_my_name(page.text(Field::Name(0)).into());
    view.set_their_name(page.text(Field::Name(1)).into());
    view.set_notes(page.text(Field::Notes).into());
    view.set_sided(call.kind == Kind::Call);
    view.set_about(about(call, Timestamp::now(), &TimeZone::system(), lang).into());
    let (mut status, wrong) = status(page, call, lang);
    if there.lines.is_empty() && call.state == State::Done {
        status = say("calls.noWords", lang);
    }
    if page.lines_locked() == Some(CallsAsks::Again) {
        status = say("calls.againLocked", lang);
    }
    view.set_status(status.into());
    view.set_status_wrong(wrong);
    view.set_editable(page.editable());
    view.set_closed(page.is_closed());

    let sides = [
        (Field::Name(0), say("calls.me", lang)),
        (Field::Name(1), say("calls.others", lang)),
    ]
    .map(|(field, usual)| {
        let own = page.text(field).trim();
        SharedString::from(if own.is_empty() { usual.as_str() } else { own })
    });
    let id = page
        .open
        .as_ref()
        .map(|open| open.id.clone())
        .unwrap_or_default();
    let from = (id.clone(), Field::Line(0));
    let drafts = page.edits.range(from..).take_while(|(key, _)| key.0 == id);
    let mut drafts = drafts.peekable();
    let locked = page.lines_locked().is_some();
    let lines = there.lines.iter().enumerate().map(|(i, line)| {
        let draft = drafts.next_if(|(key, _)| key.1 == Field::Line(i));
        CallLine {
            who: if call.kind == Kind::Call {
                sides[line.who as usize].clone()
            } else {
                SharedString::new()
            },
            mine: line.who == Track::Microphone,
            when: clock(line.start).into(),
            text: line.text.as_str().into(),
            fixing: draft.is_some() && !locked,
            draft: draft.map(|d| d.1.text.as_str()).unwrap_or_default().into(),
            begun: page.begun == Some(i),
        }
    });
    renew(&view.get_lines(), lines.collect(), |m| view.set_lines(m));
}

/// What changes while the call is heard.
fn show_play(ui: &AppWindow, page: &CallsPage, lang: Lang) {
    let view = ui.global::<CallsView>();
    let silent = page.silent().map(|key| say(key, lang));
    view.set_silent(silent.unwrap_or_default().into());
    view.set_playing(page.playing.is_some());
    let (at, length) = (page.at(), page.length());
    view.set_at(at as f32);
    view.set_length(length as f32);
    view.set_at_text(clock(at).into());
    view.set_length_text(clock(length).into());
    view.set_now_line(page.now_line().map_or(-1, |i| i as i32));
}

/// The note that is recorded, and the files that are read.
fn show_recorded(ui: &AppWindow, page: &CallsPage, lang: Lang) {
    let view = ui.global::<CallsView>();
    view.set_recorded(page.recorded.is_some());
    let note = page.note();
    view.set_note(note.is_some());
    if let Some((panel, level)) = note {
        let time = match panel.stage {
            PanelStage::Starting => say("call.starting", lang),
            PanelStage::Saving => say("call.saving", lang),
            _ => clock(panel.seconds as f64),
        };
        view.set_note_time(time.into());
        view.set_note_live(panel.live);
        view.set_note_paused(panel.stage == PanelStage::Paused);
        view.set_note_ends(panel.stage == PanelStage::Saving);
        view.set_note_level(loud(level));
    }
    view.set_asks_to_drop(page.asks_to_drop);
    let rows = page.files.rows().map(|row| {
        let name = row.file.file_name().unwrap_or_default().to_string_lossy();
        let (status, wrong) = match row.now {
            Now::Waits => (say("calls.waiting", lang), false),
            Now::Reads(share) => {
                let percent = files::percent(share).to_string();
                (fill(&say("files.reading", lang), &percent), false)
            }
            Now::Failed(why) => {
                let phrase = say(why_not_read(why), lang);
                (fill(&phrase, &say("call.spaceWanted", lang)), true)
            }
        };
        FileRow {
            number: i32::try_from(row.number).unwrap_or(-1),
            name: name.as_ref().into(),
            status: status.into(),
            wrong,
        }
    });
    renew(&view.get_files(), rows.collect(), |m| view.set_files(m));
}

/// How much of the line of the loudness is lit, as at the badge.
fn loud(level: f32) -> f32 {
    (level * LOUD).clamp(0.0, 1.0)
}

/// Puts `new` in the model, touching only the lines that changed. They have no keyboard to lose:
/// it is in the list.
fn renew<A: Clone + PartialEq + 'static>(
    now: &ModelRc<A>,
    new: Vec<A>,
    set: impl FnOnce(ModelRc<A>),
) {
    let lines = now.as_any().downcast_ref::<VecModel<A>>();
    let Some(lines) = lines.filter(|lines| lines.row_count() == new.len()) else {
        if now.row_count() + new.len() > 0 {
            set(ModelRc::new(VecModel::from(new)));
        }
        return;
    };
    for (i, line) in new.into_iter().enumerate() {
        if lines.row_data(i).as_ref() != Some(&line) {
            lines.set_row_data(i, line);
        }
    }
}

fn named(title: &str, lang: Lang) -> SharedString {
    if title.trim().is_empty() {
        say("call.panel", lang).into()
    } else {
        title.into()
    }
}

/// What is done with a call, and whether that is wrong. Nothing: all is done.
fn status(page: &CallsPage, call: &Call, lang: Lang) -> (String, bool) {
    let now = page.work.now.as_ref().filter(|(id, _)| *id == call.id);
    let share = now.map(|(_, share)| *share);
    if is_recorded(call, &page.work) {
        (say("calls.recording", lang), false)
    } else if share.is_some() || call.state == State::Transcribing {
        let percent = (share.unwrap_or_default().clamp(0.0, 1.0) * 100.0) as u32;
        let text = fill(&say("calls.transcribing", lang), &percent.to_string());
        (text, false)
    } else if call.state == State::Waiting {
        (say("calls.waiting", lang), false)
    } else if page.has_drafts(&call.id) && !page.is_open(&call.id) {
        (say("calls.unsaved", lang), true)
    } else if call.state == State::Failed {
        (say("calls.failed", lang), true)
    } else if call.broken {
        let phrase = say("calls.breaksOff", lang);
        (fill(&phrase, &clock(call.seconds)), false)
    } else {
        (String::new(), false)
    }
}

fn about(call: &Call, now: Timestamp, zone: &TimeZone, lang: Lang) -> String {
    let mut parts = vec![when_said(call.created, now, zone, lang)];
    if call.seconds > 0.0 {
        parts.push(clock(call.seconds));
    }
    parts.extend(call.app.clone());
    parts.join(" · ")
}

/// "0:07", "58:20", "1:02:03".
fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn why_not(why: Trouble, otherwise: &str, lang: Lang) -> String {
    match why {
        Trouble::Newer => say("calls.newer", lang),
        Trouble::Busy => say("calls.againLocked", lang),
        Trouble::Gone | Trouble::Disk(_) => say(otherwise, lang),
    }
}

/// What came of it, and whether that is wrong.
fn tell(outcome: &Outcome, lang: Lang) -> (String, bool) {
    match outcome {
        Outcome::Copied => (say("calls.copied", lang), false),
        Outcome::NotCopied => (say("dictate.notCopied", lang), true),
        Outcome::Exported(name) => (fill(&say("calls.saved", lang), name), false),
        Outcome::NotExported => (say("calls.notExported", lang), true),
        Outcome::NotCopiedUnsaved => (say("calls.notCopiedUnsaved", lang), true),
        Outcome::NotExportedUnsaved => (say("calls.notExportedUnsaved", lang), true),
        Outcome::SoundDeleted(freed) => {
            let size = freed.div_ceil(1_000_000).to_string();
            let size = fill(&say("calls.megabytes", lang), &size);
            (fill(&say("calls.soundDeleted", lang), &size), false)
        }
        Outcome::NotDeleted(why) => (why_not(*why, "calls.notDeleted", lang), true),
        Outcome::NotAgain(why) => (why_not(*why, "calls.notSaved", lang), true),
        Outcome::NotPlayed => (say("calls.notPlayed", lang), true),
    }
}

#[cfg(test)]
mod tests;
