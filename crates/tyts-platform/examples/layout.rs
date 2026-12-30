//! In a window of its own: which fields are passwords, how soon each layout is on, whether the
//! full screen is seen, and what watching costs. Types nothing. Afterwards the layout and the
//! program in front are as they were.
//!
//! It takes the front for less than a minute, so it only starts when nobody has touched the
//! computer for 5 minutes, and ends as soon as somebody does.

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
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
        NSBackingStoreType, NSEventMask, NSRunningApplication, NSScreen, NSSecureTextField,
        NSTextField, NSWindow, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSSize};
    use tyts_platform::{Desktop, FieldKind, ask_field, keyboards};

    const AWAY: f64 = 300.0;
    const WATCHED: Duration = Duration::from_secs(20);

    fn idle() -> f64 {
        let any = CGEventType(!0);
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, any)
    }

    /// What is put back at the end, a panic too.
    struct Before {
        app: Option<Retained<NSRunningApplication>>,
        layout: Option<String>,
        desktop: Desktop,
        own: NSRetainedApp,
    }

    struct NSRetainedApp(Retained<NSApplication>);

    impl NSRetainedApp {
        /// Lets the window live until `done`, or for `time`; whether it was done.
        fn until(&self, time: Duration, mut done: impl FnMut() -> bool) -> bool {
            let start = Instant::now();
            while !done() {
                if start.elapsed() > time {
                    return false;
                }
                assert!(idle() > AWAY, "somebody is back: the probe ends");
                let soon = NSDate::dateWithTimeIntervalSinceNow(0.005);
                let event = self.0.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&soon),
                    objc2_foundation::ns_string!("kCFRunLoopDefaultMode"),
                    true,
                );
                if let Some(event) = event {
                    self.0.sendEvent(&event);
                }
            }
            true
        }
    }

    impl Drop for Before {
        fn drop(&mut self) {
            use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
            let rest = || {
                for _ in 0..20 {
                    // SAFETY: a constant of the system's.
                    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.02, false);
                }
            };
            if let Some(layout) = &self.layout {
                self.desktop.switch_to(self.desktop.front().0, layout);
                rest();
            }
            println!(
                "the layout is as before: {}",
                self.desktop.keyboard() == self.layout
            );
            if let Some(app) = &self.app {
                app.activateWithOptions(NSApplicationActivationOptions::empty());
                rest();
                let front = i32::try_from(self.desktop.front().0);
                println!(
                    "the program is as before: {}",
                    front == Ok(app.processIdentifier())
                );
            }
        }
    }

    pub fn run() {
        let idle = idle();
        println!("nobody here for {idle:.0} s");
        if idle < AWAY {
            println!("too soon: nothing is done");
            return;
        }
        let main = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(main);
        let desktop = Desktop::start(|| {});
        // Only the system tells this one of a switch.
        let other = Desktop::start(|| {});
        let before = Before {
            app: NSWorkspace::sharedWorkspace().frontmostApplication(),
            layout: desktop.keyboard(),
            desktop,
            own: NSRetainedApp(app.clone()),
        };
        let (own, desktop) = (&before.own, &before.desktop);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();

        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        let make = |place, style| {
            // SAFETY: the window is kept here, not freed when it closes.
            unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    place,
                    style,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            }
        };
        let window = make(rect(200.0, 200.0, 400.0, 140.0), NSWindowStyleMask::Titled);
        let plain =
            NSTextField::initWithFrame(NSTextField::alloc(main), rect(20.0, 80.0, 360.0, 24.0));
        let secret = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(main),
            rect(20.0, 30.0, 360.0, 24.0),
        );
        let content = window.contentView().unwrap();
        content.addSubview(&plain);
        content.addSubview(&secret);
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)] // the new one asks the program in front, which need not agree
        app.activateIgnoringOtherApps(true);
        let pid = u64::from(std::process::id());
        let in_front = own.until(Duration::from_secs(3), || desktop.front().0 == pid);
        println!("in front: {in_front}, {:?}", desktop.front().1);
        assert!(in_front);

        let asked = || {
            let (tell, told) = channel();
            let start = Instant::now();
            ask_field(move |kind| {
                let _ = tell.send((kind, start.elapsed()));
            });
            let mut answer = None;
            own.until(Duration::from_secs(3), || {
                answer = told.try_recv().ok();
                answer.is_some()
            });
            answer
        };
        for (name, field, expected) in [
            ("plain", &*plain, FieldKind::Plain),
            ("password", &**secret, FieldKind::Password),
            ("plain again", &*plain, FieldKind::Plain),
        ] {
            window.makeFirstResponder(Some(field));
            own.until(Duration::from_millis(300), || false);
            let answer = asked();
            println!(
                "{name} field: {answer:?}, right: {}",
                answer.is_some_and(|a| a.0 == expected)
            );
        }

        desktop.switch_to(pid + 1, "com.apple.keylayout.ABC");
        own.until(Duration::from_millis(300), || false);
        println!(
            "not for another program: {}",
            desktop.keyboard() == before.layout
        );
        for keyboard in keyboards().iter().chain(&keyboards()) {
            let start = Instant::now();
            desktop.switch_to(pid, &keyboard.id);
            let is = |desktop: &Desktop| desktop.keyboard().as_ref() == Some(&keyboard.id);
            let on = own.until(Duration::from_secs(2), || is(desktop));
            let (on_in, told) = (
                start.elapsed(),
                own.until(Duration::from_secs(2), || is(&other)),
            );
            println!(
                "{}: {on} in {on_in:?}; told by the system: {told} in {:?}",
                keyboard.id,
                start.elapsed()
            );
        }

        println!("full screen with a small window: {}", desktop.full_screen());
        let screen = NSScreen::mainScreen(main).unwrap().frame();
        let large = make(screen, NSWindowStyleMask::Borderless);
        large.orderFrontRegardless();
        let seen = own.until(Duration::from_secs(3), || desktop.full_screen());
        large.orderOut(None);
        let gone = own.until(Duration::from_secs(3), || !desktop.full_screen());
        println!("a window over the screen: seen {seen}, gone {gone}");

        drop(other);
        window.orderOut(None);
        let (start, used) = (Instant::now(), cpu());
        // Without the window's own loop, which costs more than what is measured.
        while start.elapsed() < WATCHED && self::idle() > AWAY {
            use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
            // SAFETY: a constant of the system's.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 1.0, false);
        }
        let share = (cpu() - used).as_secs_f64() / start.elapsed().as_secs_f64() * 100.0;
        println!(
            "watching takes {share:.3} % of one core over {:?}",
            start.elapsed()
        );
    }

    /// Of all the threads of this program so far.
    fn cpu() -> Duration {
        const PROCESS_CPUTIME: i32 = 12;
        unsafe extern "C" {
            fn clock_gettime_nsec_np(clock: i32) -> u64;
        }
        // SAFETY: takes a number, only asks the system.
        Duration::from_nanos(unsafe { clock_gettime_nsec_np(PROCESS_CPUTIME) })
    }
}
