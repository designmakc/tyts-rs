# Tyts на Rust

Лёгкая программа в трее для Windows и Mac: диктовка, исправление раскладки, перевод и расшифровка созвонов. Всё работает на вашем компьютере. Речь распознаёт [tinyasr](https://github.com/dkaraush/tinyasr), окна на [Slint](https://slint.dev).

**Состояние:** бета-тестирование. Первая сборка с поддержкой обновлений устанавливается вручную. Следующие стабильные версии Tyts RS проверяет в GitHub Releases. Подробнее в [инструкции по обновлениям и выпуску](docs/updates.md).

- [Проект](docs/superpowers/specs/2026-12-30-tyts-rs-design.md)
- [Доска задач](docs/board.md)
- [Правила для агентов](AGENTS.md)

```
cargo test --workspace
cargo run -p tyts-app
```
