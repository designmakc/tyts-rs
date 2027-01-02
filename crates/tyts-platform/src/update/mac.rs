//! An ad-hoc build opens the disk image. With a persistent signature, only a bundle
//! signed by the same leaf certificate may replace the application.
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;

use super::*;

const NAME: &str = "Tyts RS.app";

pub(super) fn bundle(exe: &Path) -> Option<&Path> {
    if exe.starts_with("/Volumes") || exe.iter().any(|p| p == "AppTranslocation") {
        return None;
    }
    let app = exe.ancestors().nth(3)?;
    (app.ends_with(NAME) && exe.ends_with("Contents/MacOS/tyts")).then_some(app)
}

fn run(command: &mut Command) -> io::Result<()> {
    if command.output()?.status.success() {
        Ok(())
    } else {
        Err(io::Error::other("update command failed"))
    }
}

/// Swap two names on one volume atomically, with no moment when the app is missing.
fn swap(a: &Path, b: &Path) -> io::Result<()> {
    unsafe extern "C" {
        fn renamex_np(
            from: *const std::ffi::c_char,
            to: *const std::ffi::c_char,
            flags: u32,
        ) -> i32;
    }
    const RENAME_SWAP: u32 = 2;
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both names are valid nul-terminated strings, alive until renamex_np returns.
    if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn certificate(app: &Path, work: &Path, prefix: &str) -> io::Result<Vec<u8>> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R=identifier \"com.tyts.rs\""])
        .arg(app))?;
    run(Command::new("/usr/bin/codesign")
        .current_dir(work)
        .args(["-d", &format!("--extract-certificates={prefix}")])
        .arg(app))?;
    fs::read(work.join(format!("{prefix}0")))
}

fn stage(image: &Path, work: &Path, new: &Path) -> io::Result<()> {
    let mount = work.join("disk");
    fs::create_dir(&mount)?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(image))?;
    let copy = run(Command::new("/usr/bin/ditto")
        .arg(mount.join(NAME))
        .arg(new));
    run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount))?;
    copy
}

fn prepare(image: &Path, version: &str, old: &Path, work: &Path) -> io::Result<()> {
    let signer = certificate(old, work, "old")?;
    let new = work.join(NAME);
    stage(image, work, &new)?;
    let info = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(new.join("Contents/Info.plist"))
        .output()?;
    if !info.status.success()
        || info.stdout.trim_ascii() != version.as_bytes()
        || signer.is_empty()
        || certificate(&new, work, "new")? != signer
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    swap(old, &new)
}

pub(super) fn apply(image: &Path, version: &str) -> io::Result<()> {
    let exe = env::current_exe()?;
    let old = bundle(&exe).ok_or(io::ErrorKind::InvalidInput)?;
    let info = Command::new("/usr/bin/codesign")
        .arg("-dv")
        .arg(old)
        .output()?;
    if !info.status.success() || String::from_utf8_lossy(&info.stderr).contains("Signature=adhoc") {
        return run(Command::new("/usr/bin/open").arg(image));
    }
    let parent = old.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let work = parent.join(format!(".tyts-rs-update-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&work)?;
    let new = work.join(NAME);
    let mut result = prepare(image, version, old, &work);
    if result.is_ok() {
        result = run(Command::new("/usr/bin/open").arg("-n").arg(old));
        if result.is_err() {
            // If even the rollback fails, leave both copies where they are.
            swap(old, &new)?;
        }
    }
    // This is the private staging directory's copy, never the mount point.
    let _ = fs::remove_dir_all(new);
    for prefix in ["old", "new"] {
        for n in 0..10 {
            let _ = fs::remove_file(work.join(format!("{prefix}{n}")));
        }
    }
    let _ = fs::remove_dir(work.join("disk"));
    let _ = fs::remove_dir(work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_bundle_is_replaced() {
        let app = Path::new("/Applications/Tyts RS.app");
        assert_eq!(bundle(&app.join("Contents/MacOS/tyts")), Some(app));
        for path in [
            "/Volumes/Tyts RS/Tyts RS.app/Contents/MacOS/tyts",
            "/Applications/Tyts.app/Contents/MacOS/tyts",
            "/private/tmp/AppTranslocation/id/d/Tyts RS.app/Contents/MacOS/tyts",
            "/tmp/target/release/tyts",
        ] {
            assert_eq!(bundle(Path::new(path)), None);
        }
    }

    #[test]
    fn a_failed_exchange_keeps_the_previous_app() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("installed");
        let new = dir.path().join("staged");
        fs::write(&old, "old").unwrap();
        assert!(swap(&old, &new).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"old");
        fs::write(&new, "new").unwrap();
        swap(&old, &new).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"new");
        assert_eq!(fs::read(&new).unwrap(), b"old");
    }
}
