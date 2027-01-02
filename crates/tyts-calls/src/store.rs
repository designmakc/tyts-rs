//! The calls on the disk, a folder for each:
//!
//! ```text
//! <folder>/2026-03-05_140709/call.json       what the call is, and what is done with it
//!                            mic.wav         my side
//!                            computer.wav    the others
//!                            draft.json      the words so far, until all are there
//!                            text.json       who said what
//!                            notes.txt       the person's own
//! ```
//!
//! Only these files are ever changed or deleted, and never through a link in the place of a folder.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tyts_core::{Earlier, LoadProblem, load_fields, read_fields, write_whole};
use tyts_speech::RATE;

use crate::recorder::TO_GO_ON;
use crate::track::{is_plain, shrunk};
use crate::{Line, Said, repair};

const CALL: &str = "call.json";
const TEXT: &str = "text.json";
const DRAFT: &str = "draft.json";
const NOTES: &str = "notes.txt";
const SOUND: [&str; 2] = ["mic.wav", "computer.wav"];
/// How the number of a call is made of the time it began.
const NUMBER: &str = "%Y-%m-%d_%H%M%S";
/// Words before and after the one that was looked for.
const AROUND: (usize, usize) = (4, 7);
/// How long all the files are waited for that another program has at the start, and how often they are tried: on
/// Windows whatever looks for viruses may keep a file to itself for a moment. A new recording begins only after it.
const PATIENCE: Duration = Duration::from_secs(1);
const TRY: Duration = Duration::from_millis(50);
/// The most a `call.json` takes: it holds a title and a few names.
const CALL_LARGEST: u64 = 1 << 20;
/// The most the text, the words so far and the notes take, each: two people who both speak for 8 hours without a stop
/// are 20 MB of words.
pub(crate) const LARGEST: u64 = 64 << 20;

/// A side of the call: I am on the microphone, the others come out of the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Microphone,
    Computer,
}

/// What was recorded. A file and a note have one track, `Track::Microphone`, and no sides to name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Call,
    /// A file of the person's.
    File,
    /// A voice note.
    Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Recording,
    /// Recorded, and not transcribed yet.
    Waiting,
    Transcribing,
    Done,
    /// There is no text and none is to come by itself.
    Failed,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Call {
    /// The number of the call: the name of its folder.
    #[serde(skip)]
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub app: Option<String>,
    pub created: Timestamp,
    pub seconds: f64,
    pub state: State,
    /// What the person calls the two sides, by `Track`; None as Tyts calls them.
    pub names: [Option<String>; 2],
    /// The person's file breaks off where this ends.
    pub broken: bool,
}

/// What is transcribed so far.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// By `Track`.
    pub words: [Vec<Said>; 2],
    /// The second each track is done up to.
    pub done: [f64; 2],
    /// Pieces the model could not do.
    pub skipped: u32,
}

/// All the calls. One for the whole program, shared by its threads: changes wait for each other here.
pub struct Calls {
    folder: PathBuf,
    changing: Mutex<()>,
}

impl Calls {
    pub fn new(folder: PathBuf) -> Calls {
        Calls {
            // Without a slash at the end, which would hide that the folder is a link.
            folder: folder.components().collect(),
            changing: Mutex::new(()),
        }
    }

    /// A new call, being recorded. It is on the disk before any sound of it.
    pub fn create(&self, kind: Kind, title: &str, app: Option<&str>) -> io::Result<Call> {
        let _changing = self.lock();
        own(&self.folder)?;
        fs::create_dir_all(&self.folder)?;
        let now = Zoned::now();
        let time = now.strftime(NUMBER).to_string();
        let mut id = time.clone();
        let mut same = 1;
        while let Err(e) = fs::create_dir(self.folder.join(&id)) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
            same += 1;
            id = format!("{time}-{same}");
        }
        let call = Call {
            kind,
            title: title.into(),
            app: app.map(String::from),
            created: now.timestamp(),
            seconds: 0.0,
            state: State::Recording,
            names: [None, None],
            broken: false,
            id,
        };
        let folder = self.folder.join(&call.id);
        if let Err(e) = write_call(&folder, &call, Map::new()) {
            let _ = fs::remove_dir(&folder);
            return Err(e);
        }
        Ok(call)
    }

    /// Every call, the newest first. One whose file is damaged is there as `Failed`, and so is one of a kind or in a state only
    /// a newer Tyts knows.
    pub fn list(&self) -> Vec<Call> {
        let mut calls: Vec<Call> = self
            .numbers()
            .iter()
            .filter_map(|id| self.look(id))
            .collect();
        calls.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
        calls
    }

    /// The calls with every one of `words` in the title, the text or the notes, each with the words around the
    /// first find. A word is found by its start, whatever its case. All of the texts are read: not for the thread
    /// of a window.
    pub fn find(&self, words: &str) -> Vec<(Call, String)> {
        let asked = terms(words);
        let calls = self.list().into_iter();
        if asked.is_empty() {
            return calls.map(|call| (call, String::new())).collect();
        }
        calls
            .filter_map(|call| {
                // What cannot be read cannot be found.
                let lines = self.lines(&call.id).unwrap_or_default();
                let mut texts: Vec<String> = lines.into_iter().map(|line| line.text).collect();
                texts.push(self.notes(&call.id).unwrap_or_default());
                let mut left = asked.clone();
                for text in texts.iter().chain([&call.title]) {
                    let there = terms(text);
                    left.retain(|word| !there.iter().any(|t| t.starts_with(word)));
                }
                left.is_empty().then(|| {
                    let shown = excerpt(&texts, &asked);
                    (call, shown)
                })
            })
            .collect()
    }

    /// Changes a call by `how`, which sees it as it is on the disk now. A damaged file is set aside first; a call
    /// of a newer Tyts is an error, `Unsupported`. `how` must not call `Calls`.
    pub fn change(&self, id: &str, how: impl FnOnce(&mut Call)) -> io::Result<Call> {
        let _changing = self.lock();
        let folder = self.folder(id)?;
        // One that is too large is no damaged one: it stays where it is.
        read(&folder.join(CALL), CALL_LARGEST)?;
        let (fields, problem) = load_fields(&folder.join(CALL), Earlier::Kept);
        if let Some(LoadProblem::Unreadable(e)) = problem {
            return Err(e);
        }
        if is_newer(&fields) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut call = call_of(id, &fields);
        how(&mut call);
        call.id = id.into();
        write_call(&folder, &call, fields)?;
        if call.state == State::Done {
            // Left behind it does no harm.
            let _ = fs::remove_file(folder.join(DRAFT));
        }
        Ok(call)
    }

    /// The folder of a call that is there. One where only somebody else's files are left is of a call removed:
    /// written into, it would come back.
    pub fn folder(&self, id: &str) -> io::Result<PathBuf> {
        if !is_id(id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        own(&self.folder)?;
        let folder = self.folder.join(id);
        own(&folder)?;
        // Not there at all is an error too.
        if own_files(&folder)?.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(folder)
    }

    /// Where the sound of a side is, or is to be.
    pub fn track(&self, id: &str, track: Track) -> io::Result<PathBuf> {
        let file = self.folder(id)?.join(SOUND[track as usize]);
        match fs::symlink_metadata(&file) {
            Ok(there) if !there.is_file() => Err(io::ErrorKind::InvalidInput.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(file),
        }
    }

    /// Who said what; nothing when it is not transcribed yet.
    pub fn lines(&self, id: &str) -> io::Result<Vec<Line>> {
        let Some(bytes) = read(&self.folder(id)?.join(TEXT), LARGEST)? else {
            return Ok(Vec::new());
        };
        // What serde says may quote the text.
        let broken = |_| io::Error::from(io::ErrorKind::InvalidData);
        let mut lines: Vec<Line> = serde_json::from_slice(&bytes).map_err(broken)?;
        for line in &mut lines {
            if !is_time(line.start) {
                line.start = 0.0;
            }
            if !is_time(line.end) || line.end < line.start {
                line.end = line.start;
            }
        }
        Ok(lines)
    }

    pub fn save_lines(&self, id: &str, lines: &[Line]) -> io::Result<()> {
        self.put(id, TEXT, &json(&lines)?)
    }

    pub fn notes(&self, id: &str) -> io::Result<String> {
        let bytes = read(&self.folder(id)?.join(NOTES), LARGEST)?.unwrap_or_default();
        String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    pub fn save_notes(&self, id: &str, notes: &str) -> io::Result<()> {
        self.put(id, NOTES, notes.as_bytes())
    }

    /// The words so far; None when transcribing is to start over, also when the file is damaged
    /// or too large.
    pub fn draft(&self, id: &str) -> io::Result<Option<Draft>> {
        let bytes = match read(&self.folder(id)?.join(DRAFT), LARGEST) {
            Err(e) if e.kind() == io::ErrorKind::FileTooLarge => None,
            bytes => bytes?,
        };
        Ok(bytes.and_then(|b| serde_json::from_slice(&b).ok()))
    }

    pub fn save_draft(&self, id: &str, draft: &Draft) -> io::Result<()> {
        self.put(id, DRAFT, &json(draft)?)
    }

    /// Deletes a call. What somebody else put into its folder stays, and the folder with it.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        let _changing = self.lock();
        let folder = self.not_newer(id)?;
        let (call, others): (Vec<_>, Vec<_>) = own_files(&folder)?
            .into_iter()
            .partition(|(name, _)| name.starts_with(CALL));
        // The call itself goes last: broken off, it is still in the list.
        for (name, _) in others.iter().chain(&call) {
            fs::remove_file(folder.join(name))?;
        }
        match fs::remove_dir(&folder) {
            Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => Err(e),
            _ => Ok(()),
        }
    }

    /// Deletes the sound of a call and leaves its text; how many bytes that freed.
    pub fn remove_sound(&self, id: &str) -> io::Result<u64> {
        let _changing = self.lock();
        let folder = self.not_newer(id)?;
        let mut freed = 0;
        for (name, size) in own_files(&folder)? {
            if SOUND.iter().any(|sound| name.starts_with(sound)) {
                fs::remove_file(folder.join(name))?;
                freed += size;
            }
        }
        Ok(freed)
    }

    /// A track of a transcribed call that is not made smaller yet, and is none of `but`.
    pub fn next_to_shrink(&self, but: &[(String, Track)]) -> Option<(String, Track)> {
        let done = self.list().into_iter().filter(|c| c.state == State::Done);
        let mut tracks =
            done.flat_map(|c| [Track::Microphone, Track::Computer].map(|t| (c.id.clone(), t)));
        tracks.find(|next| {
            let plain = || is_plain(&self.track(&next.0, next.1).ok()?).ok();
            !but.contains(next) && plain() == Some(true)
        })
    }

    /// Makes a track of a transcribed call four times smaller; how many bytes that freed. None: the call is not
    /// transcribed, or `go_on` said no. Whatever goes wrong, the track is as it was. `free`: how much space there is
    /// in a folder; nothing begins where the system does not say. Not under the lock but for the last moment: an hour takes seconds.
    pub fn shrink(
        &self,
        id: &str,
        track: Track,
        free: impl Fn(&Path) -> Option<u64>,
        go_on: impl Fn() -> bool,
    ) -> io::Result<Option<u64>> {
        let folder = self.not_newer(id)?;
        let is_done = || self.look(id).is_some_and(|call| call.state == State::Done);
        if !is_done() {
            return Ok(None);
        }
        let file = self.track(id, track)?;
        if !is_plain(&file)? {
            return Ok(Some(0));
        }
        let room = |size| {
            if free(&folder).is_none_or(|free| free < size + TO_GO_ON) {
                return Err(io::ErrorKind::StorageFull.into());
            }
            Ok(())
        };
        let Some(part) = shrunk(&file, room, go_on)? else {
            return Ok(None);
        };
        let _changing = self.lock();
        if !is_done() {
            return Ok(None);
        }
        part.replace(&file).map(Some)
    }

    /// Puts in order what was going on when the program was killed: the calls that now wait to be transcribed. One
    /// without any sound is `Failed`, and a file that was being read is deleted: the person has it, whole. One whose
    /// files another program has is waited for a little, and then left as it is for the next start. Once, at the
    /// start, before anything is recorded; not for the thread of a window.
    pub fn recover(&self) -> Vec<String> {
        self.recover_in(PATIENCE)
    }

    fn recover_in(&self, patience: Duration) -> Vec<String> {
        let until = Instant::now() + patience;
        // One that cannot be read is `Failed` in the list, though it may have been recorded.
        for id in self.numbers() {
            let _ = patiently(until, || {
                read(&self.folder.join(&id).join(CALL), CALL_LARGEST)
            });
        }
        let mut waiting = Vec::new();
        for call in self.list() {
            if !matches!(call.state, State::Recording | State::Transcribing) {
                continue;
            }
            if (call.kind, call.state) == (Kind::File, State::Recording) {
                // Left behind, it is tried at the next start.
                let _ = self.remove(&call.id);
                continue;
            }
            let length = |track| {
                let length = patiently(until, || repair(&self.track(&call.id, track)?));
                match length {
                    Ok(length) => Some(length.as_secs_f64()),
                    Err(e) if is_taken(&e) => None,
                    Err(_) => Some(0.0),
                }
            };
            let (Some(mine), Some(theirs)) = (length(Track::Microphone), length(Track::Computer))
            else {
                continue;
            };
            let seconds = mine.max(theirs);
            let state = if seconds > 0.0 {
                State::Waiting
            } else {
                State::Failed
            };
            let changed = patiently(until, || {
                self.change(&call.id, |call| {
                    call.state = state;
                    call.seconds = seconds;
                })
            });
            if changed.is_ok() && state == State::Waiting {
                waiting.push(call.id);
            }
        }
        waiting
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, id: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        fits(bytes, LARGEST)?;
        // Not while the call is being deleted: its folder would come back.
        let _changing = self.lock();
        write_whole(&self.folder(id)?.join(name), bytes)
    }

    fn numbers(&self) -> Vec<String> {
        if own(&self.folder).is_err() {
            return Vec::new();
        }
        fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
            // Of the entry itself: a link is no folder here.
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_id(name))
            .collect()
    }

    /// None for a folder without a file of a call in it.
    fn look(&self, id: &str) -> Option<Call> {
        let folder = self.folder.join(id);
        match fields_of(&folder) {
            Some(fields) => Some(call_of(id, &fields)),
            None if own_files(&folder).is_ok_and(|files| files.is_empty()) => None,
            None => Some(call_of(id, &Map::new())),
        }
    }

    fn not_newer(&self, id: &str) -> io::Result<PathBuf> {
        let folder = self.folder(id)?;
        if fields_of(&folder).is_some_and(|fields| is_newer(&fields)) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(folder)
    }
}

/// Tries again while another program has the file.
fn patiently<T>(until: Instant, mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match work() {
            Err(e) if is_taken(&e) && Instant::now() < until => thread::sleep(TRY),
            done => return done,
        }
    }
}

/// Whether the file may well be good and only cannot be had now. Windows has several errors for it, and not all of them
/// have a name here: so by what it is not.
fn is_taken(e: &io::Error) -> bool {
    use io::ErrorKind::{
        FileTooLarge, InvalidData, InvalidInput, NotADirectory, NotFound, Unsupported,
    };
    let lasting = [
        FileTooLarge,
        InvalidData,
        InvalidInput,
        NotADirectory,
        NotFound,
        Unsupported,
    ];
    !lasting.contains(&e.kind())
}

/// An error when a link or a file stands in the place of a folder of Tyts's; there may be nothing yet.
fn own(folder: &Path) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Ok(there) if !there.is_dir() => Err(io::ErrorKind::NotADirectory.into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `2026-03-05_140709`, or with `-2` and so on for one more in the same second.
fn is_id(id: &str) -> bool {
    let (time, same) = id.split_at_checked(17).unwrap_or((id, "-"));
    let looks = time.len() == 17
        && time.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'_',
            _ => b.is_ascii_digit(),
        });
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    looks && (same.is_empty() || same.strip_prefix('-').is_some_and(number))
}

/// The files of a call in its folder, set aside and half-written ones too, with their sizes.
fn own_files(folder: &Path) -> io::Result<Vec<(String, u64)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // Of the entry itself; a link in the place of a file goes as a file does, and not what it leads to.
        let there = entry.metadata()?;
        if let Ok(name) = entry.file_name().into_string()
            && !there.is_dir()
            && is_own(&name)
        {
            files.push((name, there.len()));
        }
    }
    Ok(files)
}

fn is_own(name: &str) -> bool {
    let names = [CALL, TEXT, DRAFT, NOTES, SOUND[0], SOUND[1]];
    names
        .iter()
        .filter_map(|own| name.strip_prefix(own))
        .any(|rest| {
            let copy = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
            matches!(rest, "" | ".new" | ".part" | ".broken")
                || rest.strip_prefix(".broken-").is_some_and(copy)
        })
}

/// Whether the call is of a kind or in a state this Tyts does not know.
fn is_newer(fields: &Map<String, Value>) -> bool {
    fn unknown<T: DeserializeOwned>(word: Option<&Value>) -> bool {
        word.is_some_and(|word| word.is_string() && T::deserialize(word).is_err())
    }
    unknown::<State>(fields.get("state")) || unknown::<Kind>(fields.get("kind"))
}

/// Field by field: a wrong value costs only its own field.
fn call_of(id: &str, fields: &Map<String, Value>) -> Call {
    fn take<T: DeserializeOwned>(fields: &Map<String, Value>, name: &str) -> Option<T> {
        T::deserialize(fields.get(name)?).ok()
    }
    Call {
        id: id.into(),
        kind: take(fields, "kind").unwrap_or(Kind::Call),
        title: take(fields, "title").unwrap_or_default(),
        app: take(fields, "app").unwrap_or_default(),
        created: take(fields, "created").unwrap_or_else(|| began(id)),
        seconds: take(fields, "seconds")
            .filter(|s| is_time(*s))
            .unwrap_or_default(),
        state: take(fields, "state")
            .filter(|_| !is_newer(fields))
            .unwrap_or(State::Failed),
        names: take(fields, "names").unwrap_or_default(),
        broken: take(fields, "broken").unwrap_or_default(),
    }
}

/// When a call began, by its number.
fn began(id: &str) -> Timestamp {
    let time = id
        .get(..17)
        .and_then(|time| DateTime::strptime(NUMBER, time).ok());
    time.and_then(|time| time.to_zoned(TimeZone::system()).ok())
        .map_or(Timestamp::UNIX_EPOCH, |time| time.timestamp())
}

/// Over `fields`, which may hold what a newer Tyts wrote.
fn write_call(folder: &Path, call: &Call, mut fields: Map<String, Value>) -> io::Result<()> {
    if let Value::Object(own) = serde_json::to_value(call)? {
        fields.extend(own);
    }
    let bytes = json(&fields)?;
    fits(&bytes, CALL_LARGEST)?;
    write_whole(&folder.join(CALL), &bytes)
}

/// Whether so many seconds may be of a call: no track holds more.
pub(crate) fn is_time(seconds: f64) -> bool {
    (0.0..=f64::from(u32::MAX) / f64::from(RATE)).contains(&seconds)
}

/// What would not be read again is not written.
fn fits(bytes: &[u8], largest: u64) -> io::Result<()> {
    if bytes.len() as u64 > largest {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(())
}

/// What the call is; None also when that cannot be read.
fn fields_of(folder: &Path) -> Option<Map<String, Value>> {
    let file = folder.join(CALL);
    read(&file, CALL_LARGEST).ok()??;
    read_fields(&file)
}

fn json(value: &impl Serialize) -> io::Result<Vec<u8>> {
    Ok(serde_json::to_vec(value)?)
}

/// None when there is no such file. One with more than `largest` is an error, and so is what is no file at all: a
/// pipe or a device may give no end.
fn read(file: &Path, largest: u64) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(file) {
        Ok(there) if !there.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    // It may have grown since.
    let file = fs::File::open(file)?;
    file.take(largest + 1).read_to_end(&mut bytes)?;
    fits(&bytes, largest)?;
    Ok(Some(bytes))
}

/// The words of a text as they are looked for.
fn terms(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect()
}

/// The words around the first of `asked` in `texts`; the start of the text when none is there.
fn excerpt(texts: &[String], asked: &[String]) -> String {
    let is_asked = |word: &&str| {
        let there = terms(word);
        there.iter().any(|t| asked.iter().any(|a| t.starts_with(a)))
    };
    let found = texts.iter().find_map(|text| {
        let at = text.split_whitespace().position(|word| is_asked(&word))?;
        Some((text, at))
    });
    let Some((text, at)) = found.or_else(|| Some((texts.first()?, 0))) else {
        return String::new();
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let from = at.saturating_sub(AROUND.0);
    let to = words.len().min(at + AROUND.1 + 1);
    let cut = |more: bool| if more { "…" } else { "" };
    format!(
        "{}{}{}",
        cut(from > 0),
        words[from..to].join(" "),
        cut(to < words.len())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrackWriter;
    use std::collections::BTreeMap;
    use std::time::Duration;
    use tempfile::TempDir;

    fn library() -> (TempDir, Calls) {
        let dir = tempfile::tempdir().unwrap();
        let calls = Calls::new(dir.path().join("calls"));
        (dir, calls)
    }

    fn line(text: &str) -> Line {
        let text = text.into();
        Line {
            who: Track::Computer,
            start: 0.0,
            end: 1.0,
            text,
            edited: false,
        }
    }

    fn record(calls: &Calls, id: &str, track: Track, seconds: usize) {
        let mut writer = TrackWriter::create(&calls.track(id, track).unwrap()).unwrap();
        writer
            .write(Duration::ZERO, &vec![0.5; seconds * 16_000])
            .unwrap();
        // No `finish`: the program is killed.
    }

    fn ids(calls: &Calls) -> Vec<String> {
        calls.list().into_iter().map(|c| c.id).collect()
    }

    fn found(calls: &Calls, words: &str) -> Vec<String> {
        calls.find(words).into_iter().map(|(c, _)| c.id).collect()
    }

    fn put(calls: &Calls, id: &str, json: &str) {
        fs::write(calls.folder(id).unwrap().join("call.json"), json).unwrap();
    }

    fn held(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(held(&path));
            } else {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
        files
    }

    #[test]
    fn a_new_call_is_on_the_disk_before_its_sound() {
        let (_dir, calls) = library();
        assert!(calls.list().is_empty());
        let call = calls.create(Kind::Call, "Standup", Some("Zoom")).unwrap();
        assert!(is_id(&call.id));
        assert!(call.state == State::Recording && call.seconds == 0.0);
        let there = calls.list().remove(0);
        assert!(there.id == call.id && there.title == "Standup" && there.created == call.created);
        assert!(there.app.as_deref() == Some("Zoom") && there.state == State::Recording);
    }

    #[test]
    fn calls_of_one_second_have_their_own_folders() {
        let (_dir, calls) = library();
        let mut made: Vec<String> = (0..5)
            .map(|_| calls.create(Kind::Call, "", None).unwrap().id)
            .collect();
        assert!(made.iter().all(|id| is_id(id)));
        made.sort();
        made.dedup();
        assert_eq!(made.len(), 5);
        assert_eq!(calls.list().len(), 5);
    }

    #[test]
    fn a_number_is_of_one_look_only() {
        for good in [
            "2026-03-05_140709",
            "2026-03-05_140709-2",
            "2026-03-05_140709-12",
        ] {
            assert!(is_id(good), "{good}");
        }
        for bad in [
            "",
            "a/b",
            "a\\b",
            "..",
            ".",
            "2026-03-05_140709-",
            "2026-03-05_140709-x",
            "2026-03-05_140709/..",
            "2026-03-05_14070",
            "2026-03-05 140709",
            "2026-03-05_140709 ",
            "D:",
            "2026-03-05_140709-2-2",
            "٢026-03-05_14070",
        ] {
            assert!(!is_id(bad), "{bad}");
            let (_dir, calls) = library();
            assert!(calls.folder(bad).is_err() && calls.track(bad, Track::Computer).is_err());
            assert!(calls.lines(bad).is_err() && calls.save_lines(bad, &[]).is_err());
            assert!(calls.remove(bad).is_err() && calls.remove_sound(bad).is_err());
            assert!(calls.change(bad, |_| ()).is_err());
        }
    }

    #[test]
    fn a_change_is_kept_and_so_is_what_a_newer_tyts_wrote() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "old", None).unwrap().id;
        put(
            &calls,
            &id,
            r#"{"title":"old","created":"2026-03-05T14:07:00Z","seconds":3,"state":"waiting","future":[1]}"#,
        );
        let call = calls.change(&id, |c| {
            c.title = "New".into();
            c.names[1] = Some("Olena".into());
            c.id = "..".into();
        });
        let call = call.unwrap();
        assert!(call.id == id && call.title == "New" && call.seconds == 3.0);
        let there = calls.list().remove(0);
        assert!(
            there.title == "New"
                && there.names[1].as_deref() == Some("Olena")
                && there.names[0].is_none()
        );
        assert!(there.state == State::Waiting);
        let json = read_fields(&calls.folder(&id).unwrap().join("call.json")).unwrap();
        assert_eq!(json["future"], serde_json::json!([1]));
        assert!(!json.contains_key("id"));
    }

    #[test]
    fn changes_from_two_sides_do_not_undo_each_other() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        thread::scope(|s| {
            s.spawn(|| {
                (0..40).for_each(|_| drop(calls.change(&id, |c| c.seconds += 1.0).unwrap()))
            });
            s.spawn(|| {
                (0..40).for_each(|_| drop(calls.change(&id, |c| c.title.push('a')).unwrap()))
            });
        });
        let call = calls.list().remove(0);
        assert!(call.seconds == 40.0 && call.title.len() == 40);
    }

    #[test]
    fn the_newest_goes_first() {
        let (_dir, calls) = library();
        let a = calls.create(Kind::Call, "A", None).unwrap().id;
        let b = calls.create(Kind::Call, "B", None).unwrap().id;
        assert_eq!(ids(&calls), [b.clone(), a.clone()]);
        calls
            .change(&b, |c| c.created = "2020-01-01T00:00:00Z".parse().unwrap())
            .unwrap();
        assert_eq!(ids(&calls), [a, b]);
    }

    #[test]
    fn a_call_is_found_by_the_start_of_words() {
        let (_dir, calls) = library();
        let a = calls.create(Kind::Call, "Встреча", None).unwrap().id;
        let b = calls.create(Kind::Call, "Other", None).unwrap().id;
        calls
            .save_lines(
                &a,
                &[line("Привет"), line("Обсудили бюджет проекта, всё ещё раз")],
            )
            .unwrap();
        calls.save_lines(&b, &[line("nothing relevant")]).unwrap();
        calls.save_notes(&b, "ask about C++ [again]").unwrap();
        for words in [
            "бюдж",
            "БЮДЖЕТ",
            "встре",
            "проект встреча",
            "все еще",
            "«бюджет»",
        ] {
            assert_eq!(found(&calls, words), std::slice::from_ref(&a), "{words}");
        }
        assert_eq!(found(&calls, "again"), std::slice::from_ref(&b));
        assert_eq!(
            calls.find("бюдж")[0].1,
            "Обсудили бюджет проекта, всё ещё раз"
        );
        assert_eq!(calls.find("встре")[0].1, "Привет");
        for words in ["zzz", "юджет", "бюджет relevant"] {
            assert!(calls.find(words).is_empty(), "{words}");
        }
        for words in ["  ", "", "…"] {
            assert_eq!(found(&calls, words).len(), 2);
        }
        calls.save_lines(&a, &[line("beta")]).unwrap();
        assert!(calls.find("бюдж").is_empty());
        assert_eq!(found(&calls, "beta"), [a]);
    }

    #[test]
    fn a_long_line_is_shown_around_the_word() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        let words: Vec<String> = (0..100).map(|i| format!("w{i}")).collect();
        calls.save_lines(&id, &[line(&words.join(" "))]).unwrap();
        assert_eq!(
            calls.find("w50")[0].1,
            "…w46 w47 w48 w49 w50 w51 w52 w53 w54 w55 w56 w57…"
        );
        assert_eq!(calls.find("w99")[0].1, "…w95 w96 w97 w98 w99");
    }

    #[test]
    fn text_and_notes_are_kept() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        assert!(calls.lines(&id).unwrap().is_empty() && calls.notes(&id).unwrap().is_empty());
        let edited = Line {
            edited: true,
            who: Track::Microphone,
            ..line("Добре")
        };
        calls.save_lines(&id, &[edited, line("b")]).unwrap();
        calls.save_notes(&id, "мои\nзаметки").unwrap();
        let lines = calls.lines(&id).unwrap();
        assert!(lines[0].text == "Добре" && lines[0].edited && lines[0].who == Track::Microphone);
        assert!(lines[1].text == "b" && !lines[1].edited);
        assert_eq!(calls.notes(&id).unwrap(), "мои\nзаметки");
    }

    #[test]
    fn a_damaged_text_is_an_error_that_says_nothing_of_it() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        fs::write(
            calls.folder(&id).unwrap().join("text.json"),
            r#"["secret words"]"#,
        )
        .unwrap();
        let why = calls.lines(&id).err().unwrap();
        assert_eq!(why.kind(), io::ErrorKind::InvalidData);
        assert!(!format!("{why} {why:?}").contains("secret"));
        assert_eq!(calls.list().len(), 1);
        assert!(calls.find("secret").is_empty());
    }

    fn draft() -> Draft {
        let said = Said {
            word: "да".into(),
            start: 1.0,
            end: 1.5,
        };
        Draft {
            words: [vec![said], vec![]],
            done: [300.0, 0.0],
            skipped: 1,
        }
    }

    #[test]
    fn a_draft_lives_until_the_call_is_done() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        assert!(calls.draft(&id).unwrap().is_none());
        calls.save_draft(&id, &draft()).unwrap();
        calls
            .change(&id, |c| c.state = State::Transcribing)
            .unwrap();
        let there = calls.draft(&id).unwrap().unwrap();
        assert!(there.words[0][0].word == "да" && there.done == [300.0, 0.0] && there.skipped == 1);
        calls.change(&id, |c| c.state = State::Done).unwrap();
        assert!(calls.draft(&id).unwrap().is_none());
    }

    #[test]
    fn a_draft_broken_or_not_written_starts_over_or_stays() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        let file = calls.folder(&id).unwrap().join("draft.json");
        for bytes in [&b"{"[..], b"", b"[]", b"\xff"] {
            fs::write(&file, bytes).unwrap();
            assert!(calls.draft(&id).unwrap().is_none());
        }
        calls.save_draft(&id, &draft()).unwrap();
        fs::create_dir(file.with_file_name("draft.json.new")).unwrap();
        let more = Draft {
            skipped: 9,
            ..draft()
        };
        assert!(calls.save_draft(&id, &more).is_err());
        assert!(calls.draft(&id).unwrap().unwrap().skipped == 1);
    }

    #[test]
    fn a_damaged_call_is_seen_as_failed_and_can_be_put_right() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        for json in ["", "{", "[]", r#"{"state": 5}"#, "{}"] {
            put(&calls, &id, json);
            let call = calls.list().remove(0);
            assert!(call.id == id && call.state == State::Failed, "{json}");
            // By the number.
            assert!(
                call.created
                    .duration_since(Timestamp::now())
                    .abs()
                    .as_secs()
                    < 100
            );
        }
        put(&calls, &id, "{");
        record(&calls, &id, Track::Microphone, 1);
        assert!(calls.recover().is_empty());
        calls.change(&id, |c| c.state = State::Waiting).unwrap();
        assert!(calls.list().remove(0).state == State::Waiting);
        let kept = calls.folder(&id).unwrap().join("call.json.broken");
        assert_eq!(fs::read(kept).unwrap(), b"{");
        // Without the file altogether.
        fs::remove_file(calls.folder(&id).unwrap().join("call.json")).unwrap();
        assert!(calls.list().remove(0).state == State::Failed);
    }

    #[test]
    fn a_wrong_field_costs_only_itself() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        put(
            &calls,
            &id,
            r#"{"title":"T","app":7,"created":"x","seconds":"y","state":"done","names":["A"]}"#,
        );
        let call = calls.list().remove(0);
        assert!(
            call.title == "T"
                && call.app.is_none()
                && call.seconds == 0.0
                && call.state == State::Done
        );
        assert!(call.names == [None, None]);
    }

    #[test]
    fn a_time_that_cannot_be_is_none() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        for (seconds, read) in [
            ("-1", 0.0),
            ("-1e300", 0.0),
            ("1e300", 0.0),
            ("268436", 0.0),
            ("0", 0.0),
            ("133200.5", 133_200.5),
        ] {
            let json = format!(r#"{{"title":"T","seconds":{seconds},"state":"done"}}"#);
            put(&calls, &id, &json);
            let call = calls.list().remove(0);
            assert_eq!(call.seconds, read, "{seconds}");
            assert!(call.title == "T" && call.state == State::Done, "{seconds}");
        }
        for (start, end, read) in [
            ("-2", "3", (0.0, 3.0)),
            ("1e300", "3", (0.0, 3.0)),
            ("2", "1e300", (2.0, 2.0)),
            ("2", "-1", (2.0, 2.0)),
            ("2", "1", (2.0, 2.0)),
            ("2", "3.5", (2.0, 3.5)),
        ] {
            let json =
                format!(r#"[{{"who":"computer","start":{start},"end":{end},"text":"words"}}]"#);
            fs::write(calls.folder(&id).unwrap().join(TEXT), json).unwrap();
            let line = calls.lines(&id).unwrap().remove(0);
            assert_eq!((line.start, line.end), read, "{start} {end}");
            assert!(line.text == "words");
        }
    }

    #[test]
    fn a_file_too_large_is_an_error_and_stays_and_the_other_calls_do_not_mind() {
        let (dir, calls) = library();
        let (id, other) = (killed(&calls), killed(&calls));
        let folder = calls.folder(&id).unwrap();
        let too_large = Some(io::ErrorKind::FileTooLarge);
        for name in [TEXT, NOTES, DRAFT] {
            let file = fs::File::create(folder.join(name)).unwrap();
            file.set_len(LARGEST + 1).unwrap();
        }
        assert_eq!(calls.lines(&id).err().map(|e| e.kind()), too_large);
        assert_eq!(calls.notes(&id).err().map(|e| e.kind()), too_large);
        // Nothing of the person's: it only starts over.
        assert!(calls.draft(&id).unwrap().is_none());
        assert_eq!(calls.find("t").len(), 2);
        for name in [TEXT, NOTES, DRAFT] {
            let length = fs::metadata(folder.join(name)).unwrap().len();
            assert_eq!(length, LARGEST + 1, "{name}");
            fs::remove_file(folder.join(name)).unwrap();
        }
        // A good one, but for its size.
        let mut json = fs::read(folder.join(CALL)).unwrap();
        json.resize(CALL_LARGEST as usize + 1, b' ');
        fs::write(folder.join(CALL), &json).unwrap();
        let before = held(&folder);
        let change = calls.change(&id, |call| call.title = "other".into());
        assert_eq!(change.err().map(|e| e.kind()), too_large);
        let at = Instant::now();
        assert_eq!(calls.recover_in(Duration::from_secs(60)), [other.as_str()]);
        assert!(at.elapsed() < Duration::from_secs(60), "it was waited for");
        let there = calls.list().into_iter().find(|call| call.id == id).unwrap();
        assert!(there.state == State::Failed);
        assert_eq!(calls.list().len(), 2);
        assert!(held(&folder) == before);
        // The person may still delete it.
        calls.remove(&id).unwrap();
        assert!(!dir.path().join("calls").join(&id).exists());
    }

    #[test]
    fn a_file_as_large_as_may_be_is_read_and_nothing_larger_is_written() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "t", None).unwrap().id;
        let file = calls.folder(&id).unwrap().join(CALL);
        let mut json = fs::read(&file).unwrap();
        json.resize(CALL_LARGEST as usize, b' ');
        fs::write(&file, &json).unwrap();
        assert!(calls.list().remove(0).title == "t");
        let too_large = Some(io::ErrorKind::FileTooLarge);
        let long = "a".repeat(CALL_LARGEST as usize);
        let change = calls.change(&id, |call| call.title = long);
        assert_eq!(change.err().map(|e| e.kind()), too_large);
        assert!(calls.list().remove(0).title == "t");

        calls.save_notes(&id, "before").unwrap();
        let mut notes = "a".repeat(LARGEST as usize);
        calls.save_notes(&id, &notes).unwrap();
        assert_eq!(calls.notes(&id).unwrap().len(), notes.len());
        notes.push('a');
        let save = calls.save_notes(&id, &notes);
        assert_eq!(save.err().map(|e| e.kind()), too_large);
        assert_eq!(calls.notes(&id).unwrap().len() as u64, LARGEST);
    }

    #[cfg(unix)]
    #[test]
    fn what_is_no_file_is_not_read() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "t", None).unwrap().id;
        let folder = calls.folder(&id).unwrap();
        for name in [TEXT, NOTES, DRAFT] {
            std::os::unix::fs::symlink("/dev/null", folder.join(name)).unwrap();
        }
        let no_file = Some(io::ErrorKind::InvalidInput);
        assert_eq!(calls.lines(&id).err().map(|e| e.kind()), no_file);
        assert_eq!(calls.notes(&id).err().map(|e| e.kind()), no_file);
        assert_eq!(calls.draft(&id).err().map(|e| e.kind()), no_file);
        fs::remove_file(folder.join(CALL)).unwrap();
        std::os::unix::fs::symlink("/dev/null", folder.join(CALL)).unwrap();
        let change = calls.change(&id, |_| {});
        assert_eq!(change.err().map(|e| e.kind()), no_file);
        assert!(calls.list().remove(0).state == State::Failed);
        assert!(!folder.join("call.json.broken").exists());
    }

    #[test]
    fn a_call_of_a_newer_tyts_is_shown_and_left_alone() {
        let (dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        put(&calls, &id, r#"{"title":"Newer","state":"summarizing"}"#);
        record(&calls, &id, Track::Microphone, 1);
        let before = held(dir.path());
        let call = calls.list().remove(0);
        assert!(call.title == "Newer" && call.state == State::Failed);
        assert!(calls.recover().is_empty());
        let refused = Some(io::ErrorKind::Unsupported);
        assert_eq!(
            calls
                .change(&id, |c| c.title.clear())
                .err()
                .map(|e| e.kind()),
            refused
        );
        assert_eq!(calls.remove(&id).err().map(|e| e.kind()), refused);
        assert_eq!(calls.remove_sound(&id).err().map(|e| e.kind()), refused);
        assert!(held(dir.path()) == before);
    }

    #[test]
    fn a_killed_recording_waits_to_be_transcribed() {
        let (_dir, calls) = library();
        let both = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &both, Track::Microphone, 2);
        record(&calls, &both, Track::Computer, 3);
        // In the middle of a sample, and in the middle of the header.
        let mic = calls.track(&both, Track::Microphone).unwrap();
        let cut = fs::File::options().write(true).open(&mic).unwrap();
        cut.set_len(44 + 32_001).unwrap();
        let one = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &one, Track::Microphone, 1);
        fs::write(calls.track(&one, Track::Computer).unwrap(), b"RIFF").unwrap();
        let none = calls.create(Kind::Call, "", None).unwrap().id;
        let empty = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &empty, Track::Microphone, 0);
        let again = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &again, Track::Computer, 1);
        calls
            .change(&again, |c| c.state = State::Transcribing)
            .unwrap();
        calls.save_draft(&again, &draft()).unwrap();
        let done = calls.create(Kind::Call, "", None).unwrap().id;
        calls.change(&done, |c| c.state = State::Done).unwrap();
        fs::create_dir(calls.folder.join("2020-01-01_000000")).unwrap();

        let mut back = calls.recover();
        back.sort();
        let mut expected = vec![both.clone(), one.clone(), again.clone()];
        expected.sort();
        assert_eq!(back, expected);
        let state = |id: &str| {
            calls
                .list()
                .into_iter()
                .find(|c| c.id == id)
                .map(|c| (c.state, c.seconds))
                .unwrap()
        };
        assert!(state(&both) == (State::Waiting, 3.0));
        assert!(state(&one) == (State::Waiting, 1.0) && state(&again) == (State::Waiting, 1.0));
        assert!(state(&none).0 == State::Failed && state(&empty).0 == State::Failed);
        assert!(state(&done).0 == State::Done);
        assert!(calls.draft(&again).unwrap().is_some());
        assert_eq!(
            crate::TrackReader::open(&mic).unwrap().length(),
            Duration::from_secs(1)
        );
        assert!(calls.recover().is_empty());
        assert_eq!(calls.list().len(), 6);
    }

    /// A call in this state with so much sound on each side.
    fn with_sound(calls: &Calls, state: State, seconds: usize) -> String {
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        record(calls, &id, Track::Microphone, seconds);
        record(calls, &id, Track::Computer, seconds);
        calls.change(&id, |c| c.state = state).unwrap();
        id
    }

    fn shrinks(calls: &Calls, id: &str) -> io::Result<Option<u64>> {
        calls.shrink(id, Track::Microphone, |_| Some(u64::MAX), || true)
    }

    fn mic(calls: &Calls, id: &str) -> PathBuf {
        calls.track(id, Track::Microphone).unwrap()
    }

    fn leaves_no_part(file: &Path) {
        assert!(!file.with_file_name("mic.wav.part").exists());
    }

    #[test]
    fn only_the_tracks_of_a_done_call_are_to_be_made_smaller_and_each_once() {
        let (_dir, calls) = library();
        for state in [
            State::Recording,
            State::Waiting,
            State::Transcribing,
            State::Failed,
        ] {
            let id = with_sound(&calls, state, 1);
            assert!(shrinks(&calls, &id).unwrap().is_none());
            assert_eq!(fs::metadata(mic(&calls, &id)).unwrap().len(), 44 + 32_000);
        }
        assert!(calls.next_to_shrink(&[]).is_none());
        let id = with_sound(&calls, State::Done, 2);
        let silent = calls.create(Kind::Note, "", None).unwrap().id;
        calls.change(&silent, |c| c.state = State::Done).unwrap();

        let first = (id.clone(), Track::Microphone);
        let second = (id.clone(), Track::Computer);
        assert!(calls.next_to_shrink(&[]).as_ref() == Some(&first));
        assert!(calls.next_to_shrink(std::slice::from_ref(&first)).as_ref() == Some(&second));
        assert!(calls.next_to_shrink(&[first, second.clone()]).is_none());
        let before = fs::metadata(mic(&calls, &id)).unwrap().len();
        let freed = shrinks(&calls, &id).unwrap().unwrap();
        let file = mic(&calls, &id);
        assert_eq!(fs::metadata(&file).unwrap().len(), before - freed);
        assert!(freed > before * 7 / 10);
        leaves_no_part(&file);
        assert_eq!(
            crate::TrackReader::open(&file).unwrap().length(),
            Duration::from_secs(2)
        );
        assert!(calls.next_to_shrink(&[]) == Some(second));
        // Once more frees nothing.
        assert_eq!(shrinks(&calls, &id).unwrap(), Some(0));
    }

    #[test]
    fn a_shrinking_that_is_stopped_or_fails_leaves_the_track_as_it_was() {
        use std::cell::Cell;
        let (_dir, calls) = library();
        let id = with_sound(&calls, State::Done, 5);
        let file = mic(&calls, &id);
        let part = file.with_file_name("mic.wav.part");
        // As a Tyts that was killed left it.
        fs::write(&part, "half").unwrap();
        let was = fs::read(&file).unwrap();
        let go =
            |on: &dyn Fn() -> bool| calls.shrink(&id, Track::Microphone, |_| Some(u64::MAX), on);
        let asked = Cell::new(0);
        let count = |at: usize, then: &dyn Fn() -> bool| {
            asked.set(asked.get() + 1);
            asked.get() != at || then()
        };
        // How often it asks: at every piece, and before the track is replaced.
        for at in 1..=4 {
            asked.set(0);
            assert_eq!(go(&|| count(at, &|| false)).unwrap(), None, "{at}");
            assert_eq!(fs::read(&file).unwrap(), was);
            leaves_no_part(&file);
        }
        // The disk has lost some of it.
        asked.set(0);
        let cut = || {
            let part = fs::File::options().write(true).open(&part).unwrap();
            part.set_len(1000).unwrap();
            true
        };
        assert!(go(&|| count(4, &cut)).is_err());
        assert_eq!(fs::read(&file).unwrap(), was);
        leaves_no_part(&file);
        // The call is transcribed anew.
        asked.set(0);
        let again = || {
            calls.change(&id, |c| c.state = State::Waiting).unwrap();
            true
        };
        assert_eq!(go(&|| count(4, &again)).unwrap(), None);
        assert_eq!(fs::read(&file).unwrap(), was);
        leaves_no_part(&file);
        // It is replaced by nothing when it cannot be.
        calls.change(&id, |c| c.state = State::Done).unwrap();
        asked.set(0);
        let blocks = || {
            fs::remove_file(&file).unwrap();
            fs::create_dir(&file).unwrap();
            true
        };
        assert!(go(&|| count(4, &blocks)).is_err());
        leaves_no_part(&file);
    }

    #[test]
    fn without_room_for_the_smaller_one_nothing_begins() {
        let (_dir, calls) = library();
        let id = with_sound(&calls, State::Done, 5);
        let file = mic(&calls, &id);
        let was = fs::read(&file).unwrap();
        let small = 60 + 80_000_u64.div_ceil(505) * 256;
        let room = |free| calls.shrink(&id, Track::Microphone, move |_| free, || true);
        // Nor where the system does not say how much there is.
        for free in [Some(small + 49_999_999), None] {
            let why = room(free).unwrap_err();
            assert_eq!(why.kind(), io::ErrorKind::StorageFull);
            assert_eq!(fs::read(&file).unwrap(), was);
            leaves_no_part(&file);
        }
        assert!(
            room(Some(small + 50_000_000))
                .unwrap()
                .is_some_and(|f| f > 0)
        );
    }

    /// Another program has the file: until this is dropped nobody else reads or writes it.
    struct Kept {
        #[cfg(windows)]
        _open: fs::File,
        #[cfg(unix)]
        file: PathBuf,
    }

    fn keep(file: &Path) -> Kept {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let mut alone = fs::File::options();
            Kept {
                _open: alone.read(true).share_mode(0).open(file).unwrap(),
            }
        }
        #[cfg(unix)]
        {
            allow(file, 0o000);
            Kept { file: file.into() }
        }
    }

    #[cfg(unix)]
    fn allow(file: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    impl Drop for Kept {
        fn drop(&mut self) {
            allow(&self.file, 0o644);
        }
    }

    /// A call that was being recorded when the program was killed: 2 s of me, 3 s of them.
    fn killed(calls: &Calls) -> String {
        let id = calls.create(Kind::Call, "t", None).unwrap().id;
        record(calls, &id, Track::Microphone, 2);
        record(calls, &id, Track::Computer, 3);
        id
    }

    #[test]
    fn a_killed_recording_another_program_reads_for_a_moment_is_waited_for() {
        for name in [CALL, SOUND[0], SOUND[1]] {
            let (_dir, calls) = library();
            let id = killed(&calls);
            let kept = keep(&calls.folder(&id).unwrap().join(name));
            let other = thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                drop(kept);
            });
            let back = calls.recover_in(Duration::from_secs(60));
            other.join().unwrap();
            assert_eq!(back, [id], "{name}");
            let call = calls.list().remove(0);
            assert!(
                call.state == State::Waiting && call.seconds == 3.0,
                "{name}"
            );
        }
    }

    #[test]
    fn a_killed_recording_that_cannot_be_read_is_found_at_the_next_start() {
        for name in [CALL, SOUND[0], SOUND[1]] {
            let (_dir, calls) = library();
            let (id, other) = (killed(&calls), killed(&calls));
            let kept = keep(&calls.folder(&id).unwrap().join(name));
            assert_eq!(calls.recover_in(Duration::ZERO), [other], "{name}");
            drop(kept);
            assert_eq!(calls.recover(), std::slice::from_ref(&id), "{name}");
            let call = calls.list().into_iter().find(|call| call.id == id).unwrap();
            assert!(call.title == "t" && call.seconds == 3.0, "{name}");
        }
    }

    #[test]
    fn a_file_half_read_is_gone_and_a_note_stays() {
        let (dir, calls) = library();
        let file = calls.create(Kind::File, "f", None).unwrap().id;
        let read = calls.create(Kind::File, "f", None).unwrap().id;
        let note = calls.create(Kind::Note, "n", None).unwrap().id;
        for id in [&file, &read, &note] {
            record(&calls, id, Track::Microphone, 1);
        }
        calls
            .change(&read, |c| c.state = State::Transcribing)
            .unwrap();
        let mut back = calls.recover();
        back.sort();
        let mut kept = vec![read, note];
        kept.sort();
        assert_eq!(back, kept);
        assert!(!dir.path().join("calls").join(&file).exists());
        assert_eq!(calls.list().len(), 2);
    }

    #[test]
    fn a_call_written_before_files_could_break_off_is_whole() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::File, "f", None).unwrap().id;
        let file = calls.folder(&id).unwrap().join(CALL);
        let text = fs::read_to_string(&file).unwrap();
        let earlier = text.replace(r#","broken":false"#, "");
        assert_ne!(earlier, text);
        fs::write(&file, earlier).unwrap();
        assert!(!calls.list()[0].broken);
        calls.change(&id, |c| c.broken = true).unwrap();
        assert!(calls.list()[0].broken);
    }

    #[test]
    fn a_removed_call_leaves_what_is_not_its_own() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "gamma", None).unwrap().id;
        let other = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &id, Track::Microphone, 1);
        calls.save_lines(&id, &[line("a")]).unwrap();
        let folder = calls.folder(&id).unwrap();
        for name in [
            "mic.wav.part",
            "call.json.broken",
            "call.json.broken-2",
            "text.json.new",
        ] {
            fs::write(folder.join(name), "half").unwrap();
        }
        for name in ["mine.txt", "mic.wav.txt", "call.json.broken-x"] {
            fs::write(folder.join(name), "theirs").unwrap();
        }
        calls.remove(&id).unwrap();
        assert_eq!(ids(&calls), std::slice::from_ref(&other));
        assert_eq!(held(&folder).len(), 3);
        calls.remove(&other).unwrap();
        assert!(!calls.folder.join(&other).exists());
    }

    type Write = fn(&Calls, &str) -> io::Result<()>;

    /// Every way to write into a call that is there.
    const WRITES: [(&str, Write); 6] = [
        ("lines", |calls, id| calls.save_lines(id, &[line("a")])),
        ("draft", |calls, id| calls.save_draft(id, &draft())),
        ("notes", |calls, id| calls.save_notes(id, "a")),
        ("change", |calls, id| calls.change(id, |_| ()).map(drop)),
        ("microphone", |calls, id| {
            TrackWriter::create(&calls.track(id, Track::Microphone)?).map(drop)
        }),
        ("computer", |calls, id| {
            TrackWriter::create(&calls.track(id, Track::Computer)?).map(drop)
        }),
    ];

    #[test]
    fn a_removed_call_does_not_come_back_by_a_late_write() {
        // With a file of somebody else's the folder stays.
        for theirs in [true, false] {
            for (name, write) in WRITES {
                let (_dir, calls) = library();
                let id = calls.create(Kind::Call, "", None).unwrap().id;
                let folder = calls.folder(&id).unwrap();
                if theirs {
                    fs::write(folder.join("mine.txt"), "theirs").unwrap();
                }
                calls.remove(&id).unwrap();
                let error = write(&calls, &id).expect_err(name);
                assert_eq!(error.kind(), io::ErrorKind::NotFound, "{name}");
                assert!(calls.list().is_empty(), "{name}");
                assert_eq!(folder.exists(), theirs, "{name}");
                if theirs {
                    assert_eq!(held(&folder).len(), 1, "{name}");
                    assert_eq!(fs::read(folder.join("mine.txt")).unwrap(), b"theirs");
                }
            }
        }
    }

    #[test]
    fn a_call_with_few_files_is_written_into() {
        for (name, write) in WRITES {
            // Just begun, before any track.
            let (_dir, calls) = library();
            let id = calls.create(Kind::Call, "", None).unwrap().id;
            let folder = calls.folder(&id).unwrap();
            assert_eq!(own_files(&folder).unwrap().len(), 1);
            write(&calls, &id).expect(name);

            // Its sound deleted by the person.
            let id = calls.create(Kind::Call, "", None).unwrap().id;
            record(&calls, &id, Track::Microphone, 1);
            calls.remove_sound(&id).unwrap();
            write(&calls, &id).expect(name);
        }
        // Only a track is left.
        for (name, write) in &WRITES[..4] {
            let (_dir, calls) = library();
            let id = calls.create(Kind::Call, "", None).unwrap().id;
            record(&calls, &id, Track::Microphone, 1);
            fs::remove_file(calls.folder(&id).unwrap().join(CALL)).unwrap();
            write(&calls, &id).expect(name);
        }
    }

    #[test]
    fn a_call_removed_while_it_is_recorded_leaves_no_track() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        let folder = calls.folder(&id).unwrap();
        fs::write(folder.join("mine.txt"), "theirs").unwrap();
        let second = Duration::from_secs(1);
        let file = calls.track(&id, Track::Microphone).unwrap();
        let mut track = TrackWriter::create(&file).unwrap();
        track.write(Duration::ZERO, &[0.5; 16_000]).unwrap();
        calls.remove(&id).unwrap();
        // Whether the recorder notices or not.
        let _ = track.write(second, &[0.5; 16_000]);
        let _ = track.finish();
        assert!(calls.track(&id, Track::Computer).is_err());
        assert!(calls.list().is_empty() && calls.recover().is_empty());
        assert_eq!(held(&folder).len(), 1);
    }

    #[test]
    fn the_sound_goes_and_the_text_stays() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Call, "", None).unwrap().id;
        record(&calls, &id, Track::Microphone, 1);
        record(&calls, &id, Track::Computer, 2);
        calls.save_lines(&id, &[line("a")]).unwrap();
        assert_eq!(calls.remove_sound(&id).unwrap(), 3 * 32_000 + 2 * 44);
        assert_eq!(calls.remove_sound(&id).unwrap(), 0);
        assert_eq!(calls.lines(&id).unwrap().len(), 1);
        assert_eq!(calls.list().len(), 1);
    }

    fn link(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .args([link, target])
                .output()
                .unwrap();
            assert!(made.status.success());
        }
    }

    #[test]
    fn nothing_is_done_through_a_link() {
        for whole in [true, false] {
            let (dir, calls) = library();
            let id = calls.create(Kind::Call, "a", None).unwrap().id;
            record(&calls, &id, Track::Microphone, 1);
            calls.save_draft(&id, &draft()).unwrap();
            let theirs = dir.path().join("theirs");
            let way = if whole {
                calls.folder.clone()
            } else {
                calls.folder.join(&id)
            };
            fs::rename(&way, &theirs).unwrap();
            link(&theirs, &way);
            let before = held(&theirs);
            assert!(calls.recover().is_empty());
            assert!(calls.folder(&id).is_err() && calls.track(&id, Track::Microphone).is_err());
            assert!(calls.change(&id, |c| c.state = State::Done).is_err());
            assert!(calls.save_lines(&id, &[]).is_err() && calls.save_notes(&id, "").is_err());
            assert!(calls.save_draft(&id, &draft()).is_err());
            assert!(calls.remove(&id).is_err() && calls.remove_sound(&id).is_err());
            assert_eq!(calls.create(Kind::Call, "", None).is_err(), whole);
            assert!(held(&theirs) == before, "{whole}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_track_that_is_a_link_is_not_given() {
        let (dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        let theirs = dir.path().join("theirs.wav");
        fs::write(&theirs, "RIFF").unwrap();
        std::os::unix::fs::symlink(&theirs, calls.folder(&id).unwrap().join("mic.wav")).unwrap();
        assert!(calls.track(&id, Track::Microphone).is_err());
        assert!(calls.recover().is_empty());
        calls.remove(&id).unwrap();
        assert_eq!(fs::read(&theirs).unwrap(), b"RIFF");
    }

    #[test]
    fn a_file_and_a_note_are_told_from_a_call() {
        let (_dir, calls) = library();
        for kind in [Kind::Call, Kind::File, Kind::Note] {
            let made = calls.create(kind, "a", None).unwrap();
            assert!(made.kind == kind);
            let changed = calls.change(&made.id, |c| c.title.push('b')).unwrap();
            assert!(changed.kind == kind);
            assert!(
                calls
                    .list()
                    .iter()
                    .any(|c| c.id == made.id && c.kind == kind)
            );
        }
    }

    #[test]
    fn without_a_kind_it_is_a_call() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Note, "", None).unwrap().id;
        for json in [r#"{"state":"done"}"#, r#"{"state":"done","kind":5}"#] {
            put(&calls, &id, json);
            let call = calls.list().remove(0);
            assert!(call.kind == Kind::Call && call.state == State::Done);
        }
    }

    #[test]
    fn a_kind_only_a_newer_tyts_knows_is_shown_and_left_alone() {
        let (dir, calls) = library();
        let id = calls.create(Kind::Call, "a", None).unwrap().id;
        put(
            &calls,
            &id,
            r#"{"title":"Newer","kind":"lecture","state":"recording"}"#,
        );
        record(&calls, &id, Track::Microphone, 1);
        let before = held(dir.path());
        let call = calls.list().remove(0);
        assert!(call.title == "Newer" && call.state == State::Failed);
        assert!(calls.recover().is_empty());
        assert!(calls.change(&id, |c| c.title.clear()).is_err());
        assert!(calls.remove(&id).is_err() && calls.remove_sound(&id).is_err());
        assert!(held(dir.path()) == before);
    }

    #[test]
    fn a_killed_note_waits_to_be_transcribed() {
        let (_dir, calls) = library();
        let id = calls.create(Kind::Note, "", None).unwrap().id;
        record(&calls, &id, Track::Microphone, 1);
        assert_eq!(calls.recover(), std::slice::from_ref(&id));
        assert!(calls.list()[0].kind == Kind::Note && calls.list()[0].state == State::Waiting);
    }
}
