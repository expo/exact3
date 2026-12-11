# `exact --static-web build --json` dumps ~60 KB of binding-closure rows ahead of `files`/`control_needs`, and Contract stdlib lacks `split` / `toPrecision`

**Status:** Closed
**Resolution:**
1. **Closure verbosity:** Fixed in `cli/src/static_web.rs` — `exact --static-web build --json` now omits verbose per-binding `result.closure` rows by default and exposes them opt-in via `--closure`, keeping `files` and `control_needs` immediately readable.
2. **`string.split(...)`:** Already exists in the Contract expression stdlib (`plan/tables/format.json`, `engine/core-eval`, `web/src/expr.rs`, `semantics/Contract/`) and is now documented in `web/AUTHORING.md`.
3. **`toPrecision` / significant-digits formatting:** Per `LLP 1102 §3.2` (enforced by `contract/syntax/src/idioms.rs:194-196`, `contract/cli/tests/it/lists.rs:923`, and `FORMAT_DIGEST`), `toPrecision` and `toExponential` are deliberately excluded from the Contract expression stdlib in favor of `x.toFixed(digits)`, `formatDecimal(cents, digits)`, `formatNumber(n, "decimal"|"compact")`, or pure TypeScript functions in `app.ts` on the `Contract -> .ts -> Rust` ladder (supported end-to-end on static web via browser ESM emission in `web/src/app_data_esm.rs` and on iOS via `ibex-carrier` archive linking in `apple/tool/src/build/`).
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
