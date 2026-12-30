//! Which language a text is in, and into which one it goes. Languages are named by their codes.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use unicode_script::{Script, UnicodeScript as _};

pub struct Language {
    /// BCP-47, as in the settings.
    pub code: &'static str,
    pub name: &'static str,
    /// How the language calls itself.
    pub native: &'static str,
}

/// The languages a text is translated from and into.
pub const LANGUAGES: &[Language] = &[
    language("en", "English", "English"),
    language("es", "Spanish", "Español"),
    language("de", "German", "Deutsch"),
    language("fr", "French", "Français"),
    language("it", "Italian", "Italiano"),
    language("pt", "Portuguese", "Português"),
    language("ru", "Russian", "Русский"),
    language("uk", "Ukrainian", "Українська"),
    language("pl", "Polish", "Polski"),
    language("cs", "Czech", "Čeština"),
    language("nl", "Dutch", "Nederlands"),
    language("sv", "Swedish", "Svenska"),
    language("nb", "Norwegian", "Norsk"),
    language("da", "Danish", "Dansk"),
    language("fi", "Finnish", "Suomi"),
    language("el", "Greek", "Ελληνικά"),
    language("tr", "Turkish", "Türkçe"),
    language("ro", "Romanian", "Română"),
    language("hu", "Hungarian", "Magyar"),
    language("bg", "Bulgarian", "Български"),
    language("sr", "Serbian", "Српски"),
    language("hr", "Croatian", "Hrvatski"),
    language("ka", "Georgian", "ქართული"),
    language("hy", "Armenian", "Հայերեն"),
    language("kk", "Kazakh", "Қазақ тілі"),
    language("ar", "Arabic", "العربية"),
    language("he", "Hebrew", "עברית"),
    language("fa", "Persian", "فارسی"),
    language("hi", "Hindi", "हिन्दी"),
    language("zh", "Chinese", "中文"),
    language("ja", "Japanese", "日本語"),
    language("ko", "Korean", "한국어"),
    language("vi", "Vietnamese", "Tiếng Việt"),
    language("th", "Thai", "ไทย"),
    language("id", "Indonesian", "Bahasa Indonesia"),
];

const fn language(code: &'static str, name: &'static str, native: &'static str) -> Language {
    Language { code, name, native }
}

/// Languages of the lists of common words, in the order of the file: at a tie the first one wins.
const COMMON: [&str; 25] = [
    "en", "es", "de", "fr", "it", "pt", "pl", "cs", "nl", "sv", "nb", "da", "fi", "tr", "ro", "hu",
    "hr", "sr", "vi", "id", "ru", "uk", "bg", "ar", "fa",
];

/// Letters only one language of its script has, in the order they are looked for: Kazakh has і and ы too.
static OWN_LETTERS: LazyLock<[(Regex, &str); 5]> = LazyLock::new(|| {
    [
        ("(?i)[қғүұһәө]", "kk"),
        ("(?i)[їєґі]", "uk"),
        ("(?i)[ђћџљњј]", "sr"),
        ("(?i)[ыэё]", "ru"),
        ("[پچژگ]", "fa"),
    ]
    .map(|(letters, code)| (regex(letters), code))
});
static CODE: LazyLock<Regex> = LazyLock::new(|| regex("`[^`]*`"));
/// Up to white space as JavaScript has it (`sentences::is_space`).
static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"https?://(?:[^\s\x{FEFF}]|\x{85})+"));
static LETTER: LazyLock<Regex> = LazyLock::new(|| regex(r"\p{L}"));
static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"\p{L}+(?:'\p{L}+)*"));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a constant pattern")
}

/// What tells languages of one script apart.
pub struct LanguageWords {
    /// The most common words of each.
    common: HashMap<String, HashSet<String>>,
    /// All English words, for a text too short to hold common ones.
    english: HashSet<String>,
}

impl LanguageWords {
    /// `common`: `lang-words.json`; `english`: a word a line. None: the file is damaged.
    pub fn new(common: &str, english: &str) -> Option<LanguageWords> {
        let common: HashMap<String, HashSet<String>> = serde_json::from_str(common).ok()?;
        let whole = COMMON.iter().all(|code| common.contains_key(*code));
        whole.then(|| LanguageWords {
            common,
            english: english.lines().map(String::from).collect(),
        })
    }
}

fn known(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().map(|l| l.code).find(|c| *c == code)
}

/// The script a language is written in; None for a language that is not on the list.
fn script_for(code: &str) -> Option<Script> {
    Some(match known(code)? {
        "ru" | "uk" | "bg" | "sr" | "kk" => Script::Cyrillic,
        "el" => Script::Greek,
        "ar" | "fa" => Script::Arabic,
        "he" => Script::Hebrew,
        "hi" => Script::Devanagari,
        "zh" => Script::Han,
        "ja" => Script::Hiragana,
        "ko" => Script::Hangul,
        "ka" => Script::Georgian,
        "hy" => Script::Armenian,
        "th" => Script::Thai,
        _ => Script::Latin,
    })
}

/// The script most of the text is written in, without code and links. None: too few letters, or a mixture.
/// Japanese is `Hiragana`: any kana among Han characters makes it that.
fn script_of(text: &str) -> Option<Script> {
    // Code first: a link must not take the opening quote of the code after it.
    let prose = CODE.replace_all(text, " ");
    let prose = LINK.replace_all(&prose, " ");
    let mut counts: HashMap<Script, usize> = HashMap::new();
    for letter in LETTER.find_iter(&prose) {
        let script = match letter.as_str().chars().next()?.script() {
            Script::Katakana => Script::Hiragana,
            script => script,
        };
        if LANGUAGES.iter().any(|l| script_for(l.code) == Some(script)) {
            *counts.entry(script).or_default() += 1;
        }
    }
    let letters: usize = counts.values().sum();
    let han = counts.get(&Script::Han).copied().unwrap_or(0);
    if let Some(kana) = counts.get_mut(&Script::Hiragana) {
        *kana += han;
    }
    let (script, count) = counts.into_iter().max_by_key(|(_, count)| *count)?;
    (letters >= 3 && count * 10 >= letters * 6).then_some(script)
}

/// The language a text seems to be in: a script or letters only one language has; else the language most of
/// whose common words it holds, the person's own and then English winning a tie. A short text without them is
/// English when it has an English word, or in the person's language when it is written in its script.
///
/// `native` and `mine` are codes of the person's languages. When some of `mine` are written in the text's
/// script, the guess stays among them: a short Russian line is not taken for Bulgarian. A guess: the person
/// can change it.
pub fn language_of(
    text: &str,
    native: &str,
    words: &LanguageWords,
    mine: &[String],
) -> &'static str {
    let Some(script) = script_of(text) else {
        return "en";
    };
    let written = |code: &str| script_for(code) == Some(script);
    let mut same = LANGUAGES.iter().map(|l| l.code).filter(|c| written(c));
    if let (Some(only), None) = (same.next(), same.next()) {
        return only;
    }
    let mut own_letters = OWN_LETTERS.iter();
    if let Some((_, code)) = own_letters.find(|(l, code)| written(code) && l.is_match(text)) {
        return code;
    }

    let mine: Vec<&'static str> = mine
        .iter()
        .filter_map(|code| known(code))
        .filter(|code| written(code))
        .collect();
    let among = |code: &str| mine.is_empty() || mine.contains(&code);
    let text = text.to_lowercase().replace(['’', 'ʼ'], "'");
    let tokens: Vec<&str> = WORD.find_iter(&text).map(|w| w.as_str()).collect();
    let mut best = ("", 0);
    for code in COMMON.into_iter().filter(|c| written(c) && among(c)) {
        let common = &words.common[code];
        let score = tokens.iter().filter(|t| common.contains(**t)).count();
        let wins_a_tie = code == native || (code == "en" && best.0 != native);
        if score > best.1 || (score > 0 && score == best.1 && wins_a_tie) {
            best = (code, score);
        }
    }
    if best.1 > 0 {
        return best.0;
    }
    let english = || tokens.iter().any(|t| words.english.contains(*t));
    if script == Script::Latin && among("en") && english() {
        return "en";
    }
    match (known(native), mine.first(), script) {
        (Some(own), _, _) if written(own) => own,
        (_, Some(first), _) => first,
        (_, _, Script::Cyrillic) => "ru",
        (_, _, Script::Arabic) => "ar",
        _ => "en",
    }
}

/// English from the person's own language, the person's own from any other.
pub fn target_for(from: &str, native: &str) -> String {
    if from == native { "en" } else { native }.to_string()
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use unicode_script::Script;

    use super::*;

    const COMMON: &str = include_str!("../../../assets/lang-words.json");
    static WORDS: LazyLock<LanguageWords> = LazyLock::new(|| {
        LanguageWords::new(COMMON, include_str!("../../../assets/layout/en.txt")).unwrap()
    });

    #[track_caller]
    fn is(text: &str, native: &str, mine: &[&str], code: &str) {
        let mine: Vec<String> = mine.iter().map(|c| c.to_string()).collect();
        assert_eq!(language_of(text, native, &WORDS, &mine), code, "{text}");
    }

    #[test]
    fn a_language_is_guessed_from_its_letters_and_common_words() {
        for (text, code) in [
            ("Привет, как дела? Я сегодня работаю дома.", "ru"),
            ("Привіт, як справи? Я сьогодні працюю вдома.", "uk"),
            ("Здравей, как си? Днес работя вкъщи и това е добре.", "bg"),
            ("Сәлеметсіз бе, қалыңыз қалай?", "kk"),
            (
                "The weather is nice today and I am going to the park.",
                "en",
            ),
            (
                "Ich habe heute keine Zeit, aber morgen komme ich gern.",
                "de",
            ),
            ("Je ne sais pas ce que tu veux dire, mais c'est bien.", "fr"),
            ("No sé qué quieres decir, pero está bien.", "es"),
            ("Nie wiem, co chcesz powiedzieć, ale to jest dobre.", "pl"),
            ("Bugün çok yorgunum ama yarın seninle buluşabilirim.", "tr"),
            ("من امروز به پارک رفتم", "fa"),
            ("أنا لا أعرف ماذا تريد", "ar"),
            ("Καλημέρα, τι κάνεις;", "el"),
            ("今日はいい天気ですね", "ja"),
        ] {
            is(text, "ru", &[], code);
        }
    }

    #[test]
    fn a_short_text_is_english_by_its_words_or_in_the_own_language() {
        is("hello", "ru", &[], "en");
        is("Straße", "de", &[], "de");
        is("кошка", "bg", &[], "bg");
    }

    #[test]
    fn the_languages_of_the_person_narrow_the_guess() {
        let text = "Днес съм вкъщи.";
        is(text, "ru", &[], "bg");
        is(text, "ru", &["ru", "en"], "ru");
        is("Ich bin da", "ru", &["ru", "en", "de"], "de");
        is("hello", "ru", &["ru", "en"], "en");
        is("今日はいい天気ですね", "ru", &["ru", "en"], "ja");
        is("Привіт, як справи?", "ru", &["ru", "en"], "uk");
    }

    #[test]
    fn the_target_is_english_from_the_own_language_and_the_own_from_any_other() {
        for (from, native, to) in [
            ("ru", "ru", "en"),
            ("en", "ru", "ru"),
            ("de", "ru", "ru"),
            ("uk", "ru", "ru"),
            ("ja", "de", "de"),
            ("de", "de", "en"),
            ("en", "uk", "uk"),
            ("uk", "uk", "en"),
        ] {
            assert_eq!(target_for(from, native), to, "{from} {native}");
        }
    }

    #[test]
    fn letters_of_one_language_win() {
        for text in ["їжак", "єдність", "ґанок", "Привіт друзі", "Мій дім"]
        {
            is(text, "ru", &[], "uk");
        }
        is("їжак", "bg", &["bg", "en"], "uk");
        for text in ["Это ёж", "сыр", "эхо"] {
            is(text, "uk", &[], "ru");
        }
        is("сыр", "bg", &["bg", "en"], "ru");
        for text in ["ђак", "ћао свима", "џем", "љубав", "њихов дом"] {
            is(text, "ru", &[], "sr");
        }
        for text in ["қала", "тағам", "күн", "ұлы", "ақша һәм", "әке", "өмір"]
        {
            is(text, "ru", &[], "kk");
        }
        is("Қазақстан — біздің ыстық үй", "ru", &[], "kk");
        for text in ["پدر", "چای", "ژاله", "گل سرخ"] {
            is(text, "ar", &[], "fa");
        }
        is("أنا لا أعرف ماذا تريد", "fa", &[], "ar");
    }

    /// Known in the old Tyts and left as it was: ң is Kazakh too, but is not among its letters.
    #[test]
    fn one_kazakh_letter_is_not_known() {
        is("аңшы", "ru", &[], "ru");
    }

    #[test]
    fn a_script_of_one_language_is_that_language() {
        for (text, code) in [
            ("Καλημέρα κόσμε", "el"),
            ("שלום עולם", "he"),
            ("გამარჯობა მსოფლიო", "ka"),
            ("Բարեւ աշխարհ", "hy"),
            ("नमस्ते दुनिया", "hi"),
            ("สวัสดีชาวโลก", "th"),
            ("你好，世界", "zh"),
            ("안녕하세요 세계", "ko"),
            ("こんにちは世界", "ja"),
            ("日本語のテキストです", "ja"),
        ] {
            is(text, "ru", &[], code);
        }
        is("שלום עולם", "ru", &["ru", "en"], "he");
        is("გამარჯობა", "de", &["de", "en"], "ka");
    }

    #[test]
    fn a_text_without_letters_and_a_link_alone_are_english() {
        for text in ["12345", "3.14 + 2 = 5", "😀😀😀", "", "   ", "!!! ???"] {
            is(text, "ru", &[], "en");
        }
        is("https://example.com/a/b?c=1", "ru", &[], "en");
        is("https://ru.wikipedia.org/wiki/Привет", "ru", &[], "en");
        is(
            "Привет, смотри https://example.com/page и скажи мне",
            "ru",
            &[],
            "ru",
        );
    }

    #[test]
    fn cyrillic_without_own_letters_goes_by_common_words() {
        let (russian, bulgarian) = ("Я не знаю, что делать дальше", "Днес съм вкъщи.");
        is(russian, "de", &[], "ru");
        is(bulgarian, "de", &[], "bg");
        is(bulgarian, "de", &["de", "en", "ru"], "ru");
        is(russian, "de", &["de", "en", "bg"], "bg");
        // None of the person's languages is in this script: all are possible.
        is(bulgarian, "de", &["de", "en"], "bg");
        is(
            "Привіт, як справи? Я сьогодні працюю вдома.",
            "de",
            &["de", "en"],
            "uk",
        );
        is("أنا لا أعرف ماذا تريد", "ru", &["ru", "en"], "ar");
        is(russian, "de", &["de", "en"], "ru");
    }

    #[test]
    fn a_latin_text_stays_among_the_latin_languages_of_the_person() {
        let mine = ["ru", "en", "de"];
        is(
            "Ich habe heute keine Zeit, aber morgen komme ich gern.",
            "ru",
            &mine,
            "de",
        );
        is(
            "The weather is nice today and I am going to the park.",
            "ru",
            &mine,
            "en",
        );
        is(
            "No sé qué quieres decir, pero está bien.",
            "ru",
            &["ru", "en"],
            "en",
        );
    }

    #[test]
    fn a_script_is_read_from_prose_and_not_from_code_or_links() {
        let cyrillic = Some(Script::Cyrillic);
        assert_eq!(
            script_of("Открой меню `Get-Content` https://example.com"),
            cyrillic
        );
        assert_eq!(script_of("Open the menu."), Some(Script::Latin));
        assert_eq!(script_of("Ок"), None);
        assert_eq!(script_of("こんにちは、世界"), Some(Script::Hiragana));
        assert_eq!(script_for("uk"), cyrillic);
        assert_eq!(script_for("de"), Some(Script::Latin));
        assert_eq!(script_for("eo"), None);
    }

    #[test]
    fn code_goes_before_links_and_a_link_ends_as_in_javascript() {
        is(
            "это текст https://x.io`a very very long inline code`",
            "ru",
            &[],
            "ru",
        );
        is(
            "это текст https://zz.zz\u{FEFF}veryverylong",
            "ru",
            &[],
            "en",
        );
        is("это текст https://zz.zz\u{85}veryverylong", "ru", &[], "ru");
    }

    #[test]
    fn the_list_has_every_language_once() {
        assert_eq!(LANGUAGES.len(), 35);
        for (i, language) in LANGUAGES.iter().enumerate() {
            assert!(LANGUAGES[..i].iter().all(|l| l.code != language.code));
        }
    }

    /// A tie goes to the language that stands first in the file of words.
    #[test]
    fn a_tie_is_broken_by_the_order_of_the_words() {
        is("как", "de", &[], "ru"); // Bulgarian too
        is("como", "de", &[], "es"); // Portuguese too
        is("как", "bg", &[], "bg");
        is("como", "pt", &[], "pt");
    }

    #[test]
    fn damaged_words_and_unknown_codes_are_no_panic() {
        assert!(LanguageWords::new("", "").is_none());
        assert!(LanguageWords::new("{\"en\":[\"a\"]}", "a").is_none());
        assert!(LanguageWords::new(&COMMON[..COMMON.len() / 2], "").is_none());
        is("слово дня", "nowhere", &["", "xx"], "ru");
        is("qwrtz", "nowhere", &["xx"], "en");
    }
}
