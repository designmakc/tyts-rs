//! The free part of each screen, and a window over the others.

use objc2::{MainThreadMarker, available};
use objc2_app_kit::{
    NSColor, NSPopUpMenuWindowLevel, NSScreen, NSView, NSWindowCollectionBehavior,
};
use objc2_core_foundation::{CGPoint, CGRect};
use raw_window_handle::{RawWindowHandle, WindowHandle};

use super::paste::{self, whole};
use crate::Screen;

/// In points, as the border in ui/badge.slint.
const CORNER: f64 = 8.0;

pub fn screens() -> Vec<Screen> {
    let free = MainThreadMarker::new().map_or(vec![], free_parts);
    told(paste::screens(), &free)
}

/// In points: pixels of screens with different scales have no common place to be counted from.
fn told(screens: Vec<CGRect>, free: &[(CGRect, CGRect)]) -> Vec<Screen> {
    let screen = |bounds| {
        // A screen plugged in this moment may be known to one half of the system only.
        let work = free.iter().find(|(all, _)| *all == bounds);
        Screen {
            bounds: whole(bounds),
            work: whole(work.map_or(bounds, |(_, free)| *free)),
            scale: 1.0,
        }
    };
    screens.into_iter().map(screen).collect()
}

/// Each screen and its free part.
fn free_parts(main: MainThreadMarker) -> Vec<(CGRect, CGRect)> {
    let screens = NSScreen::screens(main);
    let Some(height) = screens.iter().next().map(|s| s.frame().size.height) else {
        return vec![];
    };
    let both = |s: objc2::rc::Retained<NSScreen>| {
        (
            from_the_top(s.frame(), height),
            from_the_top(s.visibleFrame(), height),
        )
    };
    screens.iter().map(both).collect()
}

/// What a program on the full screen has of each screen with a camera in it: the system keeps it
/// below the camera.
/// https://developer.apple.com/documentation/appkit/nsscreen/safeareainsets
pub fn below_the_cameras(main: MainThreadMarker) -> Vec<CGRect> {
    if !available!(macos = 12.0) {
        return vec![];
    }
    let screens = NSScreen::screens(main);
    let Some(height) = screens.iter().next().map(|s| s.frame().size.height) else {
        return vec![];
    };
    let below = |s: objc2::rc::Retained<NSScreen>| {
        below_the_camera(from_the_top(s.frame(), height), s.safeAreaInsets().top)
    };
    screens.iter().filter_map(below).collect()
}

/// None: there is no camera in the screen.
fn below_the_camera(mut screen: CGRect, camera: f64) -> Option<CGRect> {
    if camera <= 0.0 {
        return None;
    }
    screen.origin.y += camera;
    screen.size.height -= camera;
    Some(screen)
}

/// AppKit counts up from the bottom of the main screen, the rest of the system down from its top.
fn from_the_top(place: CGRect, main_height: f64) -> CGRect {
    let y = main_height - place.origin.y - place.size.height;
    CGRect {
        origin: CGPoint {
            x: place.origin.x,
            y,
        },
        size: place.size,
    }
}

pub fn float_over(window: WindowHandle) {
    let RawWindowHandle::AppKit(handle) = window.as_raw() else {
        return;
    };
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: a `WindowHandle` is of a window that is alive as long as it is borrowed, and for
    // AppKit it holds an NSView. This is the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(window) = view.window() else {
        return;
    };
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    // Over the Dock and other programs' windows on top.
    window.setLevel(NSPopUpMenuWindowLevel);
    // What is outside the round corners is seen through.
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    // ⌘H hides the other windows of Tyts: that it is recording must always be seen.
    window.setCanHide(false);
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(CORNER);
        layer.setMasksToBounds(true);
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::CGSize;

    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        }
    }

    /// The scales of the screens, 2 and 1 here, move nothing: in pixels the first window would be
    /// on both screens.
    #[test]
    fn a_window_is_on_one_screen_whatever_their_scales() {
        let along = |a, size, b, other| a < b + other && b < a + size;
        let is_on = |window: CGRect, screens: [CGRect; 2]| -> Vec<bool> {
            let (w, screens) = (whole(window), told(screens.to_vec(), &[]));
            let shown = screens.iter().map(|s| {
                assert_eq!(s.scale, 1.0);
                along(w.x, w.width, s.bounds.x, s.bounds.width)
                    && along(w.y, w.height, s.bounds.y, s.bounds.height)
            });
            shown.collect()
        };
        let main = rect(0., 0., 1440., 900.);
        let right = rect(1440., 0., 1920., 1080.);
        let left = rect(-1920., 0., 1920., 1080.);
        assert_eq!(
            is_on(rect(1500., 100., 500., 400.), [main, right]),
            [false, true]
        );
        assert_eq!(
            is_on(rect(-500., 100., 400., 400.), [main, left]),
            [false, true]
        );
        assert_eq!(
            is_on(rect(100., 100., 400., 400.), [main, left]),
            [true, false]
        );
    }

    #[test]
    fn only_a_screen_with_a_camera_has_a_part_below_it() {
        let screen = rect(-1512., 40., 1512., 982.);
        assert_eq!(below_the_camera(screen, 0.0), None);
        assert_eq!(
            below_the_camera(screen, 32.0),
            Some(rect(-1512., 72., 1512., 950.))
        );
    }

    #[test]
    fn places_are_counted_from_the_top_of_the_main_screen() {
        let from_the_top = |place| from_the_top(place, 900.0);
        let main = rect(0., 0., 1440., 900.);
        assert_eq!(from_the_top(main), main);
        // The Dock of 70 at the bottom, the menu bar of 25 at the top.
        assert_eq!(
            from_the_top(rect(0., 70., 1440., 805.)),
            rect(0., 25., 1440., 805.)
        );
        // Another screen to the left, its bottom 100 lower.
        assert_eq!(
            from_the_top(rect(-1920., -100., 1920., 1080.)),
            rect(-1920., -80., 1920., 1080.)
        );
        // And one above.
        assert_eq!(
            from_the_top(rect(0., 900., 1920., 1080.)),
            rect(0., -1080., 1920., 1080.)
        );
    }
}
