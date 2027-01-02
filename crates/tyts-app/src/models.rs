//! Where the speech models, the word lists of the layouts and the translator's engine are.

use std::path::{Path, PathBuf};

/// A folder, and the file without which it is not that one.
struct Folder(&'static str, &'static str);

const MODELS: Folder = Folder("models", "en-ru-uk.tzf");
const LISTS: Folder = Folder("layout", "en.txt");
const ENGINE: Folder = Folder("translate", "bergamot.wasm");

pub fn models_dir() -> Option<PathBuf> {
    dir(&MODELS, "../../models")
}

pub fn lists_dir() -> Option<PathBuf> {
    dir(&LISTS, "../../assets/layout")
}

/// The file of the translator's engine.
pub fn engine_file() -> Option<PathBuf> {
    let dir = dir(&ENGINE, "../../assets/translate")?;
    Some(dir.join(ENGINE.1))
}

/// Inside the Mac's bundle, beside tyts.exe, or the repository's own in a build for development or a test.
fn dir(folder: &Folder, repository: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join(repository);
    find(
        &exe,
        folder,
        cfg!(any(debug_assertions, test)).then_some(repository),
    )
}

fn find(exe: &Path, folder: &Folder, repository: Option<PathBuf>) -> Option<PathBuf> {
    let beside = exe.parent()?;
    let Folder(name, file) = folder;
    [beside.join("../Resources").join(name), beside.join(name)]
        .into_iter()
        .chain(repository)
        .find(|dir| dir.join(file).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_folder_is_where_the_package_put_it() {
        for folder in [MODELS, LISTS, ENGINE] {
            let Folder(name, file) = folder;
            for (exe, beside) in [
                (
                    "Tyts RS.app/Contents/MacOS/tyts",
                    "Tyts RS.app/Contents/Resources",
                ),
                ("Tyts RS/tyts.exe", "Tyts RS"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let (exe, there) = (dir.path().join(exe), dir.path().join(beside).join(name));
                let own = dir.path().join("repository");
                fs::create_dir_all(exe.parent().unwrap()).unwrap();
                fs::create_dir_all(&there).unwrap();
                fs::create_dir_all(&own).unwrap();
                assert_eq!(find(&exe, &folder, None), None, "an empty folder");
                fs::write(own.join(file), "").unwrap();
                assert_eq!(find(&exe, &folder, None), None);
                assert_eq!(find(&exe, &folder, Some(own.clone())), Some(own.clone()));
                fs::write(there.join(file), "").unwrap();
                let found = find(&exe, &folder, Some(own)).unwrap();
                assert_eq!(found.canonicalize().unwrap(), there.canonicalize().unwrap());
            }
        }
    }
}
