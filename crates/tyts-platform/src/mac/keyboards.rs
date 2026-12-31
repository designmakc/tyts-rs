//! Input sources (Carbon's TIS, which lives on the main thread alone) and the program in front.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{NonNull, null};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, sel};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidActivateApplicationNotification};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType, CGRect, ConcreteType,
};
use objc2_core_graphics::{CGEventFlags, CGEventSource, CGEventSourceStateID};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior, NSString,
};

use super::keycodes::vk_of;
use super::paste::{Seen, screens, windows};
use super::screens::below_the_cameras;
use crate::SystemKeyboard;
use crate::keyboards::{Latest, language, typed};

/// How often the windows are looked at: no one tells that one has begun to fill the screen.
const LOOK: Duration = Duration::from_secs(1);
/// The key codes that may type something: Enter and Tab are the only others among them.
const TYPING: std::ops::RangeInclusive<u16> = 0..=50;
const SHIFT: u32 = 2;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyInputSourceID: &'static CFString;
    static kTISPropertyLocalizedName: &'static CFString;
    static kTISPropertyInputSourceLanguages: &'static CFString;
    static kTISPropertyInputSourceIsSelectCapable: &'static CFString;
    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
    static kTISNotifySelectedKeyboardInputSourceChanged: &'static CFString;
    static kTISNotifyEnabledKeyboardInputSourcesChanged: &'static CFString;

    fn TISCreateInputSourceList(
        properties: *const CFDictionary,
        installed_too: u8,
    ) -> *const CFArray<CFType>;
    fn TISCopyCurrentKeyboardInputSource() -> *const CFType;
    fn TISGetInputSourceProperty(source: &CFType, key: &CFString) -> *const CFType;
    fn TISSelectInputSource(source: &CFType) -> i32;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const u8,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead: *mut u32,
        most: usize,
        length: *mut usize,
        typed: *mut u16,
    ) -> i32;
}

/// An input source, on the main thread.
struct Source(CFRetained<CFType>);

impl Source {
    /// Those the person has added.
    fn all(_main: MainThreadMarker) -> Vec<Source> {
        // SAFETY: no filter; the array is ours to release, of input sources.
        let list = unsafe {
            NonNull::new(TISCreateInputSourceList(null(), 0).cast_mut())
                .map(|list| CFRetained::from_raw(list))
        };
        list.map_or(vec![], |list| list.iter().map(Source).collect())
    }

    fn current(_main: MainThreadMarker) -> Option<Source> {
        // SAFETY: the source is ours to release.
        unsafe {
            NonNull::new(TISCopyCurrentKeyboardInputSource().cast_mut())
                .map(|source| Source(CFRetained::from_raw(source)))
        }
    }

    fn property<T: ConcreteType>(&self, key: &CFString) -> Option<CFRetained<T>> {
        // SAFETY: an input source; what it gives stays its own, so it is retained here.
        let value = unsafe {
            NonNull::new(TISGetInputSourceProperty(&self.0, key).cast_mut())
                .map(|value| CFRetained::retain(value))
        };
        value?.downcast().ok()
    }

    fn id(&self) -> Option<String> {
        // SAFETY: a constant of the framework's.
        let key = unsafe { kTISPropertyInputSourceID };
        self.property::<CFString>(key).map(|id| id.to_string())
    }

    fn keyboard(&self) -> Option<SystemKeyboard> {
        // SAFETY: constants of the framework's.
        let (name, languages, selectable, layout) = unsafe {
            (
                kTISPropertyLocalizedName,
                kTISPropertyInputSourceLanguages,
                kTISPropertyInputSourceIsSelectCapable,
                kTISPropertyUnicodeKeyLayoutData,
            )
        };
        if !self.property::<CFBoolean>(selectable)?.as_bool() {
            return None;
        }
        // An input method has none.
        let layout = self.property::<CFData>(layout)?;
        let languages = self.property::<CFArray>(languages);
        let first = languages.and_then(|list| {
            // SAFETY: documented as an array of strings.
            unsafe { list.cast_unchecked::<CFString>() }.get(0)
        });
        Some(SystemKeyboard {
            id: self.id()?,
            name: self
                .property::<CFString>(name)
                .map_or(String::new(), |name| name.to_string()),
            lang: first.map_or(String::new(), |tag| language(&tag.to_string())),
            keys: keys_of(&layout),
        })
    }
}

fn keys_of(layout: &CFData) -> Vec<((u16, bool), char)> {
    let mut keys = vec![];
    for shift in [false, true] {
        for code in TYPING {
            let Some(vk) = vk_of(code).filter(|vk| ![0x0d, 0x09].contains(vk)) else {
                continue;
            };
            let modifiers = if shift { SHIFT } else { 0 };
            let (mut dead, mut length, mut text) = (0, 0, [0; 4]);
            // SAFETY: the layout's own data, alive for the call, as are the places for the answer;
            // no more is written than there is room for.
            let error = unsafe {
                let keyboard = LMGetKbdType().into();
                UCKeyTranslate(
                    layout.byte_ptr(),
                    code,
                    0,
                    modifiers,
                    keyboard,
                    0,
                    &mut dead,
                    text.len(),
                    &mut length,
                    text.as_mut_ptr(),
                )
            };
            // A dead key types nothing yet.
            if error == 0
                && let Some(c) = text.get(..length).and_then(typed)
            {
                keys.push(((vk, shift), c));
            }
        }
    }
    keys
}

pub fn keyboards() -> Vec<SystemKeyboard> {
    let Some(main) = MainThreadMarker::new() else {
        return vec![];
    };
    let sources = Source::all(main);
    sources.iter().filter_map(Source::keyboard).collect()
}

struct Known {
    front: Latest<(i32, String)>,
    keyboard: Latest<Option<String>>,
    /// Asked again with each program that comes to the front: a screen may have been plugged in.
    below_the_cameras: Latest<Vec<CGRect>>,
    full_screen: AtomicBool,
}

impl Known {
    fn look_at_front(&self) {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication();
        self.front.set(app.map_or((0, String::new()), |app| {
            let file = app.executableURL().and_then(|url| url.lastPathComponent());
            let name = file.or_else(|| app.localizedName());
            let name = name.map_or(String::new(), |name| name.to_string().to_lowercase());
            (app.processIdentifier(), name)
        }));
        if let Some(main) = MainThreadMarker::new() {
            self.below_the_cameras.set(below_the_cameras(main));
        }
    }

    fn look_at_keyboard(&self, main: MainThreadMarker) {
        self.keyboard
            .set(Source::current(main).and_then(|source| source.id()));
    }
}

pub struct Desktop {
    known: Arc<Known>,
    _watching: Option<Watching>,
}

impl Desktop {
    pub fn start(changed: Box<dyn Fn() + Send>) -> Desktop {
        let known = Arc::new(Known {
            front: Latest::new((0, String::new())),
            keyboard: Latest::new(None),
            below_the_cameras: Latest::new(vec![]),
            full_screen: AtomicBool::new(false),
        });
        let watching = MainThreadMarker::new().map(|main| {
            known.look_at_front();
            known.look_at_keyboard(main);
            let (look, looks) = channel();
            let seen = known.clone();
            // Without the thread no program is taken for one on the full screen.
            let _ = thread::Builder::new()
                .name("tyts-screen".into())
                .spawn(move || watch_the_screen(&seen, &looks));
            Watching::start(known.clone(), changed, look)
        });
        let desktop = Desktop {
            known,
            _watching: watching,
        };
        // The first question of a program's takes up to 40 ms, the others a microsecond: the hook
        // has no time for it.
        desktop.caps();
        desktop
    }

    pub fn front(&self) -> (u64, String) {
        let (pid, name) = self.known.front.get();
        (u64::try_from(pid).unwrap_or(0), name)
    }

    pub fn keyboard(&self) -> Option<String> {
        self.known.keyboard.get()
    }

    pub fn caps(&self) -> bool {
        CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState)
            .contains(CGEventFlags::MaskAlphaShift)
    }

    pub fn full_screen(&self) -> bool {
        self.known.full_screen.load(Ordering::Relaxed)
    }

    pub fn switch_to(&self, window: u64, id: &str) {
        let (known, id) = (self.known.clone(), id.to_string());
        DispatchQueue::main().exec_async(move || {
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            if u64::try_from(known.front.get().0) != Ok(window) {
                return;
            }
            let sources = Source::all(main);
            if let Some(source) = sources.iter().find(|s| s.id().as_ref() == Some(&id)) {
                // SAFETY: an input source, on the main thread. Refused, the layout stays.
                unsafe { TISSelectInputSource(&source.0) };
            }
            known.look_at_keyboard(main);
        });
    }
}

/// Until the `Desktop` is gone.
fn watch_the_screen(known: &Known, looks: &Receiver<()>) {
    loop {
        let mut screens = screens();
        screens.extend(known.below_the_cameras.get());
        let pid = known.front.get().0.into();
        let fills = fills_a_screen(&windows(), &screens, pid);
        known.full_screen.store(fills, Ordering::Relaxed);
        if looks.recv_timeout(LOOK) == Err(RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

/// Whether the program has a window as large as a whole screen, the menu bar's place too; on one
/// with a camera, as large as the part below it.
fn fills_a_screen(windows: &[Seen], screens: &[CGRect], pid: i64) -> bool {
    let mut own = windows.iter().filter(|w| w.pid == pid && w.layer == 0);
    own.any(|w| screens.contains(&w.bounds))
}

struct Told {
    known: Arc<Known>,
    changed: Box<dyn Fn() + Send>,
    look: Sender<()>,
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "TytsDesktopWatcher"]
    #[ivars = Told]
    struct Watcher;

    // Both centers call on the main thread.
    impl Watcher {
        // SAFETY: a notification's method takes one and gives nothing; so do the others.
        #[unsafe(method(frontChanged:))]
        fn front_changed(&self, _: &NSNotification) {
            self.ivars().known.look_at_front();
            let _ = self.ivars().look.send(()); // the thread was not started
        }

        #[unsafe(method(keyboardChanged:))]
        fn keyboard_changed(&self, _: &NSNotification) {
            if let Some(main) = MainThreadMarker::new() {
                self.ivars().known.look_at_keyboard(main);
            }
        }

        #[unsafe(method(keyboardsChanged:))]
        fn keyboards_changed(&self, _: &NSNotification) {
            // A panic must not pass through the system's code.
            let _ = catch_unwind(AssertUnwindSafe(|| (self.ivars().changed)()));
        }
    }
);

struct Watching(Retained<Watcher>);

// SAFETY: another thread only drops it. That takes the object out of both centers, which may be
// used from any thread, and frees it: all it holds may be freed on any.
unsafe impl Send for Watching {}
// SAFETY: nothing can be done through a shared reference.
unsafe impl Sync for Watching {}

impl Watching {
    fn start(known: Arc<Known>, changed: Box<dyn Fn() + Send>, look: Sender<()>) -> Watching {
        let told = Told {
            known,
            changed,
            look,
        };
        let this = Watcher::alloc().set_ivars(told);
        // SAFETY: NSObject's `init`, on an object just allocated with its ivars set.
        let this: Retained<Watcher> = unsafe { msg_send![super(this), init] };
        let watcher: &AnyObject = &this;
        // SAFETY: the object has these methods, each taking a notification; constants of the
        // frameworks'. It is taken out of the centers before it is freed.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    watcher,
                    sel!(frontChanged:),
                    Some(NSWorkspaceDidActivateApplicationNotification),
                    None,
                );
            for (name, method) in [
                (
                    kTISNotifySelectedKeyboardInputSourceChanged,
                    sel!(keyboardChanged:),
                ),
                (
                    kTISNotifyEnabledKeyboardInputSourcesChanged,
                    sel!(keyboardsChanged:),
                ),
            ] {
                // At once: a program that is not in front is otherwise told when it comes there.
                NSDistributedNotificationCenter::defaultCenter()
                    .addObserver_selector_name_object_suspensionBehavior(
                        watcher,
                        method,
                        Some(&NSString::from_str(&name.to_string())),
                        None,
                        NSNotificationSuspensionBehavior::DeliverImmediately,
                    );
            }
        }
        Watching(this)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        let watcher: &AnyObject = &self.0;
        // SAFETY: an object, alive for the calls.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(watcher);
            NSDistributedNotificationCenter::defaultCenter().removeObserver(watcher);
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        let origin = CGPoint { x, y };
        let size = CGSize { width, height };
        CGRect { origin, size }
    }

    #[test]
    fn only_a_window_of_the_program_in_front_over_a_whole_screen_fills_it() {
        let screens = [rect(0., 0., 1440., 900.), rect(1440., 0., 1920., 1080.)];
        let window = |pid, layer, bounds| Seen {
            number: 1,
            pid,
            layer,
            alpha: 1.0,
            bounds,
        };
        let fills = |w| fills_a_screen(&[w], &screens, 7);
        assert!(fills(window(7, 0, screens[0])));
        assert!(fills(window(7, 0, screens[1])));
        // Under the menu bar; another program's; the Dock's layer.
        assert!(!fills(window(7, 0, rect(0., 25., 1440., 875.))));
        assert!(!fills(window(8, 0, screens[0])));
        assert!(!fills(window(7, 20, screens[0])));
        // A screen with a camera: the part below it comes beside the whole one. Under a menu bar
        // that is taller than the camera is no full screen.
        let below = rect(0., 32., 1512., 950.);
        let screens = [rect(0., 0., 1512., 982.), below];
        let fills = |bounds| fills_a_screen(&[window(7, 0, bounds)], &screens, 7);
        assert!(fills(screens[0]) && fills(below));
        assert!(!fills(rect(0., 37., 1512., 945.)));
    }

    /// The system would end the program.
    #[test]
    fn off_the_main_thread_nothing_is_asked() {
        assert!(keyboards().is_empty());
        let desktop = Desktop::start(Box::new(|| {}));
        assert_eq!(desktop.front(), (0, String::new()));
        assert_eq!(desktop.keyboard(), None);
    }
}
