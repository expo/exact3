# `CoreLayoutDriver` un-hides covered nodes on `set_kind`/resize, leaks `self.covered` on unmount, and accepts `NaN` border widths

**Status:** Closed
**Resolution:** Switched `set_kind` (`engine/core-layout/src/lib.rs`) and `resize_modal_blocks` (`engine/core-layout/src/modal.rs`) to `self.styled_for(...)`, removed unmounted slots from `self.covered` transactionally in `unmount_step` (`engine/core-layout/src/unmount.rs`), and rejected non-finite painted border widths in `engine/core-layout/src/convert.rs`.
**Systems:** Core layout driver (`engine/core-layout/src/lib.rs`, `engine/core-layout/src/modal.rs`, `engine/core-layout/src/unmount.rs`, `engine/core-layout/src/convert.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Incomplete reset, Unbounded growth, Boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three layout-driver state and boundary hygiene bugs in `engine/core-layout`:
1. `engine/core-layout/src/lib.rs:1163` (`set_kind`) and `engine/core-layout/src/modal.rs:216` (`resize_modal_blocks`) call `self.styled(...)` instead of `self.styled_for(id, ...)`, overwriting `Display::None` on nodes currently tracked in `self.covered`.
2. `engine/core-layout/src/unmount.rs:129-132` (`unmount_step`) never removes unmounted node IDs from `self.covered`, causing unbounded growth across long navigation sessions.
3. `engine/core-layout/src/convert.rs:49-56` (line 50) validates painted border widths with `painted[i] < 0. || scaled >= ...` without checking `!painted[i].is_finite()`, allowing `NaN` to pass silently as `0`.

### Reachable trigger
1. Trigger `set_kind` or a viewport resize while a route node is covered (in `self.covered`).
2. Repeatedly mount, cover, and unmount routes over a long session.
3. Supply a `NaN` painted border width into `convert.rs`.

### Actual vs. expected
- **Actual:** Covered nodes are un-hidden in the layout solver while still marked in `self.covered`, `self.covered` grows without bound across unmounts, and `NaN` painted border widths bypass validation as `0`.
- **Expected:** Use `self.styled_for(id, ...)` in `set_kind` and `resize_modal_blocks`, remove unmounted IDs from `self.covered` in `unmount_step`, and reject non-finite border widths (`!painted[i].is_finite()`) in `convert.rs`.
