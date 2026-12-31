use std::ptr::NonNull;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFType, CGPoint};
use objc2_core_graphics::CGEvent;

use super::field::{ANSWERS_IN, ask, system};
use super::paste::{Seen, first_window, front_program, windows};

pub fn pointer() -> Option<(i32, i32)> {
    let event = CGEvent::new(None)?;
    Some(whole(CGEvent::location(Some(&event))))
}

/// Down: rounded up at its edge, it would be on the next screen.
fn whole(place: CGPoint) -> (i32, i32) {
    (place.x.floor() as i32, place.y.floor() as i32)
}

#[derive(Clone)]
pub struct InFront {
    app: Retained<NSRunningApplication>,
    /// `None` when the program does not say.
    window: Option<Window>,
    /// The process and the number of its first window on the screen. `None` when another program's
    /// was the first, or the person went elsewhere meanwhile.
    first: Option<(i64, i64)>,
}

/// A window as Accessibility knows it: equal only to itself.
#[derive(Clone, PartialEq)]
struct Window(CFRetained<AXUIElement>);

// SAFETY: it never changes, its count is atomic, and what is asked of it goes to the other
// program as a message, from any thread.
unsafe impl Send for Window {}
// SAFETY: as above.
unsafe impl Sync for Window {}

/// One look at another program: all its questions together take no longer than this.
const LOOKS_FOR: Duration = Duration::from_millis(500);

struct Look {
    by: Instant,
}

impl Look {
    fn new() -> Look {
        Look {
            by: Instant::now() + LOOKS_FOR,
        }
    }

    fn ask(&self, element: &AXUIElement, attribute: &'static str) -> Option<CFRetained<CFType>> {
        let wait = longest(self.by.saturating_duration_since(Instant::now()))?;
        // SAFETY: passes a number.
        unsafe { element.set_messaging_timeout(wait) };
        ask(element, attribute).ok()
    }

    /// The process the system sends the keys to: of a panel over the others too, as Spotlight's.
    fn keyboard(&self) -> Option<i32> {
        let app = self.ask(&system(), "AXFocusedApplication")?;
        let app = app.downcast::<AXUIElement>().ok()?;
        let mut process = 0;
        // SAFETY: a place for one number, alive for the call.
        let error = unsafe { app.pid(NonNull::from(&mut process)) };
        (error == AXError::Success).then_some(process)
    }

    fn window(&self, process: i32) -> Option<Window> {
        // SAFETY: passes a number.
        let app = unsafe { AXUIElement::new_application(process) };
        let window = self.ask(&app, "AXFocusedWindow")?;
        window.downcast().ok().map(Window)
    }

    /// Neither closed, nor folded, nor on another desktop.
    fn is_open(&self, process: i32, window: &Window) -> bool {
        // SAFETY: passes a number.
        let app = unsafe { AXUIElement::new_application(process) };
        let Some(windows) = self.ask(&app, "AXWindows") else {
            return false;
        };
        let Ok(windows) = windows.downcast::<CFArray>() else {
            return false;
        };
        // SAFETY: the system says that these are all elements.
        let windows = unsafe { windows.cast_unchecked::<AXUIElement>() };
        let windows: Vec<_> = windows.iter().map(Window).collect();
        let parent = || {
            let parent = self.ask(&window.0, "AXParent")?;
            parent.downcast().ok().map(Window)
        };
        is_among(window, &windows, parent)
            && !self
                .ask(&window.0, "AXMinimized")
                .and_then(|folded| folded.downcast::<CFBoolean>().ok())
                .is_some_and(|folded| folded.as_bool())
    }
}

/// How long the next question may wait, in seconds, with so much left. `None`: it is not asked, as
/// 0 would mean the system's own 6 seconds.
fn longest(left: Duration) -> Option<f32> {
    (left >= Duration::from_millis(1)).then(|| left.as_secs_f32().min(ANSWERS_IN))
}

/// A sheet is not in the list, but the window it is on is.
fn is_among<W: PartialEq>(window: &W, windows: &[W], parent: impl FnOnce() -> Option<W>) -> bool {
    windows.contains(window) || parent().is_some_and(|parent| windows.contains(&parent))
}

/// What the system says at once.
#[derive(Clone, Copy, PartialEq)]
struct Front {
    /// The process and the number of the first window on the screen.
    first: Option<(i64, i64)>,
    /// Whether the remembered program is the active one: until Tyts has given its place away, that
    /// window may be the first already.
    is_active: bool,
}

/// Whether the keyboard is in the window `was` of `process`. What is not known is a no.
///
/// `window` is that program's window with the keyboard, `keyboard` whom the system sends the keys
/// to. Both may take long, and the person may go to another window meanwhile, of the same program
/// too: so `front` is asked again at the end. It is also asked first: while Tyts is in front, the
/// others would ask Tyts itself.
fn is_there<W: PartialEq>(
    process: i32,
    was: Option<&W>,
    front: impl Fn() -> Front,
    window: impl FnOnce() -> Option<W>,
    keyboard: impl FnOnce() -> Option<i32>,
) -> bool {
    let before = front();
    let owner = before.first.map(|(owner, _)| owner);
    was.is_some_and(|was| {
        before.is_active
            && owner == Some(process.into())
            && window().as_ref() == Some(was)
            && keyboard() == Some(process)
            && front() == before
    })
}

/// As `is_there`, of a program that does not say which its window is: `was` is what was first on
/// the screen. Such a program may not say either that it has the keyboard, but another that says so
/// is a no.
fn is_first(
    process: i32,
    was: Option<(i64, i64)>,
    front: impl Fn() -> Front,
    keyboard: impl FnOnce() -> Option<i32>,
) -> bool {
    let before = front();
    was.is_some()
        && before.is_active
        && before.first == was
        && keyboard().is_none_or(|owner| owner == process)
        && front() == before
}

impl InFront {
    pub fn now() -> Option<InFront> {
        InFront::of(NSWorkspace::sharedWorkspace().frontmostApplication()?)
    }

    /// By what is on the screen: the workspace tells what is new only as the main thread's loop
    /// runs.
    pub fn first() -> Option<InFront> {
        let process = front_program()?.try_into().ok()?;
        InFront::of(NSRunningApplication::runningApplicationWithProcessIdentifier(process)?)
    }

    fn of(app: Retained<NSRunningApplication>) -> Option<InFront> {
        let own = std::process::id().cast_signed();
        let process = app.processIdentifier();
        (process != own).then(|| {
            let before = first_window();
            let window = Look::new().window(process);
            let is_its = |&(owner, _): &(i64, i64)| owner == i64::from(process);
            InFront {
                app,
                window,
                first: before.filter(|first| is_its(first) && first_window() == before),
            }
        })
    }

    pub fn give_back(&self) -> bool {
        let Some(main) = MainThreadMarker::new() else {
            return false;
        };
        let (own, app) = (NSApplication::sharedApplication(main), &self.app);
        let process = app.processIdentifier();
        let is_open = |window| Look::new().is_open(process, window);
        if !own.isActive()
            || app.isTerminated()
            || !has_window(&windows(), process)
            || !self.window.as_ref().is_none_or(is_open)
        {
            return false;
        }
        // Since macOS 14 a program becomes active only when the one in front agrees.
        own.yieldActivationToApplication(app);
        let this = NSRunningApplication::currentApplication();
        app.activateFromApplication_options(&this, NSApplicationActivationOptions::empty())
    }

    pub fn has_the_keyboard(&self) -> bool {
        let process = self.app.processIdentifier();
        let look = Look::new();
        let window = || look.window(process);
        is_there(
            process,
            self.window.as_ref(),
            || self.front(),
            window,
            || look.keyboard(),
        )
    }

    pub fn may_be_read(&self) -> bool {
        if self.window.is_some() {
            return self.has_the_keyboard();
        }
        let process = self.app.processIdentifier();
        is_first(
            process,
            self.first,
            || self.front(),
            || Look::new().keyboard(),
        )
    }

    fn front(&self) -> Front {
        Front {
            first: first_window(),
            is_active: self.app.isActive(),
        }
    }
}

/// `windows`: those on the screen.
fn has_window(windows: &[Seen], process: i32) -> bool {
    let process = i64::from(process);
    windows.iter().any(|w| w.pid == process && w.is_plain())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use objc2_core_foundation::{CGRect, CGSize};

    use super::*;

    #[test]
    fn a_place_between_two_points_is_on_the_screen_it_is_on() {
        // A screen of 1440 by 900, another to its left and one above.
        for (x, y, place) in [
            (1439.7, 899.6, (1439, 899)),
            (-0.3, -0.4, (-1, -1)),
            (-1920.0, 12.5, (-1920, 12)),
        ] {
            assert_eq!(whole(CGPoint { x, y }), place);
        }
    }

    type Asked<T> = fn() -> Option<T>;
    type Change = fn(&mut Front, &mut Asked<i32>, &mut Asked<u8>);

    const FRONT: Front = Front {
        first: Some((7, 70)),
        is_active: true,
    };

    /// All is as when `InFront::now` was called, window 5 of the program 7, but for `change`.
    fn is_there_after(change: Change) -> bool {
        let (mut front, mut keyboard, mut window): (_, Asked<i32>, Asked<u8>) =
            (FRONT, || Some(7), || Some(5));
        change(&mut front, &mut keyboard, &mut window);
        is_there(7, Some(&5), || front, window, keyboard)
    }

    #[test]
    fn a_program_that_does_not_tell_its_window_is_known_by_its_first_one() {
        let is_first = |was, front, keyboard| is_first(7, was, || front, || keyboard);
        let was = Some((7, 70));
        assert!(is_first(was, FRONT, Some(7)));
        assert!(is_first(was, FRONT, None));
        // It was not known where the person was.
        assert!(!is_first(None, FRONT, Some(7)));
        let nothing = Front {
            first: None,
            ..FRONT
        };
        assert!(!is_first(None, nothing, Some(7)));
        // Spotlight is over it.
        assert!(!is_first(was, FRONT, Some(9)));
        let not_active = Front {
            is_active: false,
            ..FRONT
        };
        assert!(!is_first(was, not_active, Some(7)));
        // Another window of the same program, and one of another.
        for first in [(7, 71), (8, 70)] {
            let front = Front {
                first: Some(first),
                ..FRONT
            };
            assert!(!is_first(was, front, Some(7)));
        }
    }

    #[test]
    fn who_goes_to_its_second_window_during_the_question_is_not_there() {
        let front = Cell::new(FRONT);
        let keyboard = || {
            front.set(Front {
                first: Some((7, 71)),
                ..FRONT
            });
            Some(7)
        };
        assert!(!is_first(7, FRONT.first, || front.get(), keyboard));
    }

    #[test]
    fn the_keyboard_is_there_only_in_that_very_window() {
        assert!(is_there_after(|_, _, _| ()));
    }

    #[test]
    fn anywhere_else_or_not_known_it_is_not_there() {
        assert!(!is_there(7, None, || FRONT, || Some(5), || Some(7)));
        let changes: [Change; 7] = [
            |_, _, window| *window = || Some(6),
            |_, _, window| *window = || None,
            |front, _, _| front.first = Some((8, 80)),
            |front, _, _| front.first = None,
            // Tyts has hidden its card, and is still the active one.
            |front, _, _| front.is_active = false,
            // A panel of another program over it, which is active all the same: Spotlight.
            |_, keyboard, _| *keyboard = || Some(9),
            |_, keyboard, _| *keyboard = || None,
        ];
        for (i, change) in changes.iter().enumerate() {
            assert!(!is_there_after(*change), "change {i}");
        }
    }

    #[test]
    fn no_program_is_asked_while_tyts_is_in_front() {
        assert!(!is_there_after(|front, keyboard, window| {
            front.is_active = false;
            *keyboard = || panic!("asked");
            *window = || panic!("asked");
        }));
    }

    #[test]
    fn a_person_who_left_while_a_program_was_answering_is_seen() {
        let left = Front {
            first: Some((8, 80)),
            is_active: false,
        };
        // While the window was told, the keys already went elsewhere.
        let (front, keys) = (Cell::new(FRONT), Cell::new(7));
        let window = || {
            keys.set(8);
            Some(5)
        };
        assert!(!is_there(
            7,
            Some(&5),
            || front.get(),
            window,
            || Some(keys.get())
        ));
        // While the system told whom the keys go to, another program came forward.
        let keyboard = || {
            front.set(left);
            Some(7)
        };
        assert!(!is_there(7, Some(&5), || front.get(), || Some(5), keyboard));
        // Or another window of the same one.
        front.set(FRONT);
        let another = Front {
            first: Some((7, 71)),
            ..FRONT
        };
        let keyboard = || {
            front.set(another);
            Some(7)
        };
        assert!(!is_there(7, Some(&5), || front.get(), || Some(5), keyboard));
    }

    #[test]
    fn a_window_is_open_while_it_or_the_one_it_is_on_is_listed() {
        assert!(is_among(&5, &[4, 5], || None));
        assert!(is_among(&6, &[4, 5], || Some(5)));
        assert!(!is_among(&6, &[4, 5], || None));
        assert!(!is_among(&6, &[4, 5], || Some(7)));
    }

    #[test]
    fn a_question_waits_no_longer_than_is_left() {
        let longest = |ms| longest(Duration::from_millis(ms));
        assert_eq!(longest(500), Some(ANSWERS_IN));
        assert_eq!(longest(100), Some(0.1));
        assert_eq!(longest(0), None);
    }

    #[test]
    fn a_program_has_a_window_only_when_it_is_seen() {
        let seen = |pid, layer, alpha, width| Seen {
            number: 1,
            pid,
            layer,
            alpha,
            bounds: CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width,
                    height: 300.0,
                },
            },
        };
        let others = [
            seen(8, 0, 1.0, 400.0),
            seen(7, 25, 1.0, 400.0), // in the menu bar
            seen(7, 0, 0.0, 400.0),
            seen(7, 0, 1.0, 5.0),
        ];
        assert!(!has_window(&others, 7));
        assert!(has_window(&others, 8));
        assert!(has_window(
            &[seen(8, 0, 1.0, 400.0), seen(7, 0, 1.0, 400.0)],
            7
        ));
    }
}
