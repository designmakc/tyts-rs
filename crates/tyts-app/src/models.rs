//! Where the speech models are.

use std::path::{Path, PathBuf};

/// Without this file a folder holds no models.
const MODEL: &str = "en-ru-uk.tzf";

/// The folder with the models: inside the Mac's bundle, beside tyts.exe, or the repository's own in a build for
/// development.
pub fn models_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    find(&exe, cfg!(debug_assertions).then_some(repository))
}

fn find(exe: &Path, repository: Option<PathBuf>) -> Option<PathBuf> {
    let beside = exe.parent()?;
    [beside.join("../Resources/models"), beside.join("models")]
        .into_iter()
        .chain(repository)
        .find(|dir| dir.join(MODEL).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_models_are_where_the_package_put_them() {
        for (exe, models) in [
            (
                "Tyts RS.app/Contents/MacOS/tyts",
                "Tyts RS.app/Contents/Resources/models",
            ),
            ("Tyts RS/tyts.exe", "Tyts RS/models"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (exe, models) = (dir.path().join(exe), dir.path().join(models));
            let own = dir.path().join("repository");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::create_dir_all(&models).unwrap();
            fs::create_dir_all(&own).unwrap();
            assert_eq!(find(&exe, None), None, "an empty folder");
            fs::write(own.join(MODEL), "").unwrap();
            assert_eq!(find(&exe, None), None);
            assert_eq!(find(&exe, Some(own.clone())), Some(own.clone()));
            fs::write(models.join(MODEL), "").unwrap();
            let found = find(&exe, Some(own)).unwrap();
            assert_eq!(
                found.canonicalize().unwrap(),
                models.canonicalize().unwrap()
            );
        }
    }
}
