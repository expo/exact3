# `table.rs` has a 100x scale error on `LengthValue::Percent` and `modal.rs` ignores `LengthValue::Percent`

**Status:** Open
**Systems:** Core layout table and modal length conversion (`engine/core-layout/src/table.rs`, `engine/core-layout/src/modal.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Unit/scale mismatch, Incomplete match)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`MathOp::Percent(p)` lowers to `LengthValue::Percent(p / 100.0)` (`math.rs:350`), storing a `0..1` fraction. However:
- `engine/core-layout/src/table.rs:1141` forgets `* 100.0`, treating `0.33333` as `0.33333%`.
- `engine/core-layout/src/table.rs:1249-1253` (line 1251) divides by `100.0` a second time, producing fraction `0.0033333`.
- `engine/core-layout/src/modal.rs:79, 93, 119` falls into `_ => 0.0`, dropping `LengthValue::Percent` entirely.

### Reachable trigger
Specify a non-basis-point percentage (such as `33.333%`) on table padding with `border-spacing`, table caption margin, or `<dialog>` / `<popover>` padding or `max-height`.

### Actual vs. expected
- **Actual:** Table padding and caption margins are scaled down by 100x (`0.33333%`), and dialog/popover percentage padding and `max-height` resolve to `0`.
- **Expected:** Treat `LengthValue::Percent(p)` consistently as a `0..1` fraction across `table.rs` and `modal.rs`.
