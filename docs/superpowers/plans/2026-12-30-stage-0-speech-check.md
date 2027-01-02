# Этап 0. Проверка речи: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

**Цель:** узнать на голосе владельца, годится ли tinyasr вместо Parakeet.

**Устройство:** `tyts-speech` оборачивает tinyasr и остаётся в программе. `asr-bench` гоняет его по набору записей и считает ошибки; Parakeet запускается старым Python-движком и пишет ответы в том же виде.

**Технологии:** Rust 1.101, tinyasr (коммит `c2e03f2`), hound, cpal; для Parakeet — uv и `engine/` старого Tyts.

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`

## Общие условия

- Звук: WAV, моно, 16 кГц, PCM 16 бит; внутри — `f32` в [-1, 1].
- `samples/` и `models/` не попадают в git. В отчёт в git идут только числа.
- Порог: WER в целом ≤ Parakeet + 3 пункта; в группе ≤ + 5; пустых ответов 0; фраза 7 с ≤ 0,5 с; память ≤ 200 МБ.
- Компьютер замера — Mac владельца (M1, 8 ГБ), другие программы закрыты.

## На что смотреть

- Тишина или шум вместо речи: ответ пустой, программа не падает (0.1).
- Очень короткая фраза, «да»: слово не теряется (0.3, в списке фраз).
- Быстрая речь: beam 4 теряет слова, а beam 1 нет (tinyasr #91) — считаем оба (0.2).
- Первое слово пропадает при подаче кусками (tinyasr #84) — фраза подаётся целиком (0.1).
- Язык определён неверно: ошибка видна отдельно от ошибок в словах (0.2).

---

### Задача 0.1. Распознавание фразы через tinyasr

**Файлы:** изменить `crates/tyts-speech/src/lib.rs`, `crates/tyts-speech/Cargo.toml`; создать `crates/tyts-speech/src/recognizer.rs`, `crates/tyts-speech/src/language.rs`, `crates/tyts-speech/tests/spoken.rs`.

**Interfaces — даёт:**

```rust
pub const RATE: u32 = 16_000;
pub struct Word { pub text: String, pub start: f32, pub end: f32 }
#[derive(Debug)] pub enum SpeechError { Model(String), Language(String) } // Display + Error; без текста фразы
pub struct Recognizer { /* tinyasr::Models */ }
impl Recognizer {
    pub fn load(models: &Path, threads: usize) -> Result<Recognizer, SpeechError>; // папка с en-ru-uk.tzf и silero_vad.onnx
    pub fn recognize(&self, sound: &[f32], lang: Lang, words: &[&str], beam: usize) -> Result<Vec<Word>, SpeechError>;
}
pub struct LanguageGuess { /* tinyasr::lid::Model */ }
impl LanguageGuess {
    pub fn load(models: &Path) -> Result<LanguageGuess, SpeechError>; // tinylid.bin и silero_vad.onnx
    pub fn guess(&self, sound: &[f32], among: &[Lang]) -> Option<(Lang, f32)>; // None: речи нет
}
impl LanguageGuess {
    pub fn pieces(&self, sound: &[f32]) -> Vec<Range<usize>>; // куски речи по паузам, каждый до 30 с; для созвонов
}
pub fn text(words: &[Word]) -> String; // через пробел
```

- [ ] **Шаг 1.** Тесты в `tests/spoken.rs`, все `#[ignore = "needs the downloaded models"]`:
  - `silence_gives_no_words`: 2 с нулей → `recognize(.., Lang::Ru, &[], 4)` возвращает пустой `Vec`; `guess` → `None`.
  - `empty_sound_gives_no_words`: `&[]` → пустой `Vec`, без паники.
  - `a_spoken_phrase_is_recognized` (`#[cfg(target_os = "macos")]`): `say -v Milena -o <tmp>.wav --data-format=LEI16@16000 "Сегодня хорошая погода"`; ответ в нижнем регистре содержит «сегодня» и «погода»; `guess(.., &Lang::ALL)` даёт `Lang::Ru`. Если голоса Milena нет, тест падает с сообщением, как его поставить.
  - `pieces_stay_under_30_seconds`: фраза из `say`, повторённая до 70 с с паузами 1 с → куски по порядку, не пересекаются, каждый ≤ 480 000 отсчётов; тишина → пустой `Vec`.
  - `a_missing_model_is_an_error`: пустая папка → `Err(SpeechError::Model(_))`. Этот тест без `ignore`.
- [ ] **Шаг 2.** `cargo test -p tyts-speech` — не собирается: типов нет.
- [ ] **Шаг 3.** Написать `Recognizer` на `tinyasr::Transcription`: `new(models, lang.code(), beam)`, затем `set_context_phrases(words, tinyasr::DEFAULT_CONTEXT_SCORE)`, если слова есть, один `push` всей фразы, `finish`, собрать итератор. `LanguageGuess` — на `lid::Model::from_file`, `set_vad`, `detect`, `speech_ranges`; кусок длиннее 30 с режется в самом тихом месте последних 5 с. `tyts-core` перенести из `dev-dependencies` в `dependencies`.
- [ ] **Шаг 4.** `./scripts/fetch-models.sh && cargo test -p tyts-speech -- --include-ignored` — все проходят.
- [ ] **Шаг 5.** Коммит `speech: recognize a phrase with tinyasr`.

### Задача 0.2. Подсчёт ошибок и запуск на наборе

**Файлы:** создать `crates/asr-bench/Cargo.toml`, `crates/asr-bench/src/{main,score,manifest,run}.rs`.

**Interfaces — берёт:** всё из 0.1. **Даёт:**

```rust
// score.rs
pub fn normalize(text: &str) -> Vec<String>; // нижний регистр, ё→е, без знаков; апостроф и дефис внутри слова остаются; ’ → '
pub struct Errors { pub wrong: usize, pub total: usize } // wrong = замены + вставки + пропуски
pub fn word_errors(reference: &str, heard: &str) -> Errors;
```

Набор — `samples/manifest.tsv`, строки `id⇥group⇥lang⇥file⇥reference`; `group`: `ru`, `uk`, `en`, `mixed`, `call`. `file` — относительно `samples/`.
Ответы — `samples/results/<имя>.tsv`, строки `id⇥seconds⇥guessed⇥heard` (`guessed` пусто, если язык не определялся; у `call` — языки кусков через запятую). Память — `samples/results/<имя>.memory`, одно число в МБ.

Команды:
```
asr-bench run --beam 4 --name tinyasr-b4                  # как в программе: язык выбирает tinylid; порог меряется здесь
asr-bench run --beam 4 --known-language --name known-b4   # язык из набора, для справки
asr-bench report tinyasr-b4 tinyasr-b1 known-b4 parakeet
```

- [ ] **Шаг 1.** Тесты в `score.rs`:
  - `normalize("Ещё — «Да»!")` = `["еще", "да"]`; `normalize("п’ять по-русски")` = `["п'ять", "по-русски"]`.
  - `word_errors("мама мыла раму", "мама мыла")` = 1 из 3; `("а б", "а в б")` = 1 из 2; `("а", "")` = 1 из 1; `("", "а")` = 1 из 0, и отчёт на этом не делит на ноль.
- [ ] **Шаг 2.** Тест в `manifest.rs`: строка с четырьмя полями и неизвестный `lang` дают ошибку с номером строки.
- [ ] **Шаг 3.** `cargo test -p asr-bench` — падает.
- [ ] **Шаг 4.** Написать `score.rs` (расстояние Левенштейна по словам) и `manifest.rs`; тесты проходят.
- [ ] **Шаг 5.** Написать `run`: загрузить модель, один раз распознать первую запись для прогрева, затем каждую запись три раза и взять медиану времени; определение языка входит во время. Запись `call` идёт через `pieces`, язык у каждого куска свой. Пик памяти — `phys_footprint_peak` из `/usr/bin/footprint <свой pid>` в конце прогона. WAV не 16 кГц моно — ошибка с именем файла и командой `afconvert -f WAVE -d LEI16@16000 -c 1`.
- [ ] **Шаг 6.** Написать `report`: таблица Markdown «группа × имя» с WER, числом слов, пустыми ответами, медианой секунд, памятью; строка «язык угадан: N из M» по всем группам, кроме `call` (для `mixed` верный — `ru`); ниже — id фраз, где имена расходятся, без текста. С флагом `--texts` показывает и тексты, только на экран.
- [ ] **Шаг 7.** Проверить на записи из `say`: `run` и `report` печатают таблицу. Коммит `bench: run and score a set of recordings`.

### Задача 0.3. Запись фраз с микрофона

**Файлы:** создать `crates/asr-bench/src/record.rs`, `docs/speech-check/phrases.tsv`.

**Interfaces — берёт:** вид набора из 0.2. **Даёт:** `asr-bench record docs/speech-check/phrases.tsv`.

- [ ] **Шаг 1.** Составить `phrases.tsv` (`id⇥group⇥lang⇥text`): 12 `ru`, 10 `uk`, 6 `en`, 12 `mixed` (русская речь с терминами: «закинь pull request», «открой Figma и проверь auto layout»). В каждой группе: одна из 1–2 слов, две около 7 с, одна с числами, одна с именами. Фразы выдуманные, без личного.
- [ ] **Шаг 2.** Тест `to_16k_mono`: стерео 48 кГц, синус 440 Гц, 1 с → 16 000 ± 160 отсчётов, у результата 440 ± 5 периодов.
- [ ] **Шаг 3.** Написать `record`: показать фразу, Enter — начать, Enter — закончить, `r` — заново, `q` — выйти. Записанное пропускается при новом запуске. Микрофон через cpal в формате устройства, затем `to_16k_mono` (rubato). Файл `samples/<id>.wav` и строка набора появляются вместе после подтверждения.
- [ ] **Шаг 4.** Записать одну фразу вживую и прослушать `afplay samples/<id>.wav`. Коммит `bench: record the phrases`.

### Задача 0.4. Parakeet на том же наборе

**Файлы:** создать `scripts/parakeet-baseline.py`.

**Interfaces — берёт:** набор и вид ответов из 0.2. **Даёт:** `samples/results/parakeet.tsv`, `parakeet.memory`.

- [ ] **Шаг 1.** Спросить владельца о загрузке: Parakeet 670 МБ и окружение Python около 330 МБ.
- [ ] **Шаг 2.** Скрипт импортирует `asr` из `engine/`, берёт `recognizer("parakeet-tdt-0.6b-v3")`, вызывает `load`, `warm`, затем для `call` — `transcribe`, для остальных — `dictate`. Язык не передаётся: Parakeet определяет его сам. Три прогона, медиана, память — тем же `footprint`. Запуск:

```
UV_PROJECT_ENVIRONMENT=$HOME/Library/Caches/tyts-rs-parakeet PYTHONDONTWRITEBYTECODE=1 \
  uv run --project reference/engine --frozen python scripts/parakeet-baseline.py
```

- [ ] **Шаг 3.** Проверить на записи из `say`: `asr-bench report parakeet` читает ответ. Коммит `bench: the Parakeet baseline`.

### Задача 0.5. Записи владельца (делает владелец)

- [ ] `cargo run --release -p asr-bench -- record docs/speech-check/phrases.tsv` — 40 фраз обычным голосом, в обычном месте.
- [ ] Выбрать два отрывка созвонов по 3 минуты: русский и украинский или смешанный. Агент переводит их в WAV и готовит черновик текста, владелец исправляет его на слух: это эталон.

### Задача 0.6. Отчёт и решение

**Файлы:** создать `docs/speech-check/report.md`; изменить `docs/board.md` (ведущий).

- [ ] **Шаг 1.** `asr-bench run` с beam 4, с beam 1 и с `--known-language`, Parakeet, `asr-bench report`, всё в `--release`.
- [ ] **Шаг 2.** Повторить `run` со словами-подсказками: термины группы `mixed` из `phrases.tsv`. Для этого у `run` есть `--words <файл>`, по слову на строку.
- [ ] **Шаг 3.** Отчёт: таблица, каждый порог «прошёл / не прошёл», какой beam брать, помогают ли подсказки, команда запуска. Тексты ошибок показать владельцу на экране, в файл не писать.
- [ ] **Шаг 4.** Владелец решает: берём tinyasr, берём с оговоркой или ищем другую модель. Решение с датой — в отчёт. Коммит.

### Задача 0.7. Два правила языка

Решение владельца 2026-12-30: берём tinyasr с двумя правилами языка, сравнение с Parakeet закончено, созвоны не сравниваем. Правила остаются проверенными только на 40 фразах; дальше их проверяет неделя владельца на этапе 2.

**Файлы:** создать `crates/tyts-speech/src/phrase.rs`; изменить `lib.rs`, `crates/asr-bench/src/run.rs`, `docs/speech-check/report.md`.

**Interfaces — даёт:**

```rust
pub struct Speech { /* Recognizer и LanguageGuess */ }
/// Кусок фразы на одном языке; время слов — от начала всего звука.
pub struct Piece { pub lang: Lang, pub words: Vec<Word> }
impl Speech {
    pub fn load(models: &Path, threads: usize) -> Result<Speech, SpeechError>;
    /// `among`: языки человека, родной первым. До 30 с — один кусок; длиннее — части из `pieces`, у каждой свой язык.
    /// Пусто: слов нет. Beam 4.
    pub fn phrase(&self, sound: &[f32], among: &[Lang], words: &[&str]) -> Result<Vec<Piece>, SpeechError>;
}
```

- Правило 1: tinylid ответил uk с уверенностью ниже 0,9, а ru стоит в `among` раньше uk → язык ru.
- Правило 2: речь найдена, а слов нет → остальные языки `among` по порядку, до первого непустого ответа.

- [ ] **Шаг 1.** Тесты до кода, без модели: выбор языка и перебор — отдельные функции с подставным распознаванием. uk 0,89 и ru раньше → ru; uk 0,9 → uk; uk 0,5 и родной uk → uk; ru и en не меняются никогда; пусто на первом и втором языке, текст на третьем → три вызова, не больше; тишина → ни одного вызова распознавания; `among` пуст → ошибка нет, слов нет.
- [ ] **Шаг 2.** Тест с моделью (`--ignored`): звук длиннее 30 с, время слов растёт и не выходит за длину звука.
- [ ] **Шаг 3.** `asr-bench run` распознаёт через `Speech::phrase`, порядок языков — ru, uk, en; `--known-language` остаётся в обход правил. Прогон на 40 фразах без Parakeet заменяет в отчёте расчёт настоящими числами: WER по группам, пустые, время вместе с перебором, память. Больше 200 МБ или WER заметно хуже расчётных 11,6 % — найти причину. Коммит `speech: two rules for the language of a phrase`.
