//! Measures the translator: times and memory, no texts. One run is one process.
//! `probe <bergamot.wasm> <models/ru> <cache folder or -> [one|both]`; the files are those of the old Tyts.

use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use tyts_translate::{Engine, ModelFiles};

const RU: &str = include_str!("../tests/data/fifteen.ru.txt");
const EN: &str = include_str!("../tests/data/fifteen.en.txt");

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [wasm, models, cache, pairs @ ..] = &args[..] else {
        return Err("probe <bergamot.wasm> <models/ru> <cache folder or -> [one|both]".into());
    };
    let models = Path::new(models);
    let files = |model, lex, vocab| ModelFiles {
        model: models.join(model),
        lex: models.join(lex),
        vocabs: vec![models.join(vocab)],
    };
    let ruen = files(
        "aa0efa194b3d-model.ruen.intgemm.alphas.bin",
        "c944e753f298-lex.50.50.ruen.s2t.bin",
        "de8af5f87e23-vocab.ruen.spm",
    );
    let enru = files(
        "0ef9a209c5ed-model.enru.intgemm.alphas.bin",
        "3587f93c10c1-lex.50.50.enru.s2t.bin",
        "56ee63e14e8c-vocab.enru.spm",
    );

    memory("before");
    let wasm = std::fs::read(wasm)?;
    let cache = (cache != "-").then_some(Path::new(cache));
    let start = Instant::now();
    let mut engine = Engine::new(&wasm, cache)?;
    println!("start ms\t{:.0}", ms(start));
    drop(wasm);
    memory("engine");

    pair(&mut engine, "ru", "en", &ruen, RU)?;
    if pairs == ["both"] {
        pair(&mut engine, "en", "ru", &enru, EN)?;
    }
    drop(engine);
    memory("dropped");
    Ok(())
}

fn pair(
    engine: &mut Engine,
    from: &str,
    to: &str,
    files: &ModelFiles,
    text: &str,
) -> Result<(), Box<dyn Error>> {
    let sentences: Vec<String> = text.lines().map(String::from).collect();
    let start = Instant::now();
    engine.load(from, to, files)?;
    println!("{from}-{to} load ms\t{:.0}", ms(start));

    let mut times = Vec::new();
    for sentence in &sentences {
        let start = Instant::now();
        engine.translate(from, to, std::slice::from_ref(sentence))?;
        times.push(ms(start));
    }
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let worst = times.iter().copied().fold(0.0, f64::max);
    println!("{from}-{to} first ms\t{:.0}", times[0]);
    println!("{from}-{to} mean ms\t{mean:.0}");
    println!("{from}-{to} worst ms\t{worst:.0}");
    let start = Instant::now();
    engine.translate(from, to, &sentences[..10])?;
    println!("{from}-{to} ten ms\t{:.0}", ms(start));
    memory(&format!("{from}-{to}"));
    Ok(())
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

/// What macOS counts to this process, now and at the most. Elsewhere nothing is printed.
fn memory(when: &str) {
    let process = std::process::id().to_string();
    let Ok(out) = Command::new("/usr/bin/footprint")
        .args(["-f", "bytes", "-p", &process])
        .output()
    else {
        return;
    };
    let out = String::from_utf8_lossy(&out.stdout);
    for (line, name) in [("phys_footprint:", "now"), ("phys_footprint_peak:", "peak")] {
        let found = out.lines().find_map(|l| l.trim().strip_prefix(line));
        let bytes = found.and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok());
        if let Some(bytes) = bytes {
            println!("{when} {name} MB\t{:.0}", bytes / 1_048_576.0);
        }
    }
}
