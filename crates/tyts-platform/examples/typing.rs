//! Types, pastes and selects in a field of its own: this program again, run as a child. Says what
//! came of it and how long it took. What is on the clipboard is compared, never shown.
//!
//! It takes the front and presses keys for less than a minute, so it only starts when nobody has
//! touched the computer for 5 minutes, and ends as soon as somebody does or the field is not in
//! front any more.

#[cfg(target_os = "macos")]
fn main() {
    if std::env::args().nth(1).as_deref() == Some(field::CHILD) {
        field::run();
    } else {
        probe::run();
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("for a Mac");
}

/// The child: a window with a field. Tells of each change: whether it is in front, what is
/// selected and the text. Told a text and a selection, puts them there.
#[cfg(target_os = "macos")]
mod field {
    use std::io::BufRead;
    use std::sync::mpsc::{TryRecvError, channel};
    use std::time::{Duration, Instant};

    use objc2::{MainThreadMarker, MainThreadOnly, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
        NSEventModifierFlags, NSEventType, NSTextField, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSPoint, NSRange, NSRect, NSSize, NSString, ns_string};

    pub const CHILD: &str = "field";

    pub fn run() {
        let main = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        let place = NSRect::new(NSPoint::new(200.0, 300.0), NSSize::new(500.0, 80.0));
        // SAFETY: the window is kept here, not freed when it closes.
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
        let field = NSTextField::textFieldWithString(ns_string!(""), main);
        field.setFrame(NSRect::new(
            NSPoint::new(20.0, 25.0),
            NSSize::new(460.0, 30.0),
        ));
        window.contentView().unwrap().addSubview(&field);
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)] // the new way asks the program in front to give its place away
        app.activateIgnoringOtherApps(true);
        window.makeFirstResponder(Some(&field));

        let (tell, told) = channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let _ = tell.send(line);
            }
        });
        let began = Instant::now();
        let mut last = String::new();
        while began.elapsed() < Duration::from_secs(58) {
            let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&NSDate::dateWithTimeIntervalSinceNow(0.002)),
                ns_string!("kCFRunLoopDefaultMode"),
                true,
            );
            if let Some(event) = event
                && !is_shortcut(&app, &event)
            {
                app.sendEvent(&event);
            }
            match told.try_recv() {
                Ok(line) => {
                    let mut parts = line.splitn(3, '|');
                    let mut number = || parts.next().unwrap().parse().unwrap();
                    let range = NSRange::new(number(), number());
                    let text = NSString::from_str(parts.next().unwrap());
                    let editor = field.currentEditor().unwrap();
                    editor.setString(&text);
                    editor.setSelectedRange(range);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return,
            }
            let Some(editor) = field.currentEditor() else {
                continue;
            };
            let range = editor.selectedRange();
            let front = app.isActive() && window.isKeyWindow();
            let text = editor.string();
            let now = format!("{front}|{}|{}|{text}", range.location, range.length);
            if now != last {
                println!("{now}");
                last = now;
            }
        }
    }

    /// There is no menu to know ⌘C and ⌘V.
    fn is_shortcut(app: &NSApplication, event: &NSEvent) -> bool {
        let held = event
            .modifierFlags()
            .contains(NSEventModifierFlags::Command);
        if event.r#type() != NSEventType::KeyDown || !held {
            return false;
        }
        let action = match event.keyCode() {
            8 => sel!(copy:),
            9 => sel!(paste:),
            _ => return false,
        };
        // SAFETY: both take the sender alone, and need none.
        unsafe { app.sendAction_to_from(action, None, None) };
        true
    }
}

#[cfg(target_os = "macos")]
mod probe {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::thread::{sleep, spawn};
    use std::time::{Duration, Instant};

    use objc2_app_kit::{NSPasteboard, NSWorkspace};
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use tyts_platform::{
        Desktop, Hook, HookEvent, InFront, Input, Paster, Stroke, Verdict, keyboards, press,
    };

    const AWAY: f64 = 300.0;
    const BACK: u16 = 0x08;
    const ALT: u16 = 0xa4;
    const E: u16 = 0x45;

    fn idle() -> f64 {
        let any = CGEventType(!0);
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::HIDSystemState, any)
    }

    /// What the system takes for held: modifiers and locks.
    fn flags() -> String {
        let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
        format!("{:#x}", flags.0)
    }

    #[derive(Clone, Default, Debug, PartialEq)]
    struct Seen {
        front: bool,
        from: usize,
        len: usize,
        text: String,
    }

    /// The child's field, as it was told last.
    struct Field {
        child: Child,
        tell: Option<ChildStdin>,
        seen: Arc<Mutex<Seen>>,
        /// Somebody pressed something.
        back: Arc<AtomicBool>,
    }

    impl Field {
        fn open(back: Arc<AtomicBool>) -> Field {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .arg(super::field::CHILD)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let seen = Arc::<Mutex<Seen>>::default();
            let its = seen.clone();
            let lines = BufReader::new(child.stdout.take().unwrap()).lines();
            spawn(move || {
                for line in lines.map_while(Result::ok) {
                    let parts: Vec<_> = line.splitn(4, '|').collect();
                    let [front, from, len, text] = parts[..] else {
                        continue;
                    };
                    *its.lock().unwrap() = Seen {
                        front: front == "true",
                        from: from.parse().unwrap(),
                        len: len.parse().unwrap(),
                        text: text.into(),
                    };
                }
                its.lock().unwrap().front = false;
            });
            let tell = child.stdin.take();
            Field {
                child,
                tell,
                seen,
                back,
            }
        }

        fn seen(&self) -> Seen {
            self.seen.lock().unwrap().clone()
        }

        /// Right before every press.
        fn check(&self) {
            assert!(!self.back.load(Ordering::Relaxed), "somebody is back");
            let front = NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .map(|app| app.processIdentifier());
            let its = i32::try_from(self.child.id()).ok();
            let seen = self.seen().front;
            assert!(
                front == its && seen,
                "the field is not in front: {front:?} is, not {its:?}; it says {seen}"
            );
        }

        fn press(&self, keys: &[Stroke]) {
            self.check();
            press(keys).unwrap();
        }

        /// Until the field is so, or for a second.
        fn is(&self, text: &str) -> bool {
            let began = Instant::now();
            while self.seen().text != text && began.elapsed() < Duration::from_secs(1) {
                sleep(Duration::from_millis(1));
            }
            self.seen().text == text
        }

        fn put(&mut self, text: &str, from: usize, len: usize) {
            let tell = self.tell.as_mut().unwrap();
            writeln!(tell, "{from}|{len}|{text}").unwrap();
            assert!(self.is(text));
            sleep(Duration::from_millis(50));
        }
    }

    impl Drop for Field {
        fn drop(&mut self) {
            self.tell = None;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Turns it back, after a panic too.
    struct Caps<'a>(&'a Desktop, bool);

    impl Drop for Caps<'_> {
        fn drop(&mut self) {
            sleep(Duration::from_millis(100));
            if self.0.caps() != self.1 {
                let _ = press(&[Stroke::CapsLock]);
            }
            sleep(Duration::from_millis(100));
            println!("Caps Lock as it was: {}", self.0.caps() == self.1);
        }
    }

    fn hook(tell: Sender<HookEvent>, back: Arc<AtomicBool>) -> Hook {
        let hook = Hook::start(move |event| {
            // Caps Lock may be the probe's own.
            let theirs = match event {
                HookEvent::Input { input, .. } => !matches!(input, Input::Key { vk: 0x14, .. }),
                HookEvent::Pointer { .. } => true,
                _ => false,
            };
            if theirs {
                back.store(true, Ordering::Relaxed);
            }
            let _ = tell.send(event);
            Verdict::Pass
        });
        hook.unwrap()
    }

    /// What the hook told up to `Typed`.
    fn typed(told: &Receiver<HookEvent>) -> Vec<HookEvent> {
        let mut heard = vec![];
        loop {
            match told.recv_timeout(Duration::from_secs(2)).unwrap() {
                HookEvent::Typed { .. } => return heard,
                event => heard.push(event),
            }
        }
    }

    fn again(vk: u16, down: bool) -> Stroke {
        Stroke::Again { vk, down }
    }

    type Things = Vec<Vec<(String, Option<Vec<u8>>)>>;

    fn clipboard() -> Things {
        let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() else {
            return vec![];
        };
        let item = |item: objc2::rc::Retained<objc2_app_kit::NSPasteboardItem>| {
            let data = |t: objc2::rc::Retained<objc2_foundation::NSString>| {
                (t.to_string(), item.dataForType(&t).map(|d| d.to_vec()))
            };
            item.types().iter().map(data).collect()
        };
        items.iter().map(item).collect()
    }

    pub fn run() {
        if idle() < AWAY {
            println!("somebody is at the computer: nothing is done");
            std::process::exit(3);
        }
        // The layouts are the main thread's.
        let desktop = Desktop::start(|| {});
        let ids: Vec<_> = keyboards().into_iter().map(|k| k.id).collect();
        let (ask, asked) = channel::<Sender<InFront>>();
        let work = spawn(move || work(&desktop, &ids, &ask));
        while !work.is_finished() {
            // SAFETY: a constant of the system's.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.02, false);
            // For this thread alone.
            if let Ok(answer) = asked.try_recv() {
                let _ = answer.send(InFront::now().expect("nothing is in front"));
            }
        }
        std::process::exit(if work.join().is_ok() { 0 } else { 1 });
    }

    fn work(desktop: &Desktop, layouts: &[String], ask: &Sender<Sender<InFront>>) {
        let before = clipboard();
        let back = Arc::new(AtomicBool::new(false));
        let (tell, told) = channel();
        let hook = hook(tell, back.clone());
        let mut field = Field::open(back);
        let began = Instant::now();
        while !field.seen().front && began.elapsed() < Duration::from_secs(5) {
            sleep(Duration::from_millis(20));
        }
        sleep(Duration::from_millis(500));

        fix(&field, &told);
        caps_lock(&field, &told, desktop);
        selection(&mut field, ask);
        sleep(Duration::from_millis(200));
        println!("the clipboard is as it was: {}", clipboard() == before);
        drop(hook);
        without_a_hook(&mut field, desktop, layouts);
    }

    fn fix(field: &Field, told: &Receiver<HookEvent>) {
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        for turn in 0..10 {
            field.press(&[Stroke::Text("ghbdtn".into())]);
            assert_eq!(typed(told).len(), 0);
            assert!(field.is("ghbdtn"), "{:?}", field.seen());
            let mut keys = vec![Stroke::Key(BACK); 6];
            keys.push(Stroke::Text("привет".into()));
            field.check();
            let began = Instant::now();
            press(&keys).unwrap();
            let pressed = began.elapsed();
            assert_eq!(typed(told).len(), 0);
            let ended = began.elapsed();
            assert!(field.is("привет"), "{:?}", field.seen());
            println!(
                "{turn}: 6 erased, 6 typed: press {:.1} ms, Typed {:.1} ms, in the field {:.1} ms",
                ms(pressed),
                ms(ended),
                ms(began.elapsed())
            );
            field.press(&vec![Stroke::Key(BACK); 6]);
            typed(told);
            assert!(field.is(""));
        }
        let mut keys = vec![Stroke::Text("x😀".into())];
        for vk in [0x31, 0x32] {
            keys.extend([again(vk, true), again(vk, false)]);
        }
        field.press(&keys);
        let heard = typed(told);
        let replayed = heard
            .iter()
            .filter(|e| matches!(e, HookEvent::Replayed { .. }));
        println!("flags {}", flags());
        println!("text and two keys again: {}", field.is("x😀12"));
        println!("replayed: {} of {}", replayed.count(), heard.len());
    }

    fn caps_lock(field: &Field, told: &Receiver<HookEvent>, desktop: &Desktop) {
        let was = desktop.caps();
        let caps = Caps(desktop, was);
        let began = Instant::now();
        field.press(&[Stroke::CapsLock]);
        println!("Caps Lock: pressed in {:?}", began.elapsed());
        println!("the hook told: {:?}", typed(told));
        sleep(Duration::from_millis(150));
        println!("turned: {}", desktop.caps() != was);
        println!("then: {:?}", told.try_iter().collect::<Vec<_>>());
        drop(caps);
        told.try_iter().for_each(drop);
    }

    fn selection(field: &mut Field, ask: &Sender<Sender<InFront>>) {
        let paster = Paster::start().unwrap();
        field.check();
        let (answer, answered) = channel();
        ask.send(answer).unwrap();
        let window = answered.recv().unwrap();
        field.put("a ghbdtn b", 2, 6);
        for (had, new) in [("ghbdtn", "привет"), ("привет", "ghbdtn")] {
            field.check();
            let began = Instant::now();
            let was = paster
                .selected_in(&window)
                .unwrap()
                .expect("nothing is selected");
            println!("selection: {} in {:?}", was.text() == had, began.elapsed());
            field.check();
            let began = Instant::now();
            let again = paster.replace(new, &was);
            println!("replaced: {again:?} in {:?}", began.elapsed());
            println!("the field is right: {}", field.is(&format!("a {new} b")));
            sleep(Duration::from_millis(100));
            let seen = field.seen();
            println!(
                "selected again: {}, flags {}",
                (seen.from, seen.len) == (2, 6),
                flags()
            );
        }
        field.put("a ghbdtn b", 3, 0);
        field.check();
        let began = Instant::now();
        let selection = paster.selected_in(&window);
        println!(
            "nothing selected: {} in {:?}",
            matches!(selection, Ok(None)),
            began.elapsed()
        );
    }

    /// The end of a press reaches the program, and must change nothing there: not even an accent
    /// that waits for its letter.
    fn without_a_hook(field: &mut Field, desktop: &Desktop, layouts: &[String]) {
        field.put("", 0, 0);
        for _ in 0..3 {
            field.press(&[]);
        }
        sleep(Duration::from_millis(200));
        println!(
            "the end alone types nothing: {}",
            field.seen().text.is_empty()
        );

        let has_accents = |id: &&String| id.ends_with(".ABC") || id.ends_with(".US");
        let Some(latin) = layouts.iter().find(has_accents) else {
            println!("no layout with accents");
            return;
        };
        let _back = Layout(desktop, desktop.keyboard());
        turn_to(desktop, latin);
        if desktop.keyboard().as_ref() == Some(latin) {
            for ends in [0, 3] {
                field.put("", 0, 0);
                let accent = [
                    again(ALT, true),
                    again(E, true),
                    again(E, false),
                    again(ALT, false),
                ];
                field.press(&accent);
                for _ in 0..ends {
                    field.press(&[]);
                }
                sleep(Duration::from_millis(100));
                field.press(&[again(E, true), again(E, false)]);
                println!("an accent and {ends} more ends: {}", field.is("é"));
            }
        }
    }

    fn turn_to(desktop: &Desktop, id: &str) {
        desktop.switch_to(desktop.front().0, id);
        sleep(Duration::from_millis(500));
    }

    /// Turns the layout back, after a panic too.
    struct Layout<'a>(&'a Desktop, Option<String>);

    impl Drop for Layout<'_> {
        fn drop(&mut self) {
            if let Some(was) = &self.1 {
                turn_to(self.0, was);
                println!("the layout is as it was: {}", self.0.keyboard() == self.1);
            }
        }
    }
}
