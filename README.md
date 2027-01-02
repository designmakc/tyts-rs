# Tyts RS

[Скачать · Завантажити · Download](https://github.com/designmakc/tyts-rs/releases/latest)

| Windows 10/11 x64 | macOS 14.2+ · Apple silicon |
| --- | --- |
| `Tyts-RS-…-x64-setup.exe` | `Tyts-RS-…-arm64.dmg` |

## Русский

Tyts RS работает в трее. Диктуйте текст, исправляйте раскладку, переводите выделенный текст и надписи с экрана, записывайте и расшифровывайте созвоны. Обработка идёт на вашем компьютере. Модели речи входят в установщик, языковые пары для перевода скачиваются по запросу.

Установите первую версию вручную. В разделе «Диктовка» назначьте клавишу для «Печатать голосом». Удерживайте её, пока говорите, и отпустите для вставки текста. Если используете старый Tyts, отключите в нём ту же клавишу. Настройки старой версии не переносятся.

Проверка стабильных выпусков на GitHub включена по умолчанию. В разделе «Общие» её можно отключить или запустить вручную. Загрузка начинается с вашего согласия. [Подробнее об обновлениях](docs/updates.md).

## Українська

Tyts RS працює у системному треї. Диктуйте текст, виправляйте розкладку, перекладайте виділений текст і написи з екрана, записуйте й розшифровуйте дзвінки. Обробка відбувається на вашому комп’ютері. Моделі розпізнавання мовлення входять до інсталятора, мовні пари для перекладу завантажуються на запит.

Встановіть першу версію вручну. У розділі «Диктування» призначте клавішу для «Друкувати голосом». Утримуйте її, доки говорите, і відпустіть, щоб вставити текст. Якщо користуєтесь старим Tyts, вимкніть у ньому ту саму клавішу. Налаштування старої версії не переносяться.

Перевірку стабільних випусків на GitHub увімкнено за замовчуванням. У розділі «Загальне» її можна вимкнути або запустити вручну. Завантаження починається за вашою згодою.

## English

Tyts RS runs in the system tray or menu bar. Dictate text, correct keyboard layouts, translate selections or text on screen, and record and transcribe calls. Processing happens on your computer. The installer includes speech models. Translation models download on request.

Install the first version manually. In **Dictation**, assign a key to **Type by voice**. Hold it while speaking and release it to insert the text. If you also use the original Tyts, disable the same shortcut there. Tyts RS keeps its settings separate.

Tyts RS checks GitHub for stable releases once a day by default. You can disable automatic checks or check manually under **General**. Downloads require your approval.

## Разработка

Приложение написано на Rust. Речь распознаёт [tinyasr](https://github.com/dkaraush/tinyasr), окна на [Slint](https://slint.dev).

- [Проект](docs/superpowers/specs/2026-12-30-tyts-rs-design.md)
- [Доска задач](docs/board.md)
- [Правила для агентов](AGENTS.md)

Системные тесты Windows управляют клавиатурой и буфером обмена. Полный набор запускается в CI. Для локальной проверки без этих тестов используйте

```sh
cargo test --workspace --locked -- --skip sys::
cargo run -p tyts-app
```
