//! What Tyts says to the person, in the three languages it speaks.

use crate::Lang;

struct Phrase {
    key: &'static str,
    en: &'static str,
    uk: &'static str,
    ru: &'static str,
}

/// A phrase missing in one of the languages does not compile.
macro_rules! phrases {
    ($($key:literal { en: $en:literal, uk: $uk:literal, ru: $ru:literal })*) => {
        const PHRASES: &[Phrase] = &[$(Phrase { key: $key, en: $en, uk: $uk, ru: $ru }),*];
    };
}

/// The words for `key`. The caller puts its own in place of `{name}`.
pub fn phrase(key: &str, lang: Lang) -> Option<&'static str> {
    let p = PHRASES.iter().find(|p| p.key == key)?;
    Some(match lang {
        Lang::En => p.en,
        Lang::Uk => p.uk,
        Lang::Ru => p.ru,
    })
}

/// Every key, in the order of the table: the languages to choose from are its `lang.` ones.
pub fn keys() -> impl Iterator<Item = &'static str> {
    PHRASES.iter().map(|p| p.key)
}

// Tyts is Тиць in Ukrainian and Russian, as in old Tyts.
phrases! {
    "app.name" { en: "Tyts", uk: "Тиць", ru: "Тиць" }
    "app.running" { en: "Tyts is already running", uk: "Тиць уже запущений", ru: "Тиць уже запущен" }
    "common.cancel" { en: "Cancel", uk: "Скасувати", ru: "Отмена" }

    "tray.open" { en: "Open", uk: "Відкрити", ru: "Открыть" }
    "tray.pause" { en: "Pause", uk: "Пауза", ru: "Пауза" }
    "tray.resume" { en: "Resume", uk: "Продовжити", ru: "Продолжить" }
    "tray.quit" { en: "Quit", uk: "Вийти", ru: "Выйти" }
    "tray.tipPaused" { en: "Tyts · paused", uk: "Тиць · пауза", ru: "Тиць · пауза" }
    "tray.tipRecording" { en: "Tyts · recording", uk: "Тиць · запис", ru: "Тиць · запись" }

    "window.title" { en: "Tyts settings", uk: "Налаштування Тиць", ru: "Настройки Тиць" }
    "nav.general" { en: "General", uk: "Загальне", ru: "Общие" }
    "nav.dictation" { en: "Dictation", uk: "Диктування", ru: "Диктовка" }
    "nav.keys" { en: "Keys", uk: "Клавіші", ru: "Клавиши" }

    "settings.uiLanguage" { en: "Interface language", uk: "Мова інтерфейсу", ru: "Язык интерфейса" }
    "settings.yourLanguage" { en: "Your language", uk: "Ваша мова", ru: "Ваш язык" }
    "settings.theme" { en: "Theme", uk: "Тема", ru: "Тема" }
    "settings.themeSystem" { en: "As the system", uk: "Як у системі", ru: "Как в системе" }
    "settings.themeLight" { en: "Light", uk: "Світла", ru: "Светлая" }
    "settings.themeDark" { en: "Dark", uk: "Темна", ru: "Тёмная" }
    "settings.saveFailed" {
        en: "The settings could not be saved. The change works until Tyts quits.",
        uk: "Не вдалося зберегти налаштування. Зміна діє, доки ви не закриєте Тиць.",
        ru: "Не удалось сохранить настройки. Изменение действует, пока Тиць не закрыт."
    }
    "settings.broken" {
        en: "The settings file was damaged, so the settings are back to how they came. The old file is kept: {file}",
        uk: "Файл налаштувань пошкоджено, тому налаштування стали початковими. Старий файл збережено: {file}",
        ru: "Файл настроек повреждён, поэтому настройки стали начальными. Старый файл сохранён: {file}"
    }
    "settings.unreadable" {
        en: "The settings file could not be read. Tyts leaves it as it is and does not save changes.",
        uk: "Не вдалося прочитати файл налаштувань. Тиць його не чіпає і не зберігає змін.",
        ru: "Не удалось прочитать файл настроек. Тиць его не трогает и не сохраняет изменения."
    }

    "keys.window" { en: "Open Tyts’s window", uk: "Відкрити вікно Тиць", ru: "Открыть окно Тиць" }
    "keys.pause" { en: "Pause", uk: "Пауза", ru: "Пауза" }
    "keys.notSet" { en: "not set", uk: "не задано", ru: "не задано" }
    "keys.pressKeys" { en: "Press keys…", uk: "Натисніть клавіші…", ru: "Нажмите клавиши…" }
    "keys.hintWin" {
        en: "A letter or a digit goes with Ctrl, Alt, Shift or Win. Alone: those keys, once or twice, F1–F24, the side buttons of the mouse. Esc cancels.",
        uk: "Літера чи цифра — разом із Ctrl, Alt, Shift чи Win. Окремо: самі ці клавіші, раз або двічі, F1–F24, бокові кнопки миші. Esc — скасувати.",
        ru: "Буква или цифра — вместе с Ctrl, Alt, Shift или Win. Отдельно: сами эти клавиши, раз или два, F1–F24, боковые кнопки мыши. Esc — отмена."
    }
    "keys.hintMac" {
        en: "A letter or a digit goes with ⌘, ⌥, ⇧ or ⌃. Alone: those keys, once or twice, F1–F24, the side buttons of the mouse. Esc cancels.",
        uk: "Літера чи цифра — разом із ⌘, ⌥, ⇧ чи ⌃. Окремо: самі ці клавіші, раз або двічі, F1–F24, бокові кнопки миші. Esc — скасувати.",
        ru: "Буква или цифра — вместе с ⌘, ⌥, ⇧ или ⌃. Отдельно: сами эти клавиши, раз или два, F1–F24, боковые кнопки мыши. Esc — отмена."
    }
    "keys.record" { en: "Set", uk: "Задати", ru: "Задать" }
    "keys.clear" { en: "Clear", uk: "Очистити", ru: "Очистить" }
    "keys.twice" { en: "{key} twice", uk: "{key} двічі", ru: "{key} дважды" }
    "keys.taken" { en: "{key} is already for {use}.", uk: "{key} уже зайнято: {use}.", ru: "{key} уже занято: {use}." }
    "keys.useWindow" { en: "opening Tyts", uk: "відкриття Тиць", ru: "открытие Тиць" }
    "keys.usePause" { en: "pausing Tyts", uk: "пауза Тиць", ru: "пауза Тиць" }
    "keys.useDictate" { en: "typing by voice", uk: "друк голосом", ru: "печать голосом" }
    "keys.useAgain" { en: "the last phrase again", uk: "повтор останньої фрази", ru: "повтор последней фразы" }
    "keys.hookFailed" {
        en: "Tyts could not start listening for its keys, so they do not work. Quit Tyts and open it again.",
        uk: "Тиць не зміг почати стежити за своїми клавішами, тому вони не працюють. Закрийте Тиць і відкрийте знову.",
        ru: "Тиць не смог начать следить за своими клавишами, поэтому они не работают. Закройте Тиць и откройте снова."
    }
    "keys.oldTyts" {
        en: "The old Tyts is running too. Turn each feature on in only one of the two.",
        uk: "Старий Тиць теж працює. Кожну функцію вмикайте лише в одній із двох програм.",
        ru: "Старый Тиць тоже работает. Каждую функцию включайте только в одной из двух программ."
    }

    // The button opens the page of the permission that is missing: there are two.
    "access.keys" {
        en: "Tyts cannot hear its keys until the system allows it. Open the settings and turn Tyts on there.",
        uk: "Тиць не чує своїх клавіш, доки система цього не дозволить. Відкрийте параметри й увімкніть там Тиць.",
        ru: "Тиць не слышит своих клавиш, пока система это не разрешит. Откройте настройки и включите там Тиць."
    }
    "access.openSettings" { en: "Open settings", uk: "Відкрити параметри", ru: "Открыть настройки" }
    "access.microphone" {
        en: "Tyts cannot use the microphone until the system allows it. Open the settings and turn Tyts on there.",
        uk: "Тиць не може користуватися мікрофоном, доки система цього не дозволить. Відкрийте параметри й увімкніть там Тиць.",
        ru: "Тиць не может пользоваться микрофоном, пока система это не разрешит. Откройте настройки и включите там Тиць."
    }

    // The recording badge, and what it says when something went wrong.
    "badge.opening" { en: "One moment…", uk: "Хвилинку…", ru: "Минутку…" }
    "badge.typing" { en: "Typing…", uk: "Друкую…", ru: "Печатаю…" }
    "trouble.noMicrophone" { en: "No microphone found", uk: "Мікрофон не знайдено", ru: "Микрофон не найден" }
    "trouble.microphoneDenied" {
        en: "Tyts is not allowed to use the microphone",
        uk: "Тиць не має доступу до мікрофона",
        ru: "У Тиць нет доступа к микрофону"
    }
    "trouble.microphoneSilent" { en: "The microphone gives no sound", uk: "Мікрофон не дає звуку", ru: "Микрофон не даёт звука" }
    "trouble.nothingHeard" { en: "No words heard", uk: "Слів не почуто", ru: "Слов не слышно" }
    "trouble.notTyped" {
        en: "Not typed. The phrase is in Tyts’s window.",
        uk: "Не надруковано. Фраза є у вікні Тиць.",
        ru: "Не напечатано. Фраза есть в окне Тиць."
    }
    "trouble.notKept" {
        en: "The phrase could not be saved to the list",
        uk: "Не вдалося зберегти фразу до списку",
        ru: "Не удалось сохранить фразу в список"
    }
    "trouble.noModel" {
        en: "The speech model is missing. Install Tyts again.",
        uk: "Немає моделі мовлення. Встановіть Тиць ще раз.",
        ru: "Нет модели речи. Установите Тиць ещё раз."
    }

    "dictate.key" { en: "Type by voice", uk: "Друкувати голосом", ru: "Печатать голосом" }
    "dictate.keyNote" {
        en: "Hold the key while you speak and release it, or press it to start and again to stop. The text appears where the cursor is. Esc cancels.",
        uk: "Тримайте клавішу, поки говорите, і відпустіть, або натисніть, щоб почати, і ще раз, щоб закінчити. Текст з’явиться там, де курсор. Esc — скасувати.",
        ru: "Держите клавишу, пока говорите, и отпустите, или нажмите, чтобы начать, и ещё раз, чтобы закончить. Текст появится там, где курсор. Esc — отмена."
    }
    "dictate.again" { en: "Type the last phrase again", uk: "Повторити останню фразу", ru: "Повторить последнюю фразу" }
    "dictate.againNote" {
        en: "repeats it where the cursor is",
        uk: "повторює її там, де курсор",
        ru: "повторяет её там, где курсор"
    }
    "dictate.badge" {
        en: "Show the badge while dictating",
        uk: "Показувати значок під час диктування",
        ru: "Показывать значок при диктовке"
    }
    "dictate.badgeNote" {
        en: "off: the red dot in the tray shows the recording; an error still comes up for a moment",
        uk: "вимкнено: запис видно за червоною крапкою в треї, помилки все одно з’являться на кілька секунд",
        ru: "выключено: запись видна по красной точке в трее, ошибки всё равно появятся на пару секунд"
    }
    "dictate.privacy" {
        en: "Speech is recognized on this computer; nothing is sent anywhere.",
        uk: "Мовлення розпізнається на цьому комп’ютері; нічого нікуди не надсилається.",
        ru: "Речь распознаётся на этом компьютере; ничего никуда не отправляется."
    }
    "dictate.oldTyts" {
        en: "The old Tyts is running too. Clear its dictation key, or both may type the phrase.",
        uk: "Старий Тиць теж працює. Приберіть у ньому клавішу диктування, інакше фразу можуть надрукувати обидва.",
        ru: "Старый Тиць тоже работает. Уберите в нём клавишу диктовки, иначе фразу могут напечатать оба."
    }
    "dictate.takeOld" {
        en: "Take the words from the old Tyts: {count}",
        uk: "Взяти слова зі старого Тиць: {count}",
        ru: "Взять слова из старого Тиць: {count}"
    }
    "dictate.takenOld" { en: "Added: {count}", uk: "Додано: {count}", ru: "Добавлено: {count}" }

    "dictate.phrases" { en: "Phrases", uk: "Фрази", ru: "Фразы" }
    "dictate.recentEmpty" {
        en: "Nothing yet. Dictated phrases are kept here 30 days, 200 at most.",
        uk: "Поки нічого. Надиктовані фрази зберігаються тут 30 днів, не більше 200.",
        ru: "Пока ничего. Надиктованные фразы хранятся здесь 30 дней, не больше 200."
    }
    "dictate.said" { en: "Said: {heard}", uk: "Сказано: {heard}", ru: "Сказано: {heard}" }
    "dictate.yesterdayAt" { en: "yesterday {time}", uk: "учора {time}", ru: "вчера {time}" }
    "dictate.copy" { en: "Copy", uk: "Копіювати", ru: "Копировать" }
    "dictate.copied" { en: "Copied", uk: "Скопійовано", ru: "Скопировано" }
    "dictate.delete" { en: "Delete", uk: "Видалити", ru: "Удалить" }
    "dictate.clearAll" { en: "Clear all", uk: "Очистити все", ru: "Очистить всё" }
    "dictate.saveFailed" {
        en: "The change could not be saved to the disk.",
        uk: "Не вдалося зберегти зміну на диск.",
        ru: "Не удалось сохранить изменение на диск."
    }
    "dictate.fix" { en: "Correct", uk: "Виправити", ru: "Исправить" }
    "dictate.fixTitle" { en: "Correct the phrase", uk: "Виправити фразу", ru: "Исправить фразу" }
    "dictate.fixNote" {
        en: "Fix the text, and Tyts finds what changed.",
        uk: "Виправте текст, і Тиць знайде, що змінилося.",
        ru: "Исправьте текст, и Тиць найдёт, что изменилось."
    }
    "dictate.fixSave" { en: "Save", uk: "Зберегти", ru: "Сохранить" }
    "dictate.fixSaved" {
        en: "Saved. No word was replaced, so there is nothing to learn.",
        uk: "Збережено. Жодне слово не замінено, тож вчитися нічому.",
        ru: "Сохранено. Ни одно слово не заменено, так что учиться нечему."
    }
    "dictate.fixBig" {
        en: "Saved. To teach Tyts, change one word or a phrase of up to five words: large rewrites are not learned.",
        uk: "Збережено. Щоб навчити Тиць, змініть одне слово або фразу до п’яти слів: великі переписування він не запам’ятовує.",
        ru: "Сохранено. Чтобы научить Тиць, измените одно слово или фразу до пяти слов: большие переписывания он не запоминает."
    }
    "dictate.fixShort" {
        en: "Saved. A word shorter than four letters is not learned: it would be changed in every phrase.",
        uk: "Збережено. Слово коротше за чотири літери Тиць не запам’ятовує: його б міняло в кожній фразі.",
        ru: "Сохранено. Слово короче четырёх букв Тиць не запоминает: его меняло бы в каждой фразе."
    }
    "dictate.rememberAsk" {
        en: "Remember this correction?",
        uk: "Запам’ятати це виправлення?",
        ru: "Запомнить это исправление?"
    }
    "dictate.rememberPair" { en: "“{heard}” → “{right}”", uk: "«{heard}» → «{right}»", ru: "«{heard}» → «{right}»" }
    "dictate.rememberNote" {
        en: "From now on it is written this way before a phrase is typed.",
        uk: "Відтепер так і писатиметься, перш ніж фразу надруковано.",
        ru: "Теперь так и будет писаться, прежде чем фраза напечатана."
    }
    "dictate.remember" { en: "Remember", uk: "Запам’ятати", ru: "Запомнить" }
    "dictate.notNow" { en: "Not now", uk: "Не зараз", ru: "Не сейчас" }
    "dictate.learned" { en: "Learned corrections", uk: "Вивчені виправлення", ru: "Выученные исправления" }
    "dictate.forgetAll" { en: "Forget all", uk: "Забути все", ru: "Забыть всё" }
    "dictate.learnedNote" {
        en: "Put right in every dictated phrase before it is typed; a name or a term is also given to speech recognition as a word to spell.",
        uk: "Виправляються в кожній надиктованій фразі, перш ніж її надруковано; ім’я чи термін ще й підказується розпізнаванню мовлення як слово для написання.",
        ru: "Исправляются в каждой надиктованной фразе, прежде чем она напечатана; имя или термин ещё и подсказывается распознаванию речи как слово для написания."
    }

    "vocab.words" { en: "Words", uk: "Слова", ru: "Слова" }
    "vocab.wordPlaceholder" { en: "Word", uk: "Слово", ru: "Слово" }
    "vocab.wordAria" { en: "Name or term", uk: "Ім’я або термін", ru: "Имя или термин" }
    "vocab.heardPlaceholder" {
        en: "How it sounds, comma-separated",
        uk: "Як чути, через кому",
        ru: "Как слышится, через запятую"
    }
    "vocab.heardAria" { en: "What it is heard as", uk: "Як воно чується", ru: "Как оно слышится" }
    "vocab.add" { en: "Add", uk: "Додати", ru: "Добавить" }
    "vocab.change" { en: "Change it", uk: "Змінити", ru: "Изменить" }
    "vocab.remove" { en: "Remove {word}", uk: "Видалити {word}", ru: "Удалить {word}" }
    "vocab.clearAll" { en: "Clear all", uk: "Очистити все", ru: "Очистить всё" }
    "vocab.empty" {
        en: "Nothing yet. Add a name or a word above.",
        uk: "Поки нічого. Додайте ім’я або слово вище.",
        ru: "Пока ничего. Добавьте имя или слово выше."
    }
    "vocab.addNote" {
        en: "A name or a term; dictation writes it exactly so, and puts it in place of what it is heard as.",
        uk: "Ім’я чи термін; диктування пише його саме так і ставить замість того, що почулося.",
        ru: "Имя или термин; диктовка пишет его именно так и ставит вместо того, что послышалось."
    }
    "vocab.full" {
        en: "The list is full: {count} words at most.",
        uk: "Список повний: не більше {count} слів.",
        ru: "Список полон: не больше {count} слов."
    }

    // The interface's languages, each by its own name.
    "ui.en" { en: "English", uk: "English", ru: "English" }
    "ui.uk" { en: "Українська", uk: "Українська", ru: "Українська" }
    "ui.ru" { en: "Русский", uk: "Русский", ru: "Русский" }

    // The person's own language: every one that old Tyts knew.
    "lang.en" { en: "English", uk: "Англійська", ru: "Английский" }
    "lang.uk" { en: "Ukrainian", uk: "Українська", ru: "Украинский" }
    "lang.ru" { en: "Russian", uk: "Російська", ru: "Русский" }
    "lang.es" { en: "Spanish", uk: "Іспанська", ru: "Испанский" }
    "lang.de" { en: "German", uk: "Німецька", ru: "Немецкий" }
    "lang.fr" { en: "French", uk: "Французька", ru: "Французский" }
    "lang.it" { en: "Italian", uk: "Італійська", ru: "Итальянский" }
    "lang.pt" { en: "Portuguese", uk: "Португальська", ru: "Португальский" }
    "lang.pl" { en: "Polish", uk: "Польська", ru: "Польский" }
    "lang.cs" { en: "Czech", uk: "Чеська", ru: "Чешский" }
    "lang.nl" { en: "Dutch", uk: "Нідерландська", ru: "Нидерландский" }
    "lang.sv" { en: "Swedish", uk: "Шведська", ru: "Шведский" }
    "lang.nb" { en: "Norwegian", uk: "Норвезька", ru: "Норвежский" }
    "lang.da" { en: "Danish", uk: "Данська", ru: "Датский" }
    "lang.fi" { en: "Finnish", uk: "Фінська", ru: "Финский" }
    "lang.el" { en: "Greek", uk: "Грецька", ru: "Греческий" }
    "lang.tr" { en: "Turkish", uk: "Турецька", ru: "Турецкий" }
    "lang.ro" { en: "Romanian", uk: "Румунська", ru: "Румынский" }
    "lang.hu" { en: "Hungarian", uk: "Угорська", ru: "Венгерский" }
    "lang.bg" { en: "Bulgarian", uk: "Болгарська", ru: "Болгарский" }
    "lang.sr" { en: "Serbian", uk: "Сербська", ru: "Сербский" }
    "lang.hr" { en: "Croatian", uk: "Хорватська", ru: "Хорватский" }
    "lang.ka" { en: "Georgian", uk: "Грузинська", ru: "Грузинский" }
    "lang.hy" { en: "Armenian", uk: "Вірменська", ru: "Армянский" }
    "lang.kk" { en: "Kazakh", uk: "Казахська", ru: "Казахский" }
    "lang.ar" { en: "Arabic", uk: "Арабська", ru: "Арабский" }
    "lang.he" { en: "Hebrew", uk: "Іврит", ru: "Иврит" }
    "lang.fa" { en: "Persian", uk: "Перська", ru: "Персидский" }
    "lang.hi" { en: "Hindi", uk: "Гінді", ru: "Хинди" }
    "lang.zh" { en: "Chinese", uk: "Китайська", ru: "Китайский" }
    "lang.ja" { en: "Japanese", uk: "Японська", ru: "Японский" }
    "lang.ko" { en: "Korean", uk: "Корейська", ru: "Корейский" }
    "lang.vi" { en: "Vietnamese", uk: "В’єтнамська", ru: "Вьетнамский" }
    "lang.th" { en: "Thai", uk: "Тайська", ru: "Тайский" }
    "lang.id" { en: "Indonesian", uk: "Індонезійська", ru: "Индонезийский" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    /// Each phrase in every language, with its key.
    fn all() -> impl Iterator<Item = (&'static str, Lang, &'static str)> {
        keys().flat_map(|key| Lang::ALL.map(|lang| (key, lang, phrase(key, lang).unwrap())))
    }

    /// `{name}`s of a phrase, sorted.
    fn slots(text: &str) -> Vec<&str> {
        let mut slots: Vec<&str> = text
            .split('{')
            .skip(1)
            .map(|rest| rest.split_once('}').expect("a closed slot").0)
            .collect();
        slots.sort();
        slots
    }

    #[test]
    fn a_phrase_is_found_by_its_key() {
        assert_eq!(phrase("tray.open", Lang::En), Some("Open"));
        assert_eq!(phrase("tray.open", Lang::Uk), Some("Відкрити"));
        assert_eq!(phrase("tray.open", Lang::Ru), Some("Открыть"));
        assert_eq!(phrase("tray.nothing", Lang::En), None);
        assert_eq!(phrase("", Lang::En), None);
    }

    #[test]
    fn no_key_comes_twice() {
        let mut sorted: Vec<_> = keys().collect();
        assert!(!sorted.is_empty());
        sorted.sort();
        for pair in sorted.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }

    #[test]
    fn every_language_has_words_and_the_same_slots() {
        for (key, lang, text) in all() {
            assert!(!text.is_empty() && text.trim() == text, "{key} {lang:?}");
            let english = phrase(key, Lang::En).unwrap();
            assert_eq!(slots(text), slots(english), "{key} {lang:?}");
        }
    }

    #[test]
    fn no_sentence_is_left_in_english() {
        for (key, lang, text) in all() {
            let english = phrase(key, Lang::En).unwrap();
            let sentence = english.split(' ').count() > 2;
            assert!(
                lang == Lang::En || !sentence || text != english,
                "{key} {lang:?}"
            );
        }
    }

    #[test]
    fn the_app_has_its_name_in_each_language() {
        for (key, lang, text) in all() {
            let foreign = if lang == Lang::En { "Тиць" } else { "Tyts" };
            assert!(!text.contains(foreign), "{key} {lang:?}");
        }
    }

    #[test]
    fn languages_are_named() {
        // As many as old Tyts knew, the person's own among them.
        assert_eq!(keys().filter(|k| k.starts_with("lang.")).count(), 35);
        for code in Settings::default().languages {
            assert!(phrase(&format!("lang.{code}"), Lang::En).is_some());
        }
        for lang in Lang::ALL {
            let own = format!("ui.{}", lang.code());
            let names = Lang::ALL.map(|l| phrase(&own, l).unwrap());
            assert!(names.iter().all(|n| *n == names[0]));
        }
    }

    #[test]
    fn dictation_has_its_words() {
        for key in [
            "nav.dictation",
            "tray.tipRecording",
            "keys.useDictate",
            "keys.useAgain",
            "access.microphone",
            "badge.opening",
            "badge.typing",
            "trouble.noMicrophone",
            "trouble.microphoneDenied",
            "trouble.microphoneSilent",
            "trouble.nothingHeard",
            "trouble.notTyped",
            "trouble.notKept",
            "trouble.noModel",
            "dictate.key",
            "dictate.again",
            "dictate.badge",
            "dictate.fixSaved",
            "dictate.fixBig",
            "dictate.fixShort",
            "vocab.full",
        ] {
            assert!(phrase(key, Lang::En).is_some(), "{key}");
        }
        for (key, slot) in [
            ("dictate.rememberPair", "right"),
            ("dictate.takeOld", "count"),
        ] {
            assert!(
                phrase(key, Lang::En).is_some_and(|t| slots(t).contains(&slot)),
                "{key}"
            );
        }
    }
}
