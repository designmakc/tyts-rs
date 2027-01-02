//! Only the installed copy can update itself. Never take an executable name from the network.
use std::env;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use tyts_core::Update;

#[cfg(target_os = "macos")]
mod mac;

#[cfg(windows)]
fn local() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Developer builds and copies running straight from a disk image stay offline at startup.
pub fn installed() -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    #[cfg(windows)]
    {
        let Some(dir) = local().map(|d| d.join("Programs").join("Tyts RS")) else {
            return false;
        };
        exe == dir.join("tyts.exe") && dir.join("uninstall.exe").is_file()
    }
    #[cfg(target_os = "macos")]
    {
        mac::bundle(&exe).is_some()
    }
}

pub fn update_file() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = local()?.join("Tyts RS");
    #[cfg(target_os = "macos")]
    let dir = tyts_core::data_dir()?;
    Some(dir.join("updates").join(if cfg!(windows) {
        "setup.exe"
    } else {
        "Tyts RS.dmg"
    }))
}

#[cfg(windows)]
fn installer(path: &Path) -> Command {
    let mut command = Command::new(path);
    command.args(["/S", "/UPDATE"]);
    command
}

/// Called after the normal quit path has saved the person's files.
pub fn install_update(path: &Path, update: &Update) -> io::Result<()> {
    if !installed() || update_file().as_deref() != Some(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow readers only, through the launch of the installer.
        options.share_mode(1);
    }
    let mut file = options.open(path)?;
    if !update.file.matches(&mut file)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(windows)]
    {
        installer(path).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    mac::apply(path, &update.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_build_cannot_update_an_installed_copy() {
        assert!(!installed());
    }

    #[cfg(windows)]
    #[test]
    fn update_uses_the_silent_installer_and_requests_a_restart() {
        let path = Path::new(r"C:\some space\setup.exe");
        let command = installer(path);
        assert_eq!(command.get_program(), path);
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["/S", "/UPDATE"]);
    }
}
