# `try_patch_grid_lanes` and `try_append_grid_lanes` omit container `justify-items`/`align-items` from `LanesRecord` matching

**Status:** Closed
**Systems:** layout (`layout/api/src/lanes.rs`, `layout/grid/src/lanes/incremental.rs`, `layout/grid/src/lanes.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Stored `justify_items` and `align_items` on `LanesRecord` (`layout/api/src/lanes.rs`), populated them from `finish_lanes_fragment` and `LanesFrame` (`layout/grid/src/lanes/incremental.rs`, `layout/grid/src/lanes.rs`), and compared both in `record_matches`; added regression test `grid_lanes_container_justify_and_align_items_edits_match_fresh` in `layout/grid/tests/grid_lanes.rs`.
**Severity:** P1
**Related:** LLP 1184 (under-keyed cache), LLP 1186

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`LanesRecord` (`layout/api/src/lanes.rs:117-144`) and `record_matches` (`layout/grid/src/lanes/incremental.rs:63-86`, used by `try_append_grid_lanes` at `:547-704` and `try_patch_grid_lanes` at `:710-1035`) do not store or check the container's `justify_items` or `align_items`. When a container changes `justify-items` or `align-items` with no dirty children, `first_dirty >= n` takes the pure overlay-only branch (`lanes/incremental.rs:763`) and returns the previous `ChildList` verbatim; when children are also dirty or appended, clean children retain stale old offsets and widths.

### Reachable trigger
1. Lay out a `display: grid-lanes` container with definite columns and children narrower than the tracks under `justify-items: start`.
2. In the next turn, call `txn_set_style(container, ...)` changing `grid_container.justify_items` from `Start` to `End`, `Center`, or `Stretch` (alone or with a child edit/append) and revalidate.

### Actual vs. expected
- **Actual:** Incremental child X-offsets stay `[0, 100px, 0, 100px]` while fresh layout produces `[60px, 160px, 60px, 160px]`, violating CSS Grid 3 and LLP 1186 incremental-vs-fresh equivalence.
- **Expected:** Record and compare `justify_items` and `align_items` in `LanesRecord` / `record_matches` so container alignment changes invalidate the cached `ChildList`.
