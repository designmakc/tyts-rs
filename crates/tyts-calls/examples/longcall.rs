//! A call as long as a real one goes through the recorder and is transcribed. No device is opened: the sound is that
//! of `talk`, given as a device would, in its own time. On a Mac, with TYTS_RS_HOME set to an empty folder, each of
//! these is a process of its own, so that the memory is that of one work:
//! cargo run --release -p tyts-calls --example longcall -- make <minutes>
//! ... record
//! ... compare
//! ... transcribe

#[cfg(target_os = "macos")]
#[path = "../tests/talk/check.rs"]
mod check;
#[cfg(target_os = "macos")]
#[path = "../tests/talk/mod.rs"]
mod talk;

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc::{SyncSender, channel};
    use std::sync::{Arc, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};

    use tyts_calls::{
        Calls, Ended, Kind, NoSource, Recorded, Recorder, Sound, Track, TrackReader, Wanted,
        transcribe,
    };
    use tyts_core::{Lang, calls_dir};
    use tyts_speech::{RATE, Speech};

    use crate::check::measure;
    use crate::talk::{ECHO, Turn, record};

    /// As the devices give it.
    const PORTION: Duration = Duration::from_millis(200);
    const SIDES: [Track; 2] = [Track::Microphone, Track::Computer];

    pub fn main() {
        assert!(std::env::var_os("TYTS_RS_HOME").is_some(), "a home apart");
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["make", minutes] => make(minutes.parse().unwrap()),
            ["record"] => record_it(),
            ["compare"] => {
                for track in SIDES {
                    compare(&Calls::new(calls_dir().unwrap()), track);
                }
            }
            ["transcribe"] => transcribe_it(),
            _ => panic!("make <minutes>, record, compare or transcribe"),
        }
    }

    /// Beside the calls: what is to be heard, and the turns in it.
    fn source() -> PathBuf {
        calls_dir().unwrap().with_file_name("source")
    }

    fn make(minutes: u64) {
        let (_, turns, answers) = record(&Calls::new(source()), minutes, ECHO);
        for (name, turns) in [("turns", turns), ("answers", answers)] {
            let line = |t: &Turn| format!("{}\t{}\t{}\t{}\n", t.who as u8, t.start, t.end, t.text);
            let lines: String = turns.iter().map(line).collect();
            fs::write(source().join(name), lines).unwrap();
        }
    }

    fn turns(name: &str) -> Vec<Turn> {
        let lines = fs::read_to_string(source().join(name)).unwrap();
        let turn = |line: &'static str| {
            let parts: Vec<&'static str> = line.split('\t').collect();
            Turn {
                who: SIDES[parts[0].parse::<usize>().unwrap()],
                start: parts[1].parse().unwrap(),
                end: parts[2].parse().unwrap(),
                text: parts[3],
            }
        };
        String::leak(lines).lines().map(turn).collect()
    }

    fn open(calls: &Calls, track: Track) -> TrackReader {
        let id = &calls.list()[0].id;
        TrackReader::open(&calls.track(id, track).unwrap()).unwrap()
    }

    fn record_it() {
        let length = open(&Calls::new(source()), SIDES[0]).length();
        let calls = Arc::new(Calls::new(calls_dir().unwrap()));
        assert!(calls.list().is_empty(), "the home is not empty");
        // The two devices are of one clock.
        let zero = Arc::new(OnceLock::<Instant>::new());
        let clock = Arc::clone(&zero);
        let device = move |track: Track, to: SyncSender<Sound>| {
            let zero = *clock.get_or_init(Instant::now);
            thread::spawn(move || {
                let mut heard = open(&Calls::new(source()), track);
                let mut from = Duration::ZERO;
                while from < length {
                    let samples = heard.read(from, PORTION).unwrap();
                    // It is given when the last of it has sounded.
                    let at = zero + from;
                    from += PORTION;
                    thread::sleep((zero + from).saturating_duration_since(Instant::now()));
                    if to.try_send(Sound::Heard { at, samples }).is_err() {
                        println!("{track:?}: a portion at {from:?} was not taken");
                    }
                }
                // A device goes on until it is closed.
                loop {
                    thread::park();
                }
            });
            Ok::<_, NoSource>(())
        };
        let (tell, told) = channel();
        let wanted = Wanted {
            number: 1,
            kind: Kind::Call,
            title: Some("synthetic".into()),
            app: None,
        };
        let recorder = Recorder::start(
            Arc::clone(&calls),
            wanted,
            Lang::En,
            device,
            |sound| sound,
            || None,
            move |_, what| {
                let _ = tell.send(what);
            },
        );
        let begun = Instant::now();
        while zero.get().is_none() {
            thread::sleep(Duration::from_millis(1));
        }
        let zero = *zero.get().unwrap();
        // A little more than there is: the last portion is on its way still.
        let end = zero + length + PORTION;
        let mut minute = 0;
        while Instant::now() < end {
            let next = begun + Duration::from_secs(minute * 60);
            if Instant::now() >= next {
                look(&format!("{minute} min"));
                minute += 1;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let asked = begun.elapsed();
        recorder.stop();
        let mut heard = [0; 2];
        let ended = loop {
            match told.recv().unwrap() {
                Recorded::Heard(track) => heard[track as usize] += 1,
                Recorded::Ended(ended) => break ended,
                Recorded::Began { .. } => {}
                other => println!("{other:?}"),
            }
        };
        let Ended::Saved { why, .. } = ended else {
            panic!("not saved: {ended:?}");
        };
        look("saved");
        println!("ended: {why:?}; told of somebody heard, seconds: {heard:?}");
        println!(
            "between the start and the stop, s: {:.3}",
            asked.as_secs_f64()
        );
    }

    /// The whole of a side against what was given: nothing lost, nothing moved.
    fn compare(calls: &Calls, track: Track) {
        let (mut given, mut got) = (open(&Calls::new(source()), track), open(calls, track));
        println!(
            "{track:?}: {:.3} s, given {:.3} s",
            got.length().as_secs_f64(),
            given.length().as_secs_f64()
        );
        let rate = u64::from(RATE);
        let samples = |time: Duration| (time.as_secs_f64() * rate as f64).round() as i64;
        let time = |samples: i64| Duration::from_secs_f64(samples as f64 / rate as f64);
        let around = (rate / 10) as i64;
        let count = rate as i64;
        let (mut at, mut other, mut moves) = (0, 0, Vec::<(i64, i64)>::new());
        let mut last = 0;
        while at < samples(given.length()) {
            let piece = given.read(time(at), time(count)).unwrap();
            if piece.iter().any(|s| s.abs() > 0.01) {
                let from = (at + last - around).max(0);
                let there = got.read(time(from), time(count + 2 * around)).unwrap();
                let place = there.windows(piece.len()).position(|w| {
                    // On the disk a sample is a whole number: it may be rounded the other way.
                    w.iter()
                        .zip(&piece)
                        .all(|(a, b)| (a - b).abs() < 1.5 / 32_768.0)
                });
                match place.map(|place| from + place as i64 - at) {
                    Some(by) => {
                        if moves.last().is_none_or(|(_, last)| *last != by) {
                            moves.push((at / count, by));
                        }
                        last = by;
                    }
                    None => other += 1,
                }
            }
            at += count;
        }
        let least = moves.iter().map(|(_, by)| *by).min();
        let most = moves.iter().map(|(_, by)| *by).max();
        println!(
            "  seconds not found sample for sample: {other}; its place moved {} times, by {least:?} to {most:?} samples",
            moves.len().saturating_sub(1)
        );
    }

    fn transcribe_it() {
        let calls = Calls::new(calls_dir().unwrap());
        let call = calls.list().remove(0);
        let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
        let start = Instant::now();
        let speech = Speech::load(&models, 4).unwrap();
        println!("loaded in {:.1} s", start.elapsed().as_secs_f64());
        look("loaded");
        let start = Instant::now();
        let (mut last, mut longest) = (Instant::now(), 0.0f64);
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
                longest = longest.max(last.elapsed().as_secs_f64());
                last = Instant::now();
                if share == 1.0 {
                    draft = calls.draft(&call.id).unwrap();
                }
                true
            },
        );
        println!(
            "{end:?}: {:.0} s for {:.0} s of a call; longest between two go_on {longest:.1} s",
            start.elapsed().as_secs_f64(),
            call.seconds
        );
        look("transcribed");
        let lines = calls.lines(&call.id).unwrap();
        println!("lines: {}", lines.len());
        let of = measure(&turns("turns"), &turns("answers"), &draft.unwrap(), &lines);
        println!(
            "turns lost {}, at a wrong time {}; words missed {} of {}; not mine {} of {}; answers heard {}",
            of.lost.len(),
            of.late.len(),
            of.missed,
            of.all,
            of.not_mine,
            of.my_side,
            of.heard
        );
    }

    /// The memory of this process and the time of the processor it has had.
    fn look(when: &str) {
        let pid = std::process::id().to_string();
        let told = |program: &str, args: &[&str]| {
            let out = Command::new(program).args(args).output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let memory: Vec<String> = told("/usr/bin/footprint", &["-p", &pid])
            .lines()
            .filter(|line| line.contains("phys_footprint"))
            .map(|line| line.trim().to_string())
            .collect();
        let time = told("/bin/ps", &["-o", "time=", "-p", &pid]);
        println!("{when}: {}; processor {}", memory.join(", "), time.trim());
    }
}
