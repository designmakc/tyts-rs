//! Records from the microphone for 5 seconds, or as many as the first argument says, and prints
//! how long and how loud it was and why it ended. For a person to try the microphone with: the
//! sound is stored nowhere.

use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use tyts_platform::{Access, Microphone, Permission, access, ask_for_microphone};

fn main() {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok());
    let time = Duration::from_secs(seconds.unwrap_or(5));

    println!("access: {:?}", access(Permission::Microphone));
    if access(Permission::Microphone) == Access::NotAsked {
        let (tell, told) = channel();
        ask_for_microphone(move |yes| {
            let _ = tell.send(yes); // no one listens: the minute is over
        });
        match told.recv_timeout(Duration::from_secs(60)) {
            Ok(yes) => println!("allowed: {yes}"),
            Err(_) => return println!("no answer in a minute"),
        }
    }

    let began = Instant::now();
    // The limit is a little further: the end is then our own `finish`.
    let microphone = match Microphone::start(time + Duration::from_secs(1)) {
        Ok(microphone) => microphone,
        Err(e) => return println!("no microphone: {e:?}, after {:?}", began.elapsed()),
    };
    println!("the first sound came after {:?}", began.elapsed());

    let began = Instant::now();
    let mut loudest = 0f32;
    while began.elapsed() < time && microphone.ended().is_none() {
        loudest = loudest.max(microphone.level());
        thread::sleep(Duration::from_millis(50));
    }
    let lasted = began.elapsed();
    let ended = microphone.ended();
    let sound = microphone.finish();
    println!(
        "recorded {:.2} s in {:.2} s, the loudest level {loudest:.3}, ended by itself: {ended:?}",
        sound.len() as f32 / 16_000.0,
        lasted.as_secs_f32(),
    );
}
