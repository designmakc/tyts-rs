//! A text translated as it is: each sentence beside its translation, lines and list markers kept.

use std::fmt;

use crate::TranslateError;
use crate::sentences::{is_space, line_units, unwrap_lines};

/// One line of a text.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    /// The marker of a list item or a quote.
    pub prefix: String,
    /// Each sentence and its translation. None: an empty line.
    pub pairs: Vec<(String, String)>,
}

// What the person translates is never printed.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line({} sentences)", self.pairs.len())
    }
}

/// Translates with `run`, which takes sentences and two codes. Through English when neither language is
/// English: the models only go to it and from it. A sentence without an answer stays as it is.
pub fn translate_text(
    text: &str,
    from: &str,
    to: &str,
    mut run: impl FnMut(&[String], &str, &str) -> Result<Vec<String>, TranslateError>,
) -> Result<Vec<Line>, TranslateError> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let lines: Vec<_> = unwrap_lines(&lines).iter().map(|l| line_units(l)).collect();
    let all: Vec<String> = lines.iter().flat_map(|(_, s)| s).cloned().collect();

    let mut done = all.clone();
    if from != to && !all.is_empty() {
        if from != "en" {
            done = or_as_it_is(run(&done, from, "en")?, &all);
        }
        if to != "en" {
            done = or_as_it_is(run(&done, "en", to)?, &all);
        }
    }
    let mut done = done.into_iter();
    let lines = lines.into_iter().map(|(prefix, sentences)| Line {
        prefix,
        pairs: sentences.into_iter().zip(done.by_ref()).collect(),
    });
    Ok(lines.collect())
}

fn or_as_it_is(answers: Vec<String>, sentences: &[String]) -> Vec<String> {
    let mut answers = answers.into_iter();
    let answer = |sentence: &String| {
        let answer = answers.next().unwrap_or_default();
        match answer.trim_matches(is_space) {
            "" => sentence.clone(),
            answer => answer.to_string(),
        }
    };
    sentences.iter().map(answer).collect()
}

/// A text too long to translate at once: the first part is translated, the second goes after it as it is, so
/// that pasting over the whole selection loses nothing. Cut where a line ends, else a sentence, else a word,
/// at or before `max` characters. Together the parts are the text.
pub fn cut_long(text: &str, max: usize) -> (&str, &str) {
    let Some((end, _)) = text.char_indices().nth(max) else {
        return (text, "");
    };
    let part = &text[..end];
    // Near the start of what fits is no place to cut: almost nothing would be translated.
    let late = |at: &usize| *at > 0 && part[..*at].chars().count() * 2 >= max;
    let at = [
        part.rfind('\n'),
        part.rfind(". ").map(|dot| dot + 1),
        part.rfind(' '),
    ];
    let at = at.into_iter().flatten().find(late).unwrap_or(end);
    text.split_at(at)
}

/// The translations as plain text, with the markers.
pub fn plain_text(lines: &[Line]) -> String {
    let line = |line: &Line| {
        let out: Vec<&str> = line.pairs.iter().map(|(_, out)| out.as_str()).collect();
        line.prefix.clone() + &out.join(" ")
    };
    lines.iter().map(line).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    type Answer = Result<Vec<String>, TranslateError>;

    fn marked(sentences: &[String], _: &str, to: &str) -> Answer {
        Ok(sentences.iter().map(|s| format!("{to}({s})")).collect())
    }

    fn line(prefix: &str, pairs: &[(&str, &str)]) -> Line {
        Line {
            prefix: prefix.into(),
            pairs: pairs
                .iter()
                .map(|(from, to)| (from.to_string(), to.to_string()))
                .collect(),
        }
    }

    #[test]
    fn a_text_goes_through_english_when_neither_side_is_english() {
        let mut calls = Vec::new();
        let mut run = |sentences: &[String], from: &str, to: &str| {
            calls.push(format!("{from}-{to}"));
            marked(sentences, from, to)
        };
        let lines = translate_text("Hallo. Wie geht es?\n\n- Gut", "de", "ru", &mut run).unwrap();
        assert_eq!(
            plain_text(&lines),
            "ru(en(Hallo.)) ru(en(Wie geht es?))\n\n- ru(en(Gut))"
        );
        let same = translate_text("Hello.", "en", "en", &mut run).unwrap();
        assert_eq!(plain_text(&same), "Hello.");
        assert!(translate_text(" \n", "de", "en", &mut run).is_ok());
        assert_eq!(calls, ["de-en", "en-ru"]);
    }

    #[test]
    fn every_sentence_is_beside_its_translation_and_lines_are_kept() {
        let lines = translate_text("Hallo. Wie geht es?\r\n\r\n- Gut", "de", "en", marked).unwrap();
        assert_eq!(
            lines,
            [
                line(
                    "",
                    &[
                        ("Hallo.", "en(Hallo.)"),
                        ("Wie geht es?", "en(Wie geht es?)")
                    ]
                ),
                line("", &[]),
                line("- ", &[("Gut", "en(Gut)")]),
            ]
        );
    }

    #[test]
    fn a_line_broken_inside_a_sentence_is_one_sentence() {
        let text = "This is a long\nsentence. And a word bro-\nken here.";
        let lines = translate_text(text, "en", "ru", marked).unwrap();
        let sentences: Vec<_> = lines.iter().flat_map(|l| &l.pairs).map(|p| &p.0).collect();
        assert_eq!(
            sentences,
            ["This is a long sentence.", "And a word broken here."]
        );
    }

    #[test]
    fn a_sentence_without_an_answer_stays_as_it_is() {
        let empty = |sentences: &[String], _: &str, _: &str| -> Answer {
            Ok(vec!["  ".into(), format!(" x({}) ", sentences[1])])
        };
        assert_eq!(
            translate_text("One. Two.", "en", "ru", empty).unwrap(),
            [line("", &[("One.", "One."), ("Two.", "x(Two.)")])]
        );
        // Fewer answers than sentences, on the way through English too.
        let fewer = |sentences: &[String], from: &str, to: &str| -> Answer {
            marked(&sentences[..1], from, to)
        };
        assert_eq!(
            translate_text("Eins. Zwei.", "de", "ru", fewer).unwrap(),
            [line("", &[("Eins.", "ru(en(Eins.))"), ("Zwei.", "Zwei.")])]
        );
    }

    #[test]
    fn an_error_of_the_engine_comes_out() {
        let broken = |_: &[String], _: &str, _: &str| -> Answer { Err(TranslateError::NoPair) };
        assert_eq!(
            translate_text("One.", "en", "ru", broken),
            Err(TranslateError::NoPair)
        );
    }

    #[test]
    fn a_text_that_fits_is_whole() {
        assert_eq!(cut_long("short text", 100), ("short text", ""));
        assert_eq!(cut_long("слово", 5), ("слово", ""));
        assert_eq!(cut_long("", 0), ("", ""));
    }

    #[test]
    fn a_long_text_is_cut_at_a_line_else_a_sentence_else_a_word() {
        let lines = "first line\nsecond line\nthird line";
        assert_eq!(
            cut_long(lines, 25),
            ("first line\nsecond line", "\nthird line")
        );
        let sentences = "One two three. Four five six. Seven eight.";
        assert_eq!(
            cut_long(sentences, 32),
            ("One two three. Four five six.", " Seven eight.")
        );
        assert_eq!(cut_long("alpha beta gamma", 12), ("alpha beta", " gamma"));
        // Near the start is no place to cut: most of what fits is translated.
        let greeting = format!("Hi,\n{}", "word ".repeat(20));
        assert!(cut_long(&greeting, 40).0.len() > 20);
    }

    #[test]
    fn length_is_in_characters_and_none_is_cut_in_two() {
        assert_eq!(cut_long("альфа бета гамма", 12), ("альфа бета", " гамма"));
        assert_eq!(cut_long("😀😀😀😀", 3), ("😀😀😀", "😀"));
        assert_eq!(cut_long("слово", 0), ("", "слово"));
        let solid = "ы".repeat(6000);
        let (head, rest) = cut_long(&solid, 4000);
        assert_eq!((head.chars().count(), rest.chars().count()), (4000, 2000));
    }

    #[test]
    fn six_thousand_characters_without_a_space_are_one_sentence() {
        let solid = "ы".repeat(6000);
        let lines = translate_text(&solid, "ru", "en", marked).unwrap();
        assert_eq!(lines, [line("", &[(&solid, &format!("en({solid})"))])]);
    }
}
