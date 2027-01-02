//! The text of a piece of the screen: the person selects it, the system reads it. On a thread of
//! its own: both take long.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;
use std::{fs, thread};

use tyts_platform::{OcrError, Paster, SeenLine, Snip, SnipError, recognize_while};
use tyts_translate::{NotRead, Seen, paragraphs, pick};

use crate::models::lists_dir;

/// What the thread tells.
pub enum Told {
    /// The piece is there, and is being read.
    Snipped,
    /// The person changed their mind, before the piece was there or while it was read.
    Cancelled,
    Read(Result<String, NotRead>),
}

/// How often a selection given up is looked for: it may not have begun yet.
const AGAIN: Duration = Duration::from_millis(10);

/// One piece of the screen asked for.
#[derive(Clone, Default)]
pub struct Piece(Arc<Stages>);

#[derive(Default)]
struct Stages {
    given_up: AtomicBool,
    /// The person selects no more, or never will.
    over: AtomicBool,
}

impl Piece {
    /// From now on it opens nothing and reads nothing, but a selection that is on the screen
    /// already, or just about to be, is there until `take_away` has ended.
    pub fn give_up(&self) {
        self.0.given_up.store(true, Ordering::SeqCst);
    }

    fn is_wanted(&self) -> bool {
        !self.0.given_up.load(Ordering::SeqCst)
    }

    /// `cancel` ends the selection there is now, if there is one.
    fn take_away(&self, cancel: impl Fn()) {
        while !self.0.over.load(Ordering::SeqCst) {
            cancel();
            thread::sleep(AGAIN);
        }
    }

    fn select(&self, snip: impl FnOnce() -> Result<Snip, SnipError>) -> Result<Snip, SnipError> {
        if !self.is_wanted() {
            return Ok(Snip::Cancelled);
        }
        let picture = snip();
        if !self.is_wanted() {
            return Ok(Snip::Cancelled);
        }
        picture
    }
}

/// Whatever becomes of its thread, nobody waits for the piece for ever.
struct Over(Piece);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.0.over.store(true, Ordering::SeqCst);
    }
}

/// Ends the selection of a piece given up. `gone` ends when nothing is cancelled any more.
pub fn take_away(piece: Piece, paster: Option<Arc<Paster>>, gone: impl Send + 'static) {
    thread::spawn(move || {
        if let Some(paster) = paster {
            piece.take_away(|| paster.cancel_snip());
        }
        drop(gone);
    });
}

/// `languages`: codes of those the text may be in, the person's own first. `before`: ends when the
/// piece before this one is taken away, or this one could be cancelled in its place.
pub fn read(
    piece: Piece,
    paster: Option<Arc<Paster>>,
    before: Option<Receiver<()>>,
    languages: Vec<String>,
    tell: impl Fn(Told) + Send + 'static,
) {
    thread::spawn(move || {
        let wanted = piece.clone();
        let over = Over(piece);
        if let Some(before) = before {
            // It ends without a word.
            let _ = before.recv();
        }
        let picture = paster.map(|p| over.0.select(|| p.snip()));
        drop(over);
        let png = match picture {
            Some(Ok(Snip::Picture(png))) => png,
            Some(Ok(Snip::Cancelled)) => return tell(Told::Cancelled),
            Some(Err(SnipError::NotAllowed)) => return tell(Told::Read(Err(NotRead::Denied))),
            Some(Err(why)) => {
                tyts_core::log!("no piece of the screen: {why:?}");
                return tell(Told::Read(Err(NotRead::Failed)));
            }
            None => return tell(Told::Read(Err(NotRead::Failed))),
        };
        tell(Told::Snipped);
        let text = text_of(&png, &languages, || wanted.is_wanted());
        tell(text.map_or(Told::Cancelled, Told::Read));
    });
}

/// None: it is not wanted any more.
fn text_of(
    png: &[u8],
    languages: &[String],
    wanted: impl Fn() -> bool,
) -> Option<Result<String, NotRead>> {
    if !wanted() {
        return None;
    }
    let readings = recognize_while(png, languages, wanted)?.map_err(|why| {
        tyts_core::log!("the text of the screen was not read: {why:?}");
        match why {
            OcrError::NoEngine => NotRead::NoEngine,
            OcrError::Picture | OcrError::System(_) => NotRead::Failed,
        }
    });
    Some(readings.map(|readings| {
        best(readings, |code| {
            lists_dir().map(|dir| words(&dir, code)).unwrap_or_default()
        })
    }))
}

/// The text of the readings, each line from the one that reads it best. `words`: a language's.
fn best(readings: Vec<(String, Vec<SeenLine>)>, words: impl Fn(&str) -> HashSet<String>) -> String {
    // One reading, as on a Mac, has nothing to be compared with.
    let known: Vec<HashSet<String>> = match readings.len() {
        0 | 1 => vec![],
        _ => readings.iter().map(|(code, _)| words(code)).collect(),
    };
    let readings: Vec<(String, Vec<Seen>)> = readings
        .into_iter()
        .map(|(code, lines)| (code, lines.into_iter().map(seen).collect()))
        .collect();
    paragraphs(&pick(&readings, |word| {
        known.iter().any(|words| words.contains(word))
    }))
}

fn seen(line: SeenLine) -> Seen {
    let SeenLine { text, x, y, w, h } = line;
    Seen { text, x, y, w, h }
}

/// None for a language without a list.
fn words(dir: &Path, code: &str) -> HashSet<String> {
    let list = fs::read_to_string(dir.join(format!("{code}.txt"))).unwrap_or_default();
    list.lines().map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, y: f64) -> SeenLine {
        SeenLine {
            text: text.into(),
            x: 0.0,
            y,
            w: 200.0,
            h: 20.0,
        }
    }

    #[test]
    fn each_line_comes_from_the_reading_whose_words_are_known() {
        let list = |code: &str| {
            let words: &[&str] = match code {
                "ru" => &["кнопки", "окно"],
                _ => &["open", "the", "window"],
            };
            words.iter().map(|w| w.to_string()).collect()
        };
        let readings = vec![
            (
                "ru".into(),
                vec![line("Кнопки", 0.0), line("орен тне", 100.0)],
            ),
            (
                "en".into(),
                vec![line("KHonKb1", 0.0), line("open the", 100.0)],
            ),
        ];
        let text = best(readings, list);
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines, ["Кнопки", "open the"]);
    }

    #[test]
    fn one_reading_needs_no_lists() {
        let readings = vec![("uk".into(), vec![line("Слово", 0.0)])];
        let text = best(readings, |_| panic!("no list is read"));
        assert_eq!(text, "Слово");
        assert_eq!(best(vec![], |_| panic!()), "");
    }

    #[test]
    fn the_lists_beside_the_program_are_found() {
        let dir = lists_dir().unwrap();
        assert!(words(&dir, "en").contains("window"));
        assert!(words(&dir, "xx").is_empty());
    }

    #[test]
    fn without_a_paster_it_is_a_failure() {
        let (tell, told) = std::sync::mpsc::channel();
        let piece = Piece::default();
        read(piece, None, None, vec![], move |t| tell.send(t).unwrap());
        let told = told
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(matches!(told, Told::Read(Err(NotRead::Failed))));
    }

    fn is_cancelled(selected: Result<Snip, SnipError>) -> bool {
        matches!(selected, Ok(Snip::Cancelled))
    }

    #[test]
    fn a_piece_given_up_before_it_begins_never_opens_the_selection() {
        let piece = Piece::default();
        piece.give_up();
        assert!(is_cancelled(piece.select(|| panic!("it opened"))));
    }

    /// Given up after the last look and before the system has the selection: the first cancelling
    /// finds nothing there.
    #[test]
    fn a_piece_given_up_just_as_it_begins_is_cancelled_all_the_same() {
        let piece = Piece::default();
        let open = Arc::new(AtomicBool::new(false));
        let (tries, tried) = std::sync::mpsc::channel();
        let (its, there) = (piece.clone(), open.clone());
        let canceller = thread::spawn(move || {
            its.take_away(|| {
                there.store(false, Ordering::SeqCst);
                tries.send(()).unwrap();
            });
        });
        let over = Over(piece);
        let selected = over.0.select(|| {
            over.0.give_up();
            tried.recv().unwrap();
            open.store(true, Ordering::SeqCst);
            while open.load(Ordering::SeqCst) {
                thread::yield_now();
            }
            // Chosen in that very moment: it is not read.
            Ok(Snip::Picture(vec![1]))
        });
        assert!(is_cancelled(selected));
        drop(over);
        canceller.join().unwrap();
    }

    #[test]
    fn the_next_piece_waits_until_nothing_is_cancelled_any_more() {
        let (gone, before) = std::sync::mpsc::channel();
        let (tell, told) = std::sync::mpsc::channel();
        let tell = move |t| tell.send(t).unwrap();
        read(Piece::default(), None, Some(before), vec![], tell);
        assert!(told.recv_timeout(Duration::from_millis(100)).is_err());
        // The first one's thread has ended without a selection.
        let first = Piece::default();
        drop(Over(first.clone()));
        take_away(first, None, gone);
        assert!(told.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn a_reading_given_up_ends_without_a_text() {
        let piece = Piece::default();
        piece.give_up();
        // If it were read, this would be a failure: it is no picture.
        let text = text_of(b"", &["en".into()], || piece.is_wanted());
        assert!(text.is_none());
        let text = text_of(b"", &["en".into()], || true);
        assert!(text == Some(Err(NotRead::Failed)));
    }
}
