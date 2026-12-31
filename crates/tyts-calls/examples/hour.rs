//! How long a synthetic call takes to transcribe, and how much memory. On a Mac:
//! cargo run --release -p tyts-calls --example hour -- <minutes>
//! Alone: the call is made by another process of the same program, so that its memory is not counted.

#[cfg(target_os = "macos")]
#[path = "../tests/talk/mod.rs"]
mod talk;

#[cfg(target_os = "macos")]
fn main() {
    use std::path::Path;
    use std::process::Command;
    use std::time::Instant;

    use tyts_calls::{Calls, transcribe};
    use tyts_core::Lang;
    use tyts_speech::Speech;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let minutes = args.first().and_then(|m| m.parse().ok()).unwrap_or(10);
    if let Some(folder) = args.get(1) {
        talk::record(&Calls::new(folder.into()), minutes, talk::ECHO);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calls");
    let this = std::env::current_exe().unwrap();
    let made = Command::new(this)
        .arg(minutes.to_string())
        .arg(&folder)
        .status();
    assert!(made.unwrap().success());

    let memory = |when: &str| {
        let pid = std::process::id().to_string();
        let out = Command::new("/usr/bin/footprint")
            .args(["-p", &pid])
            .output()
            .unwrap();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if line.contains("phys_footprint") {
                println!("{when}: {}", line.trim());
            }
        }
    };
    let calls = Calls::new(folder);
    let id = calls.list()[0].id.clone();
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    let speech = Speech::load(&models, 4).unwrap();
    memory("loaded");
    let start = Instant::now();
    let (mut last, mut longest) = (Instant::now(), 0.0f64);
    let among = [Lang::Ru, Lang::Uk, Lang::En];
    let end = transcribe(&calls, &id, &speech, &among, &[], str::to_owned, |_| {
        longest = longest.max(last.elapsed().as_secs_f64());
        last = Instant::now();
        true
    });
    println!(
        "{end:?}: {:.0} s for {:.0} s of a call",
        start.elapsed().as_secs_f64(),
        talk::seconds(&calls, &id)
    );
    println!(
        "longest between two go_on: {longest:.1} s; lines: {}",
        calls.lines(&id).unwrap().len()
    );
    memory("done");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
