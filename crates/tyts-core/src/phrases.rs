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
    "app.quitLoses" {
        en: "Not everything is saved yet. Quit again, and the rest will be lost.",
        uk: "Ще не все збережено. Якщо вийти ще раз, решта пропаде.",
        ru: "Ещё не всё сохранено. Если выйти ещё раз, остальное пропадёт."
    }
    "common.cancel" { en: "Cancel", uk: "Скасувати", ru: "Отмена" }
    "common.close" { en: "Close", uk: "Закрити", ru: "Закрыть" }
    "common.copy" { en: "Copy", uk: "Копіювати", ru: "Копировать" }
    "common.copied" { en: "Copied", uk: "Скопійовано", ru: "Скопировано" }
    "common.paste" { en: "Paste", uk: "Вставити", ru: "Вставить" }
    "common.tryAgain" { en: "Try again", uk: "Спробувати ще раз", ru: "Попробовать ещё раз" }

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
    "settings.atLogin" {
        en: "Open at login",
        uk: "Запускати під час входу в систему",
        ru: "Запускать при входе в систему"
    }
    "settings.atLoginOff" {
        en: "Turned off in Windows. Turn it on here to allow it again.",
        uk: "Вимкнено у Windows. Увімкніть тут, щоб знову дозволити.",
        ru: "Выключено в Windows. Включите здесь, чтобы снова разрешить."
    }
    "settings.atLoginOffMac" {
        en: "Turned off in macOS. Allow Tyts there: System Settings → General → Login Items.",
        uk: "Вимкнено в macOS. Дозвольте Тиць там: Системні параметри → Загальні → Автозапуск.",
        ru: "Выключено в macOS. Разрешите Тиць там: Системные настройки → Основные → Объекты входа."
    }
    "settings.atLoginUnknown" {
        en: "Not available: Tyts is not installed, or the system does not answer.",
        uk: "Недоступно: Тиць не встановлено або система не відповідає.",
        ru: "Недоступно: Тиць не установлен или система не отвечает."
    }
    "settings.atLoginFailed" {
        en: "The system did not let this be changed. Try again.",
        uk: "Система не дала це змінити. Спробуйте ще раз.",
        ru: "Система не дала это изменить. Попробуйте ещё раз."
    }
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
    "access.askMicrophone" {
        en: "Typing by voice needs the microphone. The system will ask you once.",
        uk: "Щоб друкувати голосом, потрібен доступ до мікрофона. Система запитає про це один раз.",
        ru: "Чтобы печатать голосом, нужен доступ к микрофону. Система спросит об этом один раз."
    }
    "access.allow" { en: "Allow", uk: "Дозволити", ru: "Разрешить" }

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
    "dictate.notCopied" {
        en: "Not copied: another program is using the clipboard.",
        uk: "Не скопійовано: буфер обміну зайнятий іншою програмою.",
        ru: "Не скопировано: буфер обмена занят другой программой."
    }
    "field.tooLate" {
        en: "The field changed while the clipboard was busy, so nothing was done. Try again.",
        uk: "Поле змінилося, поки буфер обміну був зайнятий, тому нічого не зроблено. Повторіть.",
        ru: "Поле изменилось, пока буфер обмена был занят, поэтому ничего не сделано. Повторите."
    }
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

    // The page of the layouts.
    "nav.layout" { en: "Layouts", uk: "Розкладка", ru: "Раскладка" }
    "keys.useSwitch" { en: "switching the layout", uk: "перемикання розкладки", ru: "переключение раскладки" }
    "keys.useFix" { en: "fixing the layout", uk: "виправлення розкладки", ru: "исправление раскладки" }
    "keys.useLayout" { en: "going to {layout}", uk: "перехід на {layout}", ru: "переход на {layout}" }
    "layout.autoFix" { en: "Fix words as I type", uk: "Виправляти слова під час набору", ru: "Исправлять слова при наборе" }
    "layout.autoFixNote" {
        en: "{typed} → {fixed} on space; the fix key right after undoes it",
        uk: "{typed} → {fixed} на пробілі; клавіша виправлення одразу після скасовує",
        ru: "{typed} → {fixed} по пробелу; клавиша исправления сразу после отменяет"
    }
    "layout.switchKey" {
        en: "Switch to the next layout",
        uk: "Перемкнути на наступну розкладку",
        ru: "Переключить на следующую раскладку"
    }
    "layout.switchKeyNote" {
        en: "goes to the next of the layouts listed below",
        uk: "перемикає на наступну з розкладок, перелічених нижче",
        ru: "переключает на следующую из раскладок, перечисленных ниже"
    }
    "layout.fixKey" { en: "Fix the last words", uk: "Виправити останні слова", ru: "Исправить последние слова" }
    "layout.fixKeyNote" {
        en: "retypes what came out in the wrong layout; press again for the next one",
        uk: "передруковує набране не в тій розкладці; ще одне натискання — наступна розкладка",
        ru: "перепечатывает набранное не в той раскладке; ещё нажатие — следующая раскладка"
    }
    "layout.ownKey" { en: "A key of its own", uk: "Власна клавіша", ru: "Своя клавиша" }
    "layout.ownKeyNote" { en: "goes straight to it", uk: "перемикає одразу на неї", ru: "переключает сразу на неё" }
    "layout.order" { en: "Layout order", uk: "Порядок розкладок", ru: "Порядок раскладок" }
    "layout.orderNote" {
        en: "the layouts the switch key goes through, in order",
        uk: "розкладки, якими по черзі проходить клавіша перемикання",
        ru: "раскладки, по которым по очереди проходит клавиша переключения"
    }
    "layout.orderOwn" {
        en: "Your own order. Leave every layout out to go back to the languages you use.",
        uk: "Ваш власний порядок. Вилучіть усі розкладки, щоб повернутися до мов, якими ви користуєтеся.",
        ru: "Ваш собственный порядок. Исключите все раскладки, чтобы вернуться к языкам, которыми вы пользуетесь."
    }
    "layout.orderLanguages" {
        en: "The order comes from your languages; move a layout or leave one out to set your own.",
        uk: "Порядок береться з ваших мов; перемістіть або вилучіть розкладку, щоб задати свій.",
        ru: "Порядок берётся из ваших языков; переместите или исключите раскладку, чтобы задать свой."
    }
    "layout.earlier" { en: "Earlier", uk: "Раніше", ru: "Раньше" }
    "layout.later" { en: "Later", uk: "Пізніше", ru: "Позже" }
    "layout.leaveOut" { en: "Leave out", uk: "Вилучити", ru: "Исключить" }
    "layout.add" { en: "Add a layout", uk: "Додати розкладку", ru: "Добавить раскладку" }
    "layout.capitals" { en: "Capitals", uk: "Великі літери", ru: "Заглавные буквы" }
    "layout.twoCaps" {
        en: "Fix two capitals at the start",
        uk: "Виправляти дві великі літери на початку",
        ru: "Исправлять две заглавные в начале"
    }
    "layout.twoCapsNote" {
        en: "ПРивет → Привет; IDs and URLs stay",
        uk: "ПРивіт → Привіт; ID та URL лишаються",
        ru: "ПРивет → Привет; ID и URL остаются"
    }
    "layout.capsLock" {
        en: "Fix a word typed with Caps Lock on",
        uk: "Виправляти слово, набране з увімкненим Caps Lock",
        ru: "Исправлять слово, набранное с включённым Caps Lock"
    }
    "layout.capsLockNote" {
        en: "пРИВЕТ → Привет, and Caps Lock is turned off",
        uk: "пРИВІТ → Привіт, і Caps Lock вимикається",
        ru: "пРИВЕТ → Привет, и Caps Lock выключается"
    }
    "layout.keepCaps" {
        en: "Leave words in capitals as typed",
        uk: "Не чіпати слова великими літерами",
        ru: "Не трогать слова заглавными буквами"
    }
    "layout.keepCapsNote" {
        en: "abbreviations in capitals are never fixed",
        uk: "абревіатури великими літерами ніколи не виправляються",
        ru: "аббревиатуры заглавными никогда не исправляются"
    }
    "layout.onPause" { en: "Also fix after a pause", uk: "Виправляти також після паузи", ru: "Исправлять также после паузы" }
    "layout.onPauseNote" {
        en: "a wrong word is fixed a second after you stop typing",
        uk: "хибне слово виправиться за секунду, як ви перестали друкувати",
        ru: "неверное слово исправится через секунду, как вы перестали печатать"
    }
    "layout.fullScreen" { en: "Stay off in full screen", uk: "Вимикатися на повному екрані", ru: "Отключаться на полном экране" }
    "layout.fullScreenNote" { en: "games, presentations, videos", uk: "ігри, презентації, відео", ru: "игры, презентации, видео" }
    "layout.shortWords" {
        en: "Short words are fixed together with the word after them: z rfr → я как. After you switch the layout yourself, the next word is left as typed.",
        uk: "Короткі слова виправляються разом із наступним словом: z zr → я як. Після того як ви самі перемкнете розкладку, наступне слово лишається як набране.",
        ru: "Короткие слова исправляются вместе со следующим словом: z rfr → я как. После того как вы сами переключите раскладку, следующее слово остаётся как набрано."
    }

    "layout.programs" { en: "Programs", uk: "Програми", ru: "Программы" }
    "layout.programsNote" {
        en: "Here words stay as typed and the switch keys do nothing; the fix key still works.",
        uk: "Тут слова лишаються як набрані, а клавіші перемикання не діють; клавіша виправлення працює.",
        ru: "Здесь слова остаются как набраны, а клавиши переключения не действуют; клавиша исправления работает."
    }
    "layout.programsEmpty" {
        en: "None yet. Add a program where Tyts is to leave the layouts alone.",
        uk: "Поки немає. Додайте програму, у якій Тиць не чіпатиме розкладку.",
        ru: "Пока нет. Добавьте программу, в которой Тиць не будет трогать раскладку."
    }
    "layout.addProgram" { en: "Add a program", uk: "Додати програму", ru: "Добавить программу" }
    "layout.addProgramNote" {
        en: "one that was in front lately",
        uk: "одну з тих, що нещодавно були спереду",
        ru: "одну из тех, что недавно были впереди"
    }
    "layout.pickProgram" { en: "Pick a program", uk: "Виберіть програму", ru: "Выберите программу" }
    "layout.remove" { en: "Remove", uk: "Видалити", ru: "Удалить" }

    "layout.kept" { en: "Kept as typed", uk: "Не виправляти", ru: "Не исправлять" }
    "layout.keptPlaceholder" { en: "word, as you type it", uk: "слово, як ви його набираєте", ru: "слово, как вы его набираете" }
    "layout.keptNote" {
        en: "The fix key right after a fix adds the word too.",
        uk: "Клавіша виправлення одразу після виправлення теж додає слово.",
        ru: "Клавиша исправления сразу после исправления тоже добавляет слово."
    }
    "layout.keptEmpty" {
        en: "None yet. Add a word above, or press the fix key right after a fix you did not want.",
        uk: "Поки немає. Додайте слово вище або натисніть клавішу виправлення одразу після небажаного виправлення.",
        ru: "Пока нет. Добавьте слово выше или нажмите клавишу исправления сразу после нежелательного исправления."
    }
    "layout.keptThere" {
        en: "This word is in the list already.",
        uk: "Це слово вже є у списку.",
        ru: "Это слово уже есть в списке."
    }

    "layout.learn" { en: "Learn from my typing", uk: "Навчатися з мого набору", ru: "Учиться по моему набору" }
    "layout.learnNote" {
        en: "never in a password field, a program left out of fixing, or on the full screen",
        uk: "ніколи в полі пароля, у програмі без виправлення чи на повному екрані",
        ru: "никогда в поле пароля, в программе без исправления или на полном экране"
    }
    "layout.fixedAlways" { en: "Fixed always", uk: "Завжди виправляються", ru: "Всегда исправляются" }
    "layout.fixedInto" { en: "into {lang}", uk: "→ {lang}", ru: "→ {lang}" }
    "layout.fixedAlwaysEmpty" {
        en: "A word you fix by hand twice (the fix key, or erased and typed again in the other layout) is fixed by itself from then on.",
        uk: "Слово, яке ви двічі виправили вручну (клавішею виправлення або стерши й набравши в іншій розкладці), далі виправляється саме.",
        ru: "Слово, которое вы дважды исправили вручную (клавишей исправления или стерев и набрав в другой раскладке), дальше исправляется само."
    }
    "layout.myWords" { en: "Your words", uk: "Ваші слова", ru: "Ваши слова" }
    "layout.myWordNote" {
        en: "{lang} · left as typed, and fixed into it from another layout",
        uk: "{lang} · як набране не виправляється, а з чужої розкладки виправляється на нього",
        ru: "{lang} · как набрано не исправляется, а из чужой раскладки исправляется в него"
    }
    "layout.myWordsEmpty" {
        en: "A word in no dictionary that you type right three times becomes yours: Tyts leaves it as typed, and fixes into it what is typed in the wrong layout. Until then only an unreadable fingerprint of it is kept.",
        uk: "Слово, якого немає в жодному словнику і яке ви тричі набрали правильно, стає вашим: Тиць лишає його як набране і виправляє на нього, коли його набрано в чужій розкладці. До того зберігається лише нечитабельний відбиток слова.",
        ru: "Слово, которого нет ни в одном словаре и которое вы трижды набрали правильно, становится вашим: Тиць оставляет его как набрано и исправляет на него, когда его набрали в чужой раскладке. До тех пор хранится только нечитаемый отпечаток слова."
    }
    "layout.forgetAll" { en: "Forget all", uk: "Забути все", ru: "Забыть всё" }
    "layout.forgetAllNote" {
        en: "what Tyts learned goes; Kept as typed stays",
        uk: "вивчене Тиць зникне; «Не виправляти» лишиться",
        ru: "выученное Тиць исчезнет; «Не исправлять» останется"
    }
    "layout.forget" { en: "Forget", uk: "Забути", ru: "Забыть" }
    "layout.privacy" {
        en: "Tyts reads your keystrokes only to fix the layout, and sends nothing anywhere. It keeps only the words it learned, on this computer.",
        uk: "Тиць читає натискання клавіш лише для виправлення розкладки і нічого нікуди не надсилає. Він зберігає тільки вивчені слова, на цьому комп’ютері.",
        ru: "Тиць читает нажатия клавиш только для исправления раскладки и ничего никуда не отправляет. Он хранит только выученные слова, на этом компьютере."
    }
    "layout.learningBroken" {
        en: "The file of learned words was damaged, so Tyts starts learning anew. The old file is kept: {file}",
        uk: "Файл вивчених слів пошкоджено, тому Тиць починає вчитися наново. Старий файл збережено: {file}",
        ru: "Файл выученных слов повреждён, поэтому Тиць начинает учиться заново. Старый файл сохранён: {file}"
    }
    "layout.learningUnreadable" {
        en: "The file of learned words could not be read. Tyts leaves it as it is, and what it learns now lasts until it quits.",
        uk: "Не вдалося прочитати файл вивчених слів. Тиць його не чіпає, а вивчене зараз діє, доки ви не закриєте Тиць.",
        ru: "Не удалось прочитать файл выученных слов. Тиць его не трогает, а выученное сейчас действует, пока Тиць не закрыт."
    }
    "layout.learningNotSaved" {
        en: "The learned words could not be saved. Tyts will try again.",
        uk: "Не вдалося зберегти вивчені слова. Тиць спробує ще раз.",
        ru: "Не удалось сохранить выученные слова. Тиць попробует ещё раз."
    }

    "layout.fixingStopped" {
        en: "Fixing words is off until Tyts is started again: something went wrong in it. Your keys work as usual.",
        uk: "Виправлення слів вимкнено до перезапуску Тиць: у ньому стався збій. Клавіші працюють як звичайно.",
        ru: "Исправление слов выключено до перезапуска Тиць: в нём случился сбой. Клавиши работают как обычно."
    }
    "layout.keysLost" {
        en: "A few of your key presses did not reach the program: the system did not let Tyts press them. Look at what you typed last.",
        uk: "Кілька ваших натискань не дійшли до програми: система не дала Тиць їх натиснути. Перевірте набране останнім.",
        ru: "Несколько ваших нажатий не дошли до программы: система не дала Тиць их нажать. Проверьте набранное последним."
    }
    "layout.fixingPaused" {
        en: "Fixing words is paused: typing got stuck. It comes back by itself. Your keys work as usual.",
        uk: "Виправлення слів призупинено: друкування зависло. Воно повернеться саме. Клавіші працюють як звичайно.",
        ru: "Исправление слов приостановлено: печать зависла. Оно вернётся само. Клавиши работают как обычно."
    }

    // Downloads: the models, later the updates.
    "download.start" { en: "Download, {size} MB", uk: "Завантажити, {size} МБ", ru: "Скачать, {size} МБ" }
    "download.progress" { en: "{got} of {size} MB", uk: "{got} з {size} МБ", ru: "{got} из {size} МБ" }
    "download.offline" {
        en: "No connection to the server, or it broke off. Check the internet and try again.",
        uk: "Немає зв’язку із сервером, або він обірвався. Перевірте інтернет і спробуйте ще раз.",
        ru: "Нет связи с сервером, или она оборвалась. Проверьте интернет и попробуйте ещё раз."
    }
    "download.refused" {
        en: "The server did not give the file (answer {status}). Try again later.",
        uk: "Сервер не віддав файл (відповідь {status}). Спробуйте пізніше.",
        ru: "Сервер не отдал файл (ответ {status}). Попробуйте позже."
    }
    "download.notWhole" {
        en: "The file arrived damaged, so it was not kept. Try again.",
        uk: "Файл надійшов пошкодженим, тому його не збережено. Спробуйте ще раз.",
        ru: "Файл пришёл повреждённым, поэтому он не сохранён. Попробуйте ещё раз."
    }
    "download.noSpace" {
        en: "Not enough space on the disk: {size} MB are needed.",
        uk: "Бракує місця на диску: потрібно {size} МБ.",
        ru: "Не хватает места на диске: нужно {size} МБ."
    }
    "download.disk" {
        en: "The file could not be written to the disk.",
        uk: "Не вдалося записати файл на диск.",
        ru: "Не удалось записать файл на диск."
    }

    // The card with a translation.
    "card.text" { en: "The text", uk: "Текст", ru: "Текст" }
    "card.from" { en: "From", uk: "З мови", ru: "С языка" }
    "card.fromTitle" { en: "The language of the text", uk: "Мова тексту", ru: "Язык текста" }
    "card.into" { en: "Into", uk: "На мову", ru: "На язык" }
    "card.intoTitle" {
        en: "The language to translate into",
        uk: "Мова, на яку перекласти",
        ru: "Язык, на который перевести"
    }
    "card.yours" { en: "Yours", uk: "Ваші", ru: "Ваши" }
    "card.allLanguages" { en: "All languages", uk: "Усі мови", ru: "Все языки" }
    "card.swap" { en: "Swap", uk: "Поміняти", ru: "Поменять" }
    "card.swapTitle" {
        en: "Swap the languages: the translation becomes the text",
        uk: "Поміняти мови місцями: переклад стане текстом",
        ru: "Поменять языки местами: перевод станет текстом"
    }
    "card.pin" { en: "Pin: keep open", uk: "Закріпити: не закривати", ru: "Закрепить: не закрывать" }
    "card.unpin" {
        en: "Unpin: close when another window is clicked",
        uk: "Відкріпити: закривати, коли клацнуто інше вікно",
        ru: "Открепить: закрывать при щелчке по другому окну"
    }
    "card.expand" { en: "Expand", uk: "Розгорнути", ru: "Развернуть" }
    "card.restore" { en: "Restore", uk: "Відновити", ru: "Восстановить" }
    "card.pasteOver" {
        en: "Paste over the selection (Enter)",
        uk: "Вставити замість виділеного (Enter)",
        ru: "Вставить вместо выделенного (Enter)"
    }
    "card.pasteHere" {
        en: "Paste at the cursor (Enter)",
        uk: "Вставити біля курсора (Enter)",
        ru: "Вставить у курсора (Enter)"
    }
    "card.pasteLater" {
        en: "Pastes once the translation is in (Enter)",
        uk: "Вставиться, щойно надійде переклад (Enter)",
        ru: "Вставится, как только придёт перевод (Enter)"
    }
    "card.translating" { en: "Translating…", uk: "Переклад…", ru: "Перевод…" }
    "card.translatedBy" {
        en: "Translated on this computer",
        uk: "Перекладено на цьому комп’ютері",
        ru: "Переведено на этом компьютере"
    }
    "card.newLine" {
        en: "{by} · Shift+Enter, a new line",
        uk: "{by} · Shift+Enter — новий рядок",
        ru: "{by} · Shift+Enter — новая строка"
    }
    "card.longText" {
        en: "Long text: the first part is translated, the rest stays as it is.",
        uk: "Довгий текст: перекладено початок, решта лишається як є.",
        ru: "Длинный текст: переведено начало, остальное остаётся как есть."
    }
    "card.notTranslated" { en: "Not translated", uk: "Не перекладено", ru: "Не переведено" }
    "card.engineFailed" {
        en: "The translator did not start. Quit Tyts and start it again.",
        uk: "Перекладач не запустився. Закрийте Тиць і запустіть знову.",
        ru: "Переводчик не запустился. Закройте Тиць и запустите снова."
    }
    "card.translatorPair" { en: "Translator, {pair}", uk: "Перекладач, {pair}", ru: "Переводчик, {pair}" }
    "card.fromMozilla" {
        en: "Downloads once from Mozilla, then translates on this computer.",
        uk: "Завантажується один раз із Mozilla, далі перекладає на цьому комп’ютері.",
        ru: "Скачивается один раз из Mozilla, дальше переводит на этом компьютере."
    }
    "card.nothingSelected" {
        en: "No text is selected. Select a text and press the key again.",
        uk: "Текст не виділено. Виділіть текст і натисніть клавішу ще раз.",
        ru: "Текст не выделен. Выделите текст и нажмите клавишу ещё раз."
    }
    "card.notReplaced" {
        en: "Another window came forward, so the text was left as it is.",
        uk: "Відкрилося інше вікно, тому текст лишено як є.",
        ru: "Открылось другое окно, поэтому текст оставлен как есть."
    }
    "card.notTaken" {
        en: "The program did not take the text. Look there before you paste it again.",
        uk: "Програма не взяла текст. Гляньте в неї, перш ніж вставляти ще раз.",
        ru: "Программа не взяла текст. Посмотрите в неё, прежде чем вставлять ещё раз."
    }
    "card.readingScreen" {
        en: "Reading the text on the screen…",
        uk: "Читаю текст на екрані…",
        ru: "Читаю текст на экране…"
    }
    "card.readingFirst" {
        en: "The first time this can take up to two minutes.",
        uk: "Першого разу це може тривати до двох хвилин.",
        ru: "В первый раз это может занять до двух минут."
    }
    "card.noText" { en: "No text here", uk: "Тут немає тексту", ru: "Здесь нет текста" }
    "card.noTextNote" {
        en: "The piece of the screen holds no text Tyts can read. Snip a piece with words in it.",
        uk: "На цьому фрагменті екрана немає тексту, який Тиць може прочитати. Виділіть фрагмент зі словами.",
        ru: "На этом фрагменте экрана нет текста, который Тиць может прочитать. Выделите фрагмент со словами."
    }
    "card.screenDenied" {
        en: "macOS does not let Tyts see the screen. Allow it: System Settings → Privacy & Security → Screen & System Audio Recording.",
        uk: "macOS не дає Тиць бачити екран. Дозвольте: Системні параметри → Приватність і безпека → Запис екрана та системного аудіо.",
        ru: "macOS не даёт Тиць видеть экран. Разрешите: Системные настройки → Конфиденциальность и безопасность → Запись экрана и системного звука."
    }

    // Windows only: a Mac reads text by itself.
    "card.noOcr" {
        en: "Windows cannot read text yet",
        uk: "Windows поки не вміє читати текст",
        ru: "Windows пока не умеет читать текст"
    }
    "card.noOcrNote" {
        en: "Add text recognition for {lang} or English: Settings → Time & language → Language & region → the language → Language options → Optical character recognition.",
        uk: "Додайте розпізнавання тексту для мови «{lang}» або англійської: Параметри → Час і мова → Мова та регіон → мова → Параметри мови → Оптичне розпізнавання символів.",
        ru: "Добавьте распознавание текста для языка «{lang}» или английского: Параметры → Время и язык → Язык и регион → язык → Языковые параметры → Оптическое распознавание символов."
    }
    "card.openLanguageSettings" {
        en: "Open language settings",
        uk: "Відкрити параметри мови",
        ru: "Открыть языковые параметры"
    }
    "card.ocrFailed" {
        en: "The text could not be read from the screen. Try again.",
        uk: "Не вдалося прочитати текст з екрана. Спробуйте ще раз.",
        ru: "Не удалось прочитать текст с экрана. Попробуйте ещё раз."
    }

    // The page of the translation.
    "nav.translate" { en: "Translate", uk: "Переклад", ru: "Перевод" }
    "keys.useTranslate" { en: "translating the selection", uk: "переклад виділеного", ru: "перевод выделенного" }
    "keys.useText" {
        en: "translating text on the screen",
        uk: "переклад тексту з екрана",
        ru: "перевод текста с экрана"
    }
    "keys.useInPlace" {
        en: "replacing the selection with its translation",
        uk: "заміна виділеного перекладом",
        ru: "замена выделенного переводом"
    }
    "keys.useType" {
        en: "typing a text to translate",
        uk: "введення тексту для перекладу",
        ru: "ввод текста для перевода"
    }
    "keys.copyTwice" { en: "{key} twice", uk: "{key} двічі", ru: "{key} дважды" }
    "keys.copyTwiceOnly" {
        en: "{key} twice can only be the key of an action on the selected text.",
        uk: "{key} двічі може бути лише клавішею дії з виділеним текстом.",
        ru: "{key} дважды может быть только клавишей действия с выделенным текстом."
    }
    "translate.selected" { en: "Selected text", uk: "Виділений текст", ru: "Выделенный текст" }
    "translate.key" { en: "Translate", uk: "Перекласти", ru: "Перевести" }
    "translate.keyNote" {
        en: "Enter puts the translation in place of the text",
        uk: "Enter вставить переклад замість тексту",
        ru: "Enter вставит перевод вместо текста"
    }
    "translate.inPlace" { en: "Replace with translation", uk: "Замінити перекладом", ru: "Заменить переводом" }
    "translate.inPlaceNote" {
        en: "no window, right in the text",
        uk: "без вікна, просто в тексті",
        ru: "без окна, прямо в тексте"
    }
    "translate.screen" { en: "Text on the screen", uk: "Текст з екрана", ru: "Текст с экрана" }
    "translate.screenKey" { en: "Translate", uk: "Перекласти", ru: "Перевести" }
    "translate.screenKeyNote" {
        en: "draw a box around the text; it is read on this computer",
        uk: "обведіть текст рамкою; він читається на цьому комп’ютері",
        ru: "обведите текст рамкой; он читается на этом компьютере"
    }
    "translate.piecesKept" {
        en: "Windows may also keep each piece you draw a box around as a picture in its Screenshots folder. That is turned off in the settings of the Snipping Tool.",
        uk: "Windows може ще й зберігати кожен обведений фрагмент як картинку в теці «Знімки екрана». Це вимикається в параметрах програми «Ножиці».",
        ru: "Windows может ещё и сохранять каждый обведённый фрагмент как картинку в папке «Снимки экрана». Это отключается в параметрах программы «Ножницы»."
    }
    "translate.own" { en: "Your own text", uk: "Свій текст", ru: "Свой текст" }
    "translate.typeKey" {
        en: "Type a text to translate",
        uk: "Ввести текст для перекладу",
        ru: "Ввести текст для перевода"
    }
    "translate.typeKeyNote" {
        en: "an empty card by the pointer, from any program",
        uk: "порожня картка біля вказівника, з будь-якої програми",
        ru: "пустая карточка у указателя, из любой программы"
    }
    "translate.translator" { en: "Translator", uk: "Перекладач", ru: "Переводчик" }
    "translate.chipReady" { en: "ready", uk: "готово", ru: "готово" }
    "translate.chipAbsent" { en: "not downloaded", uk: "не завантажено", ru: "не скачан" }
    "translate.chipDownloading" { en: "downloading", uk: "завантаження", ru: "скачивание" }
    "translate.chipFailed" { en: "failed", uk: "помилка", ru: "ошибка" }
    "translate.chipUnsupported" { en: "not offered", uk: "недоступно", ru: "недоступно" }
    "translate.readyNote" { en: "works offline", uk: "працює офлайн", ru: "работает офлайн" }
    "translate.absentNote" {
        en: "downloads from Mozilla when you ask, then works offline",
        uk: "завантажується з Mozilla на ваше прохання, потім працює офлайн",
        ru: "скачивается с Mozilla по вашей просьбе, затем работает офлайн"
    }
    "translate.downloadingNote" {
        en: "downloading from Mozilla, once",
        uk: "завантажується з Mozilla, один раз",
        ru: "скачивается с Mozilla, один раз"
    }
    "translate.unsupportedNote" {
        en: "no offline translator for this language yet",
        uk: "для цієї мови ще немає офлайн-перекладача",
        ru: "для этого языка пока нет офлайн-переводчика"
    }
    "translate.remove" {
        en: "Delete the translator, {size} MB",
        uk: "Видалити перекладач, {size} МБ",
        ru: "Удалить переводчик, {size} МБ"
    }
    "translate.removeFailed" {
        en: "The translator could not be deleted. Try again.",
        uk: "Не вдалося видалити перекладач. Спробуйте ще раз.",
        ru: "Не удалось удалить переводчик. Попробуйте ещё раз."
    }
    "translate.try" { en: "Try it", uk: "Спробувати", ru: "Попробовать" }
    "translate.tryKey" {
        en: "Select this text and press {key}.",
        uk: "Виділіть цей текст і натисніть {key}.",
        ru: "Выделите этот текст и нажмите {key}."
    }
    "translate.tryNone" {
        en: "Set a key above, then select the text and press the key.",
        uk: "Задайте клавішу вгорі, потім виділіть текст і натисніть її.",
        ru: "Задайте клавишу выше, затем выделите текст и нажмите её."
    }
    "translate.recent" { en: "Recent translations", uk: "Останні переклади", ru: "Последние переводы" }
    "translate.empty" {
        en: "Nothing yet. Translations are kept here 30 days, 200 at most.",
        uk: "Поки нічого. Переклади зберігаються тут 30 днів, не більше 200.",
        ru: "Пока ничего. Переводы хранятся здесь 30 дней, не более 200."
    }
    "translate.forget" { en: "Delete this translation", uk: "Видалити цей переклад", ru: "Удалить этот перевод" }
    "translate.forgetAll" { en: "Delete all", uk: "Видалити всі", ru: "Удалить все" }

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

    "nav.calls" { en: "Calls", uk: "Дзвінки", ru: "Созвоны" }
    "keys.useCall" { en: "recording a call", uk: "запис дзвінка", ru: "запись созвона" }
    "call.title" { en: "Call {when}", uk: "Дзвінок {when}", ru: "Созвон {when}" }
    "note.title" { en: "Note {when}", uk: "Нотатка {when}", ru: "Заметка {when}" }
    "note.record" { en: "Record a note", uk: "Записати нотатку", ru: "Записать заметку" }
    "note.panel" { en: "Note", uk: "Нотатка", ru: "Заметка" }
    "note.stop" { en: "Stop recording the note", uk: "Зупинити запис нотатки", ru: "Остановить запись заметки" }
    "note.finish" { en: "Stop and transcribe", uk: "Зупинити і розшифрувати", ru: "Остановить и расшифровать" }
    "note.level" { en: "Loudness", uk: "Гучність", ru: "Громкость" }
    "note.dropAsk" {
        en: "Delete what has been recorded for good?",
        uk: "Видалити записане назавжди?",
        ru: "Удалить записанное навсегда?"
    }
    "note.noMic" {
        en: "Microphone unavailable: the note is not recorded",
        uk: "Мікрофон недоступний: нотатка не записується",
        ru: "Микрофон недоступен: заметка не записывается"
    }
    "note.micLost" {
        en: "The microphone is gone. The recording is stopped and saved.",
        uk: "Мікрофон зник. Запис зупинено і збережено.",
        ru: "Микрофон пропал. Запись остановлена и сохранена."
    }
    "files.pick" { en: "Choose a file", uk: "Вибрати файл", ru: "Выбрать файл" }
    "files.reading" { en: "Reading: {percent}%", uk: "Читаю: {percent}%", ru: "Читаю: {percent}%" }
    "files.drop" { en: "Drop to transcribe", uk: "Відпустіть, щоб розшифрувати", ru: "Отпустите, чтобы расшифровать" }
    "files.noSound" { en: "There is no sound in the file", uk: "У файлі немає звуку", ru: "В файле нет звука" }
    "files.unknown" {
        en: "Tyts cannot read this file. Convert it to MP3, M4A or MP4 and try again.",
        uk: "Тиць не читає такий файл. Перетворіть його на MP3, M4A або MP4 і спробуйте ще раз.",
        ru: "Тиць не читает такой файл. Преобразуйте его в MP3, M4A или MP4 и попробуйте ещё раз."
    }
    "files.noDecoder" {
        en: "Tyts cannot read this kind of sound. Convert the file to MP3 or M4A (stereo) and try again.",
        uk: "Тиць не читає звук такого виду. Перетворіть файл на MP3 або M4A (стерео) і спробуйте ще раз.",
        ru: "Тиць не читает звук такого вида. Преобразуйте файл в MP3 или M4A (стерео) и попробуйте ещё раз."
    }
    "files.noSpace" {
        en: "Not enough space on the disk: {size} must be free",
        uk: "Замало місця на диску: має бути вільно {size}",
        ru: "Мало места на диске: должно быть свободно {size}"
    }
    "files.notRead" {
        en: "The file could not be opened or saved",
        uk: "Не вдалося відкрити або зберегти файл",
        ru: "Не удалось открыть или сохранить файл"
    }
    "calls.breaksOff" {
        en: "The file breaks off: transcribed up to {time}",
        uk: "Файл обривається, розшифровано до {time}",
        ru: "Файл обрывается, расшифровано до {time}"
    }
    "call.record" { en: "Record a call", uk: "Записати дзвінок", ru: "Записать созвон" }
    "call.stop" { en: "Stop recording the call", uk: "Зупинити запис дзвінка", ru: "Остановить запись созвона" }
    "call.recordNote" {
        en: "Your microphone and all of the computer’s sound, until you stop; then it is transcribed",
        uk: "Ваш мікрофон і весь звук комп’ютера, доки не зупините; потім розшифровується",
        ru: "Ваш микрофон и весь звук компьютера, пока не остановите; потом расшифровывается"
    }
    "call.keyNote" {
        en: "Starts and stops a call recording",
        uk: "Починає і зупиняє запис дзвінка",
        ru: "Начинает и останавливает запись созвона"
    }
    "call.panel" { en: "Call", uk: "Дзвінок", ru: "Созвон" }
    "call.pause" { en: "Pause", uk: "Пауза", ru: "Пауза" }
    "call.resume" { en: "Resume", uk: "Продовжити", ru: "Продолжить" }
    "call.stopShort" { en: "Stop", uk: "Стоп", ru: "Стоп" }
    "call.paused" { en: "Paused", uk: "Пауза", ru: "Пауза" }
    "call.hide" { en: "Hide: the recording goes on", uk: "Сховати: запис триває", ru: "Скрыть: запись продолжается" }
    "call.starting" { en: "Starting…", uk: "Починаю…", ru: "Начинаю…" }
    "call.saving" { en: "Saving…", uk: "Зберігаю…", ru: "Сохраняю…" }
    "call.noSystem" {
        en: "The computer’s sound is unavailable: recording only you. Stop and start again to record the others.",
        uk: "Звук комп’ютера недоступний — пишу тільки вас. Зупиніть і почніть запис знову, щоб записати співрозмовників.",
        ru: "Звук компьютера недоступен — пишу только вас. Остановите и начните запись заново, чтобы записать собеседников."
    }
    "call.noMic" {
        en: "Microphone unavailable: recording the others only",
        uk: "Мікрофон недоступний — пишу тільки співрозмовників",
        ru: "Микрофон недоступен — пишу только собеседников"
    }
    "call.noSources" {
        en: "Neither the microphone nor the computer’s sound is available",
        uk: "Недоступні ні мікрофон, ні звук комп’ютера",
        ru: "Недоступны ни микрофон, ни звук компьютера"
    }
    "call.needsNewer" {
        en: "The others are recorded only from macOS 14.6 on: recording only you",
        uk: "Співрозмовників можна записати лише з macOS 14.6 — пишу тільки вас",
        ru: "Собеседников можно записать только с macOS 14.6 — пишу только вас"
    }
    "call.silent" {
        en: "I don’t hear the others: check the sound source",
        uk: "Не чую співрозмовників: перевірте джерело звуку",
        ru: "Не слышу собеседников: проверьте источник звука"
    }
    "call.stillAsk" {
        en: "Quiet for {minutes} min. The recording stops in {time}",
        uk: "Тихо вже {minutes} хв. Запис зупиниться через {time}",
        ru: "Тихо уже {minutes} мин. Запись остановится через {time}"
    }
    "call.stillGoOn" { en: "Keep recording", uk: "Записувати далі", ru: "Записывать дальше" }
    "call.noSpace" {
        en: "Not enough space for a recording: {size} must be free",
        uk: "Замало місця для запису: має бути вільно {size}",
        ru: "Мало места для записи: должно быть свободно {size}"
    }
    "call.spaceOver" {
        en: "The disk is full. The recording is stopped and saved.",
        uk: "На диску скінчилося місце. Запис зупинено і збережено.",
        ru: "На диске кончилось место. Запись остановлена и сохранена."
    }
    "call.spaceWanted" { en: "500 MB", uk: "500 МБ", ru: "500 МБ" }
    "call.sourcesLost" {
        en: "The microphone and the computer’s sound are gone. The recording is stopped and saved.",
        uk: "Мікрофон і звук комп’ютера зникли. Запис зупинено і збережено.",
        ru: "Микрофон и звук компьютера пропали. Запись остановлена и сохранена."
    }
    "call.diskFailed" {
        en: "The recording could not be written to the disk. What is already written is kept.",
        uk: "Не вдалося записати на диск. Те, що вже записано, збережеться.",
        ru: "Не удалось записать на диск. То, что уже записано, сохранится."
    }
    "call.untold" {
        en: "Tyts could not show that a recording goes on, so it does not record. What was already recorded is saved.",
        uk: "Тиць не зміг показати, що йде запис, тому не записує. Те, що вже було записано, збережено.",
        ru: "Тиць не смог показать, что идёт запись, поэтому не записывает. То, что уже было записано, сохранено."
    }
    "call.consentAsk" {
        en: "Many countries require the other people’s consent to record a call",
        uk: "У багатьох країнах на запис потрібна згода співрозмовників",
        ru: "Во многих странах нужно согласие собеседников на запись"
    }
    "call.consentDetail" {
        en: "Tell them you are recording. Tyts says this once.",
        uk: "Скажіть їм, що записуєте. Тиць нагадує про це один раз.",
        ru: "Скажите им, что записываете. Тиць напоминает об этом один раз."
    }
    "call.consentRecord" { en: "Record", uk: "Записати", ru: "Записать" }
    "call.copyPhrase" { en: "Copy a phrase for the chat", uk: "Скопіювати фразу для чату", ru: "Скопировать фразу для чата" }
    "call.phrase" {
        en: "I’m recording this call to make notes afterwards. The recording stays on my computer. Tell me if you’d rather I didn’t.",
        uk: "Я записую цей дзвінок, щоб потім зробити нотатки. Запис лишається на моєму комп’ютері. Скажіть, якщо ви проти.",
        ru: "Я записываю этот звонок, чтобы потом сделать заметки. Запись остаётся на моём компьютере. Скажите, если вы против."
    }
    "call.quitAsk" {
        en: "A recording goes on. Stop and save it?",
        uk: "Іде запис. Зупинити і зберегти?",
        ru: "Идёт запись. Остановить и сохранить?"
    }
    "call.quitStop" { en: "Stop and save", uk: "Зупинити і зберегти", ru: "Остановить и сохранить" }
    "call.screenAsk" {
        en: "Tyts needs permission to record the computer’s sound",
        uk: "Потрібен дозвіл записувати звук комп’ютера",
        ru: "Нужно разрешение записывать звук компьютера"
    }
    "call.screenDetail" {
        en: "Open “Screen & System Audio Recording” in the settings and turn Tyts on under “System Audio Recording Only”. Tyts does not record the screen. Then start the recording again.",
        uk: "Відкрийте в параметрах «Записування системного звуку й екрана» й увімкніть Тиць у списку «Тільки записування системного звуку». Екран Тиць не записує. Потім почніть запис знову.",
        ru: "Откройте в настройках «Запись экрана и системного звука» и включите Тиць в списке «Только запись системного звука». Экран Тиць не записывает. Потом начните запись снова."
    }
    "call.auto" {
        en: "When a call takes the microphone",
        uk: "Коли дзвінок займає мікрофон",
        ru: "Когда созвон занимает микрофон"
    }
    "call.autoNote" {
        en: "Zoom, Teams, Slack, Telegram, Discord, FaceTime, Webex, or Google Meet in a browser, on the microphone for 10 s. The recording stops 20 s after the call; one shorter than a minute is deleted.",
        uk: "Zoom, Teams, Slack, Telegram, Discord, FaceTime, Webex або Google Meet у браузері тримає мікрофон 10 с. Запис зупиняється через 20 с після дзвінка; коротший за хвилину видаляється.",
        ru: "Zoom, Teams, Slack, Telegram, Discord, FaceTime, Webex или Google Meet в браузере держит микрофон 10 с. Запись останавливается через 20 с после созвона; короче минуты удаляется."
    }
    "call.browserNote" {
        en: "A call in a browser is noticed only when Tyts is allowed to record the screen: it is known by the window’s title.",
        uk: "Дзвінок у браузері Тиць помічає, лише коли має дозвіл на запис екрана: його видно за назвою вікна.",
        ru: "Созвон в браузере Тиць замечает, только когда ему разрешена запись экрана: он виден по названию окна."
    }
    "call.programs" { en: "In these programs", uk: "У цих програмах", ru: "В этих программах" }
    "call.autoOff" { en: "Do nothing", uk: "Нічого не робити", ru: "Ничего не делать" }
    "call.autoAsk" { en: "Ask", uk: "Питати", ru: "Спрашивать" }
    "call.autoRecord" { en: "Record", uk: "Записувати", ru: "Записывать" }
    "call.askTitle" { en: "Record the call?", uk: "Записати дзвінок?", ru: "Записать созвон?" }
    "call.askNote" { en: "{app} is using the microphone", uk: "{app} використовує мікрофон", ru: "{app} использует микрофон" }
    "call.askRecord" { en: "Record", uk: "Записати", ru: "Записать" }
    "call.askLater" { en: "Not now", uk: "Не зараз", ru: "Не сейчас" }
    "call.autoStarted" { en: "Started by itself", uk: "Запис почався сам", ru: "Запись началась сама" }
    "call.dontRecord" { en: "Don’t record", uk: "Не записувати", ru: "Не записывать" }
    "calls.title" { en: "Calls", uk: "Дзвінки", ru: "Созвоны" }
    "calls.search" { en: "Search the calls", uk: "Пошук у дзвінках", ru: "Поиск по созвонам" }
    "calls.nothing" { en: "Nothing found.", uk: "Нічого не знайдено.", ru: "Ничего не найдено." }
    "calls.empty" { en: "Your calls will be here", uk: "Тут будуть ваші дзвінки", ru: "Здесь будут ваши созвоны" }
    "calls.emptyNote" {
        en: "Record a call or a note, or drop a file here: its text comes after.",
        uk: "Запишіть дзвінок чи нотатку або перетягніть сюди файл: потім з’явиться текст.",
        ru: "Запишите созвон или заметку либо перетащите сюда файл: потом появится текст."
    }
    "calls.recording" { en: "Recording", uk: "Запис", ru: "Запись" }
    "calls.waiting" { en: "Waiting its turn", uk: "Чекає черги", ru: "Ждёт очереди" }
    "calls.transcribing" { en: "Transcribing: {percent}%", uk: "Розшифровую: {percent}%", ru: "Расшифровываю: {percent}%" }
    "calls.failed" { en: "Could not transcribe it", uk: "Не вдалося розшифрувати", ru: "Не удалось расшифровать" }
    "calls.noWords" { en: "No words heard in the recording", uk: "У записі не почуто слів", ru: "В записи не слышно слов" }
    "calls.skipped" {
        en: "Pieces that could not be transcribed: {count}",
        uk: "Не вдалося розшифрувати частин: {count}",
        ru: "Не удалось расшифровать частей: {count}"
    }
    "calls.newer" {
        en: "Made by a newer Tyts. Update Tyts to change or delete it.",
        uk: "Створено новішою версією Тиць. Щоб змінити чи видалити, оновіть Тиць.",
        ru: "Создано более новой версией Тиць. Чтобы изменить или удалить, обновите Тиць."
    }
    "calls.me" { en: "Me", uk: "Я", ru: "Я" }
    "calls.others" { en: "Others", uk: "Співрозмовники", ru: "Собеседники" }
    "calls.name" { en: "Name", uk: "Ім’я", ru: "Имя" }
    "calls.titlePlaceholder" { en: "Title", uk: "Назва", ru: "Название" }
    "calls.tabText" { en: "Transcript", uk: "Розшифровка", ru: "Расшифровка" }
    "calls.tabNotes" { en: "Notes", uk: "Нотатки", ru: "Заметки" }
    "calls.notesPlaceholder" {
        en: "Your notes on this recording: what matters, what to do next",
        uk: "Ваші нотатки до запису: що важливо, що робити далі",
        ru: "Ваши заметки к записи: что важно, что делать дальше"
    }
    "calls.notesSaved" { en: "Notes saved", uk: "Нотатки збережено", ru: "Заметки сохранены" }
    "calls.play" { en: "Play or pause", uk: "Відтворити або пауза", ru: "Воспроизвести или пауза" }
    "calls.listenFrom" { en: "Listen from here", uk: "Слухати звідси", ru: "Слушать отсюда" }
    "calls.noSound" { en: "The sound was deleted", uk: "Звук видалено", ru: "Звук удалён" }
    "calls.copied" { en: "The text is copied", uk: "Текст скопійовано", ru: "Текст скопирован" }
    "calls.export" { en: "Export", uk: "Експорт", ru: "Экспорт" }
    "calls.formatTxt" { en: "Text (TXT)", uk: "Текст (TXT)", ru: "Текст (TXT)" }
    "calls.formatMd" { en: "Markdown (MD)", uk: "Markdown (MD)", ru: "Markdown (MD)" }
    "calls.formatDocx" { en: "Word (DOCX)", uk: "Word (DOCX)", ru: "Word (DOCX)" }
    "calls.formatSrt" { en: "Subtitles (SRT)", uk: "Субтитри (SRT)", ru: "Субтитры (SRT)" }
    "calls.formatVtt" { en: "Subtitles (VTT)", uk: "Субтитри (VTT)", ru: "Субтитры (VTT)" }
    "calls.formatJson" { en: "Data (JSON)", uk: "Дані (JSON)", ru: "Данные (JSON)" }
    "calls.saved" { en: "Saved: {file}", uk: "Збережено: {file}", ru: "Сохранено: {file}" }
    "calls.notSaved" {
        en: "The changes could not be saved",
        uk: "Не вдалося зберегти зміни",
        ru: "Не удалось сохранить изменения"
    }
    "calls.notExported" { en: "The file could not be saved", uk: "Не вдалося зберегти файл", ru: "Не удалось сохранить файл" }
    "calls.notOpened" {
        en: "The recording could not be opened",
        uk: "Не вдалося відкрити запис",
        ru: "Не удалось открыть запись"
    }
    "calls.again" { en: "Transcribe again", uk: "Розшифрувати знову", ru: "Расшифровать заново" }
    "calls.againAsk" {
        en: "Edits to the text will be lost. Go on?",
        uk: "Правки в тексті буде втрачено. Продовжити?",
        ru: "Правки в тексте будут потеряны. Продолжить?"
    }
    "calls.showInFolder" { en: "Show in the folder", uk: "Показати в папці", ru: "Показать в папке" }
    "calls.delete" { en: "Delete", uk: "Видалити", ru: "Удалить" }
    "calls.deleteAsk" {
        en: "Delete the sound, the text and the notes for good?",
        uk: "Видалити звук, текст і нотатки назавжди?",
        ru: "Удалить звук, текст и заметки навсегда?"
    }
    "calls.deleteSound" { en: "Delete only the sound", uk: "Видалити лише звук", ru: "Удалить только звук" }
    "calls.deleteSoundAsk" {
        en: "Delete the sound for good? The text stays, but it cannot be transcribed again.",
        uk: "Видалити звук назавжди? Текст залишиться, але розшифрувати знову буде не можна.",
        ru: "Удалить звук навсегда? Текст останется, но расшифровать заново будет нельзя."
    }
    "calls.soundDeleted" {
        en: "The sound is deleted: {size} freed",
        uk: "Звук видалено, звільнено {size}",
        ru: "Звук удалён, освобождено {size}"
    }
    "calls.notDeleted" { en: "Could not delete it", uk: "Не вдалося видалити", ru: "Не удалось удалить" }
    "calls.keep" { en: "Keep", uk: "Залишити", ru: "Оставить" }
    "calls.back" { en: "All calls", uk: "Усі дзвінки", ru: "Все созвоны" }
    "calls.settings" { en: "Recording settings", uk: "Параметри запису", ru: "Настройки записи" }
    "calls.more" { en: "More", uk: "Ще", ru: "Ещё" }
    "calls.place" { en: "Place in the recording", uk: "Місце в записі", ru: "Место в записи" }
    "calls.playLater" {
        en: "You can listen when the recording ends",
        uk: "Послухати можна буде, коли закінчиться запис",
        ru: "Послушать можно будет, когда закончится запись"
    }
    "calls.notPlayed" { en: "The sound did not start", uk: "Звук не ввімкнувся", ru: "Звук не включился" }
    "calls.megabytes" { en: "{size} MB", uk: "{size} МБ", ru: "{size} МБ" }
    "calls.unsaved" { en: "Has unsaved edits", uk: "Є незбережені правки", ru: "Есть несохранённые правки" }
    "calls.deleting" {
        en: "The call is being deleted.",
        uk: "Дзвінок видаляється.",
        ru: "Созвон удаляется."
    }
    "calls.againLocked" {
        en: "The lines cannot be edited until the call is transcribed again.",
        uk: "Репліки не можна правити, доки дзвінок не розшифровано заново.",
        ru: "Реплики нельзя править, пока созвон не расшифрован заново."
    }
    "calls.notCopiedUnsaved" {
        en: "Your edits could not be saved, so nothing was copied.",
        uk: "Правки не вдалося зберегти, тому нічого не скопійовано.",
        ru: "Правки не удалось сохранить, поэтому ничего не скопировано."
    }
    "calls.notExportedUnsaved" {
        en: "Your edits could not be saved, so no file was made.",
        uk: "Правки не вдалося зберегти, тому файл не створено.",
        ru: "Правки не удалось сохранить, поэтому файл не создан."
    }

    "update.auto" {
        en: "Check for updates automatically",
        uk: "Перевіряти оновлення автоматично",
        ru: "Проверять обновления автоматически"
    }
    "update.about" {
        en: "Once a day on GitHub. You choose when to download.",
        uk: "Раз на добу на GitHub. Ви вирішуєте, коли завантажити.",
        ru: "Раз в сутки на GitHub. Вы выбираете, когда скачать."
    }
    "update.check" {
        en: "Check now",
        uk: "Перевірити",
        ru: "Проверить"
    }
    "update.checking" {
        en: "Checking GitHub…",
        uk: "Перевіряю на GitHub…",
        ru: "Проверяю на GitHub…"
    }
    "update.current" {
        en: "No new stable release.",
        uk: "Нової стабільної версії немає.",
        ru: "Новой стабильной версии нет."
    }
    "update.available" {
        en: "Version {version} is available ({size} MB).",
        uk: "Доступна версія {version} ({size} МБ).",
        ru: "Доступна версия {version} ({size} МБ)."
    }
    "update.install" {
        en: "Download and restart",
        uk: "Завантажити й перезапустити",
        ru: "Скачать и перезапустить"
    }
    "update.mac" {
        en: "Download and quit to update",
        uk: "Завантажити й вийти для оновлення",
        ru: "Скачать и выйти для обновления"
    }
    "update.later" {
        en: "Later",
        uk: "Пізніше",
        ru: "Позже"
    }
    "update.progress" {
        en: "Downloading… {percent}%",
        uk: "Завантажую… {percent}%",
        ru: "Загружаю… {percent}%"
    }
    "update.busy" {
        en: "Update downloaded. Finish recording and save your work before restarting.",
        uk: "Оновлення завантажено. Завершіть запис і збережіть роботу перед перезапуском.",
        ru: "Обновление загружено. Завершите запись и сохраните работу перед перезапуском."
    }
    "update.restart" {
        en: "Apply update",
        uk: "Встановити оновлення",
        ru: "Установить обновление"
    }
    "update.offline" {
        en: "Could not reach GitHub. Try again later.",
        uk: "Не вдалося з’єднатися з GitHub. Спробуйте пізніше.",
        ru: "Не удалось связаться с GitHub. Попробуйте позже."
    }
    "update.invalid" {
        en: "No verified package for this system.",
        uk: "Немає перевіреного пакета для цієї системи.",
        ru: "Нет проверенного пакета для этой системы."
    }
    "update.failed" {
        en: "Could not install the update. Try again later.",
        uk: "Не вдалося встановити оновлення. Спробуйте пізніше.",
        ru: "Не удалось установить обновление. Попробуйте позже."
    }
    "update.disk" {
        en: "Could not save the update. Check free disk space.",
        uk: "Не вдалося зберегти оновлення. Перевірте вільне місце на диску.",
        ru: "Не удалось сохранить обновление. Проверьте свободное место на диске."
    }
    "update.source" {
        en: "Use the installed app to update.",
        uk: "Для оновлення запустіть встановлену програму.",
        ru: "Для обновления запустите установленное приложение."
    }
    "about.version" { en: "Version {version}", uk: "Версія {version}", ru: "Версия {version}" }
    "about.local" {
        en: "Everything works on this computer: no cloud and no account.",
        uk: "Усе працює на цьому комп’ютері: без хмари й облікового запису.",
        ru: "Всё работает на этом компьютере: без облака и учётной записи."
    }
    "report.title" { en: "Report a problem", uk: "Повідомити про проблему", ru: "Сообщить о проблеме" }
    "report.what" { en: "What happened", uk: "Що сталося", ru: "Что произошло" }
    "report.placeholder" {
        en: "What did you do, what happened, and what did you expect? The steps that make it happen again help most.",
        uk: "Що ви робили, що сталося і чого ви очікували? Найбільше допомагають кроки, які відтворюють проблему.",
        ru: "Что вы делали, что произошло и чего вы ожидали? Больше всего помогают шаги, которые воспроизводят проблему."
    }
    "report.anyLanguage" {
        en: "In any language; it goes as you wrote it.",
        uk: "Будь-якою мовою; у звіт потрапить так, як ви написали.",
        ru: "На любом языке; в отчёт попадёт так, как вы написали."
    }
    "report.save" { en: "Save the report", uk: "Зберегти звіт", ru: "Сохранить отчёт" }
    "report.saveNote" {
        en: "One file for you to send yourself: Tyts sends nothing.",
        uk: "Один файл, який ви надішлете самі: Тиць нічого не надсилає.",
        ru: "Один файл, который вы отправите сами: Тиць ничего не отправляет."
    }
    "report.saved" { en: "Saved: {file}", uk: "Збережено: {file}", ru: "Сохранено: {file}" }
    "report.failed" { en: "The report could not be saved", uk: "Не вдалося зберегти звіт", ru: "Не удалось сохранить отчёт" }
    "report.showInFolder" { en: "Show in the folder", uk: "Показати в папці", ru: "Показать в папке" }
    "report.holds" { en: "What the report holds", uk: "Що містить звіт", ru: "Что содержит отчёт" }
    "report.log" { en: "Tyts’s log", uk: "Журнал Тиць", ru: "Журнал Тиць" }
    "report.logNote" {
        en: "What went wrong lately and when",
        uk: "Що останнім часом пішло не так і коли",
        ru: "Что в последнее время пошло не так и когда"
    }
    "report.computer" { en: "This computer and Tyts", uk: "Цей комп’ютер і Тиць", ru: "Этот компьютер и Тиць" }
    "report.computerNote" {
        en: "The versions of the system and of Tyts, the models, what the system allows",
        uk: "Версії системи й Тиць, моделі, надані дозволи",
        ru: "Версии системы и Тиць, модели, выданные разрешения"
    }
    "report.settings" { en: "Your settings", uk: "Ваші налаштування", ru: "Ваши настройки" }
    "report.settingsNote" {
        en: "Your own lists are only counted: words, names and terms, programs",
        uk: "Ваші списки лише пораховано: слова, імена й терміни, програми",
        ru: "Ваши списки только посчитаны: слова, имена и термины, программы"
    }
    "report.never" {
        en: "Never in it: what you typed or said, translations and calls. The names of your account and computer are taken out, except in what you write here yourself.",
        uk: "Ніколи не потрапляють: те, що ви друкували чи говорили, переклади й дзвінки. Імена вашого облікового запису й комп’ютера вилучено, крім тексту, який ви самі напишете тут.",
        ru: "Никогда не попадают: то, что вы печатали или говорили, переводы и созвоны. Имена вашей учётной записи и компьютера убраны, кроме текста, который вы сами напишете здесь."
    }
    "report.folder" { en: "Tyts’s folder", uk: "Папка Тиць", ru: "Папка Тиць" }
    "report.folderNote" {
        en: "The log is there, to look at yourself",
        uk: "Там лежить журнал, його можна переглянути самостійно",
        ru: "Там лежит журнал, его можно посмотреть самостоятельно"
    }

    "backup.title" { en: "Backup", uk: "Резервна копія", ru: "Резервная копия" }
    "backup.note" {
        en: "The settings, your words, what Tyts learned from your typing, and the phrases and translations of the last 30 days, in one file. Calls and models are not in it.",
        uk: "Налаштування, ваші слова, вивчене з вашого набору, а також фрази й переклади за останні 30 днів — в одному файлі. Дзвінків і моделей у ньому немає.",
        ru: "Настройки, ваши слова, выученное по вашему набору, а также фразы и переводы за последние 30 дней — в одном файле. Созвонов и моделей в нём нет."
    }
    "backup.private" {
        en: "Your texts are in the file as they are, so keep it where only you can open it.",
        uk: "Ваші тексти лежать у файлі як є, тож зберігайте його там, де його відкриєте лише ви.",
        ru: "Ваши тексты лежат в файле как есть, поэтому храните его там, где его откроете только вы."
    }
    "backup.save" { en: "Save a backup…", uk: "Зберегти копію…", ru: "Сохранить копию…" }
    "backup.saved" { en: "Saved: {file}", uk: "Збережено: {file}", ru: "Сохранено: {file}" }
    "backup.saveFailed" {
        en: "The backup could not be saved. Try another folder.",
        uk: "Не вдалося зберегти копію. Спробуйте іншу папку.",
        ru: "Не удалось сохранить копию. Попробуйте другую папку."
    }
    "backup.tooLarge" {
        en: "There is too much for one backup, so it was not saved. Clear the phrases or the translations and try again.",
        uk: "Для однієї копії забагато даних, тому її не збережено. Очистьте фрази або переклади та спробуйте ще раз.",
        ru: "Для одной копии слишком много данных, поэтому она не сохранена. Очистите фразы или переводы и попробуйте ещё раз."
    }
    "backup.open" { en: "Restore from a backup…", uk: "Відновити з копії…", ru: "Восстановить из копии…" }
    "backup.file" { en: "Tyts backup", uk: "Резервна копія Тиць", ru: "Резервная копия Тиць" }
    "backup.ask" { en: "Restore from this backup?", uk: "Відновити з цієї копії?", ru: "Восстановить из этой копии?" }
    "backup.holds" {
        en: "In it besides the settings: learned words {learned}, phrases {phrases}, translations {translations}",
        uk: "У ній, крім налаштувань: вивчених слів {learned}, фраз {phrases}, перекладів {translations}",
        ru: "В ней, кроме настроек: выученных слов {learned}, фраз {phrases}, переводов {translations}"
    }
    "backup.askNote" {
        en: "The settings become those of the backup; the ones you have now stay in a file beside them. Words, phrases and translations are added to yours.",
        uk: "Налаштування стануть такими, як у копії; нинішні залишаться у файлі поруч. Слова, фрази й переклади буде додано до ваших.",
        ru: "Настройки станут такими, как в копии; нынешние останутся в файле рядом. Слова, фразы и переводы добавятся к вашим."
    }
    "backup.restore" { en: "Restore", uk: "Відновити", ru: "Восстановить" }
    "backup.restored" {
        en: "Restored. Added: learned words {learned}, phrases {phrases}, translations {translations}",
        uk: "Відновлено. Додано: вивчених слів {learned}, фраз {phrases}, перекладів {translations}",
        ru: "Восстановлено. Добавлено: выученных слов {learned}, фраз {phrases}, переводов {translations}"
    }
    "backup.unreadable" {
        en: "The file could not be read. Nothing was changed.",
        uk: "Не вдалося прочитати файл. Нічого не змінено.",
        ru: "Не удалось прочитать файл. Ничего не изменено."
    }
    "backup.broken" {
        en: "The file is damaged. Nothing was changed.",
        uk: "Файл пошкоджено. Нічого не змінено.",
        ru: "Файл повреждён. Ничего не изменено."
    }
    "backup.notBackup" {
        en: "This is not a backup of this Tyts. Nothing was changed.",
        uk: "Це не резервна копія цього Тиць. Нічого не змінено.",
        ru: "Это не резервная копия этого Тиць. Ничего не изменено."
    }
    "backup.newer" {
        en: "A newer Tyts made this backup. Update Tyts and try again; nothing was changed.",
        uk: "Цю копію зробив новіший Тиць. Оновіть Тиць і спробуйте ще раз; нічого не змінено.",
        ru: "Эту копию сделал более новый Тиць. Обновите Тиць и попробуйте ещё раз; ничего не изменено."
    }
    "settings.notKept" {
        en: "The settings you have now could not be put aside, so nothing was changed.",
        uk: "Не вдалося зберегти поруч нинішні налаштування, тому нічого не змінено.",
        ru: "Не удалось сохранить рядом нынешние настройки, поэтому ничего не изменено."
    }
    "settings.notReplaced" {
        en: "The files could not be written, so everything stays as it was.",
        uk: "Не вдалося записати файли, тому все лишилося, як було.",
        ru: "Не удалось записать файлы, поэтому всё осталось как было."
    }
    "settings.partly" {
        en: "Not everything was replaced, and it could not all be put back. The settings you had are here: {file}",
        uk: "Замінено не все, і повернути все назад не вдалося. Попередні налаштування тут: {file}",
        ru: "Заменилось не всё, и вернуть всё назад не удалось. Прежние настройки здесь: {file}"
    }
    "reset.title" { en: "Reset the settings", uk: "Скинути налаштування", ru: "Сбросить настройки" }
    "reset.note" {
        en: "Keys, switches and the lists of programs go back to how they came. Your languages, words, phrases, translations and calls stay.",
        uk: "Клавіші, перемикачі та списки програм повернуться до початкових. Ваші мови, слова, фрази, переклади й дзвінки залишаться.",
        ru: "Клавиши, переключатели и списки программ вернутся к исходным. Ваши языки, слова, фразы, переводы и созвоны останутся."
    }
    "reset.ask" { en: "Reset all settings?", uk: "Скинути всі налаштування?", ru: "Сбросить все настройки?" }
    "reset.askNote" {
        en: "The settings you have now stay in a file beside the new ones.",
        uk: "Нинішні налаштування залишаться у файлі поруч із новими.",
        ru: "Нынешние настройки останутся в файле рядом с новыми."
    }
    "reset.do" { en: "Reset", uk: "Скинути", ru: "Сбросить" }
    "reset.done" {
        en: "Done: the settings are as they came.",
        uk: "Готово: налаштування знову початкові.",
        ru: "Готово: настройки снова исходные."
    }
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
            "access.askMicrophone",
            "access.allow",
            "dictate.notCopied",
            "field.tooLate",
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
        assert!(slots(phrase("dictate.rememberPair", Lang::En).unwrap()).contains(&"right"));
    }

    #[test]
    fn the_layouts_have_their_words() {
        for key in [
            "nav.layout",
            "keys.useSwitch",
            "keys.useFix",
            "keys.useLayout",
            "layout.autoFix",
            "layout.autoFixNote",
            "layout.switchKey",
            "layout.switchKeyNote",
            "layout.fixKey",
            "layout.fixKeyNote",
            "layout.ownKey",
            "layout.ownKeyNote",
            "layout.order",
            "layout.orderNote",
            "layout.orderOwn",
            "layout.orderLanguages",
            "layout.earlier",
            "layout.later",
            "layout.leaveOut",
            "layout.add",
            "layout.capitals",
            "layout.twoCaps",
            "layout.twoCapsNote",
            "layout.capsLock",
            "layout.capsLockNote",
            "layout.keepCaps",
            "layout.keepCapsNote",
            "layout.onPause",
            "layout.onPauseNote",
            "layout.fullScreen",
            "layout.fullScreenNote",
            "layout.shortWords",
            "layout.programs",
            "layout.programsNote",
            "layout.programsEmpty",
            "layout.addProgram",
            "layout.addProgramNote",
            "layout.pickProgram",
            "layout.remove",
            "layout.kept",
            "layout.keptPlaceholder",
            "layout.keptNote",
            "layout.keptEmpty",
            "layout.keptThere",
            "layout.learn",
            "layout.learnNote",
            "layout.fixedAlways",
            "layout.fixedInto",
            "layout.fixedAlwaysEmpty",
            "layout.myWords",
            "layout.myWordNote",
            "layout.myWordsEmpty",
            "layout.forgetAll",
            "layout.forgetAllNote",
            "layout.forget",
            "layout.privacy",
            "layout.learningBroken",
            "layout.learningUnreadable",
            "layout.learningNotSaved",
            "layout.fixingStopped",
            "layout.keysLost",
            "layout.fixingPaused",
        ] {
            assert!(phrase(key, Lang::En).is_some(), "{key}");
        }
        for (key, filled) in [
            ("layout.autoFixNote", vec!["fixed", "typed"]),
            ("layout.fixedInto", vec!["lang"]),
            ("layout.myWordNote", vec!["lang"]),
            ("keys.useLayout", vec!["layout"]),
            ("layout.learningBroken", vec!["file"]),
        ] {
            assert_eq!(slots(phrase(key, Lang::En).unwrap()), filled, "{key}");
        }
    }

    #[test]
    fn the_translation_has_its_words() {
        for key in [
            "common.close",
            "common.copy",
            "common.copied",
            "common.paste",
            "common.tryAgain",
            "download.offline",
            "download.notWhole",
            "download.disk",
            "card.text",
            "card.from",
            "card.fromTitle",
            "card.into",
            "card.intoTitle",
            "card.yours",
            "card.allLanguages",
            "card.swap",
            "card.swapTitle",
            "card.pin",
            "card.unpin",
            "card.expand",
            "card.restore",
            "card.pasteOver",
            "card.pasteHere",
            "card.pasteLater",
            "card.translating",
            "card.translatedBy",
            "card.longText",
            "card.notTranslated",
            "card.engineFailed",
            "card.fromMozilla",
            "card.nothingSelected",
            "card.notReplaced",
            "card.notTaken",
            "card.readingScreen",
            "card.readingFirst",
            "card.noText",
            "card.noTextNote",
            "card.screenDenied",
            "card.noOcr",
            "card.openLanguageSettings",
            "card.ocrFailed",
            "nav.translate",
            "keys.useTranslate",
            "keys.useText",
            "keys.useInPlace",
            "keys.useType",
            "translate.selected",
            "translate.key",
            "translate.keyNote",
            "translate.inPlace",
            "translate.inPlaceNote",
            "translate.screen",
            "translate.screenKey",
            "translate.screenKeyNote",
            "translate.piecesKept",
            "translate.own",
            "translate.typeKey",
            "translate.typeKeyNote",
            "translate.translator",
            "translate.chipReady",
            "translate.chipAbsent",
            "translate.chipDownloading",
            "translate.chipFailed",
            "translate.chipUnsupported",
            "translate.readyNote",
            "translate.absentNote",
            "translate.downloadingNote",
            "translate.unsupportedNote",
            "translate.removeFailed",
            "translate.try",
            "translate.tryNone",
            "translate.recent",
            "translate.empty",
            "translate.forget",
            "translate.forgetAll",
        ] {
            assert!(phrase(key, Lang::En).is_some(), "{key}");
        }
        for (key, filled) in [
            ("download.start", "size"),
            ("download.refused", "status"),
            ("download.noSpace", "size"),
            ("card.newLine", "by"),
            ("card.translatorPair", "pair"),
            ("card.noOcrNote", "lang"),
            ("keys.copyTwice", "key"),
            ("keys.copyTwiceOnly", "key"),
            ("translate.remove", "size"),
            ("translate.tryKey", "key"),
        ] {
            assert_eq!(slots(phrase(key, Lang::En).unwrap()), [filled], "{key}");
        }
        assert_eq!(
            slots(phrase("download.progress", Lang::En).unwrap()),
            ["got", "size"]
        );
    }

    #[test]
    fn calls_have_their_words() {
        for key in [
            "nav.calls",
            "keys.useCall",
            "note.record",
            "note.panel",
            "note.stop",
            "note.finish",
            "note.level",
            "note.dropAsk",
            "note.noMic",
            "note.micLost",
            "files.pick",
            "files.drop",
            "files.noSound",
            "files.unknown",
            "files.noDecoder",
            "files.notRead",
            "call.record",
            "call.stop",
            "call.recordNote",
            "call.keyNote",
            "call.panel",
            "call.pause",
            "call.resume",
            "call.stopShort",
            "call.paused",
            "call.hide",
            "call.starting",
            "call.saving",
            "call.noSystem",
            "call.noMic",
            "call.noSources",
            "call.needsNewer",
            "call.silent",
            "call.stillGoOn",
            "call.spaceOver",
            "call.spaceWanted",
            "call.sourcesLost",
            "call.diskFailed",
            "call.untold",
            "call.consentAsk",
            "call.consentDetail",
            "call.consentRecord",
            "call.copyPhrase",
            "call.phrase",
            "call.quitAsk",
            "call.quitStop",
            "call.screenAsk",
            "call.screenDetail",
            "call.auto",
            "call.autoNote",
            "call.browserNote",
            "call.programs",
            "call.autoOff",
            "call.autoAsk",
            "call.autoRecord",
            "call.askTitle",
            "call.askRecord",
            "call.askLater",
            "call.autoStarted",
            "call.dontRecord",
            "calls.title",
            "calls.search",
            "calls.nothing",
            "calls.empty",
            "calls.emptyNote",
            "calls.recording",
            "calls.waiting",
            "calls.failed",
            "calls.noWords",
            "calls.newer",
            "calls.me",
            "calls.others",
            "calls.name",
            "calls.titlePlaceholder",
            "calls.tabText",
            "calls.tabNotes",
            "calls.notesPlaceholder",
            "calls.notesSaved",
            "calls.play",
            "calls.listenFrom",
            "calls.noSound",
            "calls.copied",
            "calls.export",
            "calls.formatTxt",
            "calls.formatMd",
            "calls.formatDocx",
            "calls.formatSrt",
            "calls.formatVtt",
            "calls.formatJson",
            "calls.notSaved",
            "calls.notExported",
            "calls.notOpened",
            "calls.again",
            "calls.againAsk",
            "calls.showInFolder",
            "calls.delete",
            "calls.deleteAsk",
            "calls.deleteSound",
            "calls.deleteSoundAsk",
            "calls.notDeleted",
            "calls.keep",
            "calls.back",
            "calls.settings",
            "calls.more",
            "calls.place",
            "calls.playLater",
            "calls.notPlayed",
            "calls.unsaved",
            "app.quitLoses",
            "calls.deleting",
            "calls.againLocked",
            "calls.notCopiedUnsaved",
            "calls.notExportedUnsaved",
        ] {
            assert_eq!(slots(phrase(key, Lang::En).expect(key)), [""; 0], "{key}");
        }
        for (key, filled) in [
            ("call.title", &["when"][..]),
            ("note.title", &["when"][..]),
            ("files.reading", &["percent"][..]),
            ("files.noSpace", &["size"][..]),
            ("calls.breaksOff", &["time"][..]),
            ("call.stillAsk", &["minutes", "time"][..]),
            ("call.noSpace", &["size"][..]),
            ("call.askNote", &["app"][..]),
            ("calls.transcribing", &["percent"][..]),
            ("calls.skipped", &["count"][..]),
            ("calls.saved", &["file"][..]),
            ("calls.soundDeleted", &["size"][..]),
            ("calls.megabytes", &["size"][..]),
        ] {
            assert_eq!(slots(phrase(key, Lang::En).expect(key)), filled, "{key}");
        }
    }

    #[test]
    fn a_report_has_its_words() {
        for key in [
            "about.local",
            "report.title",
            "report.what",
            "report.placeholder",
            "report.anyLanguage",
            "report.save",
            "report.saveNote",
            "report.failed",
            "report.showInFolder",
            "report.holds",
            "report.log",
            "report.logNote",
            "report.computer",
            "report.computerNote",
            "report.settings",
            "report.settingsNote",
            "report.never",
            "report.folder",
            "report.folderNote",
        ] {
            assert!(slots(phrase(key, Lang::En).expect(key)).is_empty(), "{key}");
        }
        for (key, slot) in [("about.version", "version"), ("report.saved", "file")] {
            assert_eq!(slots(phrase(key, Lang::En).expect(key)), [slot], "{key}");
        }
    }

    #[test]
    fn opening_at_login_has_its_words() {
        for key in [
            "settings.atLogin",
            "settings.atLoginOff",
            "settings.atLoginOffMac",
            "settings.atLoginUnknown",
            "settings.atLoginFailed",
        ] {
            assert!(slots(phrase(key, Lang::En).expect(key)).is_empty(), "{key}");
        }
    }

    #[test]
    fn a_backup_and_a_reset_have_their_words() {
        for key in [
            "backup.title",
            "backup.note",
            "backup.private",
            "backup.save",
            "backup.saveFailed",
            "backup.tooLarge",
            "backup.open",
            "backup.file",
            "backup.ask",
            "backup.askNote",
            "backup.restore",
            "backup.unreadable",
            "backup.broken",
            "backup.notBackup",
            "backup.newer",
            "settings.notKept",
            "settings.notReplaced",
            "reset.title",
            "reset.note",
            "reset.ask",
            "reset.askNote",
            "reset.do",
            "reset.done",
        ] {
            assert!(slots(phrase(key, Lang::En).expect(key)).is_empty(), "{key}");
        }
        for (key, filled) in [
            ("backup.saved", &["file"][..]),
            ("backup.holds", &["learned", "phrases", "translations"][..]),
            (
                "backup.restored",
                &["learned", "phrases", "translations"][..],
            ),
            ("settings.partly", &["file"][..]),
        ] {
            assert_eq!(slots(phrase(key, Lang::En).expect(key)), filled, "{key}");
        }
    }
}
