# `exact --static-web build --json` dumps ~60 KB of binding-closure rows ahead of `files`/`control_needs`, and Contract stdlib lacks `split` / `toPrecision`

**Status:** Open
**Systems:** Static web CLI (`web/src/`), Contract stdlib (`contract/`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P3

### Summary
Reported across diaries `06-unit-converter.md`, `07-markdown-notes.md`, `08-kanban-board.md`, and `10-tip-splitter.md`:
1. `exact --static-web build ... --json` emits ~50–60 KB of `binding N: ["script"]` entries inside `result.closure` ahead of `files` and `control_needs`, making stdout unreadable without piping to a file and filtering with a script.
2. Authors building real apps repeatedly hit two small stdlib gaps:
   - No `string.split(...)` helper (blocked line/block parsing in `07-markdown-notes`).
   - No significant-digits number formatting (`toPrecision` or trailing-zero-stripping `toFixed`), forcing `round(x * 10000) / 10000` workarounds in `06-unit-converter`.

### Expected behavior
- Consider placing `files` and `control_needs` before `closure` or gating the full per-binding closure behind `--verbose` / `--closure`.
- Evaluate adding bounded `split` and significant-digits formatting to the Contract expression stdlib.
