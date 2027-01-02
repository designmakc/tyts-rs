//! Files that are whole or not there at all.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Why nothing was loaded although there is a file.
#[derive(Debug)]
pub enum LoadProblem {
    /// Not what it should be at all. The file is set aside as `kept`; saving is safe.
    Broken { kept: PathBuf },
    /// The file could not be read or set aside, and may be good: saving now would lose it.
    Unreadable(io::Error),
}

/// What becomes of the copy of a file that was broken before, when the file is broken again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Earlier {
    /// Only the last copy matters.
    Replaced,
    /// Every copy may hold what is nowhere else: the new one gets a name of its own.
    Kept,
}

/// The fields of a file of Tyts's own; none when there is no file yet. A broken file is set aside.
pub fn load_fields(file: &Path, earlier: Earlier) -> (Map<String, Value>, Option<LoadProblem>) {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (Map::new(), None),
        Err(e) => return (Map::new(), Some(LoadProblem::Unreadable(e))),
    };
    if let Ok(fields) = serde_json::from_slice(plain(&bytes)) {
        return (fields, None);
    }
    let kept = match earlier {
        Earlier::Replaced => {
            let kept = beside(file, ".broken");
            fs::rename(file, &kept).map(|()| kept)
        }
        Earlier::Kept => set_aside(file),
    };
    let problem = match kept {
        Ok(kept) => LoadProblem::Broken { kept },
        Err(e) => LoadProblem::Unreadable(e),
    };
    (Map::new(), Some(problem))
}

/// Renames `file` to the first free name of `.broken`, `.broken-2` and so on.
fn set_aside(file: &Path) -> io::Result<PathBuf> {
    let mut kept = beside(file, ".broken");
    let mut number = 1;
    // An empty file takes the name first, so that nobody else's file is ever renamed over.
    while let Err(e) = File::create_new(&kept) {
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
        number += 1;
        kept = beside(file, &format!(".broken-{number}"));
    }
    if let Err(e) = fs::rename(file, &kept) {
        let _ = fs::remove_file(&kept);
        return Err(e);
    }
    Ok(kept)
}

/// The fields of a file of old Tyts's, which is only read; None when it is not there or broken.
pub fn read_fields(file: &Path) -> Option<Map<String, Value>> {
    serde_json::from_slice(plain(&fs::read(file).ok()?)).ok()
}

/// `settings.json` → `settings.json.new`, in the same folder.
pub(crate) fn beside(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Notepad may put a byte order mark at the start.
pub(crate) fn plain(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

/// Written beside `file` and put in its place: a failure on the way leaves what was there.
pub fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = beside(file, ".new");
    // Made anew: a link standing there would lead the write to another file.
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    put(File::create_new(&new)?, &new, file, bytes)
}

fn put(mut out: File, new: &Path, file: &Path, bytes: &[u8]) -> io::Result<()> {
    let written = out.write_all(bytes).and_then(|()| out.sync_all());
    drop(out);
    let done = written.and_then(|()| fs::rename(new, file));
    if done.is_err() {
        // It may hold the person's phrases.
        let _ = fs::remove_file(new);
    }
    done
}

/// How many names are tried for the file written first.
const NAMES: u32 = 1000;

/// As `write_whole`, for a file the person picked: the folder is theirs, so none is made, and nothing that is in it
/// is touched but the file itself.
pub fn write_picked(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    for number in 1..=NAMES {
        let new = dir.join(format!(".tyts-{number}.new"));
        match File::create_new(&new) {
            Ok(out) => return put(out, &new, file, bytes),
            // Windows says otherwise of a folder with that name.
            Err(_) if fs::symlink_metadata(&new).is_ok() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir).unwrap();
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_name_taken_for_a_file_that_did_not_move_is_given_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        fs::write(beside(&file, ".broken"), "an earlier one").unwrap();
        // Gone by the time it is renamed.
        assert!(set_aside(&file).is_err());
        assert_eq!(names(dir.path()), ["a.json.broken"]);
        assert_eq!(
            fs::read(beside(&file, ".broken")).unwrap(),
            b"an earlier one"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_file_in_a_folder_that_takes_none_stays_with_the_earlier_ones() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        fs::write(&file, "{").unwrap();
        fs::write(beside(&file, ".broken"), "an earlier one").unwrap();
        let allow = |mode| fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode));
        allow(0o555).unwrap();
        let (_, problem) = load_fields(&file, Earlier::Kept);
        allow(0o755).unwrap();
        assert!(matches!(problem, Some(LoadProblem::Unreadable(_))));
        assert_eq!(names(dir.path()), ["a.json", "a.json.broken"]);
        assert_eq!(fs::read(&file).unwrap(), b"{");
        assert_eq!(
            fs::read(beside(&file, ".broken")).unwrap(),
            b"an earlier one"
        );
    }

    #[test]
    fn the_neighbours_of_a_picked_file_stay_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copy.json");
        fs::write(&file, "before").unwrap();
        let mut theirs = vec!["copy.json.new".to_owned()];
        theirs.extend((1..4).map(|n| format!(".tyts-{n}.new")));
        for name in &theirs {
            fs::write(dir.path().join(name), "theirs").unwrap();
        }
        // A folder has a name too.
        fs::create_dir(dir.path().join(".tyts-4.new")).unwrap();
        let before = names(dir.path());
        write_picked(&file, b"whole").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"whole");
        assert_eq!(names(dir.path()), before);
        for name in &theirs {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"theirs");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_beside_a_picked_file_stays_too() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copy.json");
        for name in ["copy.json.new", ".tyts-1.new"] {
            // One of them leads nowhere.
            std::os::unix::fs::symlink(dir.path().join("none"), dir.path().join(name)).unwrap();
        }
        let before = names(dir.path());
        write_picked(&file, b"whole").unwrap();
        assert_eq!(names(dir.path()).len(), before.len() + 1);
        assert!(!dir.path().join("none").exists());
        for name in ["copy.json.new", ".tyts-1.new"] {
            let link = fs::symlink_metadata(dir.path().join(name)).unwrap();
            assert!(link.is_symlink());
        }
    }

    #[test]
    fn a_picked_file_that_cannot_be_written_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("copy.json.new"), "theirs").unwrap();
        // A folder in the file's place: everything goes well but the last step.
        let file = dir.path().join("copy.json");
        fs::create_dir_all(file.join("full")).unwrap();
        write_picked(&file, b"whole").unwrap_err();
        assert_eq!(names(dir.path()), ["copy.json", "copy.json.new"]);
    }

    #[test]
    fn no_folder_is_made_for_a_picked_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gone").join("copy.json");
        assert!(write_picked(&file, b"whole").is_err());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn what_an_interrupted_write_left_is_no_obstacle() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        fs::write(beside(&file, ".new"), "a longer half of something").unwrap();
        write_whole(&file, b"whole").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"whole");
        assert!(!beside(&file, ".new").exists());
    }

    /// A link in the place of the `.new` must not lead the write to what it points at.
    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_the_write_elsewhere() {
        type Link = fn(&Path, &Path) -> io::Result<()>;
        let links: [Link; 2] = [
            |a, b| std::os::unix::fs::symlink(a, b),
            |a, b| fs::hard_link(a, b),
        ];
        for link in links {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("a.json");
            let other = dir.path().join("other");
            for target in [&other, &file] {
                fs::write(&file, "before").unwrap();
                fs::write(&other, "not ours").unwrap();
                link(target, &beside(&file, ".new")).unwrap();
                write_whole(&file, b"whole").unwrap();
                assert_eq!(fs::read(&other).unwrap(), b"not ours");
                assert!(fs::symlink_metadata(&file).unwrap().is_file());
                assert_eq!(fs::read(&file).unwrap(), b"whole");
                assert!(fs::symlink_metadata(beside(&file, ".new")).is_err());
            }
        }
    }
}
