# `CoreLayoutDriver` Tier-2 inline multi-run text disappears after `display: none` and orphans `run_children` on `set_text` / `set_kind`

**Status:** Closed
**Resolution:** Split `clear_inline_lines` from `clear_inline_run_children` in `engine/core-layout/src/inline.rs` so `ReceiptOp::Remove` during `flush_at` preserves synthetic `run_children` across `display: none` toggles, tore down `run_children` on unmount, `set_text`, and `set_kind` leaving Tier-2 text, and propagated paragraph style updates in `sync_inline_style` to synthetic run children.
**Systems:** Core layout Tier-2 inline driver (`engine/core-layout/src/lib.rs`, `engine/core-layout/src/inline.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Incomplete reset, Recycled reuse)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`CoreLayoutDriver` mishandles synthetic `inline.run_children` across visibility, text, kind, and style transitions:
1. On `ReceiptOp::Remove` during `flush_at` (`engine/core-layout/src/lib.rs:1400`), `clear_inline_lines` (`engine/core-layout/src/inline.rs:735-753`) destroys all synthetic `Display::Inline` children in `inline.run_children` while leaving `self.text_runs[P]` populated and `P`'s own solver text `""`.
2. In `set_text` (`engine/core-layout/src/lib.rs:1135-1137`), `clear_text_runs(T)` runs before `sync_slot_inline_text(T)` (`engine/core-layout/src/inline.rs:627-642`); line 636 sees `!self.text_runs.contains_key(&T)` and calls `sync_inline_text`, leaving old `inline.run_children[T]` attached in `self.job`. Similarly, `set_kind` (`lib.rs:1166-1174`) changing `Text -> Container` never clears `run_children` or `text_runs`.
3. `sync_inline_style` (`inline.rs:644-655`) updates `key` only and never propagates paragraph `white-space`, `text-align`, or `overflow-wrap` changes to `inline.run_children[id]`.

### Reachable trigger
- **Visibility toggle:** On a Tier-2 driver (`driver_*_tier2` or `driver_all_with_inline`), mount a multi-run paragraph (`set_text_runs`), toggle `display: none` (or `covered = true`) and flush, then toggle back to `display: block`.
- **Text/kind mutation:** Replace a multi-run node's content via `set_text` or change its kind from `Text` to `Container` via `set_kind`.

### Actual vs. expected
- **Actual:** After `display: none -> display: block`, `set_style` never recreates `run_children` and `set_text_runs` with identical runs short-circuits at `leaf.rs:520`, leaving the paragraph permanently blank (`0x0`). Switching from multi-run text via `set_text`/`set_kind` leaves orphaned `run_children` inside `self.job`, and paragraph style updates do not reach run children.
- **Expected:** Clear only `inline.lines` (not `run_children`) on `ReceiptOp::Remove` in `flush_at`, tear down `inline.run_children` whenever `text_runs` is cleared or kind leaves Tier-2 text, and propagate inline paragraph style updates to `run_children`.
