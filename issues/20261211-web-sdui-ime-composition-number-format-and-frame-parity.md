# SDUI Web `host-core.mjs` and `cell-graph.mjs` drop IME text on `compositionend`, diverge on large number formatting, and skip 3 `decodeFrame` checks

**Status:** Open
**Systems:** web (`web/src/sdui/host-core.mjs`, `web/src/sdui/cell-graph.mjs`), sdui (`sdui/wire/src/codec.rs`, `sdui/wire/src/format.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (cross-host parity, trust boundaries), P11

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three correctness and Rust-wire parity gaps exist between SDUI Web (`host-core.mjs`, `cell-graph.mjs`) and the Rust wire reference (`sdui/wire/src/codec.rs`, `format.rs`):

1. **IME `compositionend` drops text (`web/src/sdui/host-core.mjs:227-242`, specifically `:229`):** `patchWidgetDom` clears `inp._cp = 0` on `compositionend` without committing the composed input via `g.setCell` / `patchWidgetDom`, so the next render overwrites CJK/IME text with the stale cell value.
2. **`formatNumber` scientific notation drift (`web/src/sdui/cell-graph.mjs:12-17`):** For `|v| >= 1e21`, JS stringification emits scientific notation (e.g., `"$1e+22.00"`), diverging from Rust `u128` fixed-decimal formatting in `sdui/wire/src/format.rs:78-132`.
3. **`decodeFrame` missing rejections (`web/src/sdui/host-core.mjs:74,80,124-135`):** Accepts `styleIr.length === 0 && node.styleRule > 0`, tables with `col_count === 0`, and `TableCount` inside `series.from`/`to` — all three are rejected by `sdui/wire/src/codec.rs`.

### Reachable trigger
1. Type CJK/IME text in a widget backed by `patchWidgetDom` and finish composition (`compositionend`), then trigger a re-render.
2. Format a numeric cell with magnitude `>= 1e21` through `formatNumber`.
3. Decode a crafted `X3RS` frame with `styleRule > 0` on empty `styleIr`, `col_count === 0`, or `TableCount` in `series.from`/`to`.

### Actual vs. expected
- **Actual:** Composed IME input reverts to stale cell state; large numbers format in scientific notation; malformed frames accepted in JS diverge from Rust wire decoding.
- **Expected:** Commit composed text on `compositionend`; match `sdui/wire/src/format.rs` formatting; enforce the same three structural rejections in `decodeFrame` as `sdui/wire/src/codec.rs`.
