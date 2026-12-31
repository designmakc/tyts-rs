//! Calls with the real model, on a Mac: scripts/fetch-models.sh, then
//! cargo test --release -p tyts-calls --test spoken -- --ignored --nocapture
#![cfg(target_os = "macos")]

#[path = "talk/check.rs"]
mod check;
mod talk;

use std::path::Path;

use check::measure;
use talk::{ECHO, record};
use tyts_calls::{Calls, Draft, End, transcribe};
use tyts_core::Lang;
use tyts_speech::Speech;

#[test]
#[ignore = "needs the downloaded models and the voices Milena, Lesya, Samantha"]
fn ten_minutes_through_loudspeakers() {
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    let speech = Speech::load(&models, 4).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let calls = Calls::new(dir.path().join("calls"));
    let (call, turns, answers) = record(&calls, 10, ECHO);
    // Every word with its time is in the draft, until the call is done.
    let mut draft = None;
    let among = [Lang::Ru, Lang::Uk, Lang::En];
    let end = transcribe(
        &calls,
        &call.id,
        &speech,
        &among,
        &[],
        str::to_owned,
        |share| {
            if share == 1.0 {
                draft = calls.draft(&call.id).unwrap();
            }
            true
        },
    );
    assert_eq!(end, Ok(End::Done { skipped: 0 }));
    let draft: Draft = draft.unwrap();

    let lines = calls.lines(&call.id).unwrap();
    let of = measure(&turns, &answers, &draft, &lines);
    assert!(of.lost.is_empty() && of.late.is_empty());
    assert!(of.missed * 20 <= of.all);
    // Without any echo it is 24 of 39, and 4 when the seconds with an echo were silenced whole.
    assert!(of.heard * 3 >= answers.len());
    assert!(of.not_mine * 25 <= of.my_side);
}
