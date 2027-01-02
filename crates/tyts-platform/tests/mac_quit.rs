//! ⌘Q and the end of the program on a Mac, and the windows ⌘H leaves. No window is shown.
//!
//! The program starts itself where it is to end.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--menu") => {
            mac::quit_in_a_menu_only_asks();
            println!("alive");
        }
        Some("--event") => mac::ends_by_an_event(),
        Some("--panic") => mac::ends_after_a_panic(),
        _ => {
            mac::without_a_delegate_or_with_its_own_answer_nothing_is_taken();
            // A program that ends here would end well, and the tests with it.
            assert_eq!(mac::told_by("--menu"), "alive\n");
            mac::a_window_over_the_others_is_not_hidden();
            assert_eq!(mac::told_by("--event"), "ended\n");
            assert_eq!(mac::told_by("--panic"), "asked\nended\n");
            println!("mac_quit: ok");
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::Cell;
    use std::process::Command;
    use std::ptr::NonNull;
    use std::rc::Rc;
    use std::thread;
    use std::time::Duration;

    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
        NSApplicationTerminateReply, NSBackingStoreType, NSMenu, NSMenuItem, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventSendOptions, NSNotification, NSObject,
        NSObjectProtocol, NSPoint, NSRect, NSSize, ns_string,
    };
    use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, WindowHandle};
    use tyts_platform::{float_over, on_quit};

    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and there is no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        /// As winit's: it does not say whether the program may end.
        struct Silent;

        // SAFETY: the protocol asks nothing more.
        unsafe impl NSObjectProtocol for Silent {}

        // SAFETY: the method is as the protocol has it.
        unsafe impl NSApplicationDelegate for Silent {
            #[unsafe(method(applicationWillTerminate:))]
            fn will_end(&self, _: &NSNotification) {
                println!("ended");
            }
        }
    );

    define_class!(
        // SAFETY: as above.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        struct Decides;

        // SAFETY: as above.
        unsafe impl NSObjectProtocol for Decides {}

        // SAFETY: as above.
        unsafe impl NSApplicationDelegate for Decides {
            #[unsafe(method(applicationShouldTerminate:))]
            fn may_end(&self, _: &NSApplication) -> NSApplicationTerminateReply {
                NSApplicationTerminateReply::TerminateCancel
            }
        }
    );

    fn main_thread() -> MainThreadMarker {
        MainThreadMarker::new().unwrap()
    }

    fn app() -> Retained<NSApplication> {
        let app = NSApplication::sharedApplication(main_thread());
        app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        app
    }

    /// The application only knows it weakly.
    fn with_silent(app: &NSApplication) -> Retained<Silent> {
        // SAFETY: NSObject's own `init`.
        let silent: Retained<Silent> = unsafe { msg_send![Silent::alloc(main_thread()), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*silent)));
        silent
    }

    /// As the one Slint makes.
    fn press_quit() {
        let main = main_thread();
        let menu = NSMenu::new(main);
        // SAFETY: the action is NSApplication's.
        let quit = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(main),
                ns_string!("Quit"),
                Some(sel!(terminate:)),
                ns_string!("q"),
            )
        };
        menu.addItem(&quit);
        menu.performActionForItemAtIndex(0);
    }

    pub fn without_a_delegate_or_with_its_own_answer_nothing_is_taken() {
        let app = app();
        assert!(!on_quit(|| panic!("not taken")));
        // SAFETY: NSObject's own `init`.
        let decides: Retained<Decides> = unsafe { msg_send![Decides::alloc(main_thread()), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*decides)));
        assert!(!on_quit(|| panic!("not taken")));
        press_quit();
        app.setDelegate(None);
        assert!(!thread::spawn(|| on_quit(|| ())).join().unwrap());
    }

    /// The delegate is there first, as with winit.
    pub fn quit_in_a_menu_only_asks() {
        let app = app();
        let silent = with_silent(&app);
        let asked = Rc::new(Cell::new(0));
        let count = |by: u32| {
            let asked = Rc::clone(&asked);
            on_quit(move || asked.set(asked.get() + by))
        };
        assert!(count(1));
        press_quit();
        press_quit();
        assert_eq!(asked.get(), 2);
        // The last one counts.
        assert!(count(10));
        press_quit();
        assert_eq!(asked.get(), 12);
        let delegate = app.delegate().unwrap();
        assert!(std::ptr::addr_eq(&*delegate, &*silent));
    }

    struct Handle<'a>(&'a NSWindow);

    impl HasWindowHandle for Handle<'_> {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = self.0.contentView().ok_or(HandleError::Unavailable)?;
            let handle = AppKitWindowHandle::new(NonNull::from(&*view).cast());
            // SAFETY: the view is the window's, which is borrowed as long as the handle.
            Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
        }
    }

    pub fn a_window_over_the_others_is_not_hidden() {
        let main = main_thread();
        // SAFETY: a window of the test's own, let go by its `Retained` alone.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(50.0, 20.0)),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                true,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        assert!(window.canHide());
        float_over(&Handle(&window));
        assert!(!window.canHide());
    }

    /// What this program said when started so; it must have ended by itself, and well.
    pub fn told_by(argument: &str) -> String {
        let program = std::env::current_exe().unwrap();
        let out = Command::new(program).arg(argument).output().unwrap();
        let told = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{argument}: {}, {told:?}", out.status);
        told
    }

    /// Runs the program until it ends; not longer than 10 s.
    fn lives(app: &NSApplication) {
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(10));
            std::process::exit(3);
        });
        app.run();
    }

    /// As at a logout, but from itself: from another program the system would ask the person.
    pub fn ends_by_an_event() {
        let app = app();
        let _silent = with_silent(&app);
        assert!(on_quit(|| println!("asked")));
        app.finishLaunching();
        let (class, quit) = (u32::from_be_bytes(*b"aevt"), u32::from_be_bytes(*b"quit"));
        let to = NSAppleEventDescriptor::currentProcessDescriptor();
        // SAFETY: the types are those of the method: two codes of four letters, a descriptor, and
        // two numbers, of which the system makes the first.
        let event: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![
                objc2::class!(NSAppleEventDescriptor),
                appleEventWithEventClass: class,
                eventID: quit,
                targetDescriptor: &*to,
                returnID: -1_i16,
                transactionID: 0_i32,
            ]
        };
        let sent = event.sendEventWithOptions_timeout_error(NSAppleEventSendOptions::NoReply, 5.0);
        assert!(sent.is_ok());
        lives(&app);
    }

    pub fn ends_after_a_panic() {
        let app = app();
        let _silent = with_silent(&app);
        assert!(on_quit(|| {
            println!("asked");
            panic!("as the test wants");
        }));
        press_quit();
        std::process::exit(3);
    }
}
