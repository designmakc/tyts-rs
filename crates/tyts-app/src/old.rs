//! Whether the old Tyts runs too: a feature turned on in both would work twice.
//! Its folder is only looked at.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub fn running() -> bool {
    let Some(home) = std::env::var_os("HOME") else {
        return false;
    };
    let lock = PathBuf::from(home).join("Library/Application Support/Tyts/SingletonLock");
    std::fs::read_link(lock)
        .ok()
        .and_then(|target| process_of(target.to_str()?))
        .and_then(name_of)
        .is_some_and(|name| is_tyts(&name))
}

/// Its lock leads to "computer-process", and stays when it crashes.
#[cfg(target_os = "macos")]
fn process_of(lock: &str) -> Option<u32> {
    lock.rsplit_once('-')?.1.parse().ok()
}

/// The program a process runs. None: it has ended.
#[cfg(target_os = "macos")]
fn name_of(process: u32) -> Option<String> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "comm=", "-p", &process.to_string()])
        .output()
        .ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The number may be another program's by now.
#[cfg(target_os = "macos")]
fn is_tyts(program: &str) -> bool {
    program.rsplit('/').next() == Some("Tyts")
}

/// Windows removes its lock together with the process, even a crashed one.
#[cfg(windows)]
pub fn running() -> bool {
    std::env::var_os("APPDATA")
        .is_some_and(|dir| PathBuf::from(dir).join("Tyts").join("lockfile").exists())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_lock_names_the_process() {
        assert_eq!(process_of("MacBook-Air.local-1237"), Some(1237));
        assert_eq!(process_of("MacBook"), None);
        assert_eq!(process_of("Mac-Book"), None);
    }

    #[test]
    fn only_a_living_tyts_counts() {
        let own = name_of(std::process::id()).unwrap();
        assert!(!is_tyts(&own));
        assert!(is_tyts("/Applications/Tyts.app/Contents/MacOS/Tyts"));
        assert!(!is_tyts(
            "/Applications/Tyts.app/Contents/MacOS/Tyts Helper"
        ));
        // Above the largest process number of a Mac.
        assert_eq!(name_of(999_999), None);
    }
}
