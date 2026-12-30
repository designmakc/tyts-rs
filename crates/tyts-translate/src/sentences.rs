//! Cuts a line of plain text into the sentences that are shown beside their translations. A list item or a
//! quote keeps its marker outside and stays whole. The rules are those of the old Tyts (`sentences.ts`).

use std::sync::LazyLock;

use regex::Regex;

/// The marks before a list item or a quote.
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^(?:[\s\x{FEFF}--\x{85}]*(?:(?:[-*+•]|[0-9]+[.)])[\s\x{FEFF}--\x{85}]+",
        r"(?:\[[ xX]\][\s\x{FEFF}--\x{85}]+)?|>[\s\x{FEFF}--\x{85}]*))+",
    ))
});
/// Their dots end no sentence.
static ABBREVIATION: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?:e\.g|i\.e|etc|vs|cf|approx|incl|fig|vol|Mr|Mrs|Ms|Dr|No|St|т\.е|т\.д|т\.п|др|см|напр|прим|стр|",
        r"рис|тыс|млн|млрд|руб|ул|г)\.",
    ))
});
/// Stands for such a dot during the split.
const DOT: &str = "\u{1}";
/// What a sentence may start with after a full stop and a space: a capital, a digit, an opening quote or
/// bracket, or a letter of a script without capitals.
static START: LazyLock<Regex> = LazyLock::new(|| regex(r#"^[\p{Lu}\p{Lo}\p{N}"'«„“(\[*_`]"#));
static LOWER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\p{Ll}"));
static LETTER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\p{L}"));
static LETTER_OR_DIGIT: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\p{L}\p{N}]"));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a constant pattern")
}

/// White space as JavaScript has it, so that texts are cut as before.
pub(crate) fn is_space(c: char) -> bool {
    c != '\u{85}' && (c.is_whitespace() || c == '\u{FEFF}')
}

fn is(class: &Regex, c: Option<char>) -> bool {
    c.is_some_and(|c| class.is_match(c.encode_utf8(&mut [0; 4])))
}

pub fn split_sentences(body: &str) -> Vec<String> {
    let body = hide_abbreviations(body);
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut last = None;
    for (at, c) in body.char_indices() {
        if at > start
            && let Some(next) = next_sentence(&body, last, at)
        {
            sentences.push(&body[start..at]);
            start = next;
        }
        last = Some(c);
    }
    sentences.push(&body[start..]);
    sentences
        .into_iter()
        .map(|s| s.replace(DOT, ".").trim_matches(is_space).to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Where the next sentence starts, if one ends at `at`, right after the character `last`.
fn next_sentence(body: &str, last: Option<char>, at: usize) -> Option<usize> {
    let last = last.filter(|c| ".!?…。！？".contains(*c))?;
    let rest = body[at..].trim_start_matches(is_space);
    let next = body.len() - rest.len();
    let spaced = next > at;
    let ends = match last {
        '。' | '！' | '？' => !rest.is_empty(),
        _ if !spaced => false,
        _ if START.is_match(rest) => true,
        '…' => false,
        // A post in lower case: the models lose such a sentence when it is glued to the one before.
        _ => LOWER.is_match(rest) && ends_a_word(&body[..at - last.len_utf8()]),
    };
    ends.then_some(next)
}

/// The text ends in a word of two letters or more; "p.m" and "U.S" are none.
fn ends_a_word(text: &str) -> bool {
    let word = text.chars().rev().take_while(|c| is(&LETTER, Some(*c)));
    let letters = word.count();
    let before = text.chars().rev().nth(letters);
    letters >= 2 && before != Some('.') && !is(&LETTER_OR_DIGIT, before)
}

fn hide_abbreviations(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let (mut done, mut from) = (0, 0);
    while let Some(found) = ABBREVIATION.find_at(body, from) {
        // The tail of a longer word is no abbreviation.
        if is(&LETTER_OR_DIGIT, body[..found.start()].chars().next_back()) {
            let first = found.as_str().chars().next().map_or(1, char::len_utf8);
            from = found.start() + first;
            continue;
        }
        out += &body[done..found.start()];
        out += &found.as_str().replace('.', DOT);
        (done, from) = (found.end(), found.end());
    }
    out + &body[done..]
}

/// The marker of a list item or a quote, and what is after it.
fn split_prefix(line: &str) -> (&str, &str) {
    let end = PREFIX.find(line).map_or(0, |m| m.end());
    line.split_at(end)
}

/// Joins back lines broken in the middle of a sentence (a PDF, an email, a terminal): the line before ends in
/// a letter, a digit, a comma or a hyphen, and the next one starts in lower case. A word broken with a hyphen
/// becomes one. Any other line break starts a new paragraph, as in chats.
pub fn unwrap_lines(lines: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for line in lines {
        let line = line.trim_end_matches(is_space);
        let next = line.trim_start_matches(is_space);
        match out.last_mut() {
            Some(previous)
                if open
                    && LOWER.is_match(next)
                    && split_prefix(line).0.is_empty()
                    && goes_on(previous) =>
            {
                let mut end = previous.chars().rev();
                if end.next() == Some('-') && is(&LETTER, end.next()) {
                    previous.pop();
                } else {
                    previous.push(' ');
                }
                previous.push_str(next);
            }
            _ => out.push(line.to_string()),
        }
        // An empty line ends the paragraph.
        open = !next.is_empty();
    }
    out
}

fn goes_on(line: &str) -> bool {
    let last = line.chars().next_back();
    last.is_some_and(|c| ",-–—".contains(c)) || is(&LETTER_OR_DIGIT, last)
}

/// One line: its marker, then its sentences. A list item is one.
pub(crate) fn line_units(line: &str) -> (String, Vec<String>) {
    let (prefix, body) = split_prefix(line.trim_end_matches(is_space));
    let whole = body.trim_matches(is_space);
    if whole.is_empty() {
        return Default::default();
    }
    let sentences = if prefix.is_empty() {
        split_sentences(body)
    } else {
        vec![whole.to_string()]
    };
    (prefix.to_string(), sentences)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn split(text: &str, sentences: &[&str]) {
        assert_eq!(split_sentences(text), sentences);
    }

    #[track_caller]
    fn units(line: &str, prefix: &str, sentences: &[&str]) {
        let (got, list) = line_units(line);
        assert_eq!(
            (got.as_str(), list),
            (prefix, sentences.iter().map(|s| s.to_string()).collect())
        );
    }

    #[track_caller]
    fn unwrapped(lines: &[&str], expected: &[&str]) {
        assert_eq!(unwrap_lines(lines), expected);
    }

    #[test]
    fn a_line_is_split_into_sentences_and_a_list_item_is_whole() {
        units(
            "Open the menu. Pick the disk.",
            "",
            &["Open the menu.", "Pick the disk."],
        );
        units(
            "1. Run it as admin. Then wait.",
            "1. ",
            &["Run it as admin. Then wait."],
        );
        units("• Готово.", "• ", &["Готово."]);
    }

    #[test]
    fn an_abbreviation_does_not_end_a_sentence() {
        split(
            "Use a tool, e.g. Victoria. It works.",
            &["Use a tool, e.g. Victoria.", "It works."],
        );
        split(
            "Возьми диск, т.е. Новый. Потом жди.",
            &["Возьми диск, т.е. Новый.", "Потом жди."],
        );
        split(
            "Pick one, i.e. The first. Then go.",
            &["Pick one, i.e. The first.", "Then go."],
        );
        split(
            "Ask Mr. Smith about it. He knows.",
            &["Ask Mr. Smith about it.", "He knows."],
        );
        split("Call Dr. Who. Now.", &["Call Dr. Who.", "Now."]);
        split(
            "Take pens, paper, etc. Then leave.",
            &["Take pens, paper, etc. Then leave."],
        );
        split(
            "Купи хлеб, молоко и т.д. Потом звони.",
            &["Купи хлеб, молоко и т.д. Потом звони."],
        );
    }

    #[test]
    fn an_abbreviation_inside_a_word_does_not_count() {
        split(
            "It was a long list. No. Really.",
            &["It was a long list.", "No. Really."],
        );
        split(
            "Read the Pro. Then the Dr.",
            &["Read the Pro.", "Then the Dr."],
        );
    }

    #[test]
    fn a_decimal_number_is_not_the_end_of_a_sentence() {
        split(
            "Version 3.5 is out. Update now.",
            &["Version 3.5 is out.", "Update now."],
        );
        split("It costs 3.5 dollars.", &["It costs 3.5 dollars."]);
    }

    #[test]
    fn an_ellipsis_ends_a_sentence_only_before_a_capital() {
        split("Well... Maybe.", &["Well...", "Maybe."]);
        split("Well... maybe so.", &["Well... maybe so."]);
        split("Хм… Может быть.", &["Хм…", "Может быть."]);
    }

    #[test]
    fn an_opening_quote_starts_the_next_sentence() {
        split(
            "He left. \"Go,\" he said.",
            &["He left.", "\"Go,\" he said."],
        );
        split(
            "Он ушёл. «Иди», — сказал он.",
            &["Он ушёл.", "«Иди», — сказал он."],
        );
    }

    /// Known in the old Tyts and left as it was: the split looks only at the dot.
    #[test]
    fn a_closing_quote_after_the_full_stop_does_not_end_the_sentence() {
        split(
            "He said \"go.\" Then he left.",
            &["He said \"go.\" Then he left."],
        );
        split(
            "Он сказал: «Иди.» Потом ушёл.",
            &["Он сказал: «Иди.» Потом ушёл."],
        );
    }

    #[test]
    fn a_question_and_an_exclamation_end_a_sentence() {
        split("Really? Yes! Fine.", &["Really?", "Yes!", "Fine."]);
        split("Is it 5? No.", &["Is it 5?", "No."]);
    }

    #[test]
    fn a_full_stop_inside_a_word_does_not_split_before_lower_case() {
        for whole in [
            "Open file.txt and read it.",
            "see you at 5 p.m. tomorrow",
            "the U.S. army came, e.g. today",
            "см. ниже, напр. так",
        ] {
            split(whole, &[whole]);
        }
    }

    #[test]
    fn a_sentence_in_lower_case_starts_after_the_full_stop_of_a_word() {
        split(
            "the build broke again. so we leaned in. fine!",
            &["the build broke again.", "so we leaned in.", "fine!"],
        );
        split(
            "Сборка упала. проверь API.",
            &["Сборка упала.", "проверь API."],
        );
    }

    #[test]
    fn a_link_or_a_file_name_stays_inside_its_sentence() {
        split(
            "Open https://example.com/a.b/c.html now. Then wait.",
            &["Open https://example.com/a.b/c.html now.", "Then wait."],
        );
        split(
            "Write to me@mail.example.com. Thanks.",
            &["Write to me@mail.example.com.", "Thanks."],
        );
    }

    #[test]
    fn a_line_in_capitals_is_cut_only_at_its_full_stops() {
        split(
            "WARNING: DO NOT TOUCH. CALL THE OFFICE.",
            &["WARNING: DO NOT TOUCH.", "CALL THE OFFICE."],
        );
        split("WARNING DO NOT TOUCH", &["WARNING DO NOT TOUCH"]);
    }

    #[test]
    fn full_width_marks_end_a_sentence_without_a_space() {
        split(
            "今日は晴れです。明日は雨です。",
            &["今日は晴れです。", "明日は雨です。"],
        );
    }

    #[test]
    fn markers_are_kept_outside() {
        units("1. First step.", "1. ", &["First step."]);
        units(
            "12) Twelfth step. And more.",
            "12) ",
            &["Twelfth step. And more."],
        );
        units("• A point. Another.", "• ", &["A point. Another."]);
        units("- A dash item.", "- ", &["A dash item."]);
        units("* A star item.", "* ", &["A star item."]);
        units("  - [x] Done task.", "  - [x] ", &["Done task."]);
        units("> Quoted words.", "> ", &["Quoted words."]);
        units("> > Twice quoted.", "> > ", &["Twice quoted."]);
    }

    #[test]
    fn a_number_or_a_dash_alone_or_without_a_space_is_text() {
        units("1.", "", &["1."]);
        units("-", "", &["-"]);
        units(
            "3.5 is a version. Use it.",
            "",
            &["3.5 is a version.", "Use it."],
        );
        units("-5 degrees today.", "", &["-5 degrees today."]);
    }

    #[test]
    fn a_line_broken_inside_a_sentence_is_joined_back() {
        unwrapped(
            &["The quick brown fox", "jumps over the lazy dog."],
            &["The quick brown fox jumps over the lazy dog."],
        );
        unwrapped(
            &["It is a well-", "known fact, and", "it holds."],
            &["It is a wellknown fact, and it holds."],
        );
        let paragraphs = [
            "Горячие клавиши:",
            "Ctrl+C дважды можно выключить.",
            "клавишу скриншота можно поменять.",
        ];
        unwrapped(&paragraphs, &paragraphs);
        let capitals = ["Size: drag an edge", "Listen to parts"];
        unwrapped(&capitals, &capitals);
        unwrapped(
            &[
                "- first item",
                "continues here",
                "",
                "next paragraph",
                "goes on",
            ],
            &["- first item continues here", "", "next paragraph goes on"],
        );
    }

    #[test]
    fn a_broken_list_item_goes_on_and_the_next_one_stays_apart() {
        unwrapped(
            &[
                "- Кнопка в образце реальна (возврат – тумблер в новом",
                "сборка). Чтобы проверить, нажмите.",
                "- Настоящая рассылка",
            ],
            &[
                "- Кнопка в образце реальна (возврат – тумблер в новом сборка). Чтобы проверить, нажмите.",
                "- Настоящая рассылка",
            ],
        );
        for apart in [
            ["- one item", "- another item"],
            ["- one item", "A new line"],
        ] {
            unwrapped(&apart, &apart);
        }
        unwrapped(
            &["> a quote broken", "in two"],
            &["> a quote broken in two"],
        );
    }

    #[test]
    fn an_empty_line_has_no_sentences() {
        units("   ", "", &[]);
        units("", "", &[]);
        split("", &[]);
    }
}
