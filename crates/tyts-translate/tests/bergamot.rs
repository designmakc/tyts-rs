//! With the real engine and the real models of the old Tyts, which are only read.
//! `cargo test -p tyts-translate -- --ignored`; the engine comes from `./scripts/old-tyts.sh`.

use std::path::{Path, PathBuf};
use std::{fs, io};

use tyts_translate::{Engine, ModelFiles, TranslateError};

const RU: &str = include_str!("data/ruen.txt");
const EN: &str = include_str!("data/enru.txt");
/// What the old Tyts (mt-worker.ts under Node) answers to the same two batches.
const RU_OLD: &str = include_str!("data/ruen.old.txt");
const EN_OLD: &str = include_str!("data/enru.old.txt");

fn lines(text: &str) -> Vec<String> {
    text.lines().map(String::from).collect()
}

fn wasm() -> Vec<u8> {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/vendor/bergamot/bergamot.wasm");
    fs::read(file).expect("run ./scripts/old-tyts.sh")
}

fn engine() -> Engine {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bergamot");
    Engine::new(&wasm(), Some(&cache)).unwrap()
}

fn model(part: &str) -> PathBuf {
    let home = std::env::var_os("HOME").expect("a home folder");
    Path::new(&home)
        .join("Library/Local/Tyts/models/ru")
        .join(part)
}

fn ruen() -> ModelFiles {
    ModelFiles {
        model: model("aa0efa194b3d-model.ruen.intgemm.alphas.bin"),
        lex: model("c944e753f298-lex.50.50.ruen.s2t.bin"),
        vocabs: vec![model("de8af5f87e23-vocab.ruen.spm")],
    }
}

fn enru() -> ModelFiles {
    ModelFiles {
        model: model("0ef9a209c5ed-model.enru.intgemm.alphas.bin"),
        lex: model("3587f93c10c1-lex.50.50.enru.s2t.bin"),
        vocabs: vec![model("56ee63e14e8c-vocab.enru.spm")],
    }
}

/// A copy of a model file that ends too early; removed at the end.
struct Cut(PathBuf);

impl Cut {
    fn new(file: &Path, keep: f64) -> Cut {
        let bytes = fs::read(file).unwrap();
        let name = file.file_name().unwrap().to_str().unwrap();
        let path = std::env::temp_dir().join(format!("tyts-cut-{}-{name}", std::process::id()));
        fs::write(&path, &bytes[..(bytes.len() as f64 * keep) as usize]).unwrap();
        Cut(path)
    }
}

impl Drop for Cut {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
#[ignore = "needs the engine and the models"]
fn answers_are_those_of_the_old_tyts() {
    let mut engine = engine();
    engine.load("ru", "en", &ruen()).unwrap();
    engine.load("en", "ru", &enru()).unwrap();
    assert_eq!(
        engine.translate("ru", "en", &lines(RU)).unwrap(),
        lines(RU_OLD)
    );
    assert_eq!(
        engine.translate("en", "ru", &lines(EN)).unwrap(),
        lines(EN_OLD)
    );
}

#[test]
#[ignore = "needs the engine, but no models"]
fn a_pair_without_its_files_stays_unknown_and_nothing_breaks() {
    let mut engine = engine();
    let nowhere = ModelFiles {
        model: "/nowhere".into(),
        lex: "/nowhere".into(),
        vocabs: vec![],
    };
    for _ in 0..2 {
        assert_eq!(
            engine.translate("en", "ru", &lines(EN)),
            Err(TranslateError::NoPair)
        );
        assert_eq!(
            engine.load("en", "ru", &nowhere),
            Err(TranslateError::Model(io::ErrorKind::NotFound))
        );
    }
}

#[test]
#[ignore = "needs the engine and the models"]
fn a_loaded_pair_is_not_loaded_again() {
    let mut engine = engine();
    engine.load("ru", "en", &ruen()).unwrap();
    let nowhere = ModelFiles {
        model: "/nowhere".into(),
        lex: "/nowhere".into(),
        vocabs: vec![],
    };
    engine.load("ru", "en", &nowhere).unwrap();
    assert_eq!(engine.translate("ru", "en", &[]).unwrap(), [""; 0]);
    assert_eq!(engine.translate("ru", "en", &lines(RU)).unwrap().len(), 20);
}

#[test]
#[ignore = "needs the engine and the models"]
fn odd_sentences_do_not_lose_their_neighbours() {
    let mut engine = engine();
    engine.load("ru", "en", &ruen()).unwrap();
    let neighbour = "Поезд уже ушёл.";
    for odd in [
        "",
        " ",
        "?! ... —",
        "😀🎉",
        "а\0б",
        &"а".repeat(5000),
        &"слово ".repeat(1000),
    ] {
        let batch = [neighbour, odd, neighbour].map(String::from);
        let got = engine.translate("ru", "en", &batch).unwrap();
        let name: String = odd.chars().take(8).collect();
        assert_eq!(got.len(), 3, "{name:?}");
        for near in [&got[0], &got[2]] {
            assert!(near.contains("train"), "{name:?}: {near:?}");
        }
    }
}

/// The first direction with its files changed by `spoil`.
fn load_spoiled(spoil: impl FnOnce(&mut ModelFiles)) -> (Engine, Result<(), TranslateError>) {
    let mut files = ruen();
    spoil(&mut files);
    let mut engine = engine();
    let loaded = engine.load("ru", "en", &files);
    (engine, loaded)
}

const BAD: Result<(), TranslateError> = Err(TranslateError::Model(io::ErrorKind::InvalidData));

#[test]
#[ignore = "needs the engine and the models"]
fn a_model_cut_short_is_an_error_and_stops_the_engine() {
    for keep in [0.0, 0.0001, 0.5, 0.99] {
        let cut = Cut::new(&ruen().model, keep);
        let (mut engine, loaded) = load_spoiled(|files| files.model = cut.0.clone());
        assert_eq!(loaded, BAD, "{keep}");
        assert_eq!(
            engine.translate("ru", "en", &lines(RU)),
            Err(TranslateError::Stopped),
            "{keep}"
        );
        let again = engine.load("ru", "en", &ruen());
        assert_eq!(again, Err(TranslateError::Stopped));
    }
}

#[test]
#[ignore = "needs the engine and the models"]
fn a_dictionary_cut_short_is_an_error() {
    for keep in [0.0, 0.5, 0.99] {
        let vocab = Cut::new(&ruen().vocabs[0], keep);
        let (_, loaded) = load_spoiled(|files| files.vocabs = vec![vocab.0.clone()]);
        assert_eq!(loaded, BAD, "{keep}");
    }
    // An empty list of words is allowed: the engine then translates without it.
    for keep in [0.5, 0.99] {
        let lex = Cut::new(&ruen().lex, keep);
        let (_, loaded) = load_spoiled(|files| files.lex = lex.0.clone());
        assert_eq!(loaded, BAD, "{keep}");
    }
    let (_, loaded) = load_spoiled(|files| files.vocabs.clear());
    assert_eq!(loaded, BAD, "no vocab");
}
