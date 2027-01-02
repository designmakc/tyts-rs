//! The layouts this Mac has and how long a look at the desktop takes. Only asks: it presses
//! nothing and switches nothing.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    each_layout_types_its_own_characters();
    a_look_takes_no_time_from_the_hook();
    the_menu_bar_is_no_free_part();
}

/// On another thread nothing is known of it.
#[cfg(target_os = "macos")]
fn the_menu_bar_is_no_free_part() {
    let screens = tyts_platform::screens();
    let Some(main) = screens.first() else {
        return; // they are asleep
    };
    assert_eq!((main.bounds.x, main.bounds.y), (0, 0));
    assert!(main.work.y > 0 && main.work.height < main.bounds.height);
    for screen in screens {
        let (all, work) = (screen.bounds, screen.work);
        assert!(work.x >= all.x && work.x + work.width <= all.x + all.width);
        assert!(work.y >= all.y && work.y + work.height <= all.y + all.height);
    }
}

/// A key without Shift and with it.
#[cfg(target_os = "macos")]
type Expected = (u16, char, char);

#[cfg(target_os = "macos")]
fn each_layout_types_its_own_characters() {
    const LATIN: &[Expected] = &[
        (0x20, ' ', ' '),
        (0x31, '1', '!'),
        (0x51, 'q', 'Q'),
        (0xba, ';', ':'),
        (0xde, '\'', '"'),
    ];
    const RUSSIAN: &[Expected] = &[(0x51, 'й', 'Й'), (0x53, 'ы', 'Ы'), (0xba, 'ж', 'Ж')];
    const UKRAINIAN: &[Expected] = &[(0x51, 'й', 'Й'), (0x53, 'і', 'І'), (0xba, 'ж', 'Ж')];

    let all = tyts_platform::keyboards();
    assert!(!all.is_empty());
    let mut checked = vec![];
    for keyboard in &all {
        assert!(!keyboard.id.is_empty() && !keyboard.name.is_empty());
        println!(
            "{}: {}, {} keys",
            keyboard.id,
            keyboard.lang,
            keyboard.keys.len()
        );
        assert!(!keyboard.keys.iter().any(|(_, c)| c.is_control()));
        let (lang, expected) = match keyboard.id.trim_start_matches("com.apple.keylayout.") {
            "ABC" | "US" => ("en", LATIN),
            "Russian" | "RussianWin" => ("ru", RUSSIAN),
            "Ukrainian" | "Ukrainian-PC" => ("uk", UKRAINIAN),
            _ => continue,
        };
        assert_eq!(keyboard.lang, lang);
        for &(vk, plain, with_shift) in expected {
            for (shift, c) in [(false, plain), (true, with_shift)] {
                let key = keyboard.keys.iter().find(|(key, _)| *key == (vk, shift));
                assert_eq!(key.map(|(_, c)| *c), Some(c), "{vk:x} {shift}");
            }
        }
        checked.push(lang);
    }
    println!("checked by key: {checked:?}");
    assert!(
        checked.contains(&"en"),
        "neither ABC nor US: nothing is learned"
    );
}

#[cfg(target_os = "macos")]
fn a_look_takes_no_time_from_the_hook() {
    use std::time::{Duration, Instant};

    const LOOKS: u32 = 1000;
    let desktop = tyts_platform::Desktop::start(|| {});
    assert!(desktop.keyboard().is_some());
    let looking = std::thread::spawn(move || {
        let mut looks: Vec<_> = (0..LOOKS)
            .map(|_| {
                let start = Instant::now();
                let _ = (desktop.front(), desktop.keyboard(), desktop.full_screen());
                let without_caps = start.elapsed();
                desktop.caps();
                (start.elapsed(), without_caps)
            })
            .collect();
        let first = looks[0];
        looks.sort();
        (first, looks[looks.len() / 2], looks[looks.len() - 1])
    });
    let (first, usual, longest) = looking.join().unwrap();
    println!("all four, and without caps: {usual:?}; the first {first:?}, the longest {longest:?}");
    assert!(usual.0 < Duration::from_micros(200));
    // A hook has 5 ms for a key, the first one too.
    assert!(first.0 < Duration::from_millis(5));
}
