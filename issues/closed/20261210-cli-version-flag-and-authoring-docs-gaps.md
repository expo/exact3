# `exact --version` fails with `cli.missing-verb` and `web/AUTHORING.md` omits `setScheme`, reserved type names (`Entry`), and expression stdlib methods

**Status:** Closed
**Systems:** CLI (`cli/`), Authoring documentation (`web/AUTHORING.md`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Added `exact --version` support in `cli/src/parse.rs`, documented `setScheme`, reserved `Entry`, stdlib helpers (including `split`), `early-control-interference`, and disabled button opacity in `web/AUTHORING.md`, and gated verbose `result.closure` behind `--closure` in `cli/src/static_web.rs`.
**Severity:** P3

### Summary
Consolidated authoring ergonomics and CLI papercuts reported across diaries `06-unit-converter.md`, `07-markdown-notes.md`, `08-kanban-board.md`, `09-weather-dash.md`, and `10-tip-splitter.md`:
1. `exact --version` (standard CLI muscle memory) fails with `cli.missing-verb` ("No verb was given") instead of behaving like `exact version`.
2. `web/AUTHORING.md` omits:
   - `setScheme("system" | "light" | "dark")` for explicit theme toggles (authors only discover it via a compiler refusal on `color-scheme="light dark"`).
   - Reserved type names declared by `routes` (e.g., `Entry`), which fail with `type-shape-reserved` without mentioning the reserved set in docs.
   - A concise reference of admitted expression methods (`toFixed`, `parseNumber`, `sum`, `first`, `round`, `min`, `max`, `slice`, `filter`, `map`, `concat`, `includes`, `trim`, `toLowerCase`).
   - A note that `early-control-interference` (`foreign-writer` / `indirect-binding`) in `build --json` is normal and benign for forms that clear inputs, presets sharing slider slots, or master-detail editors.
   - A note that `disabled=` buttons with an explicit `background-color` override browser `:disabled` dimming unless `opacity` is authored.
3. `exact --static-web build ... --json` emits ~50–60 KB of `binding N: ["script"]` closure entries ahead of `files` and `control_needs`, making human inspection noisy.
