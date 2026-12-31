//! The text of a picture, read by the system's own recognition.

use crate::sys;

/// A line of text in a picture: where it is from the top left, in the picture's pixels.
///
/// Not `Debug`: the text is the person's.
#[derive(Clone, PartialEq)]
pub struct SeenLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcrError {
    /// The system reads none of the languages.
    NoEngine,
    /// The picture cannot be read.
    Picture,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

/// Each with its language.
pub(crate) type Readings = Vec<(String, Vec<SeenLine>)>;

/// Reads a PNG. `languages`: codes such as "ru", the most wanted first. Gives a reading for each
/// engine, with its language. Windows has an engine for a language, of those the person has
/// installed; a Mac has one for all, and its reading is named by the first language it knows.
///
/// It takes up to seconds: not for the main thread, nor for the hook's. On a Mac the first reading
/// by a new build of the program takes about a minute, at most three, and the program must begin
/// with `read_picture_if_asked`.
///
/// `None` when the person has cancelled: `wanted` is asked again and again on this thread, and once
/// it is false the reading ends. Windows asks it only before the reading and after.
pub fn recognize_while(
    png: &[u8],
    languages: &[String],
    wanted: impl Fn() -> bool,
) -> Option<Result<Readings, OcrError>> {
    let Some(size) = size_of_png(png) else {
        return Some(Err(OcrError::Picture));
    };
    sys::recognize_while(png, size, languages, &wanted)
}

/// `recognize_while` that no one cancels.
pub fn recognize(png: &[u8], languages: &[String]) -> Result<Readings, OcrError> {
    recognize_while(png, languages, || true).unwrap_or(Err(OcrError::System(0)))
}

/// The first thing `main` does, before it looks for another Tyts, opens windows or writes a log.
/// True when this process was started by `recognize_while` to read a picture: that is done, and `main`
/// returns.
///
/// On a Mac the system's recognition keeps some 40 MB for good, so it works in a process that ends.
pub fn read_picture_if_asked() -> bool {
    sys::read_picture_if_asked()
}

/// The width and height. None when it is no whole PNG: Vision reads what there is of a half.
pub(crate) fn size_of_png(png: &[u8]) -> Option<(u32, u32)> {
    let mut chunks = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut size = None;
    loop {
        let (length, rest) = chunks.split_first_chunk()?;
        let length = u32::from_be_bytes(*length) as usize;
        let (name, rest) = rest.split_first_chunk::<4>()?;
        let (data, rest) = rest.split_at_checked(length)?;
        match name {
            b"IHDR" => {
                let (width, rest) = data.split_first_chunk()?;
                let height = rest.first_chunk()?;
                size = Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)));
            }
            b"IEND" => return size,
            _ => {}
        }
        chunks = rest.split_first_chunk::<4>()?.1; // the check sum
    }
}

/// Which of the system's languages read the ones wanted: the places of both, in the order wanted
/// and each of the system's once. "ru" is wanted of "ru-RU" too.
pub(crate) fn chosen(wanted: &[String], known: &[String]) -> Vec<(usize, usize)> {
    let mut taken: Vec<(usize, usize)> = vec![];
    for (place, want) in wanted.iter().enumerate() {
        let want = want.to_ascii_lowercase();
        let is_wanted = |known: &String| {
            let known = known.to_ascii_lowercase();
            let rest = known.strip_prefix(&want);
            !want.is_empty() && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        };
        if let Some(found) = known.iter().position(is_wanted)
            && taken.iter().all(|&(_, other)| other != found)
        {
            taken.push((place, found));
        }
    }
    taken
}

/// How much larger the picture is to be read, 1 for as it is. `heights`: of the lines a first
/// reading found. `longest`: the longer side of the picture, `most`: what the engine takes.
///
/// Engines misread small text; three times larger was worse than twice.
#[cfg(any(windows, test))]
pub(crate) fn enlarged(heights: &mut [f64], longest: u32, most: u32) -> u32 {
    const SMALL: f64 = 20.0;
    heights.sort_by(f64::total_cmp);
    let is_small = heights.get(heights.len() / 2).is_some_and(|&h| h < SMALL);
    if is_small && longest <= most / 2 {
        2
    } else {
        1
    }
}

/// A line from the boxes of its words, each `(x, y, w, h)` in a picture `scale` times larger.
/// None when it has no words.
#[cfg(any(windows, test))]
pub(crate) fn line_of(
    text: String,
    words: &[(f64, f64, f64, f64)],
    scale: f64,
) -> Option<SeenLine> {
    let edges = |&(x, y, w, h): &(f64, f64, f64, f64)| [x, y, x + w, y + h];
    let [left, top, right, bottom] = words.iter().map(edges).reduce(|a, b| {
        let (least, most) = (f64::min, f64::max);
        [
            least(a[0], b[0]),
            least(a[1], b[1]),
            most(a[2], b[2]),
            most(a[3], b[3]),
        ]
    })?;
    Some(SeenLine {
        text,
        x: left / scale,
        y: top / scale,
        w: (right - left) / scale,
        h: (bottom - top) / scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|&code| code.into()).collect()
    }

    #[test]
    fn languages_are_taken_in_the_order_wanted_and_each_once() {
        let known = all(&["en-GB", "en-US", "ru-RU", "zh-Hans-CN"]);
        for (wanted, taken) in [
            (&["ru", "en"][..], &[(0, 2), (1, 0)][..]),
            (&["uk", "en-us", "en-US"], &[(1, 1)]),
            (&["zh-Hans", "zh"], &[(0, 3)]),
            (&["uk", "e", ""], &[]),
            (&[], &[]),
        ] {
            assert_eq!(chosen(&all(wanted), &known), taken, "{wanted:?}");
        }
    }

    #[test]
    fn small_text_is_enlarged_twice_when_the_engine_takes_it() {
        assert_eq!(enlarged(&mut [30.0, 12.0, 14.0], 1000, 2600), 2);
        // The usual line decides.
        assert_eq!(enlarged(&mut [12.0, 20.0, 30.0], 1000, 2600), 1);
        assert_eq!(enlarged(&mut [12.0], 1300, 2600), 2);
        assert_eq!(enlarged(&mut [12.0], 1301, 2600), 1);
        assert_eq!(enlarged(&mut [], 1000, 2600), 1);
    }

    #[test]
    fn a_line_is_where_all_its_words_are() {
        let words = [(20.0, 12.0, 30.0, 10.0), (60.0, 10.0, 20.0, 16.0)];
        let line = line_of("one two".into(), &words, 2.0).unwrap();
        assert!(line.text == "one two");
        let place = (line.x, line.y, line.w, line.h);
        assert_eq!(place, (10.0, 5.0, 30.0, 8.0));
        assert!(line_of("one".into(), &[], 1.0).is_none());
    }
}
