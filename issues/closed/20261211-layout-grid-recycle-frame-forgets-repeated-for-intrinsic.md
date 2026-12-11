# `recycle_grid_frame` omits resetting `repeated_for_intrinsic = false`, skipping intrinsic `auto-fill`/`auto-fit` repeat expansion on reused frames

**Status:** Closed
**Systems:** layout (`layout/grid/src/simple_inline/support.rs`, `layout/grid/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Reset `f.repeated_for_intrinsic = false` in `recycle_grid_frame` (`layout/grid/src/simple_inline/support.rs`); added regression test `pooled_grid_frame_resets_repeated_for_intrinsic_for_sibling_auto_fill_grids` in `layout/grid/tests/grid_solver/incremental_patch.rs`.
**Severity:** P1
**Related:** LLP 1184 (incomplete reset and recycled reuse)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`recycle_grid_frame` (`layout/grid/src/simple_inline/support.rs:146-164`) resets every other boolean and state field of a pooled `GridFrame` before pushing it to `Work::frame_pool[2]`, but omits `f.repeated_for_intrinsic = false` (`layout/grid/src/lib.rs:128,909-926`). When a subsequent grid reuses that pooled frame, `finish_axis` sees `!self.repeated_for_intrinsic == false` at `lib.rs:911` and silently skips its second `PrepareRepeat(0)` pass.

### Reachable trigger
Lay out two identical sibling `display: grid; width: max-content; grid-template-columns: auto repeat(auto-fill, 50px)` containers (or `fit-content` / `auto-fit`) in a single `LayoutJob` using default `register_grid`.

### Actual vs. expected
- **Actual:** Grid 1 expands to 5 columns (`height = 1280`, 20px), while Grid 2 reusing the pooled frame skips the second pass and lays out with 2 columns (`height = 3840`, 60px), violating CSS Grid 2 §7.2.3.2.
- **Expected:** Reset `f.repeated_for_intrinsic = false` in `recycle_grid_frame` so every grid reusing a pooled frame performs the same intrinsic repeat expansion as a fresh frame.
