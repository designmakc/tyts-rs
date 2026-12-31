//! Words of the two tracks into lines: who said what, in order.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::Track;

/// A word with its punctuation, and when it was said: seconds from the start of the call.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Said {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub who: Track,
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// The person put it right.
    #[serde(default)]
    pub edited: bool,
}

/// A pause this long after a full stop starts a new line, in seconds.
const PAUSE: f64 = 1.5;
/// A monologue is cut at the next full stop after so many seconds.
const LONGEST: f64 = 45.0;
/// Between their word and my microphone hearing it, in seconds.
const ECHO: f64 = 1.5;

/// The microphone's words and the computer's as lines by time, without what the microphone heard of the others.
pub fn meeting(mut mine: Vec<Said>, mut theirs: Vec<Said>) -> Vec<Line> {
    for words in [&mut mine, &mut theirs] {
        words.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    let mut lines = group(drop_echo(mine, &theirs), Track::Microphone);
    lines.extend(group(theirs, Track::Computer));
    lines.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
    lines
}

/// The words of the only track, a file's or a voice note's, as lines by time.
pub fn solo(mut words: Vec<Said>) -> Vec<Line> {
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    group(words, Track::Microphone)
}

fn group(words: Vec<Said>, who: Track) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for Said { word, start, end } in words {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if let Some(last) = lines.last_mut() {
            let over = start - last.end > PAUSE || last.end - last.start > LONGEST;
            if !(over && ends_sentence(&last.text)) {
                last.text.push(' ');
                last.text.push_str(word);
                last.end = end;
                continue;
            }
        }
        let text = word.to_owned();
        lines.push(Line {
            who,
            start,
            end,
            text,
            edited: false,
        });
    }
    lines
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['\'', '"', ')', '»', '”'])
        .ends_with(['.', '!', '?', '…'])
}

/// Without headphones the microphone hears the others too: my words they said at the same moment go. Word by
/// word, since my own speech and the echo may be in one breath. A word too short to judge (a, is, и) goes with
/// the judged word nearest to it. Both by time.
fn drop_echo(mine: Vec<Said>, theirs: &[Said]) -> Vec<Said> {
    let their_tokens: Vec<Vec<String>> = theirs.iter().map(|w| tokens(&w.word)).collect();
    let mut from = 0;
    let judged: Vec<Option<bool>> = mine
        .iter()
        .map(|word| {
            let own = tokens(&word.word);
            if own.is_empty() {
                return None;
            }
            while theirs.get(from).is_some_and(|t| t.end < word.start - ECHO) {
                from += 1;
            }
            let near: HashSet<&String> = theirs[from..]
                .iter()
                .zip(&their_tokens[from..])
                .take_while(|(t, _)| t.start <= word.end + ECHO)
                .flat_map(|(_, tokens)| tokens)
                .collect();
            Some(own.iter().all(|token| near.contains(token)))
        })
        .collect();

    // For each word the judged one before it and after it.
    let mut last = None;
    let before: Vec<Option<usize>> = (0..mine.len())
        .map(|i| {
            last = judged[i].map(|_| i).or(last);
            last
        })
        .collect();
    let mut next = None;
    let mut after: Vec<Option<usize>> = (0..mine.len())
        .rev()
        .map(|i| {
            next = judged[i].map(|_| i).or(next);
            next
        })
        .collect();
    after.reverse();

    let echo: Vec<bool> = (0..mine.len())
        .map(|i| {
            let since = before[i].map_or(f64::INFINITY, |n| mine[i].start - mine[n].end);
            let until = after[i].map_or(f64::INFINITY, |n| mine[n].start - mine[i].end);
            let nearest = if judged[i].is_some() {
                Some(i)
            } else if since < until {
                before[i]
            } else {
                after[i]
            };
            nearest.and_then(|n| judged[n]).unwrap_or(false)
        })
        .collect();
    let words = mine.into_iter().zip(echo);
    words
        .filter(|(_, echo)| !echo)
        .map(|(word, _)| word)
        .collect()
}

/// The words in a word, without those too short to tell an echo by.
fn tokens(word: &str) -> Vec<String> {
    word.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| token.chars().count() > 2)
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(word: &str, start: f64, end: f64) -> Said {
        let word = word.into();
        Said { word, start, end }
    }

    fn texts(lines: &[Line]) -> Vec<(Track, &str)> {
        lines.iter().map(|l| (l.who, l.text.as_str())).collect()
    }

    fn mine(words: Vec<Said>) -> Vec<Line> {
        group(words, Track::Microphone)
    }

    fn left(mine: Vec<Said>, theirs: &[Said]) -> Vec<String> {
        let left = drop_echo(mine, theirs);
        left.into_iter().map(|w| w.word).collect()
    }

    #[test]
    fn words_of_one_side_are_one_line() {
        let lines = mine(vec![w("Hello", 0.0, 1.0), w("world.", 1.0, 2.0)]);
        assert!(texts(&lines) == [(Track::Microphone, "Hello world.")]);
        assert!(lines[0].start == 0.0 && lines[0].end == 2.0 && !lines[0].edited);
    }

    #[test]
    fn a_long_pause_splits_only_after_a_sentence() {
        assert_eq!(mine(vec![w("One.", 0.0, 1.0), w("Two", 5.0, 6.0)]).len(), 2);
        assert_eq!(
            mine(vec![w("«One!»", 0.0, 1.0), w("Two", 5.0, 6.0)]).len(),
            2
        );
        assert_eq!(mine(vec![w("One", 0.0, 1.0), w("two", 5.0, 6.0)]).len(), 1);
        assert_eq!(mine(vec![w("One.", 0.0, 1.0), w("Two", 2.0, 3.0)]).len(), 1);
    }

    #[test]
    fn a_monologue_is_cut_at_a_full_stop() {
        let words = (0..100).map(|i| {
            let at = f64::from(i);
            w(if i % 10 == 9 { "end." } else { "word" }, at, at + 1.0)
        });
        let lines = mine(words.collect());
        assert_eq!(lines.len(), 2);
        assert!(lines[0].end == 50.0 && lines[0].text.ends_with("end."));
    }

    #[test]
    fn empty_words_make_no_line() {
        assert!(mine(vec![w("  ", 0.0, 1.0)]).is_empty());
        let lines = mine(vec![w("a", 0.0, 1.0), w(" ", 1.0, 2.0), w(" b ", 2.0, 3.0)]);
        assert!(texts(&lines) == [(Track::Microphone, "a b")]);
    }

    #[test]
    fn what_they_said_at_the_same_moment_is_not_mine() {
        let mine = vec![
            w("Hello,", 1.0, 1.5),
            w("there", 1.5, 2.0),
            w("banana", 10.0, 10.5),
        ];
        let theirs = [w("hello", 1.1, 1.6), w("there.", 1.6, 2.1)];
        assert_eq!(left(mine, &theirs), ["banana"]);
        // The same word later is mine.
        let late = vec![w("hello", 8.0, 8.5)];
        assert_eq!(left(late, &theirs), ["hello"]);
    }

    #[test]
    fn a_short_word_goes_with_its_neighbour() {
        let mine = vec![
            w("и", 1.0, 1.1),
            w("привет", 1.1, 1.6),
            w("и", 20.0, 20.1),
            w("пока", 20.1, 20.6),
        ];
        assert_eq!(left(mine, &[w("привет", 1.2, 1.7)]), ["и", "пока"]);
    }

    #[test]
    fn alone_i_am_not_an_echo() {
        assert_eq!(
            left(vec![w("hello", 0.0, 1.0), w("и", 1.0, 1.1)], &[]),
            ["hello", "и"]
        );
        assert_eq!(left(vec![w("и", 0.0, 1.0)], &[w("и", 0.0, 1.0)]), ["и"]);
    }

    #[test]
    fn a_meeting_goes_by_time_without_the_echo() {
        let lines = meeting(
            vec![w("hello", 5.0, 5.5), w("unique", 0.0, 0.5)],
            vec![w("hello", 5.1, 5.6)],
        );
        assert!(texts(&lines) == [(Track::Microphone, "unique"), (Track::Computer, "hello")]);
        assert!(meeting(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn an_hour_of_talk_is_merged_at_once() {
        let talk = |word: &'static str| {
            (0..10_000).map(move |i| w(word, f64::from(i) * 0.36, f64::from(i) * 0.36 + 0.3))
        };
        let from = std::time::Instant::now();
        // Short words only: each looks for a neighbour to go with.
        assert_eq!(meeting(talk("и").collect(), talk("да").collect()).len(), 2);
        assert!(from.elapsed().as_secs() < 2);
    }

    #[test]
    fn one_track_alone_is_lines_by_time() {
        let words = vec![w("Two.", 9.0, 9.5), w("One.", 0.0, 1.0), w("one", 1.0, 1.5)];
        let lines = solo(words);
        assert!(texts(&lines) == [(Track::Microphone, "One. one Two.")]);
        let lines = solo(vec![w("One.", 0.0, 1.0), w("Two.", 9.0, 9.5)]);
        assert!(texts(&lines) == [(Track::Microphone, "One."), (Track::Microphone, "Two.")]);
        assert!(solo(Vec::new()).is_empty());
    }
}
