//! Prints the codes of the keys pressed for 20 seconds and keeps F8 from the programs.
//! For a person to try the hook with: what they type is shown here and stored nowhere.

use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use tyts_platform::{Hook, HookEvent, Input, Permission, Verdict, access};

const F8: u16 = 0x77;

fn main() {
    println!("access: {:?}", access(Permission::Accessibility));
    println!("listening for 20 seconds; F8 is kept");
    // Printing may wait for whoever reads it. It has a thread of its own: neither typing nor
    // the end of the 20 seconds waits with it.
    let (heard, hears) = channel();
    thread::spawn(move || {
        for event in hears {
            println!("{event:x?}");
        }
    });
    let hook = Hook::start(move |event| {
        let _ = heard.send(event);
        match event {
            HookEvent::Input {
                input: Input::Key { vk: F8, .. },
                ..
            } => Verdict::Take,
            _ => Verdict::Pass,
        }
    });
    match hook {
        Ok(_hook) => thread::sleep(Duration::from_secs(20)),
        Err(e) => println!("no hook: {e:?}"),
    }
}
