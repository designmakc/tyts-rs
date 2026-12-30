//! Files that are whole or not there at all.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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
pub(crate) fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = beside(file, ".new");
    // Made anew: a link standing there would lead the write to another file.
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut out = File::create_new(&new)?;
    let written = out.write_all(bytes).and_then(|()| out.sync_all());
    drop(out);
    let done = written.and_then(|()| fs::rename(&new, file));
    if done.is_err() {
        // It may hold the person's phrases.
        let _ = fs::remove_file(&new);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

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
