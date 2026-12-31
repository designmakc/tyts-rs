//! Whether there is room for what is about to be written.

use std::io::ErrorKind;
use std::path::Path;

use crate::sys;

/// How many bytes this program may still write where `folder` is or will be: it need not be there
/// yet. A Mac may make more room by itself, and that is not counted.
///
/// `None` when the system does not say, a file is in the way, Tyts is not let in on the way, or
/// the path does not begin at a root. For a folder on a
/// disk that is not connected, a Mac tells of its own disk.
pub fn free_space(folder: &Path) -> Option<u64> {
    if !folder.is_absolute() {
        return None;
    }
    for above in folder.ancestors() {
        match above.metadata() {
            Ok(found) if found.is_dir() => return sys::free_space(above),
            Ok(_) => return None,
            Err(e) if e.kind() == ErrorKind::NotFound => {} // it will be made
            Err(_) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_not_there_yet_has_the_room_of_the_one_it_will_be_in() {
        let there = std::env::temp_dir();
        let room = free_space(&there).unwrap();
        assert!(room > 0);
        let later = there.join("tyts-test-not-there/Calls/2027");
        let other = free_space(&later).unwrap();
        // Others write meanwhile.
        assert!(other.abs_diff(room) < 1 << 30, "{other}, not {room}");
    }

    #[test]
    fn a_file_in_the_way_leaves_no_room() {
        let file = std::env::current_exe().unwrap();
        for folder in [file.join("Calls"), file.join("Calls/2027"), file] {
            assert_eq!(free_space(&folder), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_one_is_not_let_into_is_not_passed_over() {
        use std::fs::{Permissions, create_dir, remove_dir, set_permissions};
        use std::os::unix::fs::PermissionsExt;

        let shut = std::env::temp_dir().join(format!("tyts-test-shut-{}", std::process::id()));
        create_dir(&shut).unwrap();
        set_permissions(&shut, Permissions::from_mode(0o000)).unwrap();
        let room = free_space(&shut.join("Calls"));
        remove_dir(&shut).unwrap();
        assert_eq!(room, None);
    }

    #[test]
    fn a_path_that_does_not_begin_at_a_root_is_nowhere() {
        for path in ["", "Calls", "../Calls"] {
            assert_eq!(free_space(Path::new(path)), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn it_is_what_df_says() {
        let there = std::env::temp_dir();
        let mut df = std::process::Command::new("/bin/df");
        let df = df.arg("-k").arg(&there).output().unwrap();
        let df = String::from_utf8(df.stdout).unwrap();
        let free: u64 = df
            .lines()
            .nth(1)
            .unwrap()
            .split_whitespace()
            .nth(3)
            .unwrap()
            .parse()
            .unwrap();
        let room = free_space(&there).unwrap();
        assert!(
            room.abs_diff(free * 1024) < 1 << 30,
            "{room}, not {free} KB"
        );
    }
}
