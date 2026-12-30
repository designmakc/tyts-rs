//! How long the typist takes with one key, English, Russian and Ukrainian on: words of the three
//! lists typed right and in the wrong layout, everything on. The hook answers no key before.
//!
//! `cargo run --release -p tyts-layout --example typist`

use std::error::Error;
use std::time::{Duration, Instant};

use tyts_layout::{Desk, Do, Field, Front, KeyTable, Keyboard, Known, Lexicon, Rules, Typist};

const LAYOUTS: [(&str, &str); 3] = [
    ("en", "qwertyuiop[]asdfghjkl;'zxcvbnm,.`"),
    ("ru", "йцукенгшщзхъфывапролджэячсмитьбюё"),
    ("uk", "йцукенгшщзхїфівапролджєячсмитьбю'"),
];
/// The first of the letter keys: any codes do that are no other key's.
const FIRST: u16 = 0x100;
const SPACE: u16 = 0x20;

struct Window {
    layout: u16,
}

impl Desk for Window {
    fn front(&self) -> Front {
        Front {
            window: 1,
            program: "editor".to_owned(),
        }
    }
    fn layout(&self) -> Option<u16> {
        Some(self.layout)
    }
    fn caps(&self) -> bool {
        false
    }
    fn full_screen(&self) -> bool {
        false
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let keyboards = LAYOUTS.map(|(lang, row)| {
        let keys = (FIRST..).zip(row.chars()).map(|(vk, c)| ((vk, false), c));
        let table = KeyTable::new(keys.chain([((SPACE, false), ' ')]));
        Keyboard {
            id: lang.to_owned(),
            lang: lang.to_owned(),
            table,
        }
    });
    let mut lists = Vec::new();
    let mut words = Vec::new();
    for (l, k) in (0u16..).zip(&keyboards) {
        let file = format!(
            "{}/../../assets/layout/{}.txt",
            env!("CARGO_MANIFEST_DIR"),
            k.lang
        );
        let text = std::fs::read_to_string(file)?;
        words.extend(
            text.lines()
                .step_by(10)
                .enumerate()
                .map(|(i, w)| (i, l, w.to_owned())),
        );
        lists.push((k.lang.clone(), Lexicon::new(text)));
    }
    // The languages by turns: most words are typed in the layout of the one before.
    words.sort();
    let rules = Rules {
        auto_fix: true,
        two_caps: true,
        caps_lock: true,
        learn: true,
        ..Rules::default()
    };
    let mut typist = Typist::default();
    let _ = typist.configure(keyboards.to_vec(), rules, Known::default());
    let _ = typist.set_lexicons(lists);

    let mut window = Window { layout: 0 };
    let (mut at, mut fixed) = (0, 0);
    let mut times: Vec<(Duration, bool)> = Vec::new();
    for (_, meant, word) in &words {
        let table = &keyboards[usize::from(*meant)].table;
        let keys = word
            .chars()
            .filter_map(|c| table.key_of(c))
            .map(|(vk, _)| vk);
        for vk in keys.chain([SPACE]) {
            at += 50;
            let start = Instant::now();
            let (_, mut asked) = typist.key(vk, true, false, at, &window);
            times.push((start.elapsed(), vk == SPACE));
            let _ = typist.key(vk, false, false, at, &window);
            while !asked.is_empty() {
                let mut next = Vec::new();
                for what in asked {
                    match what {
                        Do::AskField(number) => next.extend(typist.field(number, Field::Plain, at)),
                        Do::Later => next.extend(typist.due(at, &window)),
                        Do::Switch { to, .. } => window.layout = to,
                        Do::Press(_) => {
                            fixed += 1;
                            next.extend(typist.pressed(at));
                        }
                        Do::ConvertSelection { .. } | Do::Tell(_) => {}
                    }
                }
                asked = next;
            }
        }
    }
    println!("{} words, {fixed} pieces pressed", words.len());
    for (name, ends) in [("letters", false), ("ends of words", true)] {
        let mut times: Vec<Duration> = times.iter().filter(|t| t.1 == ends).map(|t| t.0).collect();
        times.sort_unstable();
        let mean = times.iter().sum::<Duration>() / times.len() as u32;
        let part = |p: usize| times[(times.len() - 1) * p / 100];
        println!(
            "{name}: mean {mean:?}, 95% {:?}, worst {:?}",
            part(95),
            part(100)
        );
    }
    Ok(())
}
