//! A file in ~/Library/LaunchAgents, as in the old Tyts. An item of SMAppService is tied to the
//! signature, and a program signed only for itself is not started by it.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSBundle, NSNumber, NSString, NSURL, NSURLVolumeIsReadOnlyKey};

use crate::login::{ARGUMENT, AtLogin};

/// packaging/mac/Info.plist.
const ID: &str = "com.tyts.rs";

/// SMAppServiceStatusRequiresApproval.
const REQUIRES_APPROVAL: isize = 2;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

pub struct Login {
    file: PathBuf,
    /// Whether the person has turned that file off.
    is_blocked: fn(&Path) -> bool,
}

impl Login {
    /// `None` when this program is not installed.
    pub fn new() -> Option<Login> {
        let installed = autoreleasepool(|_| {
            let bundle = NSBundle::mainBundle();
            let id = bundle.bundleIdentifier().map(|id| id.to_string());
            is_installed(id.as_deref(), Path::new(&bundle.bundlePath().to_string()))
        });
        installed.then(|| Login::of(&std::env::home_dir()?, is_blocked))?
    }

    fn of(home: &Path, is_blocked: fn(&Path) -> bool) -> Option<Login> {
        let file = home.join(format!("Library/LaunchAgents/{ID}.login.plist"));
        home.is_absolute().then_some(Login { file, is_blocked })
    }

    pub fn state(&self) -> Option<AtLogin> {
        match self.read() {
            Ok(Some(_)) if (self.is_blocked)(&self.file) => Some(AtLogin::Blocked),
            Ok(Some(_)) => Some(AtLogin::On),
            Ok(None) => Some(AtLogin::Off),
            Err(_) => None,
        }
    }

    /// `None` when it is not there. An error when something else is in its place: a link would
    /// lead to a file that is not Tyts's.
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        match fs::symlink_metadata(&self.file) {
            Ok(there) if there.is_file() => fs::read(&self.file).map(Some),
            Ok(_) => Err(ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// macOS reads the file at the next login.
    pub fn set(&self, on: bool) -> io::Result<()> {
        let has = self.read()?;
        if !on {
            return has.map_or(Ok(()), |_| fs::remove_file(&self.file));
        }
        let text = text();
        // A new file is a new notice from macOS.
        if has.is_some_and(|has| has == text.as_bytes()) {
            return Ok(());
        }
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        write_whole(&self.file, &text)
    }

    pub fn mend(&self) -> io::Result<()> {
        if self.read()?.is_some() {
            self.set(true)
        } else {
            Ok(())
        }
    }
}

/// Whole or not at all. What is beside it stays: only a file made here is taken away.
fn write_whole(file: &Path, text: &str) -> io::Result<()> {
    // macOS takes only what ends in "plist".
    let mut names = (0..100).map(|number| file.with_extension(format!("{number}.new")));
    let (new, mut opened) = loop {
        let new = names.next().ok_or(ErrorKind::AlreadyExists)?;
        match File::create_new(&new) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            opened => break (new, opened?),
        }
    };
    let written = opened
        .write_all(text.as_bytes())
        .and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// Whether the person has turned the file off in the settings of the system.
fn is_blocked(file: &Path) -> bool {
    autoreleasepool(|_| {
        let Some(file) = file.to_str() else {
            return false;
        };
        let file = NSURL::fileURLWithPath(&NSString::from_str(file));
        // SAFETY: the framework is linked above, and has this since macOS 13. The answer is an
        // NSInteger.
        let status: isize = unsafe { msg_send![class!(SMAppService), statusForLegacyURL: &*file] };
        status == REQUIRES_APPROVAL
    })
}

/// Not from its disk image or another disk, nor from the hidden place where macOS runs a
/// downloaded program that was not moved yet: all of them are gone at the next login.
fn is_installed(id: Option<&str>, bundle: &Path) -> bool {
    // The disk of the system is in /Volumes too, as a link.
    let Ok(bundle) = &fs::canonicalize(bundle) else {
        return false;
    };
    id == Some(ID)
        && bundle.extension().is_some_and(|e| e == "app")
        && !bundle.starts_with("/Volumes")
        && !bundle.iter().any(|folder| folder == "AppTranslocation")
        && can_be_written(bundle)
}

/// Whether the disk it is on can be. An unknown one is taken for one that cannot.
fn can_be_written(bundle: &Path) -> bool {
    let Some(bundle) = bundle.to_str() else {
        return false;
    };
    let bundle = NSURL::fileURLWithPath(&NSString::from_str(bundle));
    let mut value: Option<Retained<AnyObject>> = None;
    // SAFETY: the key is a constant of the framework's, and its value is a number.
    let told =
        unsafe { bundle.getResourceValue_forKey_error(&mut value, NSURLVolumeIsReadOnlyKey) };
    let read_only = value.and_then(|value| value.downcast::<NSNumber>().ok());
    told.is_ok() && read_only.is_some_and(|read_only| !read_only.as_bool())
}

/// `open` finds the program by its name for the system, wherever the person has moved it, and
/// gives it the environment of its Info.plist. With `-g` it does not come forward.
fn text() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{ID}.login</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/bin/open</string>
		<string>-g</string>
		<string>-b</string>
		<string>{ID}</string>
		<string>--args</string>
		<string>{ARGUMENT}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>AssociatedBundleIdentifiers</key>
	<string>{ID}</string>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A home folder made up for the test. Old Tyts starts at login in it, and another program.
    struct Home(PathBuf);

    const OTHERS: [&str; 2] = ["com.designmakc.tyts.login.plist", "com.example.plist"];

    impl Home {
        fn new() -> Home {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("tyts-login-{}-{next}", std::process::id());
            let home = Home(std::env::temp_dir().join(name));
            fs::create_dir_all(home.agents()).unwrap();
            for name in OTHERS {
                fs::write(home.agents().join(name), name).unwrap();
            }
            home
        }

        fn agents(&self) -> PathBuf {
            self.0.join("Library/LaunchAgents")
        }

        fn file(&self) -> PathBuf {
            self.agents().join("com.tyts.rs.login.plist")
        }

        fn login(&self) -> Login {
            Login::of(&self.0, |_| false).unwrap()
        }

        /// Whether only the files of others are there, and ours if `ours`.
        fn has(&self, ours: bool) -> bool {
            let as_before = OTHERS
                .iter()
                .all(|name| fs::read_to_string(self.agents().join(name)).unwrap() == *name);
            let count = fs::read_dir(self.agents()).unwrap().count();
            as_before && count == OTHERS.len() + usize::from(ours) && self.file().exists() == ours
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn it_is_turned_on_and_off_and_the_files_of_others_stay() {
        let home = Home::new();
        let login = home.login();
        assert_eq!(login.state(), Some(AtLogin::Off));
        login.set(false).unwrap();
        assert!(home.has(false));
        login.set(true).unwrap();
        assert_eq!(login.state(), Some(AtLogin::On));
        assert!(home.has(true));
        login.set(false).unwrap();
        assert_eq!(login.state(), Some(AtLogin::Off));
        assert!(home.has(false));
    }

    #[test]
    fn a_home_without_the_folder_gets_one() {
        let home = Home::new();
        fs::remove_dir_all(home.0.join("Library")).unwrap();
        assert_eq!(home.login().state(), Some(AtLogin::Off));
        home.login().set(true).unwrap();
        assert_eq!(home.login().state(), Some(AtLogin::On));
    }

    /// Each new file is a new notice from macOS.
    #[test]
    fn what_is_right_is_not_written_again() {
        let home = Home::new();
        home.login().set(true).unwrap();
        let before = fs::metadata(home.file()).unwrap().ino();
        // A number may be given anew to a file made after another is gone: this one takes it.
        let _taken = File::create(home.0.join("taken")).unwrap();
        home.login().set(true).unwrap();
        home.login().mend().unwrap();
        assert_eq!(fs::metadata(home.file()).unwrap().ino(), before);
    }

    #[test]
    fn an_older_file_is_mended_and_nothing_is_turned_on() {
        let home = Home::new();
        home.login().mend().unwrap();
        assert!(home.has(false));
        home.login().set(true).unwrap();
        let right = fs::read_to_string(home.file()).unwrap();
        fs::write(home.file(), "older").unwrap();
        assert_eq!(home.login().state(), Some(AtLogin::On));
        home.login().mend().unwrap();
        assert_eq!(fs::read_to_string(home.file()).unwrap(), right);
        assert!(home.has(true));
    }

    #[test]
    fn what_the_person_turned_off_is_told() {
        let home = Home::new();
        let blocked = Login::of(&home.0, |file| file.ends_with("com.tyts.rs.login.plist")).unwrap();
        assert_eq!(blocked.state(), Some(AtLogin::Off));
        blocked.set(true).unwrap();
        assert_eq!(blocked.state(), Some(AtLogin::Blocked));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_known() {
        let home = Home::new();
        fs::create_dir(home.file()).unwrap();
        assert_eq!(home.login().state(), None);
        assert!(home.login().set(true).is_err());
        assert_eq!(
            fs::read_dir(home.agents()).unwrap().count(),
            OTHERS.len() + 1
        );
    }

    #[test]
    fn macos_reads_the_file_as_it_is_meant() {
        let home = Home::new();
        home.login().set(true).unwrap();
        let read = |key: &str| {
            let out = Command::new("/usr/bin/plutil")
                .args(["-extract", key, "json", "-o", "-"])
                .arg(home.file())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(
            read("ProgramArguments").replace("\\/", "/"),
            r#"["/usr/bin/open","-g","-b","com.tyts.rs","--args","--at-login"]"#
        );
        let lint = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(home.file())
            .output()
            .unwrap();
        assert!(lint.status.success());
        let text = fs::read_to_string(home.file()).unwrap();
        assert!(text.contains("<string>com.tyts.rs.login</string>"));
    }

    #[test]
    fn the_program_is_the_one_that_is_packed() {
        let packed = include_str!("../../../../packaging/mac/Info.plist");
        assert!(packed.contains(&format!("<string>{ID}</string>")));
    }

    #[test]
    fn a_program_is_installed_when_it_is_ours_and_will_be_there_at_the_next_login() {
        let home = Home::new();
        let app = home.0.join("Tyts RS.app");
        fs::create_dir(&app).unwrap();
        assert!(is_installed(Some(ID), &app));
        let real = fs::canonicalize(&app).unwrap();
        let by_disk = Path::new("/Volumes/Macintosh HD").join(real.strip_prefix("/").unwrap());
        assert!(!by_disk.exists() || is_installed(Some(ID), &by_disk));
        assert!(!is_installed(Some("com.designmakc.tyts"), &app));
        assert!(!is_installed(None, &app));
        assert!(!is_installed(Some(ID), &home.0));
        // Where macOS runs a downloaded program that was not moved yet.
        let hidden = home.0.join("AppTranslocation/1A2B/d/Tyts RS.app");
        fs::create_dir_all(&hidden).unwrap();
        assert!(!is_installed(Some(ID), &hidden));
        assert!(!is_installed(Some(ID), Path::new("/nowhere/Tyts RS.app")));
    }

    /// A disk image of the test's own, shown nowhere.
    struct Image(PathBuf);

    impl Drop for Image {
        fn drop(&mut self) {
            hdiutil(&["detach", "-quiet", "-force"], &self.0);
        }
    }

    fn hdiutil(what: &[&str], path: &Path) -> bool {
        let mut hdiutil = Command::new("/usr/bin/hdiutil");
        hdiutil.args(what).arg(path).status().unwrap().success()
    }

    #[test]
    fn a_program_opened_from_its_disk_image_is_not_installed() {
        let home = Home::new();
        fs::create_dir_all(home.0.join("disk/Tyts RS.app")).unwrap();
        let (iso, mounted) = (home.0.join("disk.iso"), home.0.join("mounted"));
        let make = ["makehybrid", "-quiet", "-iso", "-joliet", "-o"];
        let make = [&make[..], &[iso.to_str().unwrap()]].concat();
        assert!(hdiutil(&make, &home.0.join("disk")));
        let attach = ["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen"];
        let attach = [&attach[..], &["-mountpoint", mounted.to_str().unwrap()]].concat();
        assert!(hdiutil(&attach, &iso));
        let _image = Image(mounted.clone());
        let app = mounted.join("Tyts RS.app");
        assert!(app.is_dir());
        assert!(!is_installed(Some(ID), &app));
    }

    /// The person may write to it, and it is gone at the next login all the same.
    #[test]
    fn a_program_on_another_disk_is_not_installed() {
        let home = Home::new();
        let name = home.0.file_name().unwrap().to_str().unwrap();
        let image = home.0.join("disk.dmg");
        let make = [
            "create", "-quiet", "-size", "2m", "-fs", "HFS+", "-volname", name,
        ];
        assert!(hdiutil(&make, &image));
        assert!(hdiutil(
            &["attach", "-quiet", "-nobrowse", "-noautoopen"],
            &image
        ));
        let mounted = Path::new("/Volumes").join(name);
        let _image = Image(mounted.clone());
        let app = mounted.join("Tyts RS.app");
        fs::create_dir(&app).unwrap();
        assert!(can_be_written(&app));
        assert!(!is_installed(Some(ID), &app));
        // Nor by another way to it.
        let link = home.0.join("Tyts RS.app");
        symlink(&app, &link).unwrap();
        assert!(!is_installed(Some(ID), &link));
    }

    #[test]
    fn a_link_in_place_of_the_file_is_left_alone() {
        let home = Home::new();
        let theirs = home.0.join("theirs");
        for there in [true, false] {
            if there {
                fs::write(&theirs, "theirs").unwrap();
            } else {
                fs::remove_file(&theirs).unwrap();
            }
            let _ = fs::remove_file(home.file());
            symlink(&theirs, home.file()).unwrap();
            assert_eq!(home.login().state(), None);
            assert!(home.login().set(true).is_err());
            assert!(home.login().mend().is_err());
            assert!(home.login().set(false).is_err());
            assert_eq!(fs::read_link(home.file()).unwrap(), theirs);
            assert_eq!(theirs.exists(), there);
            assert!(!there || fs::read_to_string(&theirs).unwrap() == "theirs");
        }
    }

    #[test]
    fn the_files_beside_it_are_not_touched() {
        let home = Home::new();
        let beside = ["login.new", "login.0.new", "login.1.new"]
            .map(|end| home.agents().join(format!("com.tyts.rs.{end}")));
        fs::write(&beside[0], "theirs").unwrap();
        fs::write(&beside[1], "theirs").unwrap();
        symlink(home.0.join("theirs"), &beside[2]).unwrap();
        home.login().set(true).unwrap();
        assert_eq!(home.login().state(), Some(AtLogin::On));
        assert_eq!(fs::read_to_string(&beside[0]).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(&beside[1]).unwrap(), "theirs");
        assert!(beside[2].is_symlink() && !home.0.join("theirs").exists());
        let count = fs::read_dir(home.agents()).unwrap().count();
        assert_eq!(count, OTHERS.len() + beside.len() + 1);
    }

    #[test]
    fn what_was_not_written_leaves_nothing_behind() {
        let home = Home::new();
        fs::create_dir(home.file()).unwrap();
        assert!(write_whole(&home.file(), "text").is_err());
        let count = fs::read_dir(home.agents()).unwrap().count();
        assert_eq!(count, OTHERS.len() + 1);
    }

    /// Only asks, and of a file that is not there.
    #[test]
    fn the_system_answers_whether_a_file_is_turned_off() {
        let home = Home::new();
        assert!(!is_blocked(&home.file()));
    }
}
