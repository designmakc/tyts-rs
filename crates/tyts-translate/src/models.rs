//! The translation models on the disk: which there are, how big, and how they come and go.
//!
//! They lie as in old Tyts, `<folder>/<language>/<12 digits of the SHA-256>-<name>`: the hash in the name keeps a
//! file of an older model from being taken for the new one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::Deserialize;
use tyts_core::{DownloadError, Pinned, copy_pinned, fetch};

use crate::{LANGUAGES, ModelFiles};

/// The models of Firefox at Mozilla, as old Tyts pinned them.
const LIST: &str = include_str!("../../../assets/mt-manifest.json");

#[derive(Deserialize)]
struct List {
    #[serde(borrow)]
    base: &'static str,
    /// By language, then by direction: "uk" → "en-uk" and "uk-en".
    #[serde(borrow)]
    languages: BTreeMap<&'static str, BTreeMap<&'static str, Vec<Remote>>>,
}

#[derive(Deserialize)]
struct Remote {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'static str,
    /// After the list's `base`.
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

impl Remote {
    fn path(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}-{}", &self.sha256[..12], self.name))
    }

    fn is_in(&self, folder: &Path) -> bool {
        fs::metadata(self.path(folder)).is_ok_and(|m| m.is_file() && m.len() == self.size)
    }

    fn pinned(&self, base: &str) -> Pinned {
        Pinned {
            url: format!("{base}{}", self.url),
            size: self.size,
            sha256: self.sha256.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// Mozilla has no translator between English and this language.
    Unsupported,
    Absent,
    Ready,
}

/// The models of Tyts's own folder. A language is named by its code, and stands for both directions between it
/// and English.
pub struct Models {
    folder: PathBuf,
    list: List,
}

impl Models {
    pub fn new(folder: PathBuf) -> Models {
        Models::of(folder, LIST)
    }

    fn of(folder: PathBuf, list: &'static str) -> Models {
        let list = serde_json::from_str(list).expect("the list built into Tyts");
        // Without a slash at the end, which would hide that the folder is a link.
        let folder = folder.components().collect();
        Models { folder, list }
    }

    /// The languages there is a translator for, in the order of `LANGUAGES`.
    pub fn languages(&self) -> Vec<&'static str> {
        let codes = LANGUAGES.iter().map(|language| language.code);
        codes
            .filter(|code| self.list.languages.contains_key(code))
            .collect()
    }

    /// The bytes of a language's models, here or not.
    pub fn size(&self, native: &str) -> Option<u64> {
        Some(self.remotes(native)?.iter().map(|file| file.size).sum())
    }

    /// By the sizes of the files: their hashes were checked as they came.
    pub fn state(&self, native: &str) -> ModelState {
        match self.remotes(native) {
            None => ModelState::Unsupported,
            Some(files) if files.iter().all(|f| f.is_in(&self.folder.join(native))) => {
                ModelState::Ready
            }
            Some(_) => ModelState::Absent,
        }
    }

    /// The files of one direction; None when they are not all here, or neither language is English.
    pub fn files(&self, from: &str, to: &str) -> Option<ModelFiles> {
        let native = if from == "en" { to } else { from };
        let pair = format!("{from}-{to}");
        let files = self.list.languages.get(native)?.get(pair.as_str())?;
        let folder = self.folder.join(native);
        if !files.iter().all(|file| file.is_in(&folder)) {
            return None;
        }
        ModelFiles::among(files, &folder)
    }

    /// Downloads what is missing of a language's models. `progress` hears how many bytes of how many are here,
    /// those that were before included, and answers whether to go on. One download of a language at a time.
    pub fn fetch(
        &self,
        native: &str,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<(), DownloadError> {
        // Nobody has such a model.
        let files = self.remotes(native).ok_or(DownloadError::Refused(404))?;
        let folder = self.own_folder(native)?;
        remove_others(&folder, &files);
        let total = files.iter().map(|file| file.size).sum();
        let (here, missing): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.is_in(&folder));
        let mut done = here.iter().map(|file| file.size).sum::<u64>();
        for file in missing {
            fetch(&file.pinned(self.list.base), &file.path(&folder), |got| {
                progress(done + got, total)
            })?;
            done += file.size;
        }
        Ok(())
    }

    /// Copies a language's models from `old`, old Tyts's folder of them, which is only read. False when a file is
    /// missing there or is not what it should be: then nothing is copied.
    pub fn take_over(&self, native: &str, old: &Path) -> io::Result<bool> {
        let Some(mut files) = self.remotes(native) else {
            return Ok(false);
        };
        let (folder, old) = (self.own_folder(native)?, old.join(native));
        files.retain(|file| !file.is_in(&folder));
        if !files.iter().all(|file| file.is_in(&old)) {
            return Ok(false);
        }
        for (i, file) in files.iter().enumerate() {
            let copied = copy_pinned(&file.pinned(""), &file.path(&old), &file.path(&folder));
            if !matches!(copied, Ok(true)) {
                for file in &files[..i] {
                    let _ = fs::remove_file(file.path(&folder));
                }
                return copied;
            }
        }
        Ok(true)
    }

    /// Deletes a language's models; how many bytes that freed. What is no model stays, and so does its folder.
    pub fn remove(&self, native: &str) -> io::Result<u64> {
        if self.remotes(native).is_none() {
            return Ok(0);
        }
        let folder = self.own_folder(native)?;
        let mut freed = 0;
        for (path, size) in model_files(&folder)? {
            fs::remove_file(path)?;
            freed += size;
        }
        match fs::remove_dir(&folder) {
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) =>
            {
                Err(e)
            }
            _ => Ok(freed),
        }
    }

    /// A language's folder, for writing and deleting; it may not exist yet. An error when it or the folder of all
    /// models is a link: what is behind it, such as old Tyts's models, is not Tyts's own.
    fn own_folder(&self, native: &str) -> io::Result<PathBuf> {
        let folder = self.folder.join(native);
        for dir in [&self.folder, &folder] {
            match fs::symlink_metadata(dir) {
                Ok(there) if !there.is_dir() => return Err(io::ErrorKind::NotADirectory.into()),
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(folder)
    }

    /// The files of both directions; what they share, once.
    fn remotes(&self, native: &str) -> Option<Vec<&Remote>> {
        let mut files: Vec<&Remote> = Vec::new();
        for file in self.list.languages.get(native)?.values().flatten() {
            if !files
                .iter()
                .any(|f| f.sha256 == file.sha256 && f.name == file.name)
            {
                files.push(file);
            }
        }
        Some(files)
    }
}

impl ModelFiles {
    fn among(files: &[Remote], folder: &Path) -> Option<ModelFiles> {
        let path = |kind| Some(files.iter().find(|f| f.kind == kind)?.path(folder));
        Some(ModelFiles {
            model: path("model")?,
            lex: path("lex")?,
            vocabs: match path("vocab") {
                Some(both) => vec![both],
                None => vec![path("srcvocab")?, path("trgvocab")?],
            },
        })
    }
}

/// Deletes what is left in a language's folder of older models and broken-off downloads.
fn remove_others(folder: &Path, files: &[&Remote]) {
    let keep: Vec<PathBuf> = files.iter().map(|file| file.path(folder)).collect();
    // A folder that cannot be listed, or a file in use: what is left does no harm.
    for (path, _) in model_files(folder).unwrap_or_default() {
        if !keep.contains(&path) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The files in `folder` that Tyts put there, older and unfinished ones too, with their sizes.
fn model_files(folder: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        // Of the entry itself: a link is no file here.
        let there = entry.metadata()?;
        if there.is_file() && entry.file_name().to_str().is_some_and(is_model_name) {
            files.push((entry.path(), there.len()));
        }
    }
    Ok(files)
}

/// Whether a file is named as `Remote::path` names the models of Mozilla, or is the `.part` of one.
fn is_model_name(name: &str) -> bool {
    let name = name.strip_suffix(".part").unwrap_or(name);
    name.split_once('-').is_some_and(|(hash, name)| {
        hash.len() == 12
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && (name.ends_with(".bin") || name.ends_with(".spm"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn hash(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Serves `files` by path until the test ends; what was asked for is written down.
    fn serve(files: BTreeMap<String, Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = first.split(' ').nth(1).unwrap()[1..].to_owned();
                let (status, body) = match files.get(&path) {
                    Some(body) => ("200 OK", body.as_slice()),
                    None => ("404 No", &[][..]),
                };
                log.lock().unwrap().push(path);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&[head.as_bytes(), body].concat());
            }
        });
        (base, asked)
    }

    struct Bench {
        dir: TempDir,
        models: Models,
        asked: Arc<Mutex<Vec<String>>>,
    }

    /// Two invented languages: Ukrainian with one word list for both directions, Japanese with two for each.
    fn bench(missing: &[&str]) -> Bench {
        let mut served = BTreeMap::new();
        let mut file = |kind: &str, name: &str, text: &str| {
            let url = format!("at/{name}");
            if !missing.contains(&name) {
                served.insert(url.clone(), text.as_bytes().to_vec());
            }
            serde_json::json!({ "type": kind, "name": name, "url": url,
                "size": text.len(), "sha256": hash(text.as_bytes()) })
        };
        let languages = serde_json::json!({
            "uk": {
                "en-uk": [file("model", "m.enuk.bin", "one"), file("lex", "l.enuk.bin", "three"), file("vocab", "v.uk.spm", "words")],
                "uk-en": [file("model", "m.uken.bin", "seven77"), file("lex", "l.uken.bin", "eleven"), file("vocab", "v.uk.spm", "words")],
            },
            "ja": {
                "en-ja": [file("srcvocab", "s.enja.spm", "s1"), file("model", "m.enja.bin", "m1"), file("trgvocab", "t.enja.spm", "t1"), file("lex", "l.enja.bin", "l1")],
                "ja-en": [file("trgvocab", "t.jaen.spm", "t2"), file("model", "m.jaen.bin", "m2"), file("srcvocab", "s.jaen.spm", "s2"), file("lex", "l.jaen.bin", "l2")],
            },
        });
        let (base, asked) = serve(served);
        let list = serde_json::json!({ "base": base, "languages": languages }).to_string();
        let dir = tempfile::tempdir().unwrap();
        let models = Models::of(dir.path().join("models"), Box::leak(list.into_boxed_str()));
        Bench { dir, models, asked }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|files| {
                files
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    const UK: u64 = 3 + 5 + 5 + 7 + 6;

    #[test]
    fn a_language_is_absent_then_downloaded_then_ready() {
        let b = bench(&[]);
        assert_eq!(b.models.languages(), ["uk", "ja"]);
        assert_eq!(b.models.size("uk"), Some(UK));
        assert_eq!(b.models.state("uk"), ModelState::Absent);
        assert!(b.models.files("uk", "en").is_none());

        let mut counts = Vec::new();
        b.models
            .fetch("uk", |got, total| {
                counts.push((got, total));
                true
            })
            .unwrap();
        assert_eq!(counts.last(), Some(&(UK, UK)));
        assert!(counts.is_sorted());
        assert_eq!(b.models.state("uk"), ModelState::Ready);
        assert_eq!(b.models.state("ja"), ModelState::Absent);
        // The word list both directions share came once.
        assert_eq!(b.asked.lock().unwrap().len(), 5);

        let there = b.models.files("en", "uk").unwrap();
        let folder = b.dir.path().join("models").join("uk");
        assert_eq!(
            there.model,
            folder.join(format!("{}-m.enuk.bin", &hash(b"one")[..12]))
        );
        assert_eq!(fs::read(&there.lex).unwrap(), b"three");
        assert_eq!(there.vocabs.len(), 1);
        assert_eq!(fs::read(&there.vocabs[0]).unwrap(), b"words");
        let back = b.models.files("uk", "en").unwrap();
        assert_eq!(fs::read(&back.model).unwrap(), b"seven77");
        assert!(b.models.files("uk", "ja").is_none());
        assert!(b.models.files("en", "en").is_none());

        // Nothing more to download.
        b.models.fetch("uk", |_, _| panic!("no bytes")).unwrap();
        assert_eq!(b.asked.lock().unwrap().len(), 5);
    }

    #[test]
    fn two_word_lists_go_source_first() {
        let b = bench(&[]);
        b.models.fetch("ja", |_, _| true).unwrap();
        let read = |from, to| {
            let files = b.models.files(from, to).unwrap();
            let vocabs = files.vocabs.iter().map(|v| fs::read_to_string(v).unwrap());
            vocabs.collect::<Vec<_>>()
        };
        assert_eq!(read("en", "ja"), ["s1", "t1"]);
        assert_eq!(read("ja", "en"), ["s2", "t2"]);
    }

    #[test]
    fn a_download_goes_on_with_what_is_missing() {
        let b = bench(&["l.uken.bin"]);
        assert_eq!(
            b.models.fetch("uk", |_, _| true),
            Err(DownloadError::Refused(404))
        );
        assert_eq!(b.models.state("uk"), ModelState::Absent);
        let folder = b.dir.path().join("models").join("uk");
        let whole = names(&folder);
        assert_eq!(whole.len(), 4);
        let before = b.asked.lock().unwrap().len();
        // What is there counts as downloaded, and is not asked for again.
        assert!(b.models.fetch("uk", |_, _| true).is_err());
        assert_eq!(b.asked.lock().unwrap().len(), before + 1);
        assert_eq!(names(&folder), whole);
    }

    #[test]
    fn a_cancelled_download_stops_at_once() {
        let b = bench(&[]);
        assert_eq!(
            b.models.fetch("uk", |_, _| false),
            Err(DownloadError::Cancelled)
        );
        assert_eq!(b.asked.lock().unwrap().len(), 1);
        assert!(names(&b.dir.path().join("models").join("uk")).is_empty());
    }

    #[test]
    fn a_file_of_another_size_is_no_file_and_older_models_go() {
        let b = bench(&[]);
        b.models.fetch("uk", |_, _| true).unwrap();
        let files = b.models.files("en", "uk").unwrap();
        fs::write(&files.model, "longer than it was").unwrap();
        assert_eq!(b.models.state("uk"), ModelState::Absent);
        assert!(b.models.files("en", "uk").is_none());
        // The other direction is whole.
        assert!(b.models.files("uk", "en").is_some());
        fs::write(files.model.with_file_name("0123456789ab-old.bin"), "old").unwrap();
        b.models.fetch("uk", |_, _| true).unwrap();
        assert_eq!(b.models.state("uk"), ModelState::Ready);
        assert_eq!(names(files.model.parent().unwrap()).len(), 5);
    }

    #[test]
    fn a_removed_language_frees_its_bytes_and_leaves_the_others() {
        let b = bench(&[]);
        assert_eq!(b.models.remove("uk").unwrap(), 0);
        b.models.fetch("uk", |_, _| true).unwrap();
        b.models.fetch("ja", |_, _| true).unwrap();
        assert_eq!(b.models.remove("uk").unwrap(), UK);
        assert_eq!(b.models.state("uk"), ModelState::Absent);
        assert_eq!(b.models.state("ja"), ModelState::Ready);
        assert_eq!(names(&b.dir.path().join("models")), ["ja"]);
    }

    #[test]
    fn a_language_without_a_translator_is_not_offered() {
        let b = bench(&[]);
        fs::write(b.dir.path().join("mine"), "a").unwrap();
        for code in ["en", "xx", "", "..", "uk/../ja"] {
            assert_eq!(b.models.state(code), ModelState::Unsupported);
            assert_eq!(b.models.size(code), None);
            assert!(b.models.files(code, "en").is_none());
            assert!(b.models.fetch(code, |_, _| true).is_err());
            assert_eq!(b.models.remove(code).unwrap(), 0);
            assert!(!b.models.take_over(code, b.dir.path()).unwrap());
        }
        assert_eq!(names(b.dir.path()), ["mine"]);
        assert!(b.asked.lock().unwrap().is_empty());
    }

    /// Another Tyts's folder with the whole of Ukrainian.
    fn old(b: &Bench) -> PathBuf {
        b.models.fetch("uk", |_, _| true).unwrap();
        let old = b.dir.path().join("old");
        fs::rename(b.dir.path().join("models"), &old).unwrap();
        b.asked.lock().unwrap().clear();
        old
    }

    #[test]
    fn models_of_old_tyts_are_copied_instead_of_downloaded() {
        let b = bench(&[]);
        let old = old(&b);
        let before = names(&old.join("uk"));
        assert!(b.models.take_over("uk", &old).unwrap());
        assert_eq!(b.models.state("uk"), ModelState::Ready);
        assert_eq!(names(&b.dir.path().join("models").join("uk")), before);
        assert_eq!(names(&old.join("uk")), before);
        assert!(b.models.take_over("uk", &old).unwrap());
        assert!(!b.models.take_over("ja", &old).unwrap());
        assert!(b.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_damaged_or_missing_file_of_old_tyts_leaves_nothing_copied() {
        for last in 0..5 {
            let b = bench(&[]);
            let old = old(&b);
            let file = old.join("uk").join(&names(&old.join("uk"))[last]);
            let size = fs::metadata(&file).unwrap().len();
            // The same size, other bytes: only the hash tells.
            fs::write(&file, vec![b'?'; usize::try_from(size).unwrap()]).unwrap();
            assert!(!b.models.take_over("uk", &old).unwrap());
            assert!(names(&b.dir.path().join("models").join("uk")).is_empty());
            fs::remove_file(&file).unwrap();
            assert!(!b.models.take_over("uk", &old).unwrap());
            assert!(names(&b.dir.path().join("models").join("uk")).is_empty());
        }
    }

    /// A folder that leads to another one: on Windows the kind that needs no rights.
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

    /// Every file under `dir` with what it holds.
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
    fn nothing_is_written_or_deleted_through_a_link() {
        for whole_root in [true, false] {
            for complete in [true, false] {
                let b = bench(&[]);
                let old = old(&b);
                let theirs = b.dir.path().join("theirs");
                fs::create_dir_all(theirs.join("uk")).unwrap();
                for name in names(&old.join("uk")).iter().skip(usize::from(!complete)) {
                    fs::copy(old.join("uk").join(name), theirs.join("uk").join(name)).unwrap();
                }
                // Both would go if the folder were Tyts's own.
                fs::write(theirs.join("uk/0123456789ab-other.bin"), "theirs").unwrap();
                fs::write(theirs.join("uk/0123456789ab-other.bin.part"), "theirs").unwrap();
                fs::write(theirs.join("uk/marker"), "theirs").unwrap();
                let before = held(&theirs);

                let root = b.dir.path().join("models");
                if whole_root {
                    link(&theirs, &root);
                } else {
                    fs::create_dir(&root).unwrap();
                    link(&theirs.join("uk"), &root.join("uk"));
                }
                let case = format!("root {whole_root}, complete {complete}");
                let removed = b.models.remove("uk").map_err(|e| e.kind());
                assert_eq!(removed, Err(io::ErrorKind::NotADirectory), "{case}");
                assert_eq!(held(&theirs), before, "remove, {case}");
                let fetched = b.models.fetch("uk", |_, _| true);
                let refused = DownloadError::Disk(io::ErrorKind::NotADirectory);
                assert_eq!(fetched, Err(refused), "{case}");
                assert_eq!(held(&theirs), before, "fetch, {case}");
                let taken = b.models.take_over("uk", &old).map_err(|e| e.kind());
                assert_eq!(taken, Err(io::ErrorKind::NotADirectory), "{case}");
                assert_eq!(held(&theirs), before, "take_over, {case}");
                assert!(b.asked.lock().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn a_slash_at_the_end_does_not_hide_a_link() {
        let mut b = bench(&[]);
        let theirs = old(&b);
        let before = held(&theirs);
        link(&theirs, &b.dir.path().join("models"));
        b.models = Models::new(b.dir.path().join("models").join(""));
        assert!(b.models.remove("uk").is_err());
        assert_eq!(held(&theirs), before);
    }

    #[test]
    fn a_data_folder_moved_behind_a_link_works() {
        let mut b = bench(&[]);
        let old = old(&b);
        fs::create_dir(b.dir.path().join("moved")).unwrap();
        link(&b.dir.path().join("moved"), &b.dir.path().join("data"));
        b.models.folder = b.dir.path().join("data").join("models");
        assert!(b.models.take_over("uk", &old).unwrap());
        assert_eq!(b.models.remove("uk").unwrap(), UK);
        b.models.fetch("uk", |_, _| true).unwrap();
        assert_eq!(names(&b.dir.path().join("moved/models/uk")).len(), 5);
    }

    #[test]
    fn what_is_not_a_model_stays() {
        let b = bench(&[]);
        b.models.fetch("uk", |_, _| true).unwrap();
        let folder = b.dir.path().join("models").join("uk");
        let others = [
            ".DS_Store",
            "0123456789a-short.bin",
            "0123456789ab-",
            "0123456789abc-long.bin",
            "0123456789xy-name.bin",
            "note.part",
            "202612301230-notes.txt",
            "202612301230-notes.txt.part",
        ];
        for name in others {
            fs::write(folder.join(name), "theirs").unwrap();
        }
        fs::create_dir(folder.join("0123456789ab-folder")).unwrap();
        fs::write(folder.join("0123456789ab-half.bin.part"), "half").unwrap();
        b.models.fetch("uk", |_, _| true).unwrap();
        assert_eq!(names(&folder).len(), 5 + others.len() + 1);
        assert_eq!(b.models.remove("uk").unwrap(), UK);
        let mut left: Vec<_> = others.into_iter().chain(["0123456789ab-folder"]).collect();
        left.sort();
        assert_eq!(names(&folder), left);
    }

    #[test]
    fn the_list_of_mozilla_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path().into());
        assert_eq!(models.languages().len(), 31);
        assert_eq!(models.languages().len(), models.list.languages.len());
        assert!(models.list.base.starts_with("https://"));
        for (code, pairs) in &models.list.languages {
            assert_eq!(pairs.len(), 2, "{code}");
            for pair in [format!("en-{code}"), format!("{code}-en")] {
                let files = &pairs[pair.as_str()];
                for file in files {
                    assert!(!file.name.contains(['/', '\\']) && !file.url.contains(".."));
                    // Another ending at Mozilla would never be deleted.
                    let path = file.path(dir.path());
                    let name = path.file_name().unwrap().to_str().unwrap();
                    assert!(
                        is_model_name(name) && is_model_name(&format!("{name}.part")),
                        "{name}"
                    );
                    assert!(file.sha256.len() == 64 && file.size > 0);
                    assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
                }
                let folder = dir.path().join(code);
                assert!(ModelFiles::among(files, &folder).is_some(), "{pair}");
            }
            assert!(models.size(code).unwrap() < 150_000_000);
        }
    }
}
