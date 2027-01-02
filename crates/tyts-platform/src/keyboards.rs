//! The keyboard layouts of the system, the window in front and the layout it types in.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock, TryLockError};

use crate::sys;

/// A layout the person has added in the system's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemKeyboard {
    /// "com.apple.keylayout.Russian" on a Mac, "04190419" on Windows.
    pub id: String,
    /// As the system names it, in the person's language.
    pub name: String,
    /// "ru": the language alone, in lower case. Empty when the system does not say.
    pub lang: String,
    /// What each key types, without Shift and with it. Dead keys and those that type nothing are
    /// left out.
    pub keys: Vec<((u16, bool), char)>,
}

/// In the system's order. On a Mac an input method (Pinyin) is not told: it has no keys of its own.
///
/// For the main thread: a Mac ends a program that asks from another one, so there nothing is
/// told on it.
pub fn keyboards() -> Vec<SystemKeyboard> {
    sys::keyboards()
}

/// What is in front, without waiting: for the hook's thread.
///
/// It looks at the system about once a second for what the system does not tell by itself. So make
/// one only while layouts are switched or fixed, and drop it after.
pub struct Desktop(sys::Desktop);

impl Desktop {
    /// `changed`: a layout was added or taken away, so ask `keyboards` again. On Windows it runs
    /// on a thread of its own, on a Mac on the main one.
    ///
    /// For the main thread; on a Mac that must run its loop, or nothing new is told.
    pub fn start(changed: impl Fn() + Send + 'static) -> Desktop {
        Desktop(sys::Desktop::start(Box::new(changed)))
    }

    /// The window and its program's file name in lower case ("chrome.exe", "google chrome"); empty
    /// when the system does not say. On a Mac the number is the program's, so two windows of one
    /// program are the same here.
    pub fn front(&self) -> (u64, String) {
        self.0.front()
    }

    /// The `id` of the layout the window in front types in. It may be an input method that
    /// `keyboards` does not tell.
    pub fn keyboard(&self) -> Option<String> {
        self.0.keyboard()
    }

    /// Whether Caps Lock is on.
    pub fn caps(&self) -> bool {
        self.0.caps()
    }

    /// Whether the program in front fills a screen: a game, a video, a presentation. Known with a
    /// delay of about a second.
    ///
    /// On a Mac that keeps the menu bar in full screen, a program in a full-screen Space stands
    /// under the bar and does not count, as in the old Tyts.
    pub fn full_screen(&self) -> bool {
        self.0.full_screen()
    }

    /// Asks for another layout; nothing is done if that window is not in front any more. The
    /// program may ignore it, or take it in a moment: look at `keyboard`.
    pub fn switch_to(&self, window: u64, id: &str) {
        self.0.switch_to(window, id);
    }
}

/// The latest value one thread has set. Reading never waits for the one who sets.
pub(crate) struct Latest<T> {
    places: [RwLock<T>; 2],
    now: AtomicUsize,
    setting: Mutex<()>,
}

/// The hook's thread reads: it must not go round for ever, whatever happens.
const TRIES: usize = 100;

impl<T: Clone + Default> Latest<T> {
    pub fn new(value: T) -> Latest<T> {
        Latest {
            places: [RwLock::new(value.clone()), RwLock::new(value)],
            now: AtomicUsize::new(0),
            setting: Mutex::new(()),
        }
    }

    /// The default, which stands for not known, when even many tries give nothing.
    pub fn get(&self) -> T {
        // No value only if two were set since the look at `now`: then the other place has the
        // latest. So the second try is already rare.
        (0..TRIES)
            .find_map(|_| self.get_at(self.now.load(Ordering::Acquire)))
            .unwrap_or_default()
    }

    fn get_at(&self, place: usize) -> Option<T> {
        let value = match self.places[place].try_read() {
            Ok(value) => value,
            Err(TryLockError::Poisoned(value)) => value.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        // Looked at while no one can write there: else it may be one that is not told of yet, and
        // the next look would give the one before it.
        (self.now.load(Ordering::Acquire) == place).then(|| value.clone())
    }

    /// As `set`, for the hook's thread: it does not wait, and the value is not kept while another
    /// thread sets one or reads the place for it.
    #[cfg(any(windows, test))]
    pub fn offer(&self, value: T) {
        // A lock poisoned by a panic is refused too: then the name is only asked for each time.
        let Ok(_setting) = self.setting.try_lock() else {
            return;
        };
        let other = 1 - self.now.load(Ordering::Acquire);
        if let Ok(mut place) = self.places[other].try_write() {
            *place = value;
            // Before it is told of: were this thread stopped in between, `get` would go round
            // and round in the hook. No test can stop it there. In `set` the lock is gone by the
            // end of the line that writes.
            drop(place);
            self.now.store(other, Ordering::Release);
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn set(&self, value: T) {
        let _setting = self.setting.lock().unwrap_or_else(|e| e.into_inner());
        let other = 1 - self.now.load(Ordering::Acquire);
        *self.places[other]
            .write()
            .unwrap_or_else(|e| e.into_inner()) = value;
        self.now.store(other, Ordering::Release);
    }
}

/// The one character a key types, if it is one that can be seen, or a space.
pub(crate) fn typed(units: &[u16]) -> Option<char> {
    let &[unit] = units else { return None };
    let c = char::from_u32(unit.into())?;
    let is_unseen = c.is_control()
        // Of text direction, joining and width; private ones, as the apple.
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e000}'..='\u{f8ff}');
    (!is_unseen).then_some(c)
}

/// "en-US" is "en".
pub(crate) fn language(tag: &str) -> String {
    let end = tag.find(['-', '_']).unwrap_or(tag.len());
    tag[..end].to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_key_types_one_character_that_can_be_seen() {
        let typed = |text: &str| super::typed(&text.encode_utf16().collect::<Vec<_>>());
        for c in ["a", "ї", "'", " ", "€", "ß"] {
            assert_eq!(typed(c), c.chars().next());
        }
        for nothing in [
            "", "ab", "\r", "\u{1b}", "\u{7f}", "\u{200c}", "\u{f8ff}", "😀",
        ] {
            assert_eq!(typed(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn the_language_is_the_first_part() {
        assert_eq!(language("en-US"), "en");
        assert_eq!(language("uk"), "uk");
        assert_eq!(language("zh_Hans"), "zh");
        assert_eq!(language("RU-ru"), "ru");
        assert_eq!(language(""), "");
    }

    /// What `get` gives after an offer of 2 on another thread; None: the offer waited.
    fn offered(latest: &Latest<i32>, held: impl Sized) -> Option<i32> {
        thread::scope(|scope| {
            let (tell, told) = channel();
            scope.spawn(move || {
                latest.offer(2);
                let _ = tell.send(latest.get());
            });
            let known = told.recv_timeout(Duration::from_secs(1)).ok();
            drop(held); // or a waiting one would never end
            known
        })
    }

    #[test]
    fn an_offer_does_not_wait_for_a_held_lock() {
        let latest = Latest::new(1);
        assert_eq!(offered(&latest, latest.setting.lock().unwrap()), Some(1));
        let latest = Latest::new(1);
        assert_eq!(offered(&latest, latest.places[1].read().unwrap()), Some(1));
        let latest = Latest::new(1);
        assert_eq!(offered(&latest, ()), Some(2));
    }

    #[test]
    fn a_value_not_told_of_yet_is_not_read() {
        let latest = Latest::new(1);
        latest.set(2); // to the place 1, after someone has looked where the latest was: at 0
        *latest.places[0].write().unwrap() = 3; // and the one who sets is stopped here
        assert_eq!(latest.get_at(0), None);
        assert_eq!(latest.get(), 2);
    }

    #[test]
    fn reading_ends_even_if_the_place_is_never_free() {
        let latest = Latest::new(1);
        let _held = latest.places[0].write().unwrap();
        assert_eq!(latest.get(), 0);
    }

    #[test]
    fn the_latest_value_is_read_whole_while_new_ones_are_set() {
        let latest = Latest::new((0, "0".to_string()));
        thread::scope(|scope| {
            scope.spawn(|| {
                for n in 1..=20_000 {
                    latest.set((n, n.to_string()));
                }
            });
            let mut last = 0;
            while last < 20_000 {
                let (n, text) = latest.get();
                assert_eq!(text, n.to_string());
                assert!(n >= last, "{n} after {last}");
                last = n;
            }
        });
    }
}
