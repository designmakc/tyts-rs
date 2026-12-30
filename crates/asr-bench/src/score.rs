//! How many words were heard wrong.

/// The words of a text as they are compared: lowercase, `ё` as `е`, no punctuation. An apostrophe or a hyphen inside a
/// word stays.
pub fn normalize(text: &str) -> Vec<String> {
    let letters: Vec<char> = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'ё' => 'е',
            '’' | 'ʼ' | '‘' | '`' => '\'',
            '\u{2010}' | '\u{2011}' => '-',
            c => c,
        })
        .collect();
    let in_word = |at: Option<usize>| {
        at.and_then(|i| letters.get(i))
            .is_some_and(|c| c.is_alphanumeric())
    };
    letters
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let inside =
                matches!(c, '\'' | '-') && in_word(i.checked_sub(1)) && in_word(Some(i + 1));
            if c.is_alphanumeric() || inside {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// `wrong`: words replaced, added and lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Errors {
    pub wrong: usize,
    pub total: usize,
}

impl Errors {
    /// Wrong words per 100 spoken ones. None: nothing was spoken.
    pub fn percent(self) -> Option<f64> {
        if self.total == 0 {
            return None;
        }
        Some(self.wrong as f64 * 100.0 / self.total as f64)
    }
}

pub fn word_errors(reference: &str, heard: &str) -> Errors {
    let (reference, heard) = (normalize(reference), normalize(heard));
    // Levenshtein over words: `row[j]` turns the reference so far into the first j heard words.
    let mut row: Vec<usize> = (0..=heard.len()).collect();
    for (i, spoken) in reference.iter().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, word) in heard.iter().enumerate() {
            let replaced = before + usize::from(spoken != word);
            before = row[j + 1];
            row[j + 1] = replaced.min(before + 1).min(row[j] + 1);
        }
    }
    Errors {
        wrong: row[heard.len()],
        total: reference.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(wrong: usize, total: usize) -> Errors {
        Errors { wrong, total }
    }

    #[test]
    fn a_text_becomes_plain_words() {
        assert_eq!(normalize("Ещё — «Да»!"), ["еще", "да"]);
        assert_eq!(normalize("п’ять по-русски"), ["п'ять", "по-русски"]);
        assert_eq!(normalize("'так' - ні,"), ["так", "ні"]);
        assert_eq!(normalize(" … "), Vec::<String>::new());
    }

    #[test]
    fn every_kind_of_mistake_counts_once() {
        assert_eq!(word_errors("мама мыла раму", "мама мыла"), errors(1, 3));
        assert_eq!(word_errors("а б", "а в б"), errors(1, 2));
        assert_eq!(word_errors("а б в", "а г в"), errors(1, 3));
        assert_eq!(word_errors("Да, ещё!", "да еще"), errors(0, 2));
    }

    #[test]
    fn nothing_heard_and_nothing_spoken() {
        assert_eq!(word_errors("а", ""), errors(1, 1));
        assert_eq!(word_errors("", "а"), errors(1, 0));
        assert_eq!(errors(1, 0).percent(), None);
        assert_eq!(errors(1, 4).percent(), Some(25.0));
    }
}
