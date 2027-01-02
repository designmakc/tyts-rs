//! A list of what the person did lately, kept in a file of its own: 200 at most, none older than 30 days.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{fs, io, mem};

use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::files::{beside, plain, write_whole};

const MOST: usize = 200;
const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);
/// Clocks are put right by a little all the time; an entry further ahead was made while the clock was wrong.
const AHEAD: SignedDuration = SignedDuration::from_mins(1);
const NANO: SignedDuration = SignedDuration::from_nanos(1);
/// An entry whose moment is taken moves by a nanosecond for each one there: never as far as this.
const MOVED: SignedDuration = SignedDuration::from_micros(1);

pub(crate) trait Entry: Serialize + DeserializeOwned {
    /// No two entries of a list have the same: it is also the entry's name.
    fn at(&self) -> Timestamp;
    fn set_at(&mut self, at: Timestamp);
    /// Whether the two say the same, whatever their times.
    fn same(&self, other: &Self) -> bool;
    /// What says the same is kept once, the newest. Otherwise only the entry itself is not brought twice.
    const ONCE: bool;
}

/// A change that could not be written is an error, and holds all the same: the list has it, and the next change that
/// can be written brings it to the disk. The errors say nothing of the entries or of where they are kept.
#[derive(Clone)]
pub(crate) struct Recent<T> {
    file: PathBuf,
    /// The newest first.
    entries: Vec<T>,
    /// The file is there but could not be read: it is not written over until it can be.
    unread: bool,
    /// The names of those of a backup that came while the file was unread: its own go before them.
    brought: Vec<Timestamp>,
    /// What is here did not get to the disk when it was last to.
    unsaved: bool,
}

impl<T: Entry> Recent<T> {
    /// A file that is no list is set aside as `.broken`, in place of an earlier one, for as long as an entry is kept.
    pub fn load(file: &Path, now: Timestamp) -> Recent<T> {
        forget_old_copy(&beside(file, ".broken"), now);
        let mut recent = Recent {
            file: file.into(),
            entries: Vec::new(),
            unread: true,
            brought: Vec::new(),
            unsaved: false,
        };
        if let Ok(changed) = recent.read(now) {
            let all = recent.entries.len();
            recent.prune(now);
            if changed || recent.entries.len() < all {
                // Failed, it is done again at the next change, and nothing is lost.
                let _ = recent.save(now);
                recent.unsaved = false;
            }
        }
        recent
    }

    pub fn list(&self) -> &[T] {
        &self.entries
    }

    pub fn find(&mut self, at: Timestamp) -> Option<&mut T> {
        self.entries.iter_mut().find(|e| e.at() == at)
    }

    /// The entry goes on top, in place of the same one here, and gets a time of its own.
    pub fn add(&mut self, mut entry: T, now: Timestamp) -> io::Result<()> {
        // Before the new entry, so that the old ones come after it; failed, `save` tries again and says so.
        let _ = self.read(now);
        self.prune(now);
        entry.set_at(match self.entries.first() {
            Some(newest) if newest.at() >= now => newest.at() + NANO,
            _ => now,
        });
        self.entries.retain(|e| !(T::ONCE && e.same(&entry)));
        self.entries.insert(0, entry);
        self.entries.truncate(MOST);
        self.save(now)
    }

    pub fn remove(&mut self, at: Timestamp) -> io::Result<()> {
        let all = self.entries.len();
        self.entries.retain(|e| e.at() != at);
        if self.entries.len() == all {
            return Ok(());
        }
        self.save(Timestamp::now())
    }

    /// Forgets every entry, those in a broken or half-written file too.
    pub fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        self.unread = false;
        let files = [
            self.file.clone(),
            beside(&self.file, ".broken"),
            beside(&self.file, ".new"),
        ];
        // Each is tried, whatever happened to the one before.
        let gone = files.map(|f| match fs::remove_file(f) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        });
        let gone: io::Result<()> = gone.into_iter().collect();
        self.unsaved = gone.is_err();
        gone
    }

    /// The entries of a backup that are not here, the newest first, as far as there is room; how many were added.
    /// None here goes for them. A wrong item costs only itself.
    pub fn merge(&mut self, items: Vec<Value>, now: Timestamp) -> io::Result<usize> {
        let _ = self.read(now);
        self.prune(now);
        let before: HashSet<Timestamp> = self.entries.iter().map(T::at).collect();
        self.bring(good(items), now);
        let names = self.entries.iter().map(T::at);
        let new: Vec<Timestamp> = names.filter(|at| !before.contains(at)).collect();
        let added = new.len();
        if self.unread {
            self.brought.extend(new);
        }
        if added > 0 {
            self.save(now)?;
        }
        Ok(added)
    }

    fn bring(&mut self, found: Vec<T>, now: Timestamp) {
        let new = self.not_here(found, now);
        self.put(new, now);
        self.prune(now);
    }

    /// An error: the file is there and cannot be read, so nothing may be written.
    pub fn ready(&mut self, now: Timestamp) -> io::Result<()> {
        self.read(now).map(drop)
    }

    pub fn save(&mut self, now: Timestamp) -> io::Result<()> {
        self.unsaved = true;
        self.read(now)?;
        write_whole(&self.file, &serde_json::to_vec_pretty(&self.entries)?)?;
        self.unsaved = false;
        Ok(())
    }

    pub fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    /// Puts the file's entries among those here, unless that is done. True when what came of them is not what the
    /// file says.
    fn read(&mut self, now: Timestamp) -> io::Result<bool> {
        if !self.unread {
            return Ok(false);
        }
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut changed = false;
        if let Some(bytes) = bytes {
            match serde_json::from_slice::<Vec<Value>>(plain(&bytes)) {
                Ok(items) => {
                    let mut found: Vec<T> = good(items);
                    let said: Vec<Timestamp> = found.iter().map(T::at).collect();
                    let brought = mem::take(&mut self.brought);
                    let (brought, own) = mem::take(&mut self.entries)
                        .into_iter()
                        .partition(|e| brought.contains(&e.at()));
                    self.entries = own;
                    // Read late: what was added since is newer.
                    found.retain(|e| !(T::ONCE && self.entries.iter().any(|here| here.same(e))));
                    self.put(found, now);
                    if !brought.is_empty() {
                        self.prune(now);
                        self.bring(brought, now);
                    }
                    changed = !self.entries.iter().map(T::at).eq(said);
                }
                Err(_) => {
                    let copy = beside(&self.file, ".broken");
                    fs::rename(&self.file, &copy)?;
                    forget_old_copy(&copy, now);
                }
            }
        }
        self.unread = false;
        self.brought.clear();
        Ok(changed)
    }

    /// Those of a backup that this list does not have. Asked before any of them moves in time: the time tells an
    /// entry from another that says the same.
    fn not_here(&self, mut found: Vec<T>, now: Timestamp) -> Vec<T> {
        found.sort_by_key(|e| Reverse(e.at()));
        let room = MOST.saturating_sub(self.entries.len());
        let mut new: Vec<T> = Vec::new();
        for e in found {
            if new.len() == room {
                break;
            }
            // A time ahead of the clock says nothing: the entry got another when it was brought before.
            let any_time = T::ONCE || is_ahead(&e, now);
            let here = self.entries.iter().any(|here| {
                here.same(&e) && (any_time || here.at().duration_since(e.at()).abs() < MOVED)
            });
            if !here && !(T::ONCE && new.iter().any(|other| other.same(&e))) {
                new.push(e);
            }
        }
        new
    }

    /// Puts the entries found among those here, every one of them. A name given out stays: the window may be showing it. One found whose
    /// moment is taken moves back to the nearest free one.
    fn put(&mut self, mut found: Vec<T>, now: Timestamp) {
        // Whatever order they had.
        found.sort_by_key(|e| Reverse(e.at()));
        for e in &mut found {
            if is_ahead(e, now) {
                e.set_at(now);
            }
        }
        found.sort_by_key(|e| Reverse(e.at()));
        let mut taken: HashSet<Timestamp> = self.entries.iter().map(T::at).collect();
        let most = self.entries.len() + MOST;
        for mut e in found {
            // The rest are older than all that can stay.
            if self.entries.len() == most {
                break;
            }
            while taken.contains(&e.at()) {
                match e.at().checked_sub(NANO) {
                    Ok(before) => e.set_at(before),
                    // The beginning of time: the entry is past its 30 days anyway.
                    Err(_) => break,
                }
            }
            if taken.insert(e.at()) {
                self.entries.push(e);
            }
        }
        self.entries.sort_by_key(|e| Reverse(e.at()));
    }

    /// Lets go what is past the 30 days or the 200. What is ahead of the clock counts from now, or it would stay for
    /// good and push the new ones out.
    fn prune(&mut self, now: Timestamp) {
        let ahead = self.entries.iter().take_while(|e| is_ahead(*e, now));
        let ahead = ahead.count();
        if ahead > 0 {
            let ahead = self.entries.drain(..ahead).collect();
            self.put(ahead, now);
        }
        self.entries.retain(|e| now.duration_since(e.at()) <= KEPT);
        self.entries.truncate(MOST);
    }
}

fn is_ahead<T: Entry>(entry: &T, now: Timestamp) -> bool {
    entry.at().duration_since(now) > AHEAD
}

fn good<T: Entry>(items: Vec<Value>) -> Vec<T> {
    items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect()
}

/// A broken list has entries in it, so it is kept no longer than they are.
fn forget_old_copy(copy: &Path, now: Timestamp) {
    let written = fs::metadata(copy).and_then(|m| m.modified()).ok();
    let written = written.and_then(|t| Timestamp::try_from(t).ok());
    if written.is_some_and(|t| now.duration_since(t) > KEPT) {
        // Failed, it is tried again at the next start.
        let _ = fs::remove_file(copy);
    }
}
