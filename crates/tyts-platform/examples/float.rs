//! A strip made by `float_over`, over a full-screen window of another program: this one again, run
//! as a child. Says whether the strip is seen there and who has the keyboard. Types nothing.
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
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
        NSBackingStoreType, NSColor, NSEventMask, NSRunningApplication, NSScreen, NSWindow,
        NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSSize};
    use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, WindowHandle};
    use tyts_platform::{Desktop, float_over, screens};

    const AWAY: f64 = 300.0;
    const CHILD: &str = "full-screen";

    fn idle() -> f64 {
        let any = CGEventType(!0);
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, any)
    }

    struct Handle<'a>(&'a NSWindow);

    impl HasWindowHandle for Handle<'_> {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = self.0.contentView().ok_or(HandleError::Unavailable)?;
            let handle = AppKitWindowHandle::new(std::ptr::NonNull::from(&*view).cast());
            // SAFETY: the view is the window's, which is borrowed as long as the handle.
            Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
        }
    }

    /// Lets the windows live until `done`, or for `time`; whether it was done.
    fn until(app: &NSApplication, time: Duration, mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > time {
                return false;
            }
            assert!(idle() > AWAY, "somebody is back: the probe ends");
            let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&NSDate::dateWithTimeIntervalSinceNow(0.01)),
                objc2_foundation::ns_string!("kCFRunLoopDefaultMode"),
                true,
            );
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        }
        true
    }

    fn window(
        main: MainThreadMarker,
        place: NSRect,
        style: NSWindowStyleMask,
    ) -> Retained<NSWindow> {
        // SAFETY: the window is kept by the caller, not freed when it closes.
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
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    /// Ends the child and gives the front back, after a panic too.
    struct After(Child, Option<Retained<NSRunningApplication>>);

    impl Drop for After {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            if let Some(app) = &self.1 {
                app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
    }

    pub fn run() {
        if idle() < AWAY {
            println!("somebody was here {:.0} s ago: nothing is done", idle());
            return;
        }
        let main = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(main);
        if std::env::args().nth(1).as_deref() == Some(CHILD) {
            return fill_the_screen(main, &app);
        }
        // As Tyts is: not in the Dock.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        println!("screens: {:?}", screens());

        let before = NSWorkspace::sharedWorkspace().frontmostApplication();
        let front = || {
            let app = NSWorkspace::sharedWorkspace().frontmostApplication();
            app.map(|app| app.processIdentifier())
        };
        let was = front();
        let wide = NSScreen::mainScreen(main).unwrap().frame().size.width;
        let place = rect((wide - 360.0) / 2.0, 100.0, 360.0, 44.0);
        let strip = window(main, place, NSWindowStyleMask::Borderless);
        float_over(&Handle(&strip));
        let content = strip.contentView().unwrap();
        println!(
            "a layer: {}",
            content.layer().is_some_and(|l| l.cornerRadius() == 8.0)
        );
        strip.orderFrontRegardless();
        let seen = || {
            strip.isOnActiveSpace()
                && strip
                    .occlusionState()
                    .contains(NSWindowOcclusionState::Visible)
        };
        println!("seen: {}", until(&app, Duration::from_secs(2), seen));
        println!(
            "the front is as before: {}",
            front() == was && !strip.isKeyWindow()
        );

        let desktop = Desktop::start(|| {});
        let child = Command::new(std::env::current_exe().unwrap())
            .arg(CHILD)
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let after = After(child, before);
        let full = until(&app, Duration::from_secs(12), || {
            front() == Some(pid) && desktop.full_screen()
        });
        println!("another program on the full screen: {full}");
        until(&app, Duration::from_secs(1), || false);
        println!("the strip is seen over it: {}", seen());
        println!(
            "it keeps the front: {}",
            front() == Some(pid) && !strip.isKeyWindow()
        );
        strip.orderOut(None);
        drop(after);
        let back = until(&app, Duration::from_secs(5), || front() == was);
        println!("the program is as before: {back}");
    }

    fn fill_the_screen(main: MainThreadMarker, app: &NSApplication) {
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable;
        let window = window(main, rect(200.0, 200.0, 600.0, 400.0), style);
        window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
        window.setBackgroundColor(Some(&NSColor::grayColor()));
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)] // the new one asks the program in front, which need not agree
        app.activateIgnoringOtherApps(true);
        window.toggleFullScreen(None);
        // The parent ends it sooner.
        until(app, Duration::from_secs(20), || false);
    }
}
