# Этап 3. Раскладка: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

Статус: **принят ведущим 2026-12-30** по поручению владельца «доведи перенос до финиша, меня зови только по очень важным функциям». Отличия от старого Tyts перечислены ниже, владелец может их поменять.

**Цель:** клавиша переключает раскладку, слово в чужой раскладке исправляется само или по клавише, Tyts учится на исправлениях. На Mac и Windows.

**Устройство:** решения — чистый код в новом крейте `tyts-layout`, с тестами старого Tyts. `tyts-platform` даёт раскладки системы, окно впереди, вопрос о поле пароля и печать. `tyts-app` соединяет их в потоке перехвата.

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`, «Потоки» и «Правила». **Откуда:** `reference/src/{layoutfix,typist,learning}.ts` с тестами, `kbd-worker.ts`, `winkbd.ts`, `kbdmac*.ts`, `build/kbd-mac.swift`, `field-worker.ts`, `uia.ts`; причины — `reference/docs/history.md`.

## Общие условия

- На событие клавиатуры — до 5 мс, без файлов, замков, ожидания и вопросов к другим программам. Долгое узнаётся в другом потоке заранее или после ответа перехвата.
- Любой сбой пропускает ввод к программе. Клавиши, задержанные на время исправления, возвращаются всегда, по порядку, не позже чем через 500 мс.
- В поле пароля слово не исправляется само и ничему не учит. Поле не ответило за 300 мс: исправляем, но не учимся.
- Набранное живёт только в памяти, до 500 нажатий. В журналах и ошибках — количества. В `learning.json` — слова, которые Tyts выучил; слова на пути к этому — только солёный отпечаток.
- Своих клавиш по умолчанию нет, исправление само по себе выключено: новый Tyts не спорит со старым.
- Память: списки только тех языков, между которыми идёт переключение, до 3 МБ на язык; исправление выключено и клавиши нет — списки не загружены. Простой вместе с ними — до 50 МБ.
- Списки слов — CC BY-SA 4.0: файлы без изменений, строка в `NOTICE`.

## Что отличается от старого Tyts

- **Нет значка раскладки у курсора и в трее, нет звуков** переключения и исправления. Понадобятся — добавим отдельной задачей.
- **Правила для программ** — только список, где Tyts не исправляет и не переключает. Своей раскладки у программы нет.
- **Буквой считается то, что считает std Rust**, без огласовок иврита и арабского. От старого `\p{L}` это отличается на знаках, которых нет на клавишах: «Ⅳ», «Ⓜ», U+08F0. Слово с ними не исправляется. «ß» с Caps Lock остаётся «ß».
- Меню на одной клавише, полоска у выделения и переписывание в стиле не переносятся (их нет в проекте); их случаи в `typist.test.ts` пропускаются, каждый назван в отчёте.

## На что смотреть

- Быстрый набор обгоняет исправление: буквы не теряются и не меняются местами (3.2, 3.5).
- Программа не приняла раскладку (Chromium): следующее слово исправляется, а не считается верным (3.2).
- Человек нажал ⌘ или щёлкнул мышью, пока исправление ждёт: ничего не стирается в другом месте (3.2, 3.5).
- Одновременно включён старый Tyts или другой переключатель: чужие нажатия не ломают слово и не зацикливаются (3.2, 3.3).
- Система без одной из раскладок, раскладка без списка слов: клавиша всё равно переключает (3.1, 3.2).

---

### Задача 3.1. Слова и выбор раскладки (logic)

**Файлы:** создать `crates/tyts-layout/{Cargo.toml,src/lib.rs,src/table.rs,src/lexicon.rs,src/fix.rs}`, `assets/layout/*.txt` (десять файлов из `reference/media/layout/`), строка в `NOTICE` — ведущий.

**Interfaces — даёт:**

```rust
pub struct Stroke { pub vk: u16, pub shift: bool, pub caps: bool, pub layout: u16 }   // layout — номер в наборе Keyboard
pub struct KeyTable { /* (vk, shift) ↔ char */ }
impl KeyTable { pub fn new(keys: impl IntoIterator<Item = ((u16, bool), char)>) -> KeyTable; pub fn char_of(&self, vk: u16, shift: bool, caps: bool) -> Option<char>; pub fn key_of(&self, c: char) -> Option<(u16, bool)>; }
pub struct Lexicon { /* одна строка со словами, отсортированный указатель, места, тройки букв; слова человека отдельно */ }
impl Lexicon { pub fn new(words: String) -> Lexicon; pub fn rank(&self, word: &str) -> Option<u32>; /* и без апострофа */ pub fn plausibility(&self, word: &str) -> f64; pub fn set_own(&mut self, words: &[String]); pub fn add_own(&mut self, word: &str); pub fn is_own(&self, word: &str) -> bool; }
pub struct Reading { pub layout: u16, pub lang: String, pub text: String }
pub fn choose_fix(..) / best_layout(..) / meant_there(..) / words_meant(..) / learnable(..) / case_slip(..) / source_layout(..) / convert_text(..) / type_in(..) / next_layout(..) / layouts_after(..)   // как в layoutfix.ts; списки — &HashMap<String, Lexicon>, mine не передаётся: есть is_own
```

- [ ] **Шаг 1.** Перенести все тесты `layoutfix.test.ts` и `layouts.fixture.ts`; имена на английском по смыслу старых.
- [ ] **Шаг 2.** `Lexicon` без отдельной строки на слово. Тест: порядок, повторы, `own` поверх списка и возврат к прежнему. Проверка `--release` на настоящих файлах: память одного языка до 3 МБ, загрузка до 100 мс, `choose_fix` с тремя языками до 0,2 мс; числа в отчёт.
- [ ] **Шаг 3.** Код. Регулярные выражения не нужны: проверки посимвольные. Коммит `layout: word lists and the choice of a layout`.

### Задача 3.2. Набор и исправление: `Typist` (logic)

**Файлы:** создать `crates/tyts-layout/src/typist.rs` (можно разделить: `run.rs`, `fixkey.rs`, `learn.rs`), `tests/`.

**Interfaces — даёт:**

```rust
/// Что видно без ожидания; два исполнения: система и поле для тестов.
pub trait Desk {
    fn front(&self) -> Front;                 // { window: u64, program: String } — имя программы строчными
    fn layout(&self) -> Option<u16>;          // раскладка окна впереди
    fn caps(&self) -> bool;
    fn full_screen(&self) -> bool;
}
pub struct Keyboard { pub id: String, pub lang: String, pub table: KeyTable }
pub struct Rules { pub auto_fix: bool, pub two_caps: bool, pub caps_lock: bool, pub keep_caps: bool, pub on_pause: bool, pub learn: bool, pub quiet_full_screen: bool, pub left_out: Vec<String>, pub keep: Vec<String>, pub cycle: Vec<String>, pub languages: Vec<String> }
pub enum Press { Key(u16), Text(String), Again { vk: u16, down: bool }, CapsLock }
pub enum Do {
    Switch { window: u64, to: u16 },
    Press(Vec<Press>),                         // пусто — одна метка
    AskField(u32),                             // номер вопроса; ответ — field()
    Later,                                     // позвать due(), когда перехват ответил
    ConvertSelection { cycle: Vec<u16>, now: Option<u16> },   // что во что — convert_selection(); ответ — converted()
    Tell(Told),
}
pub enum Told { Kept(String), FixedByHand(Learned), Tally { hash: String, count: u32, word: Option<Learned> }, Unlearn(String), NotLearned, SwitchIgnored }
pub struct Learned { pub word: String, pub lang: String }
pub struct Known { pub always: Vec<Learned>, pub words: Vec<Learned>, pub tally: HashMap<String, u32>, pub salt: String }
pub fn convert_selection(text: &str, keyboards: &[Keyboard], cycle: &[u16], now: Option<u16>) -> Option<(String, u16)>;   // для приложения
pub enum Field { Password, Plain, Unknown }
pub enum Pointer { LeftDown, LeftUp, Other }

impl Typist {
    pub fn configure(&mut self, keyboards: Vec<Keyboard>, rules: Rules, known: Known) -> Vec<Do>;   // раскладки сменились — сначала как forget()
    pub fn set_lexicons(&mut self, lexicons: Vec<(String, Lexicon)>) -> Vec<Do>;
    pub fn holding(&self, replayed: bool) -> bool;   // исправление в пути: клавиши идут в очередь, раньше Matcher
    pub fn key(&mut self, vk: u16, down: bool, replayed: bool, at_ms: u64, desk: &impl Desk) -> (Verdict, Vec<Do>);
    pub fn foreign_key(&mut self, vk: u16, down: bool, at_ms: u64) -> Vec<Do>;
    pub fn pointer(&mut self, p: Pointer, x: i32, y: i32, at_ms: u64) -> Vec<Do>;
    pub fn switch(&mut self, to: Option<u16>, at_ms: u64, desk: &impl Desk) -> Vec<Do>;   // None — следующая
    pub fn unswitch(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do>;                 // второе нажатие двойного Ctrl отменяет переключение
    pub fn fix(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do>;
    pub fn field(&mut self, ask: u32, answer: Field, at_ms: u64) -> Vec<Do>;
    pub fn converted(&mut self, to: Option<u16>, selected: bool, at_ms: u64, desk: &impl Desk) -> Vec<Do>;
    pub fn due(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do>;
    pub fn pressed(&mut self, at_ms: u64) -> Vec<Do>;                  // Press целиком в потоке ввода: HookEvent::Typed
    pub fn tick(&mut self, at_ms: u64, desk: &impl Desk) -> Vec<Do>;                      // раз в 100 мс
    pub fn forget(&mut self) -> Vec<Do>;       // перехват начат заново, Tyts на паузе: задержанное вернуть
}
```

`holding()` остаётся `true`, пока не пришёл `pressed()`: иначе нажатие человека обгонит стирание. Нет `pressed()` или `due()` — клавиши отпускаются, в сумме не позже 500 мс. Пока отданное раньше не напечатано, новое исправление не решается; метка потеряна — через 5 с. `at_ms` — часы перехвата. У `Do`, `Press`, `Told`, `Learned`, `Known` нет `Debug`: там слова человека. О поле пароля спрашиваем, пока слово набирается; нет ответа «обычное» — не запоминается ничего, даже отпечаток. В программе из `left_out` нет исправления само, переключения и обучения; клавиша исправления работает.

Клавиши самого Tyts распознаёт `Matcher` из `tyts-core`: `Typist` получает только то, что он пропустил, и действия `switch`, `fix`.

- [ ] **Шаг 1.** Перенести `Desk` из `typist.test.ts` и случаи разделов: fixing as one types; short words, apostrophes and three layouts; the fix key; learning; the switch key; the layout and Caps Lock; `kbdmac-typist.test.ts`. Не переносятся: стили, меню, полоска, значок, звуки, ожидание клавиши в поле (это `Listener`), клавиши главного процесса (это `Matcher`): список в отчёт.
- [ ] **Шаг 2.** Свои случаи: ответ о поле не пришёл → задержанные клавиши вернулись по порядку; `forget` посреди исправления → то же; щелчок или другое окно впереди, пока исправление ждёт → не стирать, вернуть клавиши; случайный набор в 10 000 нажатий тремя раскладками с задержками: без исправления текст поля равен набранному, с ним не пропала ни одна клавиша.
- [ ] **Шаг 3.** Код. `key` с тремя языками — до 1 мс в `--release` на каждом нажатии; число в отчёт. Коммит `layout: the typist`.

### Задача 3.3. Раскладки, окно впереди, поле пароля (platform)

**Файлы:** создать `crates/tyts-platform/src/{keyboards,field}.rs`, `mac/{keyboards,field}.rs`, `win/{keyboards,field}.rs`; изменить `lib.rs`, `mac/hook.rs`, `win/hook.rs`, `Cargo.toml`.

**Interfaces — даёт:**

```rust
pub struct SystemKeyboard { pub id: String, pub name: String, pub lang: String, pub keys: Vec<((u16, bool), char)> }
pub fn keyboards() -> Vec<SystemKeyboard>;                  // главный поток
pub struct Desktop;                                         // дёшево, из потока перехвата: последнее известное состояние
impl Desktop { pub fn start(changed: impl Fn() + Send + 'static) -> Desktop; pub fn front(&self) -> (u64, String); pub fn keyboard(&self) -> Option<String>; pub fn caps(&self) -> bool; pub fn full_screen(&self) -> bool; pub fn switch_to(&self, window: u64, id: &str); }
pub enum FieldKind { Password, Plain, Unknown }
pub fn ask_field(answered: impl FnOnce(FieldKind) + Send + 'static);   // свой поток
// HookEvent: добавляются Replayed { input, at_ms } (своё повторённое нажатие человека), Foreign { vk, down, at_ms }, Pointer { kind, x, y, at_ms }, Typed { at_ms } (метка в конце press: перехват её съедает)
```

- `Desktop::start` зовётся из главного потока; `changed` — изменился список раскладок. На Mac `window` — номер процесса. `Replayed` можно задержать ответом `Take`; у `Foreign`, `Pointer`, `Typed` ответ не важен. `Pointer`: левая нажата, левая отпущена, другая; колесо не приходит.
- Метки свои, не те, что у старого Tyts: 0x2b7a печать, 0x2b7b повтор, 0x2b7c вставка, 0x2b7d `Typed`. Исправление старого Tyts приходит как `Foreign`.
- Опрос полного экрана и Caps Lock — в своём потоке и только при включённой раскладке.
- Mac: функции TIS зовутся только из главного потока, иначе система роняет программу; поток перехвата читает запомненное, оно обновляется по уведомлениям `kTISNotifySelectedKeyboardInputSourceChanged` и `…EnabledKeyboardInputSourcesChanged`. Поле пароля: `IsSecureEventInputEnabled` или `AXSecureTextField`.
- Windows: `switch_to` просит и окно с фокусом, и рамку (`winkbd.ts switchLayout`); полный экран — по `quietFor`; пароль — UI Automation, поток с COM.

- [ ] **Шаг 1.** Тесты: таблицы настоящих раскладок системы (US и, если есть, русская и украинская: буквы на своих местах, мёртвые клавиши пропущены); `quietFor` из `winkbd.quiet.test.ts`; язык из кода раскладки. Вживую на Mac: своё окно с обычным и парольным полем; раскладка после пробы прежняя.
- [ ] **Шаг 2.** Код. Чтение `Desktop` — до 0,2 мс, число в отчёт. Коммит `platform: layouts, the window in front, password fields`.

### Задача 3.4. Печать исправления и выделение (platform)

**Файлы:** создать `crates/tyts-platform/src/typing.rs`, `mac/typing.rs`, `win/typing.rs`; изменить `paste.rs`, `mac/paste.rs`, `win/paste.rs`, `examples/`.

**Interfaces — даёт:**

```rust
pub enum Stroke { Key(u16), Text(String), Again { vk: u16, down: bool }, CapsLock }
pub fn press(keys: &[Stroke]) -> Result<(), TypeError>;     // NotAllowed, System(i32)
impl Paster { pub fn selection(&self) -> Result<Option<String>, PasteError>; pub fn replace_selection(&self, text: &str) -> Result<bool, PasteError>; }  // true: новый текст снова выделен
```

- Каждый `press`, и пустой тоже, заканчивается событием-пустышкой со своей меткой: перехват съедает его и сообщает `Typed`. Так всё, что стояло в потоке раньше, уже увидено.
- Свои нажатия несут метку Tyts, повторённые — метку повтора: первые перехват не слышит, вторые приходят как `Replayed`.
- `selection` копирует через `ClipboardGuard` (`claim`): буфер возвращается; ничего не выделено — `None`.
- Уточнено 2026-12-31. На Windows поле, которое не ответило на Ctrl+C за 0,6 с, читается через UI Automation, как в старом Tyts (`main.ts:119`). Между `selection` и `replace_selection` впереди оказалось другое окно (на Mac — другая программа): `PasteError::Moved`, ничего не вставлено.
- `true` у `replace_selection` значит «клавиши выделения посланы»: что программа выделила, узнать нельзя. `press` не зовётся из потока перехвата, методы `Paster` — ещё и из главного.

- [ ] **Шаг 1.** Тесты: порядок и метки событий; текст с символами вне BMP. В своём окне: стереть 6, напечатать «привет», повторить две клавиши — поле верное; выделение заменено, буфер прежний. Windows — в CI.
- [ ] **Шаг 2.** Код. Коммит `platform: typing a fix`.

Предел, известный и принятый: ⌘ или Ctrl, нажатые и отпущенные между двумя взглядами потока (обычно 10 мс), не видны. Если компьютер так занят, что взгляд опаздывает на время короткого нажатия, копия человека сойдёт за выделение, и вернётся прежний буфер.

### Задача 3.5. Обучение и настройки (logic)

**Файлы:** создать `crates/tyts-layout/src/learning.rs`; изменить `tyts-core/src/{settings,phrases,paths,oldtyts}.rs`.

**Interfaces — даёт:**

```rust
pub struct Learning { /* learning.json: salt, fixedOnce, alwaysFix, myWords, tally — вид файла как в старом Tyts */ }
impl Learning { pub fn load(file: PathBuf, today: i64) -> (Learning, Option<LoadProblem>); pub fn hear(&mut self, told: &Told, keep: &mut Vec<String>, today: i64) -> bool; /* true: изменились слова для Typist или keep */ pub fn known(&self) -> Known; pub fn remove(..); pub fn forget_all(&mut self); pub fn save(&mut self) -> io::Result<()>; }
// settings.rs: switchKey, fixKey, layoutKeys, layouts, autoFix (false), fixTwoCaps, fixCapsLock (true), keepCaps (false), fixOnPause (false), learn (true), keepWords, leftOut, quietFullScreen (true)
```

- [ ] **Шаг 1.** Перенести `learning.test.ts` (кроме резервной копии); испорченный файл → `.broken`, ничего не затёрто; запись через `write_whole`. Чтение `keepWords` и `learning.json` старого Tyts — только на чтение.
- [ ] **Шаг 2.** Код и фразы страницы «Раскладка» на трёх языках (готовые переводы из `reference/src/i18n`). Коммит `layout: what it learns`.

### Задача 3.6. Соединение и страница «Раскладка» (ui)

**Файлы:** создать `crates/tyts-app/src/layout.rs`, `ui/layout.slint`; изменить `keys.rs`, `state.rs`, `main.rs`, `window.rs`, `ui/app.slint`, `Cargo.toml`; списки слов в пакетах — `packaging/` (platform, вместе с 3.7).

- В потоке перехвата: `holding(replayed)` → сразу `key()`; иначе `Matcher`; он не ответил `Take` → сначала `key()`, потом действия `Matcher`. На отпускание `key()` может ответить `Take` и вернуть его через `Press`: выполнить.
- Исправление выдаёт только `due()`, который исполнитель зовёт прямо перед печатью; срок вышел — вместо исправления возвращаются клавиши. Что вернул `due()`, исполнитель делает сразу, раньше остального в очереди.
- Печать не вернулась за 2 с: приложение выключает исправление до её возврата и зовёт `forget()`; клавиши идут мимо `Typist`. Пока ввод идёт мимо, приложение помнит нажатые клавиши; исполнитель вернулся и допечатал — отпускает те, что нажал через `Again`, а человек уже не держит. Тест с замершим исполнителем.
- `save()` обученного — сразу после `true` от `hear`, иначе раз в 5 с и при выходе. Перенос слов и программ из старого Tyts — по кнопке, с количеством. `Do` исполняет другой поток: печать не должна ждать ответа перехвата, на который сама приходит.
- Пауза, запись клавиши в окне, `Restarted` → `forget()`: клавиши человека возвращаются.
- Shift+клавиша исправления сразу после выделения с Shift работает, как в старом Tyts: `Matcher` сверяет модификаторы точно, поэтому привязать и этот вариант. Второе нажатие двойного Ctrl зовёт `unswitch`.
- Паника в `Typist` не отключает клавиатуру: ввод идёт мимо, исправление выключается до перезапуска, об этом видно в настройках.

- [ ] **Шаг 1.** Тесты `Listener` с настоящими `Matcher` и `Typist`: клавиша переключения не доходит до программы; слово исправлено, очередь вернулась; `Replayed` не попадает в очередь второй раз, кроме случая, когда возвращённая клавиша сама начала новое исправление: тогда следующие возвращённые встают впереди свежих; пауза посреди исправления.
- [ ] **Шаг 2.** Страница: исправление само; клавиши переключения, исправления и каждой раскладки; через какие раскладки идти; слова, которые не трогать; чему научился, с удалением и «Забыть всё»; программы-исключения. Снимки в двух темах на трёх языках. Старый Tyts исправляет сам (`autoFix` в его настройках) → напоминание.
- [ ] **Шаг 3.** Вживую на Mac в своём окне, при простое: `ghbdtn ` → «привет », клавиша исправления туда и обратно, поле пароля, быстрый набор 20 знаков в секунду без потерь. Коммит `app: layouts`.

### Задача 3.7. Замер и сборка (platform)

- [ ] Память в простое со списками трёх языков (до 50 МБ); задержка перехвата: 95-й процентиль и худшая (до 5 мс); размер установщиков; CI на двух системах. Списки слов в пакетах Mac и Windows. Коммит `packaging: word lists`.

**Ворота этапа:** перенесённые тесты проходят; старый Tyts с выключенным исправлением рядом не мешает. Дневная проверка владельца — вместе с пробой диктовки.
