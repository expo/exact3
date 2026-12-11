# `MeasuredBlockFrame::recycle` drops `export_all_oof`, resetting it to `false` on pooled frames

**Status:** Closed
**Systems:** layout (`layout/block/src/lib.rs`, `layout/block/src/position.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Preserved `fresh.export_all_oof = self.export_all_oof` in `MeasuredBlockFrame::recycle` (`layout/block/src/lib.rs`); added regression test `measured_block_frame_recycle_preserves_export_all_oof` in `layout/block/tests/measured_leaves.rs`.
**Severity:** P2
**Related:** LLP 1184 (incomplete reset, dropped configuration field on frame reuse)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`MeasuredBlockFrame::recycle` (`layout/block/src/lib.rs:1344-1358`) preserves `justify`, `shape_bands`, `inline`, `follows`, `font_services`, `child`, and `omitted` across pooled frame reuse, but omits `export_all_oof` (configured via public factory `block_factory_with_measured_leaves_and_alignment_exporting_oof` at `layout/block/src/lib.rs:194-202` and consumed at `layout/block/src/position.rs:48`).

### Reachable trigger
Lay out two identical `position: relative` boxes each containing one `position: absolute` child using `block_factory_with_measured_leaves_and_alignment_exporting_oof`.

### Actual vs. expected
- **Actual:** Box 1 exports its out-of-flow child (`children = 0, oof = 1`), while Box 2 reuses the pooled frame with `export_all_oof` reset to `false` and positions the child locally (`children = 1, oof = 0`).
- **Expected:** Preserve `export_all_oof` in `MeasuredBlockFrame::recycle` so pooled frames behave identically to fresh frames.
