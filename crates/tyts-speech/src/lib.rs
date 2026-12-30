//! Speech to text through tinyasr. The rest of Tyts never names tinyasr itself.

/// The version of tinyasr's model files this build reads.
pub fn model_version() -> u32 {
    tinyasr::version()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tyts_core::Lang;

    #[test]
    fn the_pinned_tinyasr_reads_version_10() {
        assert_eq!(super::model_version(), 10);
    }

    /// Needs scripts/fetch-models.sh first: cargo test -p tyts-speech -- --ignored
    #[test]
    #[ignore = "needs the downloaded models"]
    fn the_model_knows_every_language_of_tyts() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        let models =
            tinyasr::Models::load_file(dir.join("en-ru-uk.tzf"), dir.join("silero_vad.onnx"))
                .unwrap();
        for l in Lang::ALL {
            assert!(models.langs().contains(&l.code()), "{l:?}");
        }
    }
}
