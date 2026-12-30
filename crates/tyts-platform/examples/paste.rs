//! Pastes one word into the window in front, 5 seconds after it is started, and says whether it
//! was read and whether the clipboard is as it was. For a person to try pasting with: what is on
//! the clipboard is compared, never shown.
//!
//! With the argument `copy` it also copies a text of its own 1 second into the paste, as the
//! person may: that must stay. Try it where there is nowhere to paste into.
//!
//! Any other arguments are the bundle ids of the programs meant: with another one in front it
//! touches neither the clipboard nor the keys and ends with the code 3.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    use std::sync::mpsc::channel;
    use std::thread::{sleep, spawn};
    use std::time::{Duration, Instant};

    use tyts_platform::{Paster, Permission, access};

    let (copy, meant): (Vec<_>, Vec<_>) = std::env::args().skip(1).partition(|a| a == "copy");
    let copies = !copy.is_empty();
    println!("access: {:?}", access(Permission::Accessibility));
    println!("go to the window to paste into: 5 seconds");
    let began = Instant::now();
    run_loop_while(|| began.elapsed() < Duration::from_secs(5));

    let id = front::say();
    if !meant.is_empty() && !meant.contains(&id) {
        println!("not the program meant: nothing is pasted");
        return 3.into();
    }

    let (ends, ended) = channel();
    spawn(move || {
        let before = clipboard::read();
        println!("on the clipboard: {}", clipboard::sizes(&before));
        match Paster::start() {
            Ok(paster) => {
                let copy = copies.then(|| {
                    spawn(|| {
                        sleep(Duration::from_secs(1));
                        clipboard::copy("a copy made during the paste");
                        (clipboard::read(), Instant::now())
                    })
                });
                let began = Instant::now();
                let landed = paster.paste("проба ");
                let ended = Instant::now();
                println!("{landed:?} after {:?}", ended - began);
                let expected = match copy.map(|copy| copy.join().unwrap()) {
                    Some((copied, at)) => {
                        println!("copied before the paste was over: {}", at < ended);
                        copied
                    }
                    None => before,
                };
                sleep(Duration::from_millis(500));
                let after = clipboard::read();
                println!("as expected afterwards: {}", after == expected);
                clipboard::say_differences(&expected, &after);
            }
            Err(e) => println!("no paster: {e:?}"),
        }
        let _ = ends.send(());
    });
    run_loop_while(|| ended.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty));
    front::say();
    0.into()
}

/// The system asks for the promised text here, and tells which program is in front.
#[cfg(target_os = "macos")]
fn run_loop_while(goes_on: impl Fn() -> bool) {
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};

    while goes_on() {
        // SAFETY: a constant of the system's.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.05, false);
    }
}

#[cfg(target_os = "macos")]
mod front {
    use objc2_app_kit::NSWorkspace;
    use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect};
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
        kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerName,
    };
    use tyts_platform::{Rect, front_window};

    /// The program in front by the system's word, and whose window `front_window` took.
    /// Gives the bundle id of the former.
    pub fn say() -> String {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication();
        let name = app.as_ref().and_then(|a| a.localizedName());
        let id = app.as_ref().and_then(|a| a.bundleIdentifier());
        let (name, id) = (
            name.map_or("?".into(), |n| n.to_string()),
            id.map_or("?".into(), |i| i.to_string()),
        );
        println!("the program in front: {name} ({id})");
        match front_window() {
            Some(rect) => {
                let owner = owner(rect).unwrap_or("?".into());
                println!("front_window: of {owner}, {rect:?}");
                println!("the same program: {}", owner == name);
            }
            None => println!("front_window: none"),
        }
        id
    }

    /// Of the first plain window at that place.
    fn owner(rect: Rect) -> Option<String> {
        let options =
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID)?;
        // SAFETY: documented as an array of dictionaries with these keys of strings.
        let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
        list.iter().find_map(|window| owner_at(&window, rect))
    }

    fn owner_at(window: &CFDictionary<CFString, CFType>, rect: Rect) -> Option<String> {
        // SAFETY: constants of the framework's.
        let (layer, place, name) = unsafe { (kCGWindowLayer, kCGWindowBounds, kCGWindowOwnerName) };
        let layer = window.get(layer)?.downcast::<CFNumber>().ok()?.as_i64()?;
        let place = window.get(place)?.downcast::<CFDictionary>().ok()?;
        let mut b = CGRect::default();
        // SAFETY: the dictionary is the one the system made of a CGRect; `b` outlives the call.
        unsafe { CGRectMakeWithDictionaryRepresentation(Some(&place), &mut b) }.then_some(())?;
        // The scale of the screen is not known here: it is the same for all four.
        let scale = f64::from(rect.width) / b.size.width;
        let same = |points: f64, pixels: i32| (points * scale - f64::from(pixels)).abs() <= 1.0;
        let there = [1.0, 1.5, 2.0, 3.0].contains(&scale)
            && same(b.origin.x, rect.x)
            && same(b.origin.y, rect.y)
            && same(b.size.height, rect.height);
        let name: CFRetained<CFString> = window.get(name)?.downcast().ok()?;
        (layer == 0 && there).then(|| name.to_string())
    }
}

#[cfg(target_os = "macos")]
mod clipboard {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    /// Each thing, with its types and their data.
    pub type Things = Vec<Vec<(String, Option<Vec<u8>>)>>;

    pub fn read() -> Things {
        let items = NSPasteboard::generalPasteboard().pasteboardItems();
        let types = |item: objc2::rc::Retained<objc2_app_kit::NSPasteboardItem>| {
            let data = |kind: &NSString| item.dataForType(kind).map(|data| data.to_vec());
            item.types()
                .iter()
                .map(|kind| (kind.to_string(), data(&kind)))
                .collect()
        };
        items.into_iter().flatten().map(types).collect()
    }

    pub fn sizes(things: &Things) -> String {
        let types: usize = things.iter().map(Vec::len).sum();
        let bytes: usize = things
            .iter()
            .flatten()
            .filter_map(|(_, data)| data.as_ref().map(Vec::len))
            .sum();
        format!("{} things, {types} types, {bytes} bytes", things.len())
    }

    /// Names of types and sizes only.
    pub fn say_differences(before: &Things, after: &Things) {
        if before.len() != after.len() {
            println!("  things: {} -> {}", before.len(), after.len());
        }
        for (n, (before, after)) in before.iter().zip(after).enumerate() {
            let order = |types: &[(String, Option<Vec<u8>>)]| {
                let names: Vec<_> = types.iter().map(|(kind, _)| kind.as_str()).collect();
                names.join(", ")
            };
            if order(before) != order(after) {
                println!("  thing {n}, types before: {}", order(before));
                println!("  thing {n}, types after:  {}", order(after));
            }
            for (kind, data) in before {
                let size = |data: &Option<Vec<u8>>| data.as_ref().map(Vec::len);
                match after.iter().find(|(k, _)| k == kind) {
                    None => println!("  thing {n}, {kind}: gone, was {:?} bytes", size(data)),
                    Some((_, now)) if now != data => println!(
                        "  thing {n}, {kind}: other data, {:?} -> {:?} bytes",
                        size(data),
                        size(now)
                    ),
                    Some(_) => {}
                }
            }
        }
    }

    pub fn copy(text: &str) {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        // SAFETY: a constant of the framework's.
        board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("only on a Mac so far");
}
