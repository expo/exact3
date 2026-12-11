# `splits::set_pane_bounds` clobbers reactive `height` and `bottom` bindings on split collapse or modal-bounds transition

**Status:** Closed
**Resolution:** Updated `splits::set_pane_bounds` in `engine/core-plan/src/state/splits.rs` to skip restoring `BOTTOM` and `HEIGHT` on collapse when `applied_h.is_none()`, and to re-snapshot live `BOTTOM` and `HEIGHT` when transitioning from a width-only split into a height-overridden modal bound.
**Systems:** Core plan split pane geometry (`engine/core-plan/src/state/splits.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Incomplete reset, Two sources of truth)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`splits::set_pane_bounds` (`engine/core-plan/src/state/splits.rs:100-105, 160-168`) snapshots all 8 `PANE_PROPS` (including `BOTTOM` and `HEIGHT`) when applying a width-only split override (`applied_h = None`). When collapsing the split (`bounds = None`), lines 164-166 unconditionally restore all 8 saved properties, overwriting reactive `height`/`bottom` changes that occurred while `applied_h` was `None`. Transitioning from `applied_h = None` to `Some(h)` modal bounds similarly fails to refresh `entry.props[4]`/`entry.props[7]` before overriding them.

### Reachable trigger
1. Open a split route at `900px` (`width`-only override: `applied_h = None`) whose pane root binds `height=(tall ? 400 : 200)` with `tall = false` (`height = 200`).
2. Toggle `tall = true` so the reactive height updates to `400`.
3. Resize the viewport to `390px` so the split collapses (`bounds = None`).

### Actual vs. expected
- **Actual:** `init = 200`, `after grow = 400`, and after collapsing to `390px` the pane height is clobbered back to `200` from stale `prev.props[7]`.
- **Expected:** When `applied_h.is_none()`, skip restoring `BOTTOM` and `HEIGHT` on `bounds = None` (keeping height `400`), and re-snapshot live `BOTTOM`/`HEIGHT` before applying a new `Some(h_units)` override.
