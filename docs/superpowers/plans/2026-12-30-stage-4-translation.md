# Этап 4. Перевод: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

Статус: **принят ведущим 2026-12-30** по поручению владельца «доведи перенос до финиша, меня зови только по очень важным функциям». Движок после пробы 4.1 владелец оставил. Отличия от старого Tyts перечислены ниже, владелец может их поменять.

**Цель этапа:** клавиша показывает перевод выделенного или текста с экрана, без интернета. На Mac и Windows.

**Цель пробы:** узнать, хватит ли нынешнего `bergamot.wasm` внутри `wasmtime`.

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`, «Перевод». **Откуда:** `reference/src/{engine,mt-worker,translate,sentences,render,languages}.ts` с тестами, `reference/src/mt-manifest.json`, `reference/vendor/bergamot/`.

## Общие условия

- Движок Bergamot — MPL-2.0: файлы без изменений. На время пробы читаются из `reference/`; в репозиторий и `NOTICE` их добавляет ведущий, если проба прошла.
- Модели для пробы — русско-английская пара, которую старый Tyts уже скачал: `~/Library/Local/Tyts/models/ru/`. **Только чтение.** Новых загрузок проба не требует.
- Предложения для проверки сочинить самим. Тексты и переводы человека (`translations.json` и другие файлы старого Tyts) не открывать.
- В журналах и ошибках — количества и коды языков, без текста.
- `unsafe` в `tyts-translate` нет. Готовый машинный код `wasmtime` загружается только через `unsafe`: если без него запуск слишком долгий, назвать это в отчёте, а не добавлять.

## На что смотреть

- `bergamot.wasm` собран с embind: классы и функции он сообщает при запуске через `_embind_register_*`, а не обычным экспортом. Эту связку, 67 импортов, в старом Tyts даёт `bergamot-translator.js`; здесь её пишем на Rust. Нужны только вызовы из `mt-worker.ts` (4.1).
- Ускоренного умножения `mozIntGemm` вне Firefox нет: импорты `wasm_gemm` замыкаются на `int8…Fallback` того же модуля. Старый Tyts работает так же (4.1).
- Битый или обрезанный файл модели: ошибка, а не падение программы (4.1).
- Слово на 5000 букв без пробелов, пустая строка, одни знаки, эмодзи: ответ приходит, сосед по пачке не теряется (4.1).
- Текст из PDF с переносами, список, цитата, строчные буквы после точки: строки и метки на месте (4.2).

---

### Задача 4.1. Проба: Bergamot внутри `wasmtime` (speech)

**Файлы:** создать `crates/tyts-translate/{Cargo.toml,src/lib.rs,src/engine.rs,src/embind.rs}`, `crates/tyts-translate/examples/probe.rs`, `docs/translate-check/README.md`.

**Interfaces — даёт:**

```rust
pub struct ModelFiles { pub model: PathBuf, pub lex: PathBuf, pub vocabs: Vec<PathBuf> }   // один словарь или два: исходный, переводной
pub struct Engine { /* wasmtime Store, загруженные пары */ }
impl Engine {
    pub fn new(wasm: &[u8]) -> Result<Engine, TranslateError>;
    pub fn load(&mut self, from: &str, to: &str, files: &ModelFiles) -> Result<(), TranslateError>;   // пара уже есть — ничего не делает
    pub fn translate(&mut self, from: &str, to: &str, sentences: &[String]) -> Result<Vec<String>, TranslateError>;   // столько же ответов, в том же порядке
}
pub enum TranslateError { Engine, Model(io::ErrorKind), NoPair, Stopped }   // без текста человека
```

Настройки декодера, выравнивание памяти и `gemm-precision` — как в `mt-worker.ts`. Память отпускается, когда `Engine` удалён.

- [ ] **Шаг 1.** Эталон: старый `mt-worker.ts` в Node на 40 своих предложениях (20 ru→en, 20 en→ru; от 3 до 40 слов), вывод сохранить во временную папку.
- [ ] **Шаг 2.** Тесты до кода. Без моделей: битый wasm — `Engine`, нет файла — `Model`, незагруженная пара — `NoPair`. С моделями, `#[ignore]`: 40 ответов совпадают с эталоном слово в слово; обрезанная модель — ошибка; случаи из «На что смотреть».
- [ ] **Шаг 3.** Код. Версию и возможности `wasmtime` (SIMD, размер, кэш машинного кода) смотреть в документации выбранной версии, а не по памяти. Лишние возможности выключить.
- [ ] **Шаг 4.** Замеры `--release` на Mac владельца, когда рядом не идёт сборка, каждый не меньше трёх раз: первый запуск и повторный (разбор wasm); загрузка пары; предложение из 15 слов после загрузки (среднее и худшее на 20 предложениях); пачка из 10 предложений; память процесса (`footprint`) с одной парой и с обеими, пик и после удаления `Engine`; сколько `wasmtime` добавляет к размеру программы. Те же предложения в старом коде под Node — для сравнения.
- [ ] **Шаг 5.** Отчёт `docs/translate-check/README.md`: числа, команды, компьютер, что на Windows проверено только сборкой.

**Мера:** предложение из 15 слов до 0,5 с после загрузки; память до 150 МБ на пару; ответы те же, что у старого Tyts. Прошло — ведущий принимает и дописывает план. Не прошло — в отчёте назвать, что именно и насколько; ускорять в обход плана не нужно.

**Итог пробы:** скорость и ответы прошли, память — 217 МБ вместо 150. Владелец 2026-12-30: «если уменьшить не получится, тогда приемлемо». Поэтому сначала задача 4.3; движок остаётся в любом случае.

### Задача 4.3. Меньше памяти (speech, после 4.2)

**Файлы:** `crates/tyts-translate/{src,examples}`, `docs/translate-check/README.md`. `bergamot.wasm` не меняется и не пересобирается.

- [ ] **Шаг 1.** Понять, на что уходят 148 МБ при первом переводе: печатать каждый `emscripten_resize_heap` и крупный `malloc` с размером и порядком; снимок занятых страниц. Проверить, что `workspace` вообще доходит до движка: прирост близок к 128 МБ, а замер при 32 и 8 тот же, поэтому настройка, возможно, не читается или место берётся целиком в другом месте.
- [ ] **Шаг 2.** Попробовать по одному, каждое с замером до и после: `workspace`; `mini-batch-words` и `max-length-break`, если от них зависит размер рабочей области; рост памяти модуля ровно на просимое; место под файлы, которое движок уже не читает; 32 МБ вне модуля (пустые блоки после разбора кода и чтения файлов).
- [ ] **Шаг 3.** Оставить только то, что даёт не меньше 10 МБ, не меняет ни одного из 40 ответов и не замедляет предложение больше чем на 20 %. Длинные предложения и пачка из 1000 слов по-прежнему переводятся.
- [ ] **Шаг 4.** Не вышло — в отчёте написать, что занимает память и почему это не убрать. Приемлемо и 217 МБ.

Предел на работу — один проход по списку; новых путей не искать, написать ведущему. Приложение держит в памяти одну пару, выгружает через 5 минут без дела; ошибка `Engine` или первой загрузки → удалить папку кэша и попробовать один раз снова.

### Задача 4.2. Предложения, язык, направление (speech)

**Файлы:** создать `crates/tyts-translate/src/{sentences,languages,text}.rs`, `assets/lang-words.json` (из `reference/media/`, кладёт ведущий); изменить `src/lib.rs`, `Cargo.toml`.

**Interfaces — даёт:**

```rust
pub fn split_sentences(body: &str) -> Vec<String>;
pub fn unwrap_lines(lines: &[&str]) -> Vec<String>;
pub fn language_of(text: &str, native: &str, words: &LanguageWords, mine: &[String]) -> &'static str;   // коды языков
pub fn target_for(from: &str, native: &str) -> String;                                     // с родного — на английский, с любого другого — на родной
pub fn cut_long(text: &str, max: usize) -> (&str, &str);                                   // max — в символах; части вместе дают исходный текст
pub fn translate_text(text: &str, from: &str, to: &str, run: impl FnMut(&[String], &str, &str) -> Result<Vec<String>, TranslateError>) -> Result<Vec<Line>, TranslateError>;   // через английский, если ни один не английский
pub struct Line { pub prefix: String, pub pairs: Vec<(String, String)> }                   // предложение и перевод; пусто — пустая строка
pub fn plain_text(lines: &[Line]) -> String;
pub const LANGUAGES: &[Language];                                                           // 35 языков старого Tyts: код, имя, самоназвание
```

- [ ] **Шаг 1.** Перенести все тесты `sentences.test.ts`, `languages.test.ts` и `translate.test.ts`; случаи про голоса и карточку пропустить, каждый назвать в отчёте. Из `render.test.ts` — только то, что остаётся нужным без HTML.
- [ ] **Шаг 2.** Свои случаи: длина считается в символах, разрез не попадает внутрь символа; пустой ответ движка оставляет исходное предложение; 6000 символов без единого пробела.
- [ ] **Шаг 3.** Код. Коммит `translate: sentences and languages`.

### Задача 4.4. Загрузка моделей и чтение картинки, чистая часть (logic)

**Файлы:** создать `crates/tyts-core/src/download.rs`, `crates/tyts-translate/src/{models,picture}.rs`, `assets/mt-manifest.json` (из `reference/src/`, кладёт ведущий); изменить `lib.rs` и `Cargo.toml` обоих крейтов, `tyts-core/src/{paths,settings,phrases}.rs`.

**Interfaces — даёт:**

```rust
// tyts-core: пригодится и обновлениям этапа 6
pub struct Pinned { pub url: String, pub size: u64, pub sha256: String }
pub enum DownloadError { Offline, Refused(u16), NotWhole, NoSpace, Cancelled, Disk(io::ErrorKind) }
pub fn fetch(file: &Pinned, target: &Path, progress: impl FnMut(u64) -> bool) -> Result<(), DownloadError>;   // false — отмена; через <target>.part
// tyts-translate
pub struct Models { /* папка, список моделей */ }
impl Models { pub fn new(folder: PathBuf) -> Models; pub fn languages(&self) -> Vec<&'static str>; pub fn size(&self, native: &str) -> Option<u64>; pub fn state(&self, native: &str) -> ModelState; pub fn files(&self, from: &str, to: &str) -> Option<ModelFiles>; pub fn fetch(&self, native: &str, progress: impl FnMut(u64, u64) -> bool) -> Result<(), DownloadError>; pub fn remove(&self, native: &str) -> io::Result<u64>; pub fn take_over(&self, native: &str, old: &Path) -> io::Result<bool>; /* модели старого Tyts */ }
pub enum ModelState { Unsupported, Absent, Ready }
pub struct Seen { pub text: String, pub x: f64, pub y: f64, pub w: f64, pub h: f64 }                // строка картинки
pub fn pick(readings: &[(String, Vec<Seen>)], known: impl Fn(&str) -> bool) -> Vec<Seen>;          // ocrpick.ts
pub fn paragraphs(lines: &[Seen]) -> String;                                                       // ocrtext.ts
// settings.rs: translateKey, textKey, inPlaceKey, typeKey (все пустые), cardWidth
```

- Файлы моделей лежат как в старом Tyts: `<папка>/<язык>/<12 знаков sha256>-<имя>`. Модели старого Tyts можно скопировать к себе вместо загрузки, если размер и SHA-256 сошлись; его папка — только чтение.
- HTTP — блокирующий клиент с TLS системы (предложение: `ureq` с `native-tls`); нет байтов минуту — `Offline`. Прокси системы, если клиент умеет сам.
- Загрузка только по просьбе, с размером на кнопке. В ошибках нет адреса с личными данными и нет текста.

- [ ] **Шаг 1.** Перенести `download.test.ts`, `ocrpick.test.ts`, `ocrtext.test.ts`. Свои: местный сервер в тесте — обрыв, меньше и больше байтов, чужой SHA-256, отмена, 404, замолчал; `.part` не остаётся; готовый файл не трогается. Настоящих загрузок в тестах нет.
- [ ] **Шаг 2.** Код и фразы карточки, страницы «Перевод» и загрузки на трёх языках (готовые переводы из `reference/src/i18n`). Коммит `translate: the models' files and the words of a picture`.

### Задача 4.5. Кусок экрана и его текст (platform)

**Файлы:** создать `crates/tyts-platform/src/{snip,ocr}.rs`, `mac/{snip,ocr}.rs`, `win/{snip,ocr}.rs`; изменить `lib.rs`, `mac/mod.rs`, `win/mod.rs`, `Cargo.toml`, `packaging/`.

```rust
pub enum Snip { Picture(Vec<u8>), Cancelled }                      // PNG
impl Paster { pub fn snip(&self) -> Result<Snip, SnipError>; }     // свой поток, до 2 минут; NotAllowed — нет разрешения на экран (Mac), Busy, System(i32)
pub fn recognize(png: &[u8], languages: &[String]) -> Result<Vec<(String, Vec<SeenLine>)>, OcrError>;   // по чтению на каждый движок; NoEngine — ни одного языка, Picture — картинку не прочитать
```

- Mac: выделение самой macOS (`/usr/sbin/screencapture -i`, файл во временной папке удаляется сразу), Vision. Windows: `ms-screenclip:` и картинка из буфера в течение двух минут, буфер возвращается; копия без картинки — человек передумал; `Windows.Media.Ocr` прямо из Rust, без PowerShell, мелкий текст увеличивается вдвое.
- Картинка и текст не попадают в журналы и не остаются на диске.
- Уточнено 2026-12-31. `snip` живёт в `Paster`: на Windows снимок приходит через буфер, а за ним следит один поток. Вставка, выделение или новый снимок заканчивают ожидание ответом `Cancelled`. Разрешение на запись экрана — рядом с микрофоном в `access`. Новая Windows может сама сохранять снимки в «Снимки экрана»: сказать об этом на странице перевода.

- [ ] **Шаг 1.** Тесты: распознать нарисованную в тесте картинку с русским и английским текстом; пустая картинка; мелкий шрифт; испорченный PNG. На Windows — если на машине CI есть движок, иначе `NoEngine`.
- [ ] **Шаг 2.** Код. Коммит `platform: a piece of the screen and its text`.

### Задача 4.6. Карточка и перевод на месте (ui)

**Файлы:** создать `crates/tyts-app/src/{translate,card}.rs`, `ui/{card,translate}.slint`; изменить `keys.rs`, `state.rs`, `main.rs`, `window.rs`, `ui/app.slint`, `Cargo.toml`; журнал переводов — `crates/tyts-core/src/translationlog.rs`.

- Поток переводчика держит один `Engine` с одной парой, освобождает через 5 минут без дела; ошибка `Engine` или первой загрузки → удалить папку кэша и один раз повторить.
- Клавиша перевода: выделение (`Paster::selection`) → карточка у курсора. Клавиша экрана: `snip` → `recognize` → `pick` → `paragraphs` → карточка. Перевод на месте: замена выделения, буфер возвращается; окно сменилось или модели нет — карточка. Клавиша пустой карточки. Ctrl+C дважды можно назначить одному из двух действий с выделением.
- Карточка: сверху текст, который можно править (снова переводится через 0,7 с), снизу перевод; «Копировать» у обоих, языки «с» и «на», обмен, «Вставить» и Enter, закрепить, развернуть, Esc. Щелчок по предложению отмечает его пару. Длиннее 6000 символов — переводится начало, остаток возвращается как был, и карточка об этом говорит.
- Нет модели: размер и кнопка «Скачать»; сама загрузка не начинается.
- Переводы хранятся как в старом: 200 штук, 30 дней, на странице последние, удаление по одному и все.
- Место карточки — по `placement.ts`; карточка на Mac остаётся на том рабочем столе, где человек.

- [ ] **Шаг 1.** Перенести `translationlog.test.ts` и случаи карточки из `placement.test.ts`. Свои: ответ на прежний текст не показывается под новым; Enter до готового перевода вставляет один раз, когда он пришёл; окно закрыто во время перевода.
- [ ] **Шаг 2.** Код. Снимки карточки и страницы в двух темах на трёх языках.
- [ ] **Шаг 3.** Вживую на Mac в своём окне: выделение → карточка → вставка; на месте; кусок экрана. Коммит `app: translation`.

### Задача 4.7. Замер и сборка (platform)

- [ ] `bergamot.wasm` в пакетах Mac и Windows, лицензии в `NOTICE` (кладёт ведущий). Память: простой до 50 МБ после выгрузки, пик с парой; первый перевод от нажатия; размер установщиков. Разрешения `wasmtime` на исполняемую память в подписанной сборке Mac. CI запускает `cargo test -p tyts-translate -- --ignored` там, где не нужны модели. Коммит `packaging: the translator`.

**Ворота этапа:** перенесённые тесты проходят, карточка переводит выделенное и текст с экрана на Mac вживую, на Windows — в CI и по списку для владельца.

## Что отличается от старого Tyts

- Карточка одна: для переписывания в стиле её нет, меню и полоски у выделения тоже.
- На Mac Vision определяет язык сам; на Windows текст читается языками, для которых в системе установлено распознавание, как раньше.
- Запуск перевода из командной строки (`--translate`) не переносится; понадобится — добавим.
