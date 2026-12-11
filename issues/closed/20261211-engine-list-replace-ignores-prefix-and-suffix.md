# `List::replace` ignores `self.prefix` and `self.suffix`, stranding zero-height rows at `0px` and miscomputing reorders

**Status:** Closed
**Resolution:** Updated `List::replace` in `engine/core-plan/src/state/list.rs` to diff surviving rows and reorder positions across `0..old_len` via `self.row(i)` (covering `prefix`, `items`, and `suffix`), forget changed index entries in `self.measured_reads`, and invalidate `self.measured_reads` whenever row indices shift.
**Systems:** Core plan virtualized list state (`engine/core-plan/src/state/list.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Incomplete reset, Two sources of truth)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, suffix zero-row stuck at `0px` reproduced end-to-end).

The general replacement path in `List::replace` (`engine/core-plan/src/state/list.rs:1039-1080`) diffs surviving rows against `self.items` only, ignoring `self.prefix` and `self.suffix`. It also computes reorder detection (`moved`) at line 1078 via `self.items.iter().position(...)` (wrong whenever `prefix` or `suffix` is non-empty) and fails at lines 1036-1075 to invalidate index-keyed `self.measured_reads` when membership changes shift row indices (unlike lines 882 and 923).

### Reachable trigger
1. Mount a virtualized list with 10 rows (stored in `self.items`).
2. Append row `"c"` with height `0px` (the fast path places `"c"` in `self.suffix`).
3. Scroll to the end so `"c"` is measured at `0px` and recorded in `self.zeroes`, then scroll back to the start so `"c"` is off-screen.
4. In a single turn, drop row `"0"` and update `"c"` so its height grows from `0px` to `90px`, then scroll to the end again.

### Actual vs. expected
- **Actual:** `"c"` is not found in `self.items`, so it is never invalidated in `SizeIndex` or revived from `self.zeroes`. Scrolling to the end reports `ScrollPosition { offset: 170.0, maximum: 170.0 }` (`9 * 30 + 0 - 100`), stranding `"c"` at `0px`.
- **Expected:** Diff surviving rows across `0..old_len` using `self.row(i)` so `"c"` is revived and `maximum` updates to `260.0` (`9 * 30 + 90 - 100`), compare logical positions across `0..old_len` for `moved`, and invalidate `self.measured_reads` whenever row indices shift.
