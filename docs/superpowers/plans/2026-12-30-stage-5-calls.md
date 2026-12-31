# Этап 5. Созвоны: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

Статус: **принят ведущим 2026-12-30** по поручению владельца «доведи перенос до финиша, меня зови только по очень важным функциям». Отличия от старого Tyts перечислены ниже, владелец может их поменять.

**Цель:** Tyts записывает созвон из любой программы и расшифровывает его: «я» и «собеседники». На Mac и Windows, без интернета.

**Устройство:** `tyts-platform` отдаёт звук двух источников и говорит, кто держит микрофон. Новый крейт `tyts-calls` пишет дорожки на диск, расшифровывает, сливает, хранит и экспортирует; решения о начале и конце записи — чистый код. `tyts-app` рисует панель и страницу «Созвоны».

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`, «Созвоны». **Откуда:** `reference/src/{capture,callwatch,callquiet,callapps,micwatch}.ts`, `src/webview/{capture,transcripts,calls}.ts`, `build/mic-mac.swift`, `engine/{merge,export,store,audio,jobs}.py` с тестами; причины — `reference/docs/history.md`.

## Общие условия

- Звук попадает на диск не позже чем через секунду. Падение программы, выключение, полный диск: всё записанное до этого цело и расшифровывается.
- Место на дорожке — это время записи: секунда 600 в файле — это десятая минута без пауз. Молчание источника дописывается тишиной.
- Дорожку никогда не держать в памяти целиком: час — 230 МБ в `f32`. Читать кусками до 5 минут. Память во время записи — не больше 30 МБ сверх простоя.
- Диктовка важнее: расшифровка уступает ей между кусками.
- Записи, тексты, названия созвонов и окон, заметки не попадают в журналы, ошибки, отчёты и git. Можно: номер записи, секунды, количества, название программы из известного списка.
- Сама по себе запись выключена. Перед первой записью Tyts один раз напоминает о согласии собеседников.
- Настоящие созвоны владельца и `~/Documents/Tyts/Transcripts` не открывать. Проверки — на синтезированной речи.

## Что отличается от старого Tyts

- **Собеседники не различаются между собой**, голоса не запоминаются, краткого итога нет: так решено в проекте. Имена двух сторон можно поменять в каждой записи.
- **Расшифровка после созвона**, а не во время: фраза в 7 с распознаётся за 0,2–0,3 с, час созвона с двумя дорожками — ожидаемо около 5 минут, проверяется в 5.4 и 5.7.
- **Отдельного окна созвонов и перетаскивания панели нет**: страница в окне Tyts, панель внизу экрана.
- **Записи лежат в своей папке**, а не в базе; библиотека старого Tyts не трогается.
- **Фраз-призраков Whisper не ищем**: у tinyasr другое устройство. Появятся — вернём `phantoms.py`.
- **Нужна macOS 14.6**: с неё библиотека `cpal` берёт звук компьютера. На 14.0–14.5 остаётся запись одного микрофона, и панель об этом говорит.
- **Свои аудио- и видеофайлы и голосовые заметки переносятся** после созвонов: владелец решил 2026-12-30, задача 5.8. Папка, за которой Tyts следит и сам расшифровывает новые файлы, не переносится: файлы выбирает или бросает в окно человек.

## На что смотреть

- Windows не присылает звук компьютера, пока ничего не играет: дорожка собеседников не должна «съехать» к началу (5.1, 5.2).
- Наушники подключили посреди созвона, система сменила устройство: запись продолжается, пропуск — тишина (5.1).
- Mac без разрешения отдаёт нули, а не ошибку: через минуту панель говорит, что собеседников не слышно, и ведёт в настройки (5.1, 5.5).
- Без наушников микрофон слышит собеседников: их слова не записаны как мои (5.2).
- Человек сменил язык посреди созвона: язык у каждого куска свой (5.4).
- Компьютер уснул или крышка закрыта: после пробуждения запись цела, сон без дела во время записи не наступает (5.1, 5.3).

---

### Задача 5.1. Звук двух источников (platform)

**Файлы:** создать `crates/tyts-platform/src/{listen,awake}.rs`, `mac/awake.rs`, `win/awake.rs`; изменить `microphone.rs` (общий код с диктовкой, её поведение прежнее), `lib.rs`, `mac/mod.rs`, `win/mod.rs`, `Cargo.toml`, `packaging/mac/{Info.plist,check.sh,*.lproj}`.

**Interfaces — даёт:**

```rust
pub enum Source { Microphone, Computer }
pub enum Sound { Heard { at: Instant, samples: Vec<f32> }, Lost }        // 16 кГц, моно; at — время первого отсчёта; Lost — устройства больше нет
pub struct Listener { /* закрывается при удалении, никого не ждёт */ }
impl Listener { pub fn start(source: Source, to: SyncSender<Sound>) -> Result<Listener, MicError>; }
pub struct Awake;                                                       // пока жив, компьютер не засыпает без дела; экран гаснуть может
impl Awake { pub fn keep() -> Option<Awake>; }
```

- `Computer` — вход `cpal` на устройстве вывода по умолчанию: на Windows это WASAPI loopback, на Mac — process tap. Звук Tyts туда тоже попадает: во время записи Tyts сам не звучит.
- Устройство по умолчанию сменилось — `Listener` открывает новое сам и продолжает; не открылось за 5 с — `Lost`.
- Получатель не успевает: поток звука не ждёт, куски теряются и заметны по `at`.
- На Mac нужна строка `NSAudioCaptureUsageDescription` на трёх языках. Отказ виден только как нули.

- [ ] **Шаг 1.** Тесты до кода: переход на 16 кГц для 44,1 и 48 кГц, 1, 2 и 6 каналов; `at` растёт без накопления ошибки за час (на счётчике, без устройства); полный канал не держит поток; смена устройства на подставном источнике.
- [ ] **Шаг 2.** Код. Все тесты диктовки проходят без изменений.
- [ ] **Шаг 3.** Вживую на Mac, до 60 с, по правилам живых проб: `afplay` тона, записанная частота и длина совпадают; звук слышен человеку как раньше. Разрешение спросит система: если окно разрешения появилось и нажать некому, остановиться и написать. Windows — тест в CI, если на машине есть звук, иначе честно `NoDevice`.
- [ ] **Шаг 4.** Коммит `platform: the computer's sound`.

### Задача 5.2. Файлы созвона, слияние, экспорт (logic)

**Файлы:** создать `crates/tyts-calls/{Cargo.toml,src/lib.rs,src/track.rs,src/store.rs,src/merge.rs,src/export.rs}`; изменить `crates/tyts-core/src/{paths,lib}.rs` (`calls_dir`: рядом с моделями, на Windows не в перемещаемом профиле).

**Interfaces — даёт:**

```rust
// track.rs: WAV, 16 кГц, моно, 16 бит
pub struct TrackWriter; impl TrackWriter { pub fn create(file: &Path) -> io::Result<TrackWriter>; pub fn write(&mut self, at: Duration, samples: &[f32]) -> io::Result<()>; pub fn finish(self) -> io::Result<Duration>; }
pub fn repair(file: &Path) -> io::Result<Duration>;                                        // заголовок по длине файла; хвост в полотсчёта отрезается
pub struct TrackReader; impl TrackReader { pub fn open(file: &Path) -> io::Result<TrackReader>; pub fn length(&self) -> Duration; pub fn read(&mut self, from: Duration, most: Duration) -> io::Result<Vec<f32>>; }
pub fn shrink(file: &Path) -> io::Result<()>;                                              // в IMA ADPCM WAV: вчетверо меньше, играет в любой программе; TrackReader читает оба
// store.rs: <папка>/<номер>/{call.json,text.json,notes.txt,mic.wav,computer.wav}
pub enum Track { Microphone, Computer }
pub enum Kind { Call, File, Note }                                                          // File и Note — одна дорожка (Track::Microphone), в тексте и экспорте без имён сторон
pub enum State { Recording, Waiting, Transcribing, Done, Failed }
pub struct Call { pub id: String, pub kind: Kind, pub title: String, pub app: Option<String>, pub created: Timestamp, pub seconds: f64, pub state: State, pub names: [Option<String>; 2] }
pub struct Calls; impl Calls { pub fn new(folder: PathBuf) -> Calls; pub fn create(&self, kind: Kind, title: &str, app: Option<&str>) -> io::Result<Call>; pub fn list(&self) -> Vec<Call>; pub fn find(&self, words: &str) -> Vec<(Call, String)>; pub fn change(&self, id: &str, how: impl FnOnce(&mut Call)) -> io::Result<Call>; /* под замком: расшифровка не сотрёт новое название */ pub fn folder(&self, id: &str) -> io::Result<PathBuf>; pub fn track(&self, id: &str, track: Track) -> io::Result<PathBuf>; pub fn lines(&self, id: &str) -> io::Result<Vec<Line>>; pub fn save_lines(..); pub fn notes(..); pub fn save_notes(..); pub fn draft(&self, id: &str) -> io::Result<Option<Draft>>; pub fn save_draft(&self, id: &str, draft: &Draft) -> io::Result<()>; pub fn remove(&self, id: &str) -> io::Result<()>; pub fn remove_sound(&self, id: &str) -> io::Result<u64>; pub fn recover(&self) -> Vec<String>; /* Recording и Transcribing: repair, State::Waiting; ни одной целой дорожки — Failed; один раз при запуске */ }
pub struct Draft { pub words: [Vec<Said>; 2], pub done: [f64; 2], pub skipped: u32 }        // готовые куски расшифровки; удаляется при State::Done
// merge.rs
pub struct Said { pub word: String, pub start: f64, pub end: f64 }
pub struct Line { pub who: Track, pub start: f64, pub end: f64, pub text: String, pub edited: bool }
pub fn meeting(mine: Vec<Said>, theirs: Vec<Said>) -> Vec<Line>;                           // drop_echo, group, по времени
pub fn solo(words: Vec<Said>) -> Vec<Line>;                                                // файл и заметка: одна дорожка, без drop_echo
// export.rs
pub enum Format { Txt, Md, Srt, Vtt, Docx, Json }
pub fn render(call: &Call, lines: &[Line], notes: &str, format: Format, lang: Lang) -> Vec<u8>;
```

- `TrackWriter::write`: место раньше конца файла — лишнее начало отрезается; позже — тишина. Меньше 0,2 с разницы не исправляется, иначе в речи будут щелчки. На диск — каждую секунду.
- Меняется и удаляется только своё, как в 4.4: номер записи проверяется, ссылка на месте папки — ошибка, посторонние файлы остаются.
- `Call`, `Line`, `Said` и `Draft` без `Debug`: в них речь и названия. `find` отдаёт отрывок простым текстом. JSON экспорта — свой вид, со старым `transcript.json` не совпадает.
- `shrink` сжимает с потерями, поэтому «Расшифровать заново» после него может дать чуть другой текст.
- DOCX — `zip` и свой XML, без тяжёлых библиотек. Слова в экспорте — на языке интерфейса (в старом были только английские).

- [ ] **Шаг 1.** Перенести из `test_merge.py` случаи `group`, `drop_echo`, `meeting`; `test_export.py` целиком; из `test_store.py` — номер, проверку папки, порядок, поиск по началу слова и кириллице, удаление. Случаи про собеседников пропустить, назвать в отчёте.
- [ ] **Шаг 2.** Свои до кода: процесс убит посреди записи (файл оборван на любом байте) — `recover` возвращает всё до него; пропуск 10 минут дописан тишиной, не занимая память; куски внахлёст; час дорожки читается кусками; диск не принимает запись — ошибка, записанное цело; `shrink` прерван — исходный файл цел; в `call.json` мусор — запись видна как `Failed`, а не пропадает.
- [ ] **Шаг 3.** Код. Коммит `calls: files, merging, export`.

### Задача 5.3. Когда записывать (logic)

**Файлы:** создать `crates/tyts-calls/src/{watch,quiet,apps}.rs`; изменить `crates/tyts-core/src/{settings,phrases}.rs`.

**Interfaces — даёт:**

```rust
pub struct MicUser { pub pid: u32, pub name: String, pub titles: Vec<String> }              // без Debug
pub struct Watch; impl Watch { pub fn step(&mut self, seen: &Seen) -> Act; pub fn answer(&mut self, record: bool, now: Instant) -> Act; }
pub struct Seen<'a> { pub users: Option<&'a [MicUser]>, pub now: Instant, pub mode: CallAuto, pub skip: &'a [String], pub blocked: Option<&'static str>, pub recording: Option<Began> }   // без Debug; users: None — система не ответила: ничего не начинать и не останавливать
pub enum Began { Itself, Person }                                                            // останавливается сама только Itself
pub enum Act { Nothing, Start { app: &'static str, title: Option<String> }, Ask { app, title }, Stop, Unask, Missed { app, why: String } }   // title: None — взять call_title
pub const KEEP: Duration;  /* 60 с */  pub const CALL_PROGRAMS: [&str; 9];  pub fn only_app(..) -> Option<&'static str>;   // название записи, начатой человеком
pub enum Quiet { Fine, Asks { left: u32 }, Stop }  pub fn quiet(last_heard: Instant, now: Instant) -> Quiet;
pub fn app_of(process: &str) -> Option<&'static str>;  pub fn call_title(app: Option<&str>, at: &Zoned, lang: Lang) -> String;
// settings.rs: callKey (пусто), callAuto: off | ask | record (off), callAutoSkip, callConsentSeen
```

- [ ] **Шаг 1.** Перенести все тесты `callwatch`, `callquiet`, `callapps`; `parseMicRegistry` не нужен: реестр читает platform.
- [ ] **Шаг 2.** Код и фразы `call.*`, `calls.*` страницы и панели на трёх языках; готовые переводы — из `reference/src/i18n`. `call.screenDetail` переписать: теперь это разрешение «Запись системного звука». Коммит `calls: when to record`.

### Задача 5.4. Расшифровка (speech)

**Файлы:** создать `crates/tyts-calls/src/transcribe.rs`; изменить `crates/tyts-calls/{Cargo.toml,src/lib.rs}`, `crates/tyts-speech/src/language.rs` (если нужно отдать паузы).

```rust
pub fn transcribe(calls: &Calls, id: &str, speech: &Speech, among: &[Lang], words: &[&str], right: impl Fn(&str) -> String, go_on: impl FnMut(f64) -> bool) -> Result<End, CallError>;   // right — исправления человека, на готовую реплику; go_on: доля 0..1, после каждого участка до 30 с; false — остановиться, продолжить можно потом
pub enum End { Done { skipped: u32 }, Stopped }
pub enum CallError { NoSound, Speech, Disk(io::ErrorKind) }
```

- Кусок до 5 минут кончается в паузе (`cut_at_silence`), слово не режется. Готовые куски сохраняются: после перезапуска работа идёт с последнего.
- Диктовка во время расшифровки обслуживается прямо внутри `go_on`, и он возвращает `true`: остановка отбрасывает незаконченный кусок, и частые фразы не дали бы работе сдвинуться. `false` — выход из Tyts или отмена.
- Исправления человека применяются, как в диктовке. Кусок с ошибкой модели пропускается и считается, остальное не теряется.
- Эхо: сначала слова (`drop_echo`). Если на синтезированном созвоне без наушников остаётся больше 2 % чужих слов, перенести `mute_echo` из `engine/asr.py` с `test_echo.py`.

- [ ] **Шаг 1.** Тесты до кода: разрез в паузе и без паузы; продолжение после остановки даёт тот же текст; пустая дорожка; одной дорожки нет.
- Пределы подавления эха, приняты 2026-12-31: очень тихий голос (десятая часть обычной громкости) и громкие колонки с тихим голосом теряют часть коротких ответов; громкость колонок изменилась посреди отрезка — до его конца может остаться чужое слово. Настоящая комната проверяется в 5.7.
- [ ] **Шаг 2.** С моделями, `#[ignore]`: созвон на 10 минут из синтезированной речи на трёх языках с эхом в микрофоне: все реплики на месте, стороны не перепутаны, начала слов с точностью до 0,5 с, концы — до 0,6 с (уточнено 2026-12-31: порядок реплик и показ времени берутся из начал).
- [ ] **Шаг 3.** Код. Замер: секунд на час созвона, память. Коммит `calls: transcription`.

### Задача 5.5. Запись и панель (ui)

**Файлы:** создать `crates/tyts-app/src/{call,callpanel}.rs`, `ui/callpanel.slint`; изменить `keys.rs`, `state.rs`, `main.rs`, `tray.rs`, `worker.rs`, `ui/app.slint`, `Cargo.toml`.

- Клавиша и строка в трее начинают и останавливают запись; `callAuto` спрашивает или начинает сама. Созвон, начатый человеком, сам не останавливается, кроме десяти минут тишины с вопросом.
- Панель — как в `webview/capture.ts`: точка, время, «Пауза», «Стоп», «Скрыть», одна строка под ними: что не так, тихо ли, «Скопировать фразу для чата». Место и поведение поверх окон — как у полоски диктовки.
- Нет одного источника — запись идёт с другим, и панель об этом говорит. Нет обоих — ошибка. Меньше 500 МБ на диске — отказ с объяснением; место кончилось — остановить и сохранить.
- Порядок важен (уточнено 2026-12-31): удаляется созвон, который пишется, — сначала остановить запись, потом `remove`. Сменился `callAuto` или началась запись — сразу `step`, иначе старый вопрос ещё ответит `Start`.
- Пауза: в файлы ничего не пишется, время стоит. Выход из Tyts во время записи спрашивает.
- Начатая сама и короче минуты — удаляется. После «Стоп» — очередь на расшифровку; при запуске `recover` и продолжение очереди.

- [ ] **Шаг 1.** Тесты решений без окон: все состояния панели; остановка во время начала; пауза и тишина; вторая запись не начинается; диктовка во время созвона.
- [ ] **Шаг 2.** Код, снимки панели в двух темах на трёх языках.
- [ ] **Шаг 3.** Вживую на Mac, до 60 с: запись синтезированной речи, `kill -9` посередине, запуск, запись расшифрована. Коммит `app: recording a call`.

### Задача 5.6. Страница «Созвоны» и кто держит микрофон (ui, platform)

**5.6а, platform.** `pub fn microphone_users() -> Option<Vec<(u32, String, Vec<String>)>>`: Mac 14.4+ — CoreAudio, как в `mic-mac.swift`, программа вместо её помощника, названия окон только с разрешением на экран, `None` на прежних; Windows — реестр напрямую, без `reg.exe`, и названия окон программы по её пути: иначе созвон в браузере там не узнать. Спрашивать раз в 5 с и только при включённом `callAuto` или пока идёт запись `Began::Itself`, в том числе на паузе Tyts: иначе её некому остановить. Коммит `platform: who holds the microphone`.

**5.6б, ui.** Файлы: создать `crates/tyts-app/src/calls.rs`, `ui/calls.slint`. Список с поиском; запись: название, имена сторон и текст правятся, заметки, щелчок по реплике играет звук с этого места, «Копировать», экспорт в шесть форматов, «Расшифровать заново», «Показать в папке», «Удалить» с вопросом и «удалить только звук». Раздел настроек: клавиша, `callAuto`, программы. Час созвона (до 1500 реплик) листается без задержек: рисуются только видимые строки. Коммит `app: the calls page`.

### Задача 5.7. Созвон на 60 минут (platform)

- [ ] На Mac владельца, без его участия: 60 минут синтезированного созвона через подставной источник в отдельной папке `TYTS_RS_HOME`. Потерь нет: длина дорожек ±1 с, все реплики на месте. Память и процессор во время записи, время и пик памяти расшифровки, место на диске.
- [ ] То же 10 минут настоящим звуком компьютера, когда Mac свободен; звук динамиков владельцу не мешает, иначе отложить и написать.
- [ ] Сборка dmg и установщика, размер. Числа — в `docs/board.md`. Чего не проверили на Windows — список для владельца.

**Мера:** потерь нет; память при записи до 80 МБ; час расшифровывается до 10 минут на M1.

### Задача 5.8. Свои файлы и голосовые заметки (speech, ui; после 5.7)

**5.8а, speech.** Файл: создать `crates/tyts-calls/src/media.rs`.

```rust
pub fn import(file: &Path, to: &mut TrackWriter, go_on: impl FnMut(f64) -> bool) -> Result<Duration, MediaError>;   // первая звуковая дорожка → 16 кГц, моно
pub enum MediaError { NoSound, Unknown, Broken { after: Duration }, Cancelled, Disk(io::ErrorKind) }                  // без имени файла
```

- Разбор — `symphonia` (MPL-2.0), только нужные возможности: wav, mp3, aac, alac, flac, vorbis, mp4, mkv/webm, ogg. **Opus в нём нет**, а это голосовые Telegram и записи старого Tyts: найти декодер на Rust с подходящей лицензией и сверить его на своих файлах. Не нашлось — остановиться и написать ведущему, что есть.
- Старый Tyts брал ещё `.avi` и `.wma`. Не читаются — ошибка `Unknown` и строка в отчёте для владельца.
- Час видео не держится в памяти. Обрыв посередине: всё до него расшифровывается, человек об этом узнаёт. Исходный файл только читается.

**5.8б, ui.** Страница «Созвоны»: «Выбрать файл», перетаскивание в окно, несколько файлов встают в очередь; «Записать заметку» — время, уровень, «Отмена», «Остановить и расшифровать», красная точка в трее. Заметка пишется на диск, как созвон, и переживает падение. Во время созвона заметка не начинается, диктовка работает.

- [ ] Тесты до кода: каждый формат на синтезированной речи (файлы делает тест или `afconvert`); видео без звука; переименованный текстовый файл; обрыв; отмена; 5.1 и 8 кГц.
- [ ] Вживую на Mac: файл каждого вида, заметка на 30 секунд. Коммиты `calls: the person's own files`, `app: files and voice notes`.
