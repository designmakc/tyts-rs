//! The text of a piece of the screen, from what the system's text recognition saw there.
//!
//! The picture is read by every engine of the person's languages, and each line is taken from the reading that
//! reads it best. One engine is not enough: a Russian one turns many English words into Cyrillic look-alikes
//! ("can" → "сап"), an English one turns Russian into Latin rubbish ("Кнопки" → "KHonKb1").

use std::fmt;

use unicode_script::{Script, UnicodeScript as _};

/// A line of the picture and its box; `y` grows downwards.
#[derive(Clone, PartialEq)]
pub struct Seen {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Without the words: they are from the person's screen.
impl fmt::Debug for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Seen")
            .field("letters", &self.text.chars().count())
            .field("x", &self.x)
            .field("y", &self.y)
            .field("w", &self.w)
            .field("h", &self.h)
            .finish()
    }
}

/// Letters of other scripts a recognizer writes for Latin ones: Cyrillic and Greek look-alikes, and the shapes
/// Windows' Russian engine was seen to give (п for n, и for u, д for g).
const LOOKALIKES: &str = "аеорсухпидтАВЕКМНОРСТХИДУПοαειкνρτυχΑΒΕΖΗΙΚΜΝΟΡΤΥΧ";

/// The lines of a picture, each from the reading that reads it best; the first reading wins a tie, so the
/// person's own language goes first. `known` tells whether a word, in lower case, is in a list of words.
/// Lines of different readings that cover the same place are one line there; a line one reading split in two and
/// another did not is taken whole from either.
pub fn pick(readings: &[(String, Vec<Seen>)], known: impl Fn(&str) -> bool) -> Vec<Seen> {
    let readings: Vec<&[Seen]> = readings
        .iter()
        .map(|(_, lines)| lines.as_slice())
        .filter(|lines| !lines.is_empty())
        .collect();
    if readings.len() < 2 {
        return readings.concat();
    }
    let mut ordered: Vec<(Place, Vec<Seen>)> = Vec::new();
    let (mut own, others): (Vec<Place>, Vec<Place>) = places(&readings)
        .into_iter()
        .partition(|place| place.first().is_some());
    // The first reading's order, so that columns stay apart; what it has no line for goes by its height.
    own.sort_by_key(Place::first);
    for place in own {
        let lines = best(&place, &known);
        ordered.push((place, lines));
    }
    for place in others {
        let at = ordered.iter().position(|(p, _)| p.top() > place.top());
        let lines = best(&place, &known);
        ordered.insert(at.unwrap_or(ordered.len()), (place, lines));
    }
    ordered.into_iter().flat_map(|(_, lines)| lines).collect()
}

struct Item<'a> {
    reading: usize,
    index: usize,
    line: &'a Seen,
}

/// The lines that cover one place, by reading.
struct Place<'a>(Vec<Item<'a>>);

impl Place<'_> {
    /// Where the first reading has it.
    fn first(&self) -> Option<usize> {
        self.0.iter().find(|i| i.reading == 0).map(|i| i.index)
    }

    fn top(&self) -> f64 {
        self.0
            .iter()
            .map(|i| i.line.y)
            .fold(f64::INFINITY, f64::min)
    }
}

/// Lines of different readings that overlap, joined.
fn places<'a>(readings: &[&'a [Seen]]) -> Vec<Place<'a>> {
    let mut places: Vec<Place> = Vec::new();
    for (reading, lines) in readings.iter().enumerate() {
        for (index, line) in lines.iter().enumerate() {
            let touches = |place: &mut Place| {
                let mut others = place.0.iter().filter(|i| i.reading != reading);
                others.any(|i| overlap(i.line, line))
            };
            // The new line may be what joins several places.
            let mut joined: Vec<Item> = places.extract_if(.., touches).flat_map(|p| p.0).collect();
            joined.push(Item {
                reading,
                index,
                line,
            });
            joined.sort_by_key(|i| (i.reading, i.index));
            places.push(Place(joined));
        }
    }
    places
}

fn overlap(a: &Seen, b: &Seen) -> bool {
    let vertical = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    let horizontal = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    vertical > 0.5 * a.h.min(b.h) && horizontal > 0.0
}

fn best(place: &Place, known: &impl Fn(&str) -> bool) -> Vec<Seen> {
    let read: Vec<(&[Item], String)> = place
        .0
        .chunk_by(|a, b| a.reading == b.reading)
        .map(|items| {
            let texts: Vec<&str> = items.iter().map(|i| i.line.text.as_str()).collect();
            (items, texts.join(" "))
        })
        .collect();
    let mut chosen = 0;
    for (i, (_, text)) in read.iter().enumerate() {
        if score(text, known) > score(&read[chosen].1, known) {
            chosen = i;
        }
    }
    let mut lines: Vec<Seen> = read[chosen].0.iter().map(|i| i.line.clone()).collect();
    // One line: its words that another reading reads better are taken from there.
    if let [line] = lines.as_mut_slice() {
        for (i, (_, text)) in read.iter().enumerate() {
            if i != chosen {
                line.text = merge(&line.text, text, known);
            }
        }
    }
    lines
}

/// A word without the signs around it; apostrophes and hyphens inside stay.
fn core(token: &str) -> &str {
    token.trim_matches(|c: char| !c.is_alphanumeric())
}

fn letters(token: &str) -> String {
    core(token).chars().filter(|c| c.is_alphabetic()).collect()
}

fn latin(c: char) -> bool {
    c.script() == Script::Latin
}

fn mixed(letters: &str) -> bool {
    letters.chars().any(latin) && !letters.chars().all(latin)
}

fn lookalike(letters: &str) -> bool {
    letters.chars().all(|c| LOOKALIKES.contains(c))
}

/// Whether a bracket or a bar stands next to a letter: "a[ready", "[п", "FastAP|".
fn broken(token: &str) -> bool {
    let bracket = |c: char| "[]|{}".contains(c);
    pairs(token)
        .any(|(a, b)| (a.is_alphabetic() && bracket(b)) || (bracket(a) && b.is_alphabetic()))
}

fn pairs(text: &str) -> impl Iterator<Item = (char, char)> {
    text.chars().zip(text.chars().skip(1))
}

fn is_known(core: &str, known: &impl Fn(&str) -> bool) -> bool {
    let word = core.to_lowercase();
    known(&word)
        || known(&word.replace(['\'', '’'], ""))
        || (word.contains('-') && word.split('-').all(|part| !part.is_empty() && known(part)))
}

/// How well a line reads: a word from the lists counts for it; a word that mixes scripts, holds a bracket by a
/// letter, or is of look-alike letters between Latin words, against it.
fn score(text: &str, known: &impl Fn(&str) -> bool) -> i32 {
    let tokens: Vec<(&str, String)> = text.split_whitespace().map(|t| (t, letters(t))).collect();
    let is_latin = |letters: &str| letters.chars().all(latin);
    let mut score = 0;
    for (i, (token, own)) in tokens.iter().enumerate() {
        if own.is_empty() {
            continue;
        }
        if broken(token) || mixed(own) {
            score -= 1;
            continue;
        }
        if !is_latin(own) && lookalike(own) {
            let word = |(_, letters): &&(&str, String)| !letters.is_empty();
            let before = tokens[..i].iter().rev().find(word);
            let after = tokens[i + 1..].iter().find(word);
            let mut around = before.into_iter().chain(after).peekable();
            if around.peek().is_some() && around.all(|(_, letters)| is_latin(letters)) {
                score -= 1;
                continue;
            }
        }
        score += i32::from(is_known(core(token), known));
    }
    score
}

/// A word a recognizer may have got wrong: a bracket or a digit among its letters, scripts mixed, or only
/// look-alike letters of another script than Latin.
fn doubtful(token: &str) -> bool {
    let own = letters(token);
    if own.is_empty() {
        return false;
    }
    broken(token)
        || digits_inside(token)
        || mixed(&own)
        || (!own.chars().all(latin) && lookalike(&own))
}

fn digits_inside(token: &str) -> bool {
    let after_letter = token.trim_start_matches(|c: char| !c.is_alphabetic());
    let inside = after_letter.trim_end_matches(|c: char| !c.is_alphabetic());
    inside
        .split(|c: char| !c.is_alphabetic() && !c.is_ascii_digit())
        .any(|run| {
            let run = run.trim_matches(|c: char| c.is_ascii_digit());
            run.contains(|c: char| c.is_ascii_digit())
        })
}

/// A line with the words another reading of it reads better. The two are lined up by the words they share, and a
/// stretch where they differ that holds a doubtful word is taken from the other when the line then scores
/// higher: "Translate (п place" → "Translate in place", while "ГБ" stays though "rS" is in a list. Words only
/// one of them has stay as the line has them.
fn merge(line: &str, other: &str, known: &impl Fn(&str) -> bool) -> String {
    let a: Vec<&str> = line.split_whitespace().collect();
    let b: Vec<&str> = other.split_whitespace().collect();
    // How many words the ends of the two share, from each pair of words on.
    let mut shared = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            shared[i][j] = if a[i] == b[j] {
                shared[i + 1][j + 1] + 1
            } else {
                shared[i + 1][j].max(shared[i][j + 1])
            };
        }
    }
    let mut out: Vec<&str> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push(a[i]);
            i += 1;
            j += 1;
            continue;
        }
        // The next pair of shared words ends this stretch; with none left, the ends do.
        let (mut end_a, mut end_b) = (i, j);
        if shared[i][j] == 0 {
            (end_a, end_b) = (a.len(), b.len());
        } else {
            while a[end_a] != b[end_b] {
                if shared[end_a + 1][end_b] >= shared[end_a][end_b + 1] {
                    end_a += 1;
                } else {
                    end_b += 1;
                }
            }
        }
        // As many words on both sides: word by word; else the stretch whole.
        let step = if end_a - i == end_b - j {
            1
        } else {
            usize::MAX
        };
        while i < end_a || j < end_b {
            let next_a = end_a.min(i.saturating_add(step));
            let next_b = end_b.min(j.saturating_add(step));
            let (own, theirs) = (&a[i..next_a], &b[j..next_b]);
            let with =
                |words: &[&str]| score(&[&out, words, &a[next_a..]].concat().join(" "), known);
            let better = !theirs.is_empty()
                && own.iter().any(|word| doubtful(word))
                && with(theirs) > with(own);
            out.extend(if better { theirs } else { own });
            (i, j) = (next_a, next_b);
        }
    }
    out.join(" ")
}

/// A gap under a line wider than this share of the usual line's height starts a new paragraph.
const PARAGRAPH_GAP: f64 = 0.8;

/// The lines as text: those close under each other are one paragraph, and a word hyphenated at the end of a line
/// is joined back. A wider gap, or a line that starts far to the side of the one above, starts a new paragraph.
pub fn paragraphs(lines: &[Seen]) -> String {
    let lines: Vec<(&Seen, &str)> = lines
        .iter()
        .map(|line| (line, line.text.trim()))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    let mut heights: Vec<f64> = lines.iter().map(|(line, _)| line.h).collect();
    heights.sort_by(f64::total_cmp);
    let height = heights.get(heights.len() / 2).copied().unwrap_or_default();

    let mut out = String::new();
    let mut above: Option<&Seen> = None;
    for (line, text) in lines {
        let together = above.is_some_and(|above| {
            line.y - (above.y + above.h) < PARAGRAPH_GAP * height
                && line.y >= above.y
                && (line.x - above.x).abs() < 2.0 * height
        });
        if together {
            let cut = out
                .strip_suffix('-')
                .is_some_and(|o| o.ends_with(char::is_alphabetic));
            if cut && text.starts_with(char::is_lowercase) {
                out.pop();
            } else {
                out.push(' ');
            }
        } else if above.is_some() {
            out.push_str("\n\n");
        }
        out.push_str(text);
        above = Some(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::LazyLock;

    static WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
        ["en", "ru"]
            .iter()
            .flat_map(|code| {
                let list = format!(
                    "{}/../../assets/layout/{code}.txt",
                    env!("CARGO_MANIFEST_DIR")
                );
                let list = std::fs::read_to_string(list).unwrap();
                list.lines().map(String::from).collect::<Vec<_>>()
            })
            .collect()
    });

    #[test]
    fn a_line_is_never_told_with_its_words() {
        let told = format!("{:?}", seen("чапля heron", 1.0, 2.5, 30.0, 4.0));
        assert!(!told.contains("чапля") && !told.contains("heron"));
        assert_eq!(
            told,
            "Seen { letters: 11, x: 1.0, y: 2.5, w: 30.0, h: 4.0 }"
        );
    }

    fn known(word: &str) -> bool {
        WORDS.contains(word)
    }

    fn seen(text: &str, x: f64, y: f64, w: f64, h: f64) -> Seen {
        let text = text.to_owned();
        Seen { text, x, y, w, h }
    }

    fn reading(language: &str, texts: &[&str]) -> (String, Vec<Seen>) {
        let lines = (0u8..)
            .zip(texts)
            .map(|(i, text)| seen(text, 10.0, 10.0 + f64::from(i) * 21.0, 880.0, 13.0));
        (language.into(), lines.collect())
    }

    fn picked(readings: &[(String, Vec<Seen>)]) -> Vec<String> {
        pick(readings, known).into_iter().map(|l| l.text).collect()
    }

    // What the two engines of Windows read from text drawn at 13 px, scaled up twice.
    const ENGLISH: [&str; 4] = [
        "Mozilla's —32 MB model (Bergamot) mistranslates short instructions: the owner asked whether",
        "the speech engine (CTranslate2 runtime, RTX card) can be used for translation. Yes, the engine and",
        "the card can. Whisper can't translate text, so a new model is needed, chosen with a setting.",
        "the CUDA libraries in the gpu part; one FastAPl app; a model catalog (engine/models.json); downloads.",
    ];
    const ENGLISH_BY_RUSSIAN: [&str; 4] = [
        "Mozilla's —32 МВ model (Bergamot) mistranslates short instructions: the owner asked whether",
        "the speech engine (CTranslate2 runtime, RTX card) сап be used for translation. Yes, the engine and",
        "the card сап. Whisper can't translate text, so а new model is needed, chosen with а setting.",
        "the CUDA libraries [п the дри part; опе FastAPl арр; а model catalog (engine/models.json); downloads.",
    ];
    const MIXED: [&str; 3] = [
        "Кнопки сундука и молнии поменять местами.",
        "открой Settings и включи Translate in place, потом нажми Paste.",
        "скачать модель TranslateGemma 48 (2,5 ГБ) для видеокарты RTX 2080 SUPER.",
    ];
    const MIXED_BY_ENGLISH: [&str; 3] = [
        "KHonKb1 CYHAYKa Moni-Olbi not,aeHRTb MeaaMb1.",
        "OTKPOVi Settings BK.mOl-U1 Translate in place, nOTOM Haxtvlbl Paste.",
        "CKagaTb MOAenb TranslateGemma 4B (2,5 rS) AnR BblAeOGPTbl RTX 2080 SUPER.",
    ];

    #[test]
    fn lookalikes_between_english_words_count_against_a_line() {
        let score = |text| score(text, &known);
        assert!(
            score("the card can. Whisper can't translate text")
                > score("the card сап. Whisper can't translate text")
        );
        assert!(score("so a new model") > score("so а new model"));
    }

    #[test]
    fn a_russian_word_next_to_an_english_one_is_no_lookalike() {
        assert_eq!(score("открой Settings и включи Translate", &known), 5);
    }

    #[test]
    fn a_bracket_by_a_letter_or_mixed_scripts_count_against_a_word() {
        assert_eq!(score("a[ready", &known), -1);
        assert_eq!(score("KНопКи", &known), -1);
        assert_eq!(score("— 2080, (2,5)", &known), 0);
    }

    #[test]
    fn a_stretch_the_other_reading_reads_better_is_taken_from_it() {
        assert_eq!(
            merge(
                "Открой Settings и включи Translate (п place.",
                "OTKPOVi Settings BK.mOl-U1 Translate in place.",
                &known
            ),
            "Открой Settings и включи Translate in place."
        );
        assert_eq!(
            merge(
                "Открой Settings и включи Translate in р1асе, потом",
                "OTKpovi Settings Translate in place, noTOM",
                &known
            ),
            "Открой Settings и включи Translate in place, потом"
        );
    }

    #[test]
    fn words_read_alike_or_no_better_or_by_one_only_stay() {
        for (line, other) in [
            ("а потом нажми", "a noTOM HaxM"),
            ("the card can", "the card"),
            ("the card", "the card can"),
            ("", "the card"),
        ] {
            assert_eq!(merge(line, other, &known), line);
        }
    }

    #[test]
    fn english_text_is_taken_from_the_english_engine_line_by_line() {
        let readings = [
            reading("ru", &ENGLISH_BY_RUSSIAN),
            reading("en-US", &ENGLISH),
        ];
        assert_eq!(picked(&readings), ENGLISH);
    }

    #[test]
    fn russian_text_with_english_words_is_taken_from_the_russian_engine() {
        let readings = [reading("ru", &MIXED), reading("en-US", &MIXED_BY_ENGLISH)];
        assert_eq!(picked(&readings), MIXED);
    }

    #[test]
    fn a_picture_of_both_takes_each_line_from_the_engine_that_reads_it() {
        let readings = [
            reading("ru", &[ENGLISH_BY_RUSSIAN[2], MIXED[0]]),
            reading("en-US", &[ENGLISH[2], MIXED_BY_ENGLISH[0]]),
        ];
        assert_eq!(picked(&readings), [ENGLISH[2], MIXED[0]]);
    }

    #[test]
    fn a_line_split_in_two_is_taken_whole_from_the_other_in_the_first_ones_order() {
        let russian = vec![
            seen("the card сап", 10.0, 10.0, 200.0, 13.0),
            seen("be used", 230.0, 10.0, 100.0, 13.0),
            seen("Кнопки сундука", 10.0, 40.0, 200.0, 13.0),
        ];
        let english = vec![
            seen("KHonKb1 CYHAYKa", 10.0, 40.0, 200.0, 13.0),
            seen("the card can be used", 10.0, 10.0, 320.0, 13.0),
        ];
        let readings = [("ru".into(), russian), ("en-US".into(), english)];
        assert_eq!(
            picked(&readings),
            ["the card can be used", "Кнопки сундука"]
        );
    }

    #[test]
    fn one_reading_is_taken_as_it_is() {
        assert_eq!(picked(&[reading("ru", &MIXED)]), MIXED);
        assert_eq!(
            picked(&[reading("en-US", &[]), reading("ru", &MIXED)]),
            MIXED
        );
        assert!(picked(&[]).is_empty());
    }

    #[test]
    fn a_line_only_one_engine_saw_is_kept_in_its_place() {
        for (y, order) in [(60.0, [MIXED[0], "Paste"]), (-20.0, ["Paste", MIXED[0]])] {
            let english = vec![seen("Paste", 10.0, y, 50.0, 13.0)];
            let readings = [reading("ru", &[MIXED[0]]), ("en-US".into(), english)];
            assert_eq!(picked(&readings), order);
        }
    }

    #[test]
    fn nonsense_for_a_place_breaks_nothing() {
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            let lines = vec![seen("a", bad, bad, bad, bad), seen("b", 0.0, bad, 1.0, 0.0)];
            let readings = [("ru".into(), lines.clone()), ("en".into(), lines)];
            assert!(!paragraphs(&pick(&readings, known)).is_empty());
        }
    }

    fn line(text: &str, y: f64) -> Seen {
        seen(text, 10.0, y, 300.0, 20.0)
    }

    #[test]
    fn close_lines_are_one_paragraph_and_a_hyphenated_word_is_joined_back() {
        let lines = [
            line("The build failed again, so we have to", 0.0),
            line("check the log be-", 26.0),
            line("fore the release.", 52.0),
        ];
        assert_eq!(
            paragraphs(&lines),
            "The build failed again, so we have to check the log before the release."
        );
    }

    #[test]
    fn a_wide_gap_or_a_line_far_to_the_side_starts_a_paragraph() {
        let lines = [
            line("Settings", 0.0),
            line("Dark mode", 60.0),
            line("Turn it on", 86.0),
            seen("Cancel", 400.0, 112.0, 300.0, 20.0),
        ];
        assert_eq!(
            paragraphs(&lines),
            "Settings\n\nDark mode Turn it on\n\nCancel"
        );
    }

    #[test]
    fn a_dash_between_words_stays_and_empty_lines_are_skipped() {
        let lines = [
            line("A well-", 0.0),
            line("Known fact", 26.0),
            line("  ", 52.0),
        ];
        assert_eq!(paragraphs(&lines), "A well- Known fact");
        assert_eq!(paragraphs(&[]), "");
    }
}
