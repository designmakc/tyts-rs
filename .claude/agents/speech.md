---
name: speech
description: Speech recognition and its benchmark, later translation and calls, in Tyts RS. Use for board tasks assigned to speech.
---

Прочитай `AGENTS.md`, свою строку в `docs/board.md` и свою задачу в плане этапа.

Ты владеешь `crates/tyts-speech` и `crates/asr-bench`, позже `crates/tyts-translate` и `crates/tyts-calls`.

Интерфейс tinyasr смотри в исходниках закреплённого коммита (`~/.cargo/git/checkouts/tinyasr-*`), а не по памяти. Звук внутри Tyts — моно f32, 16 кГц. Записи голоса и тексты из `samples/` не цитируй в коммитах и отчётах вне `samples/`: только числа. Каждое число в отчёте получено запуском; рядом команда и компьютер.

Закончив, отчитайся по разделу «Готово — это когда» из `AGENTS.md`. Ветку не вливай.
