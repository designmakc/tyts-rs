# Этап 4. Перевод: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

Статус: **задачи 4.1 и 4.2 приняты ведущим 2026-12-30** по поручению владельца «доведи перенос до финиша, меня зови только по очень важным функциям». Загрузка моделей, текст с экрана и карточка дописываются сюда после пробы: от неё зависит, каким будет переводчик. Проба не прошла — движок выбирает владелец.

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
