# Этап 2. Диктовка: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

Статус: **владелец утвердил 2026-12-30**, вместе с отличиями от старого Tyts.

**Цель:** нажал клавишу, сказал, и текст появился там, где курсор: на Mac и Windows, без облака.

**Устройство:** решения (слова, исправления, журнал, ход диктовки) — чистый код с тестами. Микрофон и вставка через буфер — в `tyts-platform` за одним договором. Один рабочий поток в `tyts-app` держит микрофон и модель; главный поток рисует, поток перехвата только сообщает о клавишах.

**Технологии:** как в этапе 1, плюс cpal 0.18 и rubato 5.2 (уже есть в `asr-bench`), jiff (даты журнала).

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`, разделы «Речь», «Данные», «Правила». **Решение о модели:** `docs/speech-check/report.md`.

## Общие условия

- Память при диктовке, вся программа, — до 250 МБ. Фраза 7 с на M1 от конца речи до текста — до 0,5 с. Установщик — до 80 МБ.
- Модель выгружается через 10 минут без фраз.
- Диктовка — на en, ru, uk. Языки фразы — языки человека из этих трёх, родной первым.
- Своей клавиши по умолчанию нет: диктовка включается, когда человек её назначил. Так она не спорит со старым Tyts.
- Текст фраз есть только в `dictation.json`, в поле ввода и в окне Tyts. В журналах ошибок — количества.
- Сначала запись в `dictation.json`, потом печать.

## Что отличается от старого Tyts

Решено здесь, владелец может поменять:

- **Слов во время речи нет**, фраза распознаётся целиком (так в проекте).
- **Значок записи стоит на месте**: внизу по центру экрана, где печатают. Его нельзя перетащить или свернуть, щелчки проходят сквозь него. Скрыть можно в настройках.
- **Удержание и нажатие работают всегда оба**, настройки нет: держал 300 мс и дольше — фраза кончается на отпускании, короче — следующим нажатием.
- **Похожие по буквам слова не угадываются** (`Matcher.guess` из `engine/vocab.py`): модель получает слова как подсказки. Понадобится — добавим.
- **Предел фразы — 5 минут.** Сказанное до предела распознаётся и печатается.

## На что смотреть

- Отпускание клавиши потерялось (окно администратора, экран блокировки): запись не идёт вечно, сказанное не пропадает (2.5).
- Человек скопировал что-то, пока шла вставка: остаётся его копия (2.3, 2.4).
- Микрофон отключили посреди фразы: распознаётся то, что успели сказать (2.2, 2.5).
- Одиночный правый Alt оказался частью сочетания: запись отменяется молча, ничего не печатается (2.5).
- Вставлять некуда (например, окно администратора): Tyts говорит об этом, фраза лежит в списке (2.3, 2.4, 2.5). Исключение — рабочий стол Mac: там текст кто-то забирает, видимо сам Finder, ответ `Read`, и сообщения нет. Владелец согласился с этим 2026-12-30; фраза всё равно в списке.

---

### До этапа: задача 0.7

Даёт `Speech::load` и `Speech::phrase(&self, sound, among, words) -> Result<Vec<Piece>, SpeechError>` — на них опирается 2.5. Договор — в плане этапа 0.

### Задача 2.1. Слова, исправления, журнал фраз (logic)

**Файлы:** создать `crates/tyts-core/src/{words,corrections,worddiff,phraselog,oldtyts,files}.rs`; изменить `settings.rs`, `lib.rs`, `phrases.rs`, `Cargo.toml` (jiff, regex).

**Interfaces — даёт:**

```rust
// settings.rs, новые поля
pub dictate_key: String,                 // ""
pub again_key: String,                   // ""
pub dictation_badge: bool,               // true
pub vocabulary: Vec<String>,             // строка как в старом Tyts: "Tyts (тиц, тыц)"
pub corrections: Vec<Correction>,

pub struct WordEntry { pub word: String, pub heard: Vec<String> }
pub fn word_entries(s: &Settings) -> Vec<WordEntry>;           // свои, затем имена из исправлений
pub fn add_word(list: &mut Vec<String>, word: &str, heard: &str) -> bool; // прежняя строка с этим словом заменяется; false: слова нет или список полон
pub fn hints(entries: &[WordEntry]) -> Vec<&str>;              // не больше 64, свои первыми
pub fn spell(text: &str, entries: &[WordEntry]) -> String;     // «тиц» → «Tyts», «TYTS» → «Tyts»

pub struct Correction { pub heard: String, pub right: String }
pub enum Found { Pair(Correction), Nothing, TooBig, TooShort }
pub fn find_correction(was: &str, now: &str) -> Found;
pub fn add_correction(list: &mut Vec<Correction>, c: Correction);
pub fn apply_corrections(text: &str, list: &[Correction]) -> String;

pub struct Phrase { pub at: jiff::Timestamp, pub text: String, pub heard: Option<String> }
pub struct PhraseLog { /* */ }
impl PhraseLog {
    pub fn load(file: &Path) -> PhraseLog;
    pub fn list(&self) -> &[Phrase];                           // новые первыми
    pub fn add(&mut self, text: String, heard: Option<String>) -> io::Result<()>;
    pub fn fix(&mut self, at: Timestamp, text: &str) -> io::Result<()>;
    pub fn remove(&mut self, at: Timestamp) -> io::Result<()>;
    pub fn clear(&mut self) -> io::Result<()>;
}

pub struct OldWords { pub vocabulary: Vec<String>, pub corrections: Vec<Correction> }
pub fn old_words() -> Option<OldWords>;                        // папка старого Tyts, только чтение; None: нет папки или обоих списков
pub fn take_over(s: &mut Settings, old: OldWords) -> usize;    // сколько добавлено; свои записи важнее
```

- [ ] **Шаг 1.** Перенести все случаи `vocabulary.test.ts`, `corrections.test.ts`, `worddiff.test.ts`, `dictationlog.test.ts`, из `engine/tests/test_vocab.py` — случаи `correct` с написанием и услышанным, без похожих по буквам.
- [ ] **Шаг 2.** Свои тесты: `add` при ошибке записи возвращает ошибку, а фраза остаётся в `list`; испорченный `dictation.json` сохраняется рядом как `.broken`; «Очистить» удаляет и `.broken`, сам он живёт не дольше 30 дней; журнал, который не прочитался, но цел, не затирается; запись через `.new` и переименование; 201-я фраза и фраза старше 30 дней уходят; `take_over` дважды добавляет один раз; `old_words` не меняет ни одного байта и времени в папке старого Tyts; `{"vocabulary": 5}` портит только это поле.
- [ ] **Шаг 3.** Фразы страницы «Диктовка», значка и ошибок на трёх языках — из `dict.*` и `dictate.*` старого Tyts, без движка и загрузки модели.
- [ ] **Шаг 4.** Падают → написать → `cargo test -p tyts-core` проходит. Коммит `core: words, corrections and the phrase log`.

### Задача 2.2. Микрофон (platform)

**Файлы:** создать `crates/tyts-platform/src/microphone.rs`; изменить `lib.rs`, `mac/access.rs`, `Cargo.toml`.

**Interfaces — даёт:**

```rust
/// Звук копится уже в 16 кГц моно: 5 минут — 19 МБ. Открывать не в главном потоке: Bluetooth отвечает до секунды.
pub struct Microphone { /* Drop останавливает запись */ }
impl Microphone {
    pub fn start(limit: Duration) -> Result<Microphone, MicError>;   // возвращается, когда пришёл первый звук; ждёт до 5 с
    pub fn level(&self) -> f32;                                      // 0..1 за последние 50 мс
    pub fn ended(&self) -> Option<MicEnd>;
    pub fn finish(self) -> Vec<f32>;                                 // всё, что услышано, и после обрыва тоже
}
pub enum MicEnd { Limit, Lost }
pub enum MicError { NotAllowed, NoDevice, Silent, System(String) }   // Silent: устройство открыто, звук не пришёл или одни нули
pub fn ask_for_microphone(answered: impl FnOnce(bool) + Send + 'static); // Mac: вопрос системы; Windows: сразу ответ access()
```

- [ ] **Шаг 1.** Тесты без устройства, на вложенном приёмнике звука: 48 кГц стерео → 16 кГц моно той же длины (± 1 %); синус 440 Гц остаётся 440 Гц; порции по 1, 441 и 4800 отсчётов дают одно и то же; предел обрезает ровно на нём и даёт `Limit`; ошибка потока даёт `Lost`, а услышанное возвращается.
- [ ] **Шаг 2.** Написать на cpal: форматы f32, i16, i32; пересчёт rubato порциями по мере записи. `from_microphone` в `asr-bench/src/record.rs` — образец, его не менять.
- [ ] **Шаг 3.** `examples/microphone.rs`: пишет 5 с, печатает длину, уровень и причину конца, звук никуда не сохраняет. Вживую на Mac: запись; отказ в разрешении; отключение внешнего микрофона посреди записи. Windows — в список владельца. Коммит `platform: the microphone`.

### Задача 2.3. Буфер и вставка на Mac (platform)

**Файлы:** создать `crates/tyts-platform/src/{clipguard,paste}.rs`, `src/mac/paste.rs`; изменить `lib.rs`, `Cargo.toml`.

**Interfaces — даёт:**

```rust
/// Свой поток: владеет буфером, пока тот занят. Drop возвращает занятое сразу.
pub struct Paster { /* */ }
impl Paster {
    pub fn start() -> Result<Paster, PasteError>;
    /// Ждёт отпускания модификаторов (до 1,5 с), нажимает Ctrl+V или ⌘V, ждёт чтения. Не звать из главного потока и из перехвата.
    pub fn paste(&self, text: &str) -> Result<Landed, PasteError>;
    /// Обычная копия, как у человека: без меток Tyts, прежнее не возвращается. Добавляет 2.4 для обеих систем, берёт 2.7.
    /// Пока идёт вставка и 150 мс после, другие потоки Tyts буфер на Mac не трогают: AppKit роняет программу.
    pub fn copy(&self, text: &str) -> Result<(), PasteError>;
}
pub enum Landed { Read, NotRead }        // NotRead: за 2,5 с текст никто не забрал
pub enum PasteError { Busy, NotAllowed, System(i32) } // Busy: буфер держит другая программа дольше 930 мс
pub fn front_window() -> Option<Rect>;   // окно, куда печатают, в координатах winit; нужно 2.6
pub struct Rect { pub x: i32, pub y: i32, pub width: i32, pub height: i32 }
```

- [ ] **Шаг 1.** `clipguard.rs`: правила `clipguard.ts` без системы, время снаружи. Перенести все 13 случаев `clipguard.test.ts`.
- [ ] **Шаг 2.** Mac: снимок — все предметы `NSPasteboard` со всеми типами, до 128 МБ; больше — такой тип не хранится. Свой текст помечен `org.nspasteboard.TransientType` и `ConcealedType`. ⌘V — `CGEventPost` кодом клавиши 9 с меткой Tyts: так вставка работает и в русской раскладке.
- [ ] **Шаг 3.** Чтение узнаётся через обещанный текст (`NSPasteboardItemDataProvider`): прежнее возвращается через 150 мс после чтения. Проба в `examples/paste.rs`: TextEdit, Chrome, Telegram, Terminal. Если обещание не срабатывает хоть в одной, вместо него — 500 мс ожидания и всегда `Read`; что выбрано и почему — в отчёт.
- [ ] **Шаг 4.** Вживую: скопированы картинка, файл из Finder и текст с оформлением — после вставки каждое вставляется как раньше; копия, сделанная во время вставки, остаётся. Коммит `platform: pasting on a Mac`.

### Задача 2.4. Вставка на Windows (platform)

**Файлы:** создать `crates/tyts-platform/src/win/paste.rs`; изменить `win/mod.rs`, `Cargo.toml`.

**Interfaces:** те же, что в 2.3; `lib.rs` не меняется.

- [ ] **Шаг 1.** Прочитать `winclipboard.ts` и `winclip.ts`. Скрытое окно в потоке `Paster` владеет обещанным текстом (`WM_RENDERFORMAT`, `WM_RENDERALLFORMATS`); три метки скрывают его от Win+V и облачного буфера. Форматы с описателями GDI и личные не копируются. Кто читает до Ctrl+V, тот не получает ничего.
- [ ] **Шаг 2.** Тесты в CI: своё окно с полем `EDIT` впереди, `paste` печатает в него и даёт `Read`; прежние текст и `CF_HDROP` вернулись; копия, сделанная посреди вставки, осталась; впереди окно без поля → `NotRead` и буфер прежний; буфер занят другим потоком 200 мс → вставка прошла.
- [ ] **Шаг 3.** Окно администратора впереди: ввод туда Windows не пускает, ответ `NotRead`. Это в список владельца вместе с Word, Chrome, Telegram, VS Code и терминалом. Коммит `platform: pasting on Windows`.

### Задача 2.5. Ход диктовки (ui)

**Файлы:** создать `crates/tyts-app/src/{dictation,worker,models}.rs`; изменить `keys.rs`, `state.rs`, `main.rs`, `Cargo.toml`.

**Interfaces — берёт:** `Speech`, `Microphone`, `ask_for_microphone`, `Paster`, `PhraseLog`, `hints`, `spell`, `apply_corrections`. **Даёт:**

```rust
pub enum Action { OpenWindow, Pause, Dictate, Again }          // Dictate: hold = true
// keys.rs: Heard получает Released(Action), Cancelled(Action), Escape, Missed (перехват начат заново)

pub enum Phase { Idle, Opening, Recording { since: Instant }, Working }
pub enum Trouble { NoMicrophone, MicrophoneDenied, MicrophoneSilent, NothingHeard, NotTyped, NotKept, NoModel }
pub struct Dictation { /* без системы и времени: события → Vec<Do> */ }
pub enum Do { Open, Finish, Drop, Type { text: String, heard: String }, Say(Trouble) }

pub struct Worker { /* поток: микрофон, Speech, Paster */ }    // события назад идут через later()
pub fn models_dir() -> Option<PathBuf>;                        // Contents/Resources/models; рядом с tyts.exe; models/ репозитория в сборке для разработки
```

- [ ] **Шаг 1.** Тесты `Dictation`:
  - Нажал и отпустил через 100 мс → запись идёт; второе нажатие → `Finish`. Держал 300 мс → `Finish` на отпускании.
  - Отпустил, пока микрофон открывается, → фраза кончится сразу после открытия, а не потеряется.
  - `Cancelled`, `Escape`, пауза → `Drop`, без `Say`. `Escape` во время распознавания → ответ не печатается.
  - `Missed` во время удержания → `Finish`. Отпускание не пришло совсем → следующее нажатие или предел в 5 минут дают `Finish`.
  - `Lost` и `Limit` → `Finish`, а не ошибка. Нет слов → `Say(NothingHeard)`.
  - Нажатие во время `Working` ничего не ломает и новую запись не начинает.
- [ ] **Шаг 2.** Порядок в одном тесте с подставными частями: распознано → `spell` → `apply_corrections` → `PhraseLog::add` → `paste(text + " ")`. Журнал не записался → всё равно печатается, затем `Say(NotKept)`. `NotRead` или `PasteError` → `Say(NotTyped)`, фраза в списке.
  Пока идёт `paste`, главный поток не вставать: macOS просит обещанный текст только через него, и без ответа висит программа, куда вставляют.
- [ ] **Шаг 3.** Esc забирается у программ, только пока идёт диктовка: `Order::Match` получает `Hotkey::Key { mods: [], vk: 0x1b }`. Закончилась — Esc снова проходит.
- [ ] **Шаг 4.** Модель грузится параллельно с открытием микрофона, выгружается через 10 минут без фраз; потоков — до 4, не больше числа физических ядер. Разрешение `NotAsked` → `ask_for_microphone`, запись начинает следующее нажатие.
- [ ] **Шаг 5.** Вживую на Mac: фраза удержанием правого Alt и нажатием в TextEdit, Chrome и Telegram; Esc; первая фраза после выгрузки модели; «повторить последнюю». Коммит `app: dictation`.

### Задача 2.6. Значок записи и трей (ui)

**Файлы:** создать `crates/tyts-app/src/badge.rs`, `ui/badge.slint`; изменить `tray.rs`, `main.rs`, `assets/`.

**Interfaces — берёт:** `Phase`, `Trouble`, `front_window`. **Даёт:** `Badge::show(&BadgeView)`, `Badge::hide()`; `pub fn place(front: Option<Rect>, screens: &[Rect], size: (i32, i32)) -> (i32, i32)`.

- [ ] **Шаг 1.** Тесты: `place` — случаи `placeBadge` из `placement.test.ts` и второй экран слева от первого; снимки значка в памяти: запись, распознавание, каждая `Trouble`, три языка, две темы — текст не обрезан.
- [ ] **Шаг 2.** Окно создаётся на фразу и уничтожается после: точка, время, волна уровня; «Печатаю…»; ошибка на 3,5 с. Без рамки, поверх всех, `with_active(false)`, `set_cursor_hittest(false)`; Mac — на любом Space и поверх полноэкранных, Windows — `WS_EX_NOACTIVATE`. Фон непрозрачный: программный рендерер прозрачность на Mac не отдаёт. Углы круглит система: слой окна на Mac, DWM на Windows 11.
- [ ] **Шаг 3.** Значок выключен в настройках → виден только при ошибке. Пока идёт запись, значок в трее — красная точка из `media/tray-recording.png`.
- [ ] **Шаг 4.** Вживую на Mac: фокус и курсор остаются в программе, где печатают; полноэкранная программа; второй экран, если есть. Снимки — в отчёт. Коммит `app: the recording badge`.

### Задача 2.7. Страница «Диктовка» (ui)

**Файлы:** создать `crates/tyts-app/ui/dictation.slint`; изменить `ui/app.slint`, `ui/widgets.slint`, `window.rs`, `state.rs`.

**Interfaces — берёт:** всё из 2.1, `Action::{Dictate, Again}`, `access(Permission::Microphone)`.

- [ ] **Шаг 1.** Тесты мышью и снимками в памяти, как в `window.rs`: каждый элемент страницы делает своё; пустые списки; фраза в 500 знаков; ширина 720; три языка, две темы.
- [ ] **Шаг 2.** Сверху вниз: клавиша диктовки и строка о двух способах; клавиша «Повторить последнюю фразу»; «Показывать значок»; слова (строка — слово, в скобках — как слышится); выученные исправления с крестиками; последние фразы: копировать, исправить, удалить, очистить всё. Копирование кладёт текст в буфер насовсем: об этом просил человек.
- [ ] **Шаг 3.** Исправил фразу → `find_correction` → вопрос «Запомнить?» или причина, почему нет.
- [ ] **Шаг 4.** Нет разрешения на микрофон — полоса с кнопкой. Работает старый Tyts — напоминание убрать его клавишу диктовки. Есть `old_words()` — кнопка «Взять слова из старого Tyts» с числом слов, после переноса исчезает.
- [ ] **Шаг 5.** Вживую на Mac и снимки в отчёт. Коммит `app: the dictation page`.

### Задача 2.8. Замер и сборка для каждого дня (platform)

**Файлы:** изменить `packaging/`, `.github/workflows/ci.yml`; замеры отдаются ведущему.

- [ ] **Шаг 1.** Проверка пакета в CI: установленная программа находит модели (`tyts --check-models` печатает их число и выходит).
  Mac: `LSEnvironment` с `MallocLargeCache=0` в `Info.plist`. Без неё macOS держит за программой до 240 МБ и после выгрузки модели (`docs/speech-check/report.md`, «Память»). Настройка внутренняя: проверить, что она действует в подписанной программе из Finder и при входе в систему, и что без неё Tyts просто занимает больше.
- [ ] **Шаг 2.** Замер на Mac от сети: память во время фразы и через 11 минут после неё; от отпускания клавиши до текста для фразы 7 с, 10 раз, медиана и худший; первая фраза с загрузкой модели; размер dmg и установщика. Не укладывается в цель — найти причину до закрытия этапа.
- [ ] **Шаг 3.** **СТОП, владелец:** постоянный сертификат «Tyts RS» в «Связке ключей» — без него macOS забывает разрешения с каждой сборкой, и неделю так не прожить. Команды и что они меняют — в отчёт до запуска.
- [ ] **Шаг 4.** Список ручной проверки на Windows. Коммит `packaging: a build for every day`.

## Ворота этапа

Владелец неделю диктует новым Tyts, клавиша диктовки в старом убрана. Каждый день записываются только количества: сколько фраз, сколько исправлено, сколько не напечатано. Отдельно — сколько фраз распознано не на том языке: правила языка проверены только на 40 фразах. Решает владелец.
