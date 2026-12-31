//! Gives the keyboard back between windows of its own, in processes of their own, and tells how
//! soon it is there. Presses nothing. Afterwards the program that was in front is in front.
//!
//! It takes the front for some seconds, so it only starts when nobody has touched the computer
//! for 5 minutes. It looks all the time, and ends as soon as somebody does, or in a minute: it
//! takes the front no more, not even to put back what was there.

#[cfg(target_os = "macos")]
fn main() {
    probe::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("for a Mac");
}

#[cfg(target_os = "macos")]
mod probe {
    use std::io::{BufRead, BufReader, Write, stdin};
    use std::panic::{catch_unwind, resume_unwind};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::ptr::{NonNull, null};
    use std::sync::OnceLock;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSWindow,
        NSWindowStyleMask, NSWorkspace,
    };
    use objc2_application_services::{AXError, AXUIElement};
    use objc2_core_foundation::{CFRetained, CFString};
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize};
    use tyts_platform::{InFront, Permission, access, pointer};

    const LONG: Duration = Duration::from_secs(3);

    fn idle() -> f64 {
        let any = CGEventType(!0);
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, any)
    }

    const NOBODY_FOR: f64 = 300.0;

    /// Ends the probe when it must go on no longer. Nothing here presses a key or moves the
    /// pointer, so the time since the last touch only grows unless somebody is back. The windows
    /// and the other programs go as this unwinds.
    fn goes_on() {
        static BEGAN: OnceLock<Instant> = OnceLock::new();
        let long = BEGAN.get_or_init(Instant::now).elapsed();
        let why = if idle() < NOBODY_FOR {
            "somebody is back"
        } else if long > Duration::from_secs(60) {
            "a minute is over"
        } else {
            return;
        };
        resume_unwind(Box::new(Ends(why)));
    }

    struct Ends(&'static str);

    /// Nothing comes forward then.
    fn is_locked() -> bool {
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        front
            .and_then(|app| app.bundleIdentifier())
            .is_some_and(|id| id.to_string() == "com.apple.loginwindow")
    }

    fn now() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    }

    struct Own {
        app: Retained<NSApplication>,
        window: Retained<NSWindow>,
    }

    impl Own {
        fn new(x: f64) -> Own {
            let main = MainThreadMarker::new().unwrap();
            let app = NSApplication::sharedApplication(main);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            let place = NSRect::new(NSPoint::new(x, 300.0), NSSize::new(300.0, 200.0));
            // SAFETY: not released when closed: it is ours until dropped.
            let window = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    place,
                    NSWindowStyleMask::Titled,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            app.finishLaunching();
            Own { app, window }
        }

        #[allow(deprecated)] // as crates/tyts-app/src/window.rs does
        fn come_forward(&self) {
            goes_on();
            self.window.makeKeyAndOrderFront(None);
            self.app.activateIgnoringOtherApps(true);
        }

        /// Lets the window live until `done`, or for `time`; whether it was done.
        fn until(&self, time: Duration, mut done: impl FnMut() -> bool) -> bool {
            let began = Instant::now();
            loop {
                goes_on(); // before `done` too: it may do more than look
                if done() {
                    return true;
                }
                if began.elapsed() > time {
                    return false;
                }
                // SAFETY: a constant of the framework's.
                let mode = unsafe { NSDefaultRunLoopMode };
                let soon = NSDate::dateWithTimeIntervalSinceNow(0.002);
                let event = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&soon),
                    mode,
                    true,
                );
                if let Some(event) = event {
                    self.app.sendEvent(&event);
                }
            }
        }

        fn hide(&self) {
            goes_on();
            self.window.orderOut(None);
        }
    }

    /// The other program: tells each time its window gets the keyboard. A line sent to it opens
    /// another window over the first, and the next line closes that.
    fn other(x: f64) {
        let own = Own::new(x);
        own.come_forward();
        let (tell, lines) = channel();
        std::thread::spawn(move || {
            for line in stdin().lines().map_while(Result::ok) {
                let _ = tell.send(line);
            }
        });
        let mut second: Option<Own> = None;
        let mut had = false;
        own.until(Duration::from_secs(20), || {
            let has = own.app.isActive() && own.window.isKeyWindow();
            if has && !had {
                println!("{}", now());
            }
            had = has;
            if lines.try_recv().is_ok() {
                match second.take() {
                    Some(second) => second.window.close(),
                    None => {
                        let new = Own::new(x + 40.0);
                        new.window.makeKeyAndOrderFront(None);
                        second = Some(new);
                    }
                }
            }
            false
        });
    }

    fn give_back(to: &InFront) -> bool {
        goes_on();
        to.give_back()
    }

    /// Whether the system says whom it sends the keys to: Tyts pastes nothing otherwise.
    fn receiver_is_known() -> bool {
        let mut value = null();
        // SAFETY: a place for one value, alive for the call; what is put there is ours to release.
        unsafe {
            let system = AXUIElement::new_system_wide();
            system.set_messaging_timeout(0.25);
            let asked = CFString::from_static_str("AXFocusedApplication");
            let error = system.copy_attribute_value(&asked, NonNull::from(&mut value));
            let value = NonNull::new(value.cast_mut()).map(|v| CFRetained::from_raw(v));
            error == AXError::Success && value.is_some()
        }
    }

    struct Other(Child, Receiver<u128>);

    impl Other {
        /// In front when this returns.
        fn new(own: &Own, x: &str) -> (Other, InFront) {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["other", x])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = BufReader::new(child.stdout.take().unwrap()).lines();
            let (tell, told) = channel();
            std::thread::spawn(move || {
                for line in lines.map_while(Result::ok) {
                    let Ok(at) = line.parse() else { break }; // it says why it ended
                    let _ = tell.send(at);
                }
            });
            let other = Other(child, told);
            let has = own.until(LONG, || other.1.try_recv().is_ok());
            assert!(has, "the other program did not come forward");
            let mut front = None;
            own.until(LONG, || {
                front = InFront::now();
                front.is_some()
            });
            (other, front.expect("no one is in front"))
        }
    }

    impl Drop for Other {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Its second window comes or goes.
    fn send(to: &mut ChildStdin) {
        goes_on();
        writeln!(to).unwrap();
    }

    fn card(own: &Own) {
        own.come_forward();
        let ours = || own.app.isActive() && own.window.isKeyWindow();
        assert!(own.until(LONG, ours), "our window did not come forward");
        own.until(LONG, || InFront::now().is_none());
        assert!(InFront::now().is_none());
    }

    pub fn run() {
        if let Err(why) = catch_unwind(probe) {
            match why.downcast::<Ends>() {
                Ok(why) => println!("ended: {}", why.0),
                Err(failed) => resume_unwind(failed),
            }
        }
    }

    fn probe() {
        let mut args = std::env::args().skip(1);
        if args.next().is_some() {
            return other(args.next().unwrap().parse().unwrap());
        }
        goes_on();
        if is_locked() {
            println!("the screen is locked: not run");
            return;
        }
        let own = Own::new(500.0);
        own.until(Duration::from_millis(100), || false);
        let before = InFront::now();
        println!("the pointer is known: {}", pointer().is_some());

        println!("allowed: {:?}", access(Permission::Accessibility));
        println!(
            "whom the keys go to is known: {}, and that very window: {}",
            receiver_is_known(),
            before.as_ref().is_some_and(InFront::has_the_keyboard)
        );
        let (mut first, was) = Other::new(&own, "100");
        println!("known for a window of our own: {}", receiver_is_known());
        for round in 1..=5 {
            card(&own);
            assert!(!was.has_the_keyboard());
            goes_on();
            let (began, at) = (Instant::now(), now());
            let agreed = was.give_back();
            let took = began.elapsed();
            own.hide();
            let told = own.until(LONG, || was.has_the_keyboard());
            let seen = began.elapsed();
            let mut key = None;
            own.until(LONG, || {
                key = first.1.try_recv().ok();
                key.is_some()
            });
            let key = key.map(|key| key.saturating_sub(at));
            println!(
                "{round}: agreed {agreed} in {took:.1?}; has_the_keyboard {told} after {seen:.1?}; \
                 its window has it after {key:?} ms"
            );
        }
        // Its own second window, over the first.
        let mut says = first.0.stdin.take().unwrap();
        for (what, there) in [("has another window", false), ("has closed it", true)] {
            send(&mut says);
            let changed = own.until(LONG, || was.has_the_keyboard() == there);
            println!("the same program {what}, told so: {changed}");
        }
        send(&mut says);
        own.until(LONG, || !was.has_the_keyboard());
        let second = InFront::now().expect("no one is in front");
        println!("the second window is told: {}", second.has_the_keyboard());
        card(&own);
        send(&mut says);
        own.until(Duration::from_millis(300), || false);
        println!("closed, nothing is done: {}", !give_back(&second));
        println!("the first one is still there: {}", give_back(&was));
        own.hide();
        let told = own.until(LONG, || was.has_the_keyboard());
        println!("and gets the keyboard: {told}");

        println!("elsewhere already, nothing is done: {}", !give_back(&was));

        card(&own);
        let (third, its) = Other::new(&own, "900");
        let left = !give_back(&was);
        own.until(Duration::from_millis(300), || false);
        println!("a third one keeps it: {}", left && its.has_the_keyboard());
        drop(third);

        card(&own);
        drop(first);
        own.until(Duration::from_millis(300), || false);
        println!("ended, nothing is done: {}", !give_back(&was));

        let back = before.is_some_and(|before| {
            give_back(&before) && own.until(LONG, || before.has_the_keyboard())
        });
        println!("in front as before: {back}");
    }
}
