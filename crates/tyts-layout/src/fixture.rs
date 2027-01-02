//! Keyboards for the tests: what the letter keys of a US, a Russian and a Ukrainian keyboard type,
//! and the word lists of their languages.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::{KeyTable, Lexicon, Stroke};

pub(crate) const EN: u16 = 0;
pub(crate) const RU: u16 = 1;
pub(crate) const UK: u16 = 2;
const LANGS: [&str; 3] = ["en", "ru", "uk"];

/// The letter keys row by row, then the signs, "`" and the space.
const VKS: &[u8] = b"QWERTYUIOP\xdb\xddASDFGHJKL\xba\xdeZXCVBNM\xbc\xbe\xbf\xc0\x20";

fn layout(lower: &str, upper: &str, shifted_digits: &str) -> KeyTable {
    let row = |chars: &str, shift: bool| {
        assert_eq!(chars.chars().count(), VKS.len());
        VKS.iter()
            .zip(chars.chars())
            .map(|(&vk, c)| ((u16::from(vk), shift), c))
            .collect::<Vec<_>>()
    };
    let digits = |chars: &str, shift: bool| {
        (0x31..)
            .zip(chars.chars())
            .map(|(vk, c)| ((vk, shift), c))
            .collect::<Vec<_>>()
    };
    let rows = [
        row(lower, false),
        row(upper, true),
        digits(shifted_digits, true),
        digits("1234567", false),
    ];
    KeyTable::new(rows.concat())
}

pub(crate) static TABLES: LazyLock<Vec<KeyTable>> = LazyLock::new(|| {
    vec![
        layout(
            "qwertyuiop[]asdfghjkl;'zxcvbnm,./` ",
            "QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?~ ",
            "!@#$%^&",
        ),
        layout(
            "йцукенгшщзхъфывапролджэячсмитьбю.ё ",
            "ЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,Ё ",
            "!\"№;%:?",
        ),
        layout(
            "йцукенгшщзхїфівапролджєячсмитьбю.' ",
            "ЙЦУКЕНГШЩЗХЇФІВАПРОЛДЖЄЯЧСМИТЬБЮ,₴ ",
            "!\"№;%:?",
        ),
    ]
});

pub(crate) static LEXICONS: LazyLock<HashMap<String, Lexicon>> = LazyLock::new(|| {
    LANGS
        .iter()
        .map(|lang| {
            let file = format!(
                "{}/../../assets/layout/{lang}.txt",
                env!("CARGO_MANIFEST_DIR")
            );
            (
                lang.to_string(),
                Lexicon::new(std::fs::read_to_string(file).unwrap()),
            )
        })
        .collect()
});

pub(crate) fn word_list(lang: &str) -> String {
    let file = format!(
        "{}/../../assets/layout/{lang}.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(file).unwrap()
}

pub(crate) fn table(layout: u16) -> &'static KeyTable {
    &TABLES[usize::from(layout)]
}

pub(crate) fn lang(layout: u16) -> &'static str {
    LANGS[usize::from(layout)]
}

/// The strokes that type `text` in a layout.
pub(crate) fn strokes(text: &str, layout: u16) -> Vec<Stroke> {
    text.chars()
        .map(|c| {
            let (vk, shift) = table(layout)
                .key_of(c)
                .unwrap_or_else(|| panic!("no key for {c} in {layout}"));
            Stroke {
                vk,
                shift,
                caps: false,
                layout,
            }
        })
        .collect()
}
