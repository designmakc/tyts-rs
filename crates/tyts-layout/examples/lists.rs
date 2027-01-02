//! How long the word lists take to load and a choice to make, on the real lists. Then it waits for
//! Enter, so its memory can be looked at from outside (`footprint lists` on a Mac).
//!
//! `cargo run --release -p tyts-layout --example lists -- en ru uk`

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::time::{Duration, Instant};

use tyts_layout::{KeyTable, Lexicon, Reading, choose_fix, convert_text};

/// The letters of the layouts the choice is timed with, key by key.
const LAYOUTS: [(&str, &str); 3] = [
    ("en", "qwertyuiop[]asdfghjkl;'zxcvbnm,.`"),
    ("ru", "йцукенгшщзхъфывапролджэячсмитьбюё"),
    ("uk", "йцукенгшщзхїфівапролджєячсмитьбю'"),
];

fn main() -> Result<(), Box<dyn Error>> {
    let mut lexicons = HashMap::new();
    let mut typed = Vec::new();
    for lang in std::env::args().skip(1) {
        let file = format!(
            "{}/../../assets/layout/{lang}.txt",
            env!("CARGO_MANIFEST_DIR")
        );
        let start = Instant::now();
        let text = std::fs::read_to_string(file)?;
        let words: Vec<String> = text.lines().step_by(10).map(str::to_owned).collect();
        let read = start.elapsed();
        let start = Instant::now();
        let lexicon = Lexicon::new(text);
        println!("{lang}: read {read:?}, made {:?}", start.elapsed());
        lexicons.insert(lang.clone(), lexicon);
        typed.push((lang, words));
    }
    let tables = LAYOUTS.map(|(lang, row)| {
        (
            lang,
            KeyTable::new((0u16..).zip(row.chars()).map(|(vk, c)| ((vk, false), c))),
        )
    });
    if tables.iter().all(|(lang, _)| lexicons.contains_key(*lang)) {
        time_choices(&tables, &lexicons, &typed);
    }
    drop(typed);
    println!("waiting for Enter");
    std::io::stdin().read_line(&mut String::new())?;
    println!("{} lists", lexicons.len());
    Ok(())
}

/// Every tenth word of each list, typed right and in each other layout.
fn time_choices(
    tables: &[(&str, KeyTable)],
    lexicons: &HashMap<String, Lexicon>,
    typed: &[(String, Vec<String>)],
) {
    let (keep, always) = (HashSet::new(), HashMap::new());
    let mut times: Vec<Duration> = Vec::new();
    for (lang, words) in typed {
        let Some((_, meant)) = tables.iter().find(|(l, _)| l == lang) else {
            continue;
        };
        for word in words {
            for (from, table) in tables {
                let keys = convert_text(word, meant, table);
                let mut others: Vec<Reading> = (0..)
                    .zip(tables)
                    .map(|(layout, (lang, there))| Reading {
                        layout,
                        lang: (*lang).to_owned(),
                        text: convert_text(&keys, table, there),
                    })
                    .collect();
                let Some(own) = others.iter().position(|r| r.lang == *from) else {
                    continue;
                };
                let own = others.remove(own);
                let start = Instant::now();
                std::hint::black_box(choose_fix(&own, &others, lexicons, &keep, &always, &[]));
                times.push(start.elapsed());
            }
        }
    }
    times.sort_unstable();
    let (Some(worst), false) = (times.last(), times.is_empty()) else {
        return;
    };
    println!(
        "choose_fix, {} words: mean {:?}, 95% {:?}, worst {worst:?}",
        times.len(),
        times.iter().sum::<Duration>() / times.len() as u32,
        times[times.len() * 95 / 100],
    );
}
