//! Calls with the real model, on a Mac: scripts/fetch-models.sh, then
//! cargo test --release -p tyts-calls --test spoken -- --ignored --nocapture
#![cfg(target_os = "macos")]

mod talk;

use std::collections::HashSet;
use std::path::Path;

use talk::{ECHO, record};
use tyts_calls::{Calls, Draft, End, Track, transcribe};
use tyts_core::Lang;
use tyts_speech::Speech;

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() > 3)
        .map(String::from)
        .collect()
}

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

    let mut offs = [Vec::new(), Vec::new()];
    let (mut lost, mut late, mut missed, mut all) = (Vec::new(), Vec::new(), 0, 0);
    for (i, turn) in turns.iter().enumerate() {
        let words = &draft.words[turn.who as usize];
        let near: Vec<_> = words
            .iter()
            .filter(|w| w.start > turn.start - 1.0 && w.end < turn.end + 1.0)
            .collect();
        let said = tokens(turn.text);
        let got: Vec<String> = near.iter().flat_map(|w| tokens(&w.word)).collect();
        let found = said.iter().filter(|t| got.contains(t)).count();
        all += said.len();
        missed += said.len() - found;
        if found * 2 < said.len() {
            lost.push(i);
        }
        // The first and the last word, when they were heard right.
        for (token, at, start) in [
            (said.first(), turn.start, true),
            (said.last(), turn.end, false),
        ] {
            let word = near.iter().find(|w| tokens(&w.word).first() == token);
            // A short word before it was not looked for: its time is not known.
            let whole = turn.text.to_lowercase().replace('ё', "е");
            if let (Some(word), Some(token)) = (word, token)
                && (!start || whole.starts_with(token.as_str()))
            {
                let off = if start {
                    word.start - at
                } else {
                    word.end - at
                };
                offs[usize::from(start)].push(off);
                // tinyasr ends one of the voices' last words 0.53 s early; every start is within 0.3 s.
                if off.abs() > if start { 0.5 } else { 0.6 } {
                    late.push((i, start, (off * 100.0).round() / 100.0));
                }
            }
        }
    }
    // The sides share no long word, so what is not mine on my side is theirs, or heard wrong.
    let said = |who| -> HashSet<String> {
        let turns = turns.iter().chain(&answers).filter(|t| t.who == who);
        turns.flat_map(|t| tokens(t.text)).collect()
    };
    let (mine, theirs) = (said(Track::Microphone), said(Track::Computer));
    assert!(mine.is_disjoint(&theirs));
    let lines = calls.lines(&call.id).unwrap();
    let on = |who| -> Vec<String> {
        let lines = lines.iter().filter(|l| l.who == who);
        lines.flat_map(|l| tokens(&l.text)).collect()
    };
    let (my_side, their_side) = (on(Track::Microphone), on(Track::Computer));
    let not_mine = my_side.iter().filter(|t| !mine.contains(*t)).count();
    let not_theirs = their_side.iter().filter(|t| !theirs.contains(*t)).count();
    println!(
        "turns {}, lost {lost:?}, at a wrong time {late:?}",
        turns.len()
    );
    println!("words said {all}, missed {missed}");
    println!("my side: words {}, not mine {not_mine}", my_side.len());
    println!(
        "their side: words {}, not theirs {not_theirs}",
        their_side.len()
    );
    for (what, offs) in ["ends", "starts"].iter().zip(&mut offs) {
        offs.sort_by(f64::total_cmp);
        let at = |share: usize| offs[(offs.len() - 1) * share / 100];
        println!(
            "{what} off by, s: from {:.2} to {:.2}, middle {:.2}, of {}",
            at(0),
            at(100),
            at(50),
            offs.len()
        );
    }
    let heard = answers.iter().filter(|answer| {
        let near = draft.words[0]
            .iter()
            .filter(|w| w.start > answer.start - 0.7 && w.end < answer.end + 0.7);
        let mut near = near.flat_map(|w| {
            w.word
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .map(String::from)
                .collect::<Vec<_>>()
        });
        near.any(|word| word == answer.text)
    });
    let heard = heard.count();
    println!(
        "short answers over their speech {}, heard right {heard}",
        answers.len()
    );
    let my_turns = turns
        .iter()
        .enumerate()
        .filter(|(_, t)| t.who == Track::Microphone);
    let whole = my_turns.clone().filter(|(i, _)| !lost.contains(i)).count();
    println!("my turns {}, heard {whole}", my_turns.count());
    println!(
        "my words said {}, heard right {}",
        turns
            .iter()
            .filter(|t| t.who == Track::Microphone)
            .map(|t| tokens(t.text).len())
            .sum::<usize>(),
        my_side.iter().filter(|t| mine.contains(*t)).count()
    );
    assert!(lost.is_empty() && late.is_empty());
    assert!(missed * 20 <= all);
    // Without any echo it is 24 of 39, and 4 when the seconds with an echo were silenced whole.
    assert!(heard * 3 >= answers.len());
    assert!(not_mine * 25 <= my_side.len());
}
