# Откуда переносить

Пути слева — в `reference/` (`./scripts/old-tyts.sh`, коммит `82ba526`). Тест лежит рядом: `src/<имя>.test.ts`; у движка — `engine/tests/`.

| Старое | Новое | Этап | Замечание |
|---|---|---|---|
| `src/settings.ts` | `tyts-core/src/settings.rs` | 1 и дальше | поле переносится вместе с функцией, которая его читает |
| `src/hotkey.ts` | `tyts-core/src/hotkey.rs` | 1 | Electron-часть (`isAccelerator`) не нужна |
| `src/i18n/*` | `tyts-core/src/phrases.rs` | 1 и дальше | брать готовые переводы |
| `media/theme.css` | `tyts-app/ui/theme.slint` | 1 | светлая и тёмная темы |
| `src/kbd-worker.ts`, `src/winkbd.ts` | `tyts-platform/src/win/` | 1, 3 | |
| `src/kbdmac-worker.ts`, `src/kbdmac.ts`, `build/kbd-mac.swift` | `tyts-platform/src/mac/` | 1, 3 | клавиши Mac в кодах Windows |
| `src/dictation.ts`, `src/holdtalk.ts` | `tyts-app` | 2 | сценарий без HTTP-движка |
| `src/vocabulary.ts`, `src/corrections.ts`, `src/worddiff.ts` | `tyts-core` | 2 | |
| `src/dictationlog.ts` | `tyts-core` | 2 | 200 фраз, 30 дней |
| `src/clipguard.ts`, `src/winclipboard.ts`, `src/winclip.ts`, `build/clip-mac.swift` | `tyts-platform` | 2 | записи Tyts скрыты от Win+V |
| `src/placement.ts` | `tyts-app` | 2 | |
| `src/layoutfix.ts`, `media/layout/*.txt` | `tyts-layout` | 3 | списки слов под CC BY-SA 4.0 |
| `src/typist.ts` | `tyts-layout` | 3 | главный по объёму: 1683 строки и 1417 строк тестов |
| `src/learning.ts` | `tyts-layout` | 3 | |
| `src/field-worker.ts`, `src/uia.ts` | `tyts-platform` | 3 | поля паролей |
| `src/translate.ts`, `src/sentences.ts`, `src/render.ts`, `src/languages.ts` | `tyts-translate` | 4 | |
| `src/engine.ts`, `src/mt-worker.ts`, `src/mt-manifest.json`, `vendor/bergamot/` | `tyts-translate` | 4 | MPL-2.0, файлы без изменений |
| `src/download.ts` | `tyts-core` | 4 | проверка размера и SHA-256 |
| `src/ocr.ts`, `src/ocrpick.ts`, `src/ocrtext.ts`, `build/ocr.swift` | `tyts-platform` | 4 | |
| `src/webview/card.ts`, `src/webview/halves.ts` | `tyts-app` | 4 | |
| `src/capture.ts`, `src/webview/capture.ts` | `tyts-calls`, `tyts-platform` | 5 | |
| `src/callwatch.ts`, `src/callapps.ts`, `src/micwatch.ts`, `build/mic-mac.swift`, `src/callquiet.ts` | `tyts-calls`, `tyts-platform` | 5 | |
| `engine/merge.py`, `engine/export.py`, `engine/store.py`, `engine/phantoms.py` | `tyts-calls` | 5 | |
| `src/update.ts` | `tyts-app` | 6 | |
| `src/report.ts` | `tyts-app` | 6 | |

**Не переносится:** `engine/app.py` и `auth.py` (движок теперь внутри программы), `speechpack.ts`, `speechservice.ts`, `speechhost.ts`, `speechplan.ts`, `device.ts`, `asr.py`, `stream.py`, `bench.py`, `restyle*.ts`, `llama.ts`, `diarize.py`, `voices.py`, `leftovers.ts`, `bridge.ts`, `protocol.ts`, `preload.ts`.
