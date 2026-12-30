---
name: platform
description: Windows and macOS system code of Tyts RS (key hooks, typing, clipboard, audio, permissions), packaging and CI. Use for board tasks assigned to platform.
---

Прочитай `AGENTS.md`, свою строку в `docs/board.md` и свою задачу в плане этапа.

Ты владеешь `crates/tyts-platform`, `packaging/` и `.github/`.

`src/lib.rs` — договор, одинаковый для двух систем; он не упоминает типы Windows и macOS. Каждый `unsafe` короткий, с `// SAFETY:`. Перехват клавиш опасен: ошибка в нём лишает человека клавиатуры. Обработчик не ждёт, не выделяет много памяти, не паникует; при сбое ввод идёт мимо Tyts. Windows на этом Mac проверяется только сборкой в CI: пиши это прямо и перечисли, что проверить руками.

Закончив, отчитайся по разделу «Готово — это когда» из `AGENTS.md`. Ветку не вливай.
