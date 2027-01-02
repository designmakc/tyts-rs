//! Where a window of Tyts stands over the other programs. In the system's own units, as `Rect`.

use slint::winit_030::winit;
use tyts_platform::{Rect, Screen};

/// From the pointer to the corner of the card.
const OFFSET: i32 = 14;

/// The top left corner of a window, and the scale of the screen it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
}

impl Place {
    /// On a Mac winit divides pixels by the scale of the screen the window is on now, not of this one.
    pub fn for_winit(self) -> winit::dpi::Position {
        use winit::dpi::{LogicalPosition, PhysicalPosition};
        if cfg!(target_os = "macos") {
            let points = |pixels: i32| f64::from(pixels) / self.scale;
            LogicalPosition::new(points(self.x), points(self.y)).into()
        } else {
            PhysicalPosition::new(self.x, self.y).into()
        }
    }
}

/// The screen that shows most of `front`, else the first, the main one. None: there is no screen.
pub fn screen_of(front: Option<Rect>, screens: &[Screen]) -> Option<&Screen> {
    let shown = |s: &Screen| front.map_or(0, |f| shared(f, s.bounds));
    let mut on = screens.first()?;
    for screen in screens {
        if shown(screen) > shown(on) {
            on = screen;
        }
    }
    Some(on)
}

fn shared(a: Rect, b: Rect) -> i64 {
    let along = |from: i32, size: i32, other: i32, other_size: i32| {
        let end = (i64::from(from) + i64::from(size)).min(i64::from(other) + i64::from(other_size));
        (end - i64::from(from.max(other))).max(0)
    };
    along(a.x, a.width, b.x, b.width) * along(a.y, a.height, b.y, b.height)
}

/// Where a card `size` large opens: by the pointer; without one, in the middle of the screen of the
/// window in front.
pub fn opens(
    size: impl Fn(&Screen) -> (i32, i32),
    pointer: Option<(i32, i32)>,
    front: impl FnOnce() -> Option<Rect>,
    screens: &[Screen],
) -> Option<(Rect, f64)> {
    let of_pointer = pointer.map(|(x, y)| Rect {
        x,
        y,
        width: 1,
        height: 1,
    });
    let screen = screen_of(of_pointer.or_else(front), screens)?;
    let place = match pointer {
        Some(point) => near(point, size(screen), screen.work),
        None => centred(size(screen), screen.work),
    };
    Some((place, screen.scale))
}

/// Just below and to the right of `point`, turned to the other side of it where `area` ends, and
/// never outside it.
pub fn near((x, y): (i32, i32), (width, height): (i32, i32), area: Rect) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    let along = |at: i32, size: i32, from: i32, whole: i32| {
        let end = from + whole;
        let after = at + OFFSET;
        let turned = if after + size > end {
            at - OFFSET - size
        } else {
            after
        };
        turned.clamp(from, end - size)
    };
    Rect {
        x: along(x, width, area.x, area.width),
        y: along(y, height, area.y, area.height),
        width,
        height,
    }
}

/// In the middle of `area`.
pub fn centred((width, height): (i32, i32), area: Rect) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// `window` with another height: it keeps its top while `area` lasts, then moves up.
pub fn resized(window: Rect, height: i32, area: Rect) -> Rect {
    let height = height.min(area.height);
    let lowest = area.y + area.height - height;
    Rect {
        y: window.y.min(lowest).max(area.y),
        height,
        ..window
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const AREA: Rect = rect(0, 0, 1920, 1040);
    const SIZE: (i32, i32) = (440, 200);

    #[test]
    fn a_card_stands_below_and_to_the_right_of_the_pointer() {
        assert_eq!(near((100, 100), SIZE, AREA), rect(114, 114, 440, 200));
    }

    #[test]
    fn near_the_edges_it_turns_to_the_left_and_above() {
        assert_eq!(near((1800, 1000), SIZE, AREA), rect(1346, 786, 440, 200));
    }

    #[test]
    fn it_stays_on_a_second_screen_that_starts_left_of_the_first() {
        let left = rect(-1280, 0, 1280, 1000);
        assert_eq!(near((-10, 10), SIZE, left), rect(-464, 24, 440, 200));
    }

    #[test]
    fn one_larger_than_the_screen_takes_all_of_it() {
        let small = rect(50, 60, 300, 100);
        assert_eq!(near((200, 100), SIZE, small), small);
    }

    #[test]
    fn without_a_pointer_it_stands_in_the_middle_of_the_screen() {
        assert_eq!(centred(SIZE, AREA), rect(740, 420, 440, 200));
    }

    #[test]
    fn it_opens_on_the_screen_of_the_pointer_in_the_units_of_that_screen() {
        let screen = |bounds: Rect, scale| Screen {
            bounds,
            work: bounds,
            scale,
        };
        let both = [
            screen(rect(0, 0, 1000, 800), 1.0),
            screen(rect(1000, 0, 2000, 1600), 2.0),
        ];
        let size = |s: &Screen| ((100.0 * s.scale) as i32, (50.0 * s.scale) as i32);
        let first = || Some(rect(0, 0, 500, 500));
        assert_eq!(
            opens(size, Some((1500, 100)), first, &both),
            Some((rect(1514, 114, 200, 100), 2.0))
        );
        assert_eq!(
            opens(size, None, first, &both),
            Some((rect(450, 375, 100, 50), 1.0))
        );
        assert_eq!(opens(size, Some((1, 1)), first, &[]), None);
    }

    #[test]
    fn it_grows_down_while_it_fits_and_then_moves_up() {
        let grown = |y| resized(rect(10, y, 440, 200), 300, AREA);
        assert_eq!(grown(100), rect(10, 100, 440, 300));
        assert_eq!(grown(900), rect(10, 740, 440, 300));
        let whole = resized(rect(10, 900, 440, 200), 5000, AREA);
        assert_eq!(whole, rect(10, 0, 440, 1040));
    }

    #[test]
    fn a_window_is_on_the_screen_that_shows_most_of_it() {
        let screen = |bounds| Screen {
            bounds,
            work: bounds,
            scale: 1.0,
        };
        let two = [
            screen(rect(0, 0, 1920, 1080)),
            screen(rect(-1280, 0, 1280, 1024)),
        ];
        let on = |front| screen_of(front, &two).map(|s| s.bounds.x);
        assert_eq!(on(Some(rect(-500, 100, 800, 600))), Some(-1280));
        assert_eq!(on(Some(rect(-300, 100, 800, 600))), Some(0));
        assert_eq!(on(Some(rect(5000, 5000, 800, 600))), Some(0));
        assert_eq!(on(None), Some(0));
        assert_eq!(screen_of(None, &[]), None);
    }
}
