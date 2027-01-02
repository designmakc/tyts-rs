//! The words of a language, by how common they are, and what its words look like.

use std::borrow::Cow;
use std::collections::HashSet;
use std::iter::once;

/// Where the person's own words stand among a language's: known, neither rare nor among the commonest.
const OWN_RANK: u32 = 5000;

/// Three letters in a row; the edges of a word count as '^' and '$'.
type Run = [char; 3];

/// A language's words, most frequent first, and the three-letter runs they are made of. The list
/// stays the one text it came in: 45 000 separate strings would take several times its size.
#[cfg_attr(test, derive(Clone))]
pub struct Lexicon {
    text: String,
    /// Each word once, sorted by the word.
    words: Box<[Entry]>,
    /// Sorted.
    runs: Box<[Run]>,
    own: HashSet<String>,
    own_runs: HashSet<Run>,
}

#[cfg_attr(test, derive(Clone))]
struct Entry {
    /// Where in the text the word starts; it goes on to the end of the line.
    start: u32,
    rank: u32,
}

impl Lexicon {
    /// `words`: one a line, the most frequent first. Of a word given twice the first place counts.
    pub fn new(words: String) -> Lexicon {
        let mut entries = Vec::new();
        let mut runs = HashSet::new();
        let mut start = 0;
        for line in words.split_inclusive('\n') {
            let word = line.trim_end_matches(['\n', '\r']);
            // The place of a word is kept in 32 bits: a list longer than 4 GB would end there.
            let (Ok(at), Ok(rank)) = (u32::try_from(start), u32::try_from(entries.len())) else {
                break;
            };
            if !word.is_empty() {
                entries.push(Entry { start: at, rank });
                runs.extend(runs_of(word));
            }
            start += line.len();
        }
        entries.sort_unstable_by_key(|e| (word_at(&words, e.start), e.rank));
        entries.dedup_by(|next, first| word_at(&words, next.start) == word_at(&words, first.start));
        let mut runs: Box<[Run]> = runs.into_iter().collect();
        runs.sort_unstable();
        Lexicon {
            text: words,
            words: entries.into_boxed_slice(),
            runs,
            own: HashSet::new(),
            own_runs: HashSet::new(),
        }
    }

    /// How common a word is (0 the commonest), with or without its apostrophes; `None` when it is
    /// no word here.
    pub fn rank(&self, word: &str) -> Option<u32> {
        self.rank_as_written(word).or_else(|| match bare(word) {
            Cow::Owned(bare) => self.rank_as_written(&bare),
            Cow::Borrowed(_) => None,
        })
    }

    fn rank_as_written(&self, word: &str) -> Option<u32> {
        match self
            .words
            .binary_search_by_key(&word, |e| word_at(&self.text, e.start))
        {
            Ok(i) => Some(self.words[i].rank),
            Err(_) => self.own.contains(word).then_some(OWN_RANK),
        }
    }

    /// The share of a word's three-letter runs the language has: 1 for any real-looking word, low
    /// for "ghbdtn" in English.
    pub fn plausibility(&self, word: &str) -> f64 {
        let runs = runs_of(&bare(word));
        if runs.is_empty() {
            return 0.0;
        }
        let known = runs
            .iter()
            .filter(|run| self.runs.binary_search(run).is_ok() || self.own_runs.contains(*run))
            .count();
        known as f64 / runs.len() as f64
    }

    /// Exactly these words are the person's own now; the ones before are taken back.
    pub fn set_own(&mut self, words: &[String]) {
        self.own.clear();
        self.own_runs.clear();
        for word in words {
            self.add_own(word);
        }
    }

    /// One more word of the person's own. A word of the list keeps its place there.
    pub fn add_own(&mut self, word: &str) {
        self.own.insert(word.to_owned());
        self.own_runs.extend(runs_of(word));
    }

    /// Whether the person taught this word, in the list or not.
    pub fn is_own(&self, word: &str) -> bool {
        self.own.contains(word)
    }
}

/// The word of the line that starts at `start`.
fn word_at(text: &str, start: u32) -> &str {
    text[start as usize..].lines().next().unwrap_or_default()
}

fn runs_of(word: &str) -> Vec<Run> {
    let marked: Vec<char> = once('^').chain(word.chars()).chain(once('$')).collect();
    marked.array_windows().copied().collect()
}

/// A word without its apostrophe, as the word lists keep it: "don't" is "dont", "п'ять" is "пять".
/// Only where a word has one: before an English ending (don't, I'm, we're, I'll) or before я, ю,
/// є, ї. Any other stays: "h'q" (рэй typed in English) is not "hq".
fn bare(word: &str) -> Cow<'_, str> {
    let ending = word
        .rsplit_once('\'')
        .is_some_and(|(_, end)| matches!(end, "t" | "s" | "m" | "d" | "re" | "ve" | "ll"));
    let before_vowel = word
        .split('\'')
        .skip(1)
        .any(|part| part.starts_with(['я', 'ю', 'є', 'ї']));
    if ending || before_vowel {
        Cow::Owned(word.replace('\'', ""))
    } else {
        Cow::Borrowed(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lexicon(words: &str) -> Lexicon {
        Lexicon::new(words.to_owned())
    }

    fn own(lexicon: &mut Lexicon, words: &[&str]) {
        lexicon.set_own(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn exactly_the_own_words_given_are_there_and_the_list_stays_as_it_was() {
        let mut l = lexicon("hello\nworld\n");
        own(&mut l, &["tyts", "hello"]);
        assert_eq!(l.rank("tyts"), Some(OWN_RANK));
        assert_eq!(l.rank("hello"), Some(0));
        l.add_own("duck");
        assert_eq!(l.rank("duck"), Some(OWN_RANK));
        own(&mut l, &["duck"]);
        assert_eq!(l.rank("tyts"), None);
        assert_eq!(l.rank("duck"), Some(OWN_RANK));
        own(&mut l, &[]);
        assert_eq!(l.rank("duck"), None);
        assert_eq!(l.rank("hello"), Some(0));
        assert_eq!(l.rank("world"), Some(1));
    }

    #[test]
    fn an_own_word_of_the_list_keeps_its_place_and_is_still_own() {
        let mut l = lexicon("hello\nworld\n");
        assert!(!l.is_own("world"));
        own(&mut l, &["world", "tyts"]);
        assert!(l.is_own("world") && l.is_own("tyts") && !l.is_own("hello"));
        assert_eq!(l.rank("world"), Some(1));
        own(&mut l, &[]);
        assert!(!l.is_own("world"));
        assert_eq!(l.rank("world"), Some(1));
    }

    #[test]
    fn own_words_bring_their_letter_runs_and_take_them_away() {
        let mut l = lexicon("hello\nworld\n");
        assert_eq!(l.plausibility("tyts"), 0.0);
        own(&mut l, &["tyts", "hero"]);
        assert_eq!(l.plausibility("tyts"), 1.0);
        // "^he" and "hel" are the list's as well as the own word's: they stay.
        own(&mut l, &[]);
        assert_eq!(l.plausibility("tyts"), 0.0);
        assert_eq!(l.plausibility("hello"), 1.0);
    }

    #[test]
    fn plausibility_is_the_share_of_known_runs() {
        let l = lexicon("hello\n");
        // ^he hel elp lp$
        assert_eq!(l.plausibility("help"), 0.5);
        assert_eq!(l.plausibility(""), 0.0);
    }

    #[test]
    fn words_rank_by_their_line_whatever_the_alphabet() {
        let l = lexicon("я\nне\nabc\nab\nб\nჩემი\nجدا");
        for (rank, word) in ["я", "не", "abc", "ab", "б", "ჩემი", "جدا"]
            .iter()
            .enumerate()
        {
            assert_eq!(l.rank(word), Some(rank as u32), "{word}");
        }
        for word in ["", "a", "abcd", "н", "нет", "zz"] {
            assert_eq!(l.rank(word), None, "{word}");
        }
    }

    #[test]
    fn a_word_given_twice_keeps_its_first_place() {
        let l = lexicon("one\ntwo\none\nthree\n");
        assert_eq!(l.rank("one"), Some(0));
        assert_eq!(l.rank("three"), Some(3));
    }

    #[test]
    fn empty_lines_and_windows_line_ends_do_not_count() {
        let l = lexicon("\r\none\r\n\r\ntwo\r\n");
        assert_eq!(l.rank("one"), Some(0));
        assert_eq!(l.rank("two"), Some(1));
        assert_eq!(l.rank(""), None);
        assert_eq!(lexicon("").rank("one"), None);
    }

    #[test]
    fn a_word_is_found_with_its_apostrophe_and_without() {
        let l = lexicon("dont\nпять\no'clock\nhq\n");
        assert_eq!(l.rank("don't"), Some(0));
        assert_eq!(l.rank("п'ять"), Some(1));
        assert_eq!(l.rank("o'clock"), Some(2));
        assert_eq!(l.rank("oclock"), None);
        // An apostrophe where no word has one stays.
        assert_eq!(l.rank("h'q"), None);
        assert_eq!(l.plausibility("don't"), 1.0);
    }
}
