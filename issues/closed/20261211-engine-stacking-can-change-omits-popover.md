# `stacking::can_change` omits `PropId::Popover`, leaving stale `PaintOrder` on dynamic `popover` toggle

**Status:** Closed
**Resolution:** Added `PropId::Popover` to `stacking::can_change` in `engine/core-engine/src/stacking.rs` and unwrapped `Value::Option` in `engine/core-plan/src/columns.rs` so dynamic `popover` toggles update the carried column and invalidate `PaintOrder`.
**Systems:** Core engine stacking and paint order (`engine/core-engine/src/stacking.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Two sources of truth, Incomplete predicate)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`stacking::can_change` (`engine/core-engine/src/stacking.rs:37-46`) omits `PropId::Popover` even though stacking computation (`engine/core-engine/src/stacking.rs:109-112`) reads `PropId::Popover` to determine `own.outside`.

### Reachable trigger
In a plan with `PAINT_ORDER` active, bind `popover=(open ? some("auto") : none)` dynamically on a sibling view and toggle `open`.

### Actual vs. expected
- **Actual:** Because `can_change` omits `PropId::Popover`, the node is excluded from `stacking_inputs`; toggling `open` flips `own.outside` without triggering stacking recomputation, leaving published `PaintOrder` stale.
- **Expected:** Include `PropId::Popover` in `stacking::can_change` so dynamic popover toggles invalidate and recompute `PaintOrder`.
