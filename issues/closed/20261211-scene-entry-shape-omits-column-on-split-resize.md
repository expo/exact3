# `Snapshot::entry_shape` omits `Entry::column`, breaking input and coverage after adaptive split resize deltas

**Status:** Closed
**Systems:** Scene snapshot (`scene/src/snapshot.rs`, `scene/src/entry_index.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Included `entry.column & 3` in `Snapshot::entry_shape` and partitioned `collect_coverage` by `(entry.outlet, entry.column & 3)` so split resize deltas update `EntryIndex`, coverage, and input eligibility identically to whole snapshots.
**Severity:** P1
**Related:** LLP 1184 (Incomplete reset, Two sources of truth), LLP 1212.000 D2, LLP 1172.023.000

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`Snapshot::entry_shape` in `scene/src/snapshot.rs:692-704` returns `(entry.stack_order(), entry.node, entry.outlet, entry.presentation == Sheet, selected)` and omits `entry.column`. When an adaptive split viewport resize changes an entry's `column` without changing any of those five fields, `navigation_changes` (`scene/src/snapshot.rs:673`) sees `old.map(entry_shape) == Some(entry_shape(new))` and skips updating `EntryIndex` (`scene/src/entry_index.rs:66`), which partitions coverage by `(outlet, column, selected)`.

Sibling defect: `collect_coverage` (`scene/src/snapshot.rs:524-573`, used on `exact_core_no_std` and non-native iOS) also omits `entry.column` from its `top` key.

### Reachable trigger
1. Open a Contract app with adaptive split routes (e.g. `folders "/" split FoldersList minWidth=600` -> `folder "/folders/:fid"` -> `NotesList`) at compact width (`390px < 600px`) on `/folders/1`. Both entries have `column == 0`, so `FoldersList` is covered (`inert == true`).
2. Call `CoreEngine::resize(800x800)` to widen across `minWidth=600`. The delta revision updates entry 1's `column` from `0` to `1` while leaving `order`, `node`, `outlet`, `presentation`, and `presented_stack` unchanged.
3. Dispatch `Event::Shown { Press }` to a button in column 0 (or inversely collapse `800 -> 390` and press a button in covered column 0).

### Actual vs. expected
- **Actual:** After widening `390 -> 800`, `live.entries()` reports `[(visit=0, col=0), (visit=1, col=1)]`, yet `live.inert(col0_btn) == true`, `live.takes_input(col0_btn) == false`, and `Event::Shown { Press }` returns `Verdict::Dropped` (while a fresh whole snapshot at the identical state reports `inert == false`, `takes_input == true`). Collapsing `800 -> 390` leaves column 0 `inert == false` and interactive behind the top route.
- **Expected:** Include `entry.column` in `entry_shape` (and in `collect_coverage`'s `top` key `(outlet, entry.column)` for the `no_std`/iOS fallback) so delta and whole snapshots maintain identical coverage and input eligibility.
