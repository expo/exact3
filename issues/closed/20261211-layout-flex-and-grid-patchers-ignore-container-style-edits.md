# `try_patch_prev_flex` and `try_patch_prev_grid` ignore container-level `gap`/`align-items`/`justify-items`/`flex-direction` changes when paired with a child edit

**Status:** Closed
**Systems:** layout (`layout/api/src/style.rs`, `layout/api/src/style/tree.rs`, `layout/api/src/style/undo.rs`, `layout/api/src/style/state.rs`, `layout/flex/src/simple_inline/patch.rs`, `layout/grid/src/simple_inline/patch.rs`, `layout/block/src/simple_inline/patch.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Tracked per-node `style_epoch` (with rollback restoration) in `SimpleTree` / `NodeInfo` (`layout/api/src/style.rs`, `style/undo.rs`, `style/tree.rs`) and gated `try_patch_prev_flex_inner`, `try_patch_prev_grid_inner`, and `try_patch_prev_block_inner` on `info.style_epoch <= f.key.1` so any container style edit invalidates incremental child-only patching; added regression tests in `layout/flex/tests/fast_path_equal.rs` and `layout/grid/tests/grid_solver/incremental_patch.rs`.
**Severity:** P1
**Related:** LLP 1184 (under-keyed incremental patcher), LLP 1186

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Neither `try_patch_prev_flex_inner` / `patch_column_flex` / `patch_row_wrap_flex` (`layout/flex/src/simple_inline/patch.rs:377-596,621,758-804,853-862`) nor `try_patch_prev_grid_inner` / `patch_single_sparse_row` / `patch_in_place_multi` (`layout/grid/src/simple_inline/patch.rs:472-524,631-676,1058-1060`) checks container epoch (`f.key.1 == info.epoch`) or validates container `gap`, `align_items`, `justify_items`, and `flex_direction` against `pf`. Furthermore, `try_patch_prev_grid`'s `next_i` check at `patch.rs:642-664` is completely bypassed when the dirty child is `kids[n - 1]`.

### Reachable trigger
1. **Flex:** Lay out a flex container with `>= 16` items; in one transaction change container `gap[1]` (`10px -> 30px`) and `align-items` (`flex-start -> flex-end`) while editing `child[0]` height (`20 -> 25`), then revalidate.
2. **Grid:** Lay out a fixed-row grid container with `>= 4` items; in one transaction change container `gap[1]` (`10px -> 30px`) and `justify-items` (`start -> end`) while editing `child[5]` padding, then revalidate.

### Actual vs. expected
- **Actual:** Flex incremental layout produces `height = 495px, x = 0, y = [0, 55, 85, 115]` vs. fresh `height = 775px, x = 150, y = [0, 55, 105, 155]`. Grid incremental layout produces `height = 110px, offs = [(0,0),(100,0),(0,40),(100,40),(0,80),(160,80)]` vs. fresh `height = 150px, offs = [(60,0),(160,0),(60,60),(160,60),(60,120),(160,120)]`.
- **Expected:** Reject the incremental fast path whenever container style/epoch changes invalidate `pf` (including `gap`, `align_items`, `justify_items`, and `flex_direction`) so incremental and fresh layouts match bit-for-bit.
