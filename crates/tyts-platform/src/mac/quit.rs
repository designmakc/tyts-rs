//! The delegate of the program is winit's, and does not say whether it may end. The answer is added
//! to it: Slint makes a menu for each window and puts it back each time the window comes forward,
//! so no item of a menu can be kept.

use std::cell::RefCell;
use std::mem::transmute;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::from_ref;
use std::rc::Rc;

use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, ffi, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use objc2_foundation::NSAppleEventManager;

type Asked = Rc<dyn Fn()>;

thread_local! {
    /// The main thread's.
    static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
}

pub fn on_quit(asked: impl Fn() + 'static) -> bool {
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    let ours = ASKED.with_borrow(Option::is_some);
    if ours || add_the_answer(main) {
        ASKED.set(Some(Rc::new(asked)));
        return true;
    }
    false
}

fn add_the_answer(main: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(main);
    let Some(delegate) = app.delegate() else {
        return false;
    };
    let object: &AnyObject = (*delegate).as_ref();
    let (class, name) = (object.class(), sel!(applicationShouldTerminate:));
    if class.responds_to(name) {
        return false;
    }
    let answer: extern "C-unwind" fn(&AnyObject, Sel, &NSApplication) -> _ = may_end;
    // SAFETY: the type of every method's function; the system calls it by the types given below.
    let answer: Imp = unsafe { transmute(answer) };
    // SAFETY: the class is there for good and lacks the method. The types are those of `may_end`:
    // an NSUInteger from the object, the selector and an object.
    let added =
        unsafe { ffi::class_addMethod(from_ref(class).cast_mut(), name, answer, c"Q@:@".as_ptr()) };
    // AppKit may have asked what the delegate can do when it was set.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
    added.as_bool()
}

extern "C-unwind" fn may_end(
    _: &AnyObject,
    _: Sel,
    _: &NSApplication,
) -> NSApplicationTerminateReply {
    // The system and other programs ask by an Apple event, and must not be kept waiting.
    let by_event = NSAppleEventManager::sharedAppleEventManager()
        .currentAppleEvent()
        .is_some();
    let asked = ASKED.with_borrow(Clone::clone);
    match asked {
        // After a panic there may be no other way to end it.
        Some(asked) if !by_event && catch_unwind(AssertUnwindSafe(|| asked())).is_ok() => {
            NSApplicationTerminateReply::TerminateCancel
        }
        _ => NSApplicationTerminateReply::TerminateNow,
    }
}
