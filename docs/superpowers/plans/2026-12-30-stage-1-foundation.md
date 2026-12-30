# Этап 1. Основа: план

> **Агентам:** обязательный навык — superpowers:subagent-driven-development (или superpowers:executing-plans). Шаги отмечаются галочками.

**Цель:** Tyts живёт в трее на Mac и Windows, открывает настройки на трёх языках и слышит свои клавиши.

**Устройство:** чистые данные и решения — в `tyts-core`, системные вызовы — в новом `tyts-platform` за одним договором, окна — в `tyts-app`.

**Технологии:** Rust 1.101, Slint 1.19.1 (winit, программный рендерер), tray-icon 0.29, serde_json, objc2 0.6, windows 0.101.

**Проект:** `docs/superpowers/specs/2026-12-30-tyts-rs-design.md`

## Общие условия

- Клавиши на обеих системах — в кодах Windows (VK), как в старом Tyts.
- Папка данных: `%APPDATA%\Tyts RS`, `~/Library/Application Support/Tyts RS`; `TYTS_RS_HOME` важнее.
- Память в простое с закрытыми окнами — до 50 МБ.
- Своих клавиш по умолчанию нет.

## На что смотреть

- Испорченный `settings.json`: программа запускается, старый файл цел рядом (1.1).
- Настройки от более новой версии: неизвестные поля не пропадают при записи (1.1).
- Клавиша отпущена, пока перехвата не было (сон, экран блокировки): модификатор не «залипает» (1.2).
- На Mac нет разрешения «Универсальный доступ»: Tyts говорит об этом, а не молчит (1.4, 1.6).
- Второй запуск: открывается окно уже работающего Tyts (1.6).

---

### Задача 1.1. Настройки и папка данных

**Файлы:** создать `crates/tyts-core/src/settings.rs`, `crates/tyts-core/src/paths.rs`; изменить `lib.rs`, `Cargo.toml` (serde, serde_json).

**Interfaces — даёт:**

```rust
pub enum Theme { System, Light, Dark }            // в JSON: "system" | "light" | "dark"
pub struct Settings {
    pub ui_language: Lang,                         // En
    pub native: String,                            // "uk"; код: у перевода и раскладки языков больше, чем в Lang
    pub languages: Vec<String>,                    // "en", "ru", "uk"
    pub theme: Theme,                              // System
    pub window_key: String,                        // ""
    pub pause_key: String,                         // ""
    /* неизвестные поля: serde(flatten) */
}
impl Settings {
    pub fn load(file: &Path) -> (Settings, Option<LoadProblem>);
    pub fn save(&self, file: &Path) -> std::io::Result<()>;
}
pub enum LoadProblem { Broken { kept: PathBuf }, Unreadable(std::io::Error) }
pub fn data_dir() -> Option<PathBuf>;
```

- [ ] **Шаг 1.** Тесты: нет файла → значения по умолчанию, `None`; `{` → значения по умолчанию, `Broken`, исходные байты лежат в `settings.json.broken`; неверное значение одного поля (`"theme": "blue"`) → по умолчанию только оно, остальные сохранены; `{"future": 1}` после `load` и `save` содержит `future`; `Unreadable` → `save` не вызывается сам и файл не тронут.
- [ ] **Шаг 2.** Тесты падают. **Шаг 3.** Написать; `save` пишет `settings.json.new`, `sync_all`, `rename`. **Шаг 4.** `cargo test -p tyts-core` проходит. **Шаг 5.** Коммит `core: settings`.

### Задача 1.2. Запись клавиш и их распознавание

**Файлы:** создать `crates/tyts-core/src/hotkey.rs`, `crates/tyts-core/src/matcher.rs`.

**Interfaces — даёт:**

```rust
pub enum Mod { Control, Alt, Shift, Super }       // в этом порядке
pub enum Side { Back, Forward }
pub enum Hotkey { Tap(u16), Double(u16), Chord(Vec<Mod>), Key { mods: Vec<Mod>, vk: u16 }, Mouse { mods: Vec<Mod>, button: Side }, CopyTwice }
impl Hotkey { pub fn parse(s: &str) -> Option<Hotkey>; pub fn label(&self, mac: bool, lang: Lang) -> String; } // + Display, обратный к parse: так клавиша хранится в настройках
pub enum Input { Key { vk: u16, down: bool }, Mouse { button: Side, down: bool }, OtherMouse }
pub enum Verdict { Pass, Take, Mask }              // Mask: пропустить и послать пустую клавишу, чтобы Alt или Win не открыли меню
pub enum Edge { Pressed, Released, Cancelled }     // Cancelled: удержанный модификатор оказался частью сочетания
pub struct Binding<A> { pub action: A, pub hotkey: Hotkey, pub hold: bool } // hold: действию нужны нажатие и отпускание
pub struct Matcher<A> { /* */ }
impl<A: Copy + PartialEq> Matcher<A> {
    pub fn new(keys: Vec<Binding<A>>) -> Matcher<A>;
    pub fn feed(&mut self, input: Input, at_ms: u64) -> (Verdict, Vec<(A, Edge)>); // одно событие может отменить удержание и нажать другую клавишу
    pub fn reset(&mut self);                       // после сна или пропавшего перехвата; Released уже не придёт, удержанное действие завершает вызывающий
}
#[derive(Default)] pub struct Recorder { /* запись новой клавиши в настройках */ }
impl Recorder { pub fn feed(&mut self, input: Input, at_ms: u64) -> Option<Hotkey>; pub fn holding(&self) -> bool; pub fn copied_at(&self) -> Option<u64>; } // holding: Esc без удержанных клавиш отменяет запись; copied_at: когда нажато первое C из Control+C*2, пока ждём второе
```

- [ ] **Шаг 1.** Перенести все случаи `parseHotkey`, `hotkeyLabel` и `HotkeyRecorder` из `src/hotkey.test.ts` старого Tyts, кроме `isAccelerator` и `pageCode`. `Double` — второй тап не позже 400 мс.
- [ ] **Шаг 2.** Тесты `Matcher`:
  - `Control+Alt+T`: нажатие T → `Take`, `Pressed`; автоповтор T → `Take`, без действия; отпускание T → `Take`, `Released`; отпускание модификаторов → `Pass`.
  - Тап `LeftControl`, `hold: false`: вниз → ничего, вверх → `Pressed`; вниз, C, вверх → ничего. Всегда `Pass`.
  - Тап `RightAlt`, `hold: true` (диктовка удержанием): вниз → `Pressed` сразу; вверх → `Released` и `Mask`; вниз, C → `Cancelled`, вверх → ничего. Случаи взять из `onModifierDown` в `reference/src/typist.ts` и его тестов.
  - Тап `LeftAlt` и `LeftSuper`, `hold: false`: на отпускании `Mask`.
  - `LeftControl*2`: через 300 мс срабатывает, через 500 мс нет.
  - `Control+C*2`: два нажатия C при удержанном Control за 400 мс → `Pressed`, всегда `Pass`: копирование работает.
  - Control нажат, `reset()`, затем T при `Control+T` → `Pass`, без действия.
- [ ] **Шаг 3.** Падают → написать → `cargo test -p tyts-core` проходит. Коммит `core: hotkeys`.

### Задача 1.3. Фразы на трёх языках

**Файлы:** создать `crates/tyts-core/src/phrases.rs`.

**Interfaces — даёт:** `pub fn phrase(key: &str, lang: Lang) -> Option<&'static str>` и `pub fn keys() -> impl Iterator<Item = &'static str>`. Таблицу строит макрос `phrases! { "tray.open" { en: "…", uk: "…", ru: "…" } … }`: пропущенный язык не собирается.

- [ ] **Шаг 1.** Тесты: ключи не повторяются; ни одна строка не пустая; подстановки `{name}` одинаковы во всех трёх языках; неизвестный ключ → `None`.
- [ ] **Шаг 2.** Перенести из `src/i18n/{en,uk,ru}.ts` фразы трея (открыть, пауза, продолжить, выйти), страниц «Общие» и «Клавиши», разрешения Mac и «Tyts уже запущен». Коммит `core: phrases in three languages`.

### Задача 1.4. Договор tyts-platform и перехват на Mac

**Файлы:** создать `crates/tyts-platform/Cargo.toml`, `src/lib.rs`, `src/mac/{mod,hook,keycodes,access}.rs`, `src/win/mod.rs`, `examples/keys.rs`.

**Interfaces — берёт:** `Input`, `Verdict` из 1.2. **Даёт:**

```rust
pub struct Hook { /* Drop останавливает поток и снимает перехват */ }
impl Hook { pub fn start(handler: impl FnMut(HookEvent) -> Verdict + Send + 'static) -> Result<Hook, HookError>; }
pub enum HookEvent { Input { input: Input, at_ms: u64 }, Restarted } // Restarted: события могли пропасть → Matcher::reset
pub enum HookError { NotAllowed, System(i32) }
pub enum Permission { Accessibility, Microphone, ScreenRecording }
pub enum Access { Allowed, Denied, NotAsked }
pub fn access(p: Permission) -> Access;           // Windows: Allowed, кроме микрофона
pub fn open_access_settings(p: Permission);
```

- [ ] **Шаг 1.** Прочитать `build/kbd-mac.swift` и `src/kbdmac.ts` старого Tyts. Тест `keycodes`: коды Mac ↔ VK туда и обратно для букв, цифр, F1–F20, стрелок и восьми модификаторов; `0x00` → `0x41`.
- [ ] **Шаг 2.** Написать перехват на `CGEventTap` в своём потоке с `CFRunLoop`. `tapDisabledByTimeout` и `tapDisabledByUserInput` → включить снова и послать `Restarted`. События, посланные самим Tyts, помечены полем `eventSourceUserData` и проходят мимо. `Mask` на Mac равен `Pass`. Паника в обработчике ловится, событие проходит. `win/mod.rs` пока возвращает `HookError::System(0)`.
- [ ] **Шаг 3.** `examples/keys.rs` печатает VK нажатых клавиш 20 секунд и забирает F8. Проверить вживую: буквы проходят, F8 не доходит, без разрешения ответ `NotAllowed`. Коммит `platform: the key hook on a Mac`.

### Задача 1.5. Перехват на Windows

**Файлы:** создать `crates/tyts-platform/src/win/{hook,access}.rs`; изменить `src/win/mod.rs`, `Cargo.toml`.

**Interfaces:** те же, что в 1.4; `lib.rs` не меняется.

- [ ] **Шаг 1.** Прочитать `src/kbd-worker.ts` и `src/winkbd.ts`. `Mask` посылает VK `0xE8` до отпускания модификатора. Написать `WH_KEYBOARD_LL` и `WH_MOUSE_LL` в потоке со своим `GetMessageW`; остановка — `PostThreadMessageW(WM_QUIT)` и `join`. Свои события узнаются по `dwExtraInfo` = `0x2a7a`, `0x2a7b`, `0x2a7c`. Выдуманный системой левый Ctrl у AltGr (скан `0x21d`) и события чужих программ в `Input` не попадают: `Matcher` их не отличит. После пробуждения и разблокировки экрана — `Restarted`. Принятое ограничение — потерянное отпускание забранной клавиши:
  - Когда: её отпустили над окном администратора или на защищённом экране, либо отпускание забрал чужой перехватчик. Windows об этом не сообщает и забранную клавишу нажатой не показывает.
  - Если после неё другую клавишу не нажимали, она считается отпущенной, когда молчит больше 2 с; проверяется это на следующем событии клавиатуры или мыши, таймера нет. Нажатие той же клавиши раньше этого срока считается автоповтором: оно и его повторы пропадают до отпускания.
  - Если до обнаружения потери нажали другую клавишу, срок перестаёт действовать. Состояние может сохраняться бессрочно. Оно сбрасывается при получении отпускания этой клавиши, при её новом нажатии, если Windows не показывает её нажатой, или при `Restarted`. В случае нового нажатия сначала передаётся пропущенное отпускание. Так сохраняется настоящее долгое удержание. Каждая потерянная клавиша очищается отдельно, `Restarted` сбрасывает все сразу.
  - Пока она считается удержанной, не приходит `Released` её действия и не начинаются одиночные и двойные нажатия модификаторов, сочетания из одних модификаторов и удержания на модификаторе.
  - Этап 2: диктовка с удержанием не должна полагаться только на `Released`, у записи нужен свой предел.
- [ ] **Шаг 2.** Тест на Windows в CI: `Hook::start`, `SendInput` клавиши F24, обработчик получил её вниз и вверх за 2 с, `drop` завершился за 1 с. Если в CI нет рабочего стола для ввода, тест `#[ignore]` с этой причиной, а проверка уходит в список владельца.
- [ ] **Шаг 3.** Список ручной проверки на Windows — в отчёт. Коммит `platform: the key hook on Windows`.

### Задача 1.6. Трей, окно, одна копия

**Файлы:** создать `crates/tyts-app/src/{tray,window,single,keys}.rs`, `ui/{theme,widgets,general,keys}.slint`, `assets/`; изменить `main.rs`, `ui/app.slint`, `Cargo.toml`.

**Interfaces — берёт:** `Settings`, `data_dir`, `Matcher`, `Recorder`, `phrase`, `Hook`, `access`. **Даёт:** `enum Action { OpenWindow, Pause }` — сюда этапы 2–5 добавляют свои действия.

- [ ] **Шаг 1.** Тест: каждый ключ `T.t("…")` в `ui/*.slint` есть в `phrases::keys()` (поиск по файлам).
- [ ] **Шаг 2.** `theme.slint`: цвета из `media/theme.css`, обе темы; Inter и JetBrains Mono в TTF с кириллицей с официальных страниц шрифтов, лицензии OFL рядом, строка в `NOTICE`.
- [ ] **Шаг 3.** Фразы в Slint: `global T { in property <int> lang; pure callback t(string, int) -> string; }`, вызов `T.t("tray.open", T.lang)`: смена языка перерисовывает всё сразу.
- [ ] **Шаг 4.** Трей (tray-icon): создаётся в главном потоке после старта цикла winit; Открыть, Пауза, Выйти. Цикл — `slint::run_event_loop_until_quit`: закрытое окно не завершает программу и освобождается. На Mac программа без значка в Dock (`ActivationPolicy::Accessory`).
- [ ] **Шаг 5.** Окно: «Общие» (язык, тема, родной язык) и «Клавиши» (открыть Tyts, пауза; запись через `Recorder`, очистка). Изменение сохраняется сразу; при ошибке записи видно сообщение. Нет разрешения на Mac — полоса с кнопкой, открывающей настройки системы; после выдачи перехват запускается без перезапуска.
- [ ] **Шаг 6.** Одна копия: занятый файл-замок в папке данных; второй запуск просит первый открыть окно через локальный сокет (Unix-сокет, на Windows — named pipe) и выходит. Работает старый Tyts — на странице «Клавиши» строка: одну функцию включайте только в одной из программ. Перехват работает.
- [ ] **Шаг 7.** Вживую на Mac: клавиша открывает окно из другой программы; пауза отключает остальные клавиши, но не саму себя; смена языка и темы видна сразу; второй запуск открывает первое окно. Снимки обеих страниц в двух темах — в отчёт. Коммит `app: the tray and the settings window`.

### Задача 1.7. Упаковка и замер

**Файлы:** создать `packaging/mac/{Info.plist,build.sh}`, `packaging/win/installer.nsi`; изменить `.github/workflows/ci.yml`, `docs/board.md` (замеры отдаются ведущему).

- [ ] **Шаг 1.** `packaging/mac/build.sh` → `release/Tyts-RS-<версия>-arm64.dmg`: `LSUIElement`, `NSMicrophoneUsageDescription` на трёх языках, id `com.tyts.rs`, подпись сертификатом из `TYTS_RS_SIGN` (имя в «Связке ключей»), без него — ad hoc с предупреждением. Модели из `models/` — в `Contents/Resources`.
- [ ] **Шаг 2.** NSIS: установка для пользователя без прав администратора, модели рядом с программой, удаление оставляет папку данных.
- [ ] **Шаг 3.** CI собирает оба и хранит 7 дней.
- [ ] **Шаг 4.** Замер на Mac: размер dmg; `footprint <pid>` через 2 минуты после закрытия окна. Больше 50 МБ — найти причину до закрытия этапа. Попробовать `renderer-femtovg` и записать оба числа. Коммит `packaging: dmg and installer`.
