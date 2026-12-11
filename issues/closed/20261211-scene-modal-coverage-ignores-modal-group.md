# `Snapshot` modal coverage and `is_native_chrome_item` ignore `Entry::modal_group`

**Status:** Closed
**Systems:** Scene entry index and read queries (`scene/src/entry_index.rs`, `scene/src/snapshot.rs`, `scene/src/read.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Tracked active modal-group entries (`entry.modal_group != 0`) in `EntryIndex` (`MODAL_ENTRY` relation and `mode()`) and `Snapshot::collect_coverage` so any open modal covers all non-modal split columns and keeps top modal descendants and full-screen modals in `Snapshot::modals` (keeping `is_native_chrome_item` blocked and preserving modal inert escape).
**Severity:** P1
**Related:** LLP 1184 (UI modality disagreement, Two sources of truth), LLP 1212 D3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`EntryIndex` (`scene/src/entry_index.rs:234-250`) and `Snapshot` (`scene/src/snapshot.rs:524-573, 692-704`) track open modals only via `entry.presentation == Presentation::Sheet` and ignore `entry.modal_group != 0`. In addition, coverage partitions strictly by `(outlet, column)` without covering other split columns when a modal is open, directly disagreeing with `engine/core-engine/src/covered.rs:109-128`. `is_native_chrome_item` (`scene/src/read.rs:273, 294`) depends on `!self.modals.is_empty()` and `self.modals.contains(&item.route)`, so any modal descendant pushed on top of a sheet root clears `self.modals`.

### Reachable trigger
- **Trigger A (split column 1 stays interactive behind a modal):** Open a 2-column split route at `800px` (`col 0`, `col 1`), then push a `modal` sheet (`column == 0`, `modal_group == 3`, `presentation == Sheet`). Query `inert` and `accepts_target` on a button in column 1.
- **Trigger B (child route pushed inside a modal clears `Snapshot::modals`):** Under `--cfg exact_native --cfg exact_typography --cfg exact_canvas_images`, open a `modal` sheet (`presentation == Sheet`, `modal_group == 3`) in a tabbed app (`TabBar` + `TabBarItem`s), then push a child route `/sheet/step2` inside the modal (`presentation == Push`, `modal_group == 3`). Also applies to `Presentation::FullScreen` modals, which never enter `self.modals`.

### Actual vs. expected
- **Actual:**
  - In Trigger A, `col0_btn` has `inert == true`, but `col1_btn` has `inert == false` and `accepts_target == true` while the modal sheet is open.
  - In Trigger B, entry 2 (the sheet root) becomes covered by entry 3 (`/sheet/step2`) and is removed from `self.modals`, while entry 3 (`presentation == Push`) is not inserted, leaving `self.modals` empty. Background `TabBar` items revert to `accepts == true`, and if an ancestor carries `AUTHOREDINERT`, controls inside `/sheet/step2` become `inert == true`.
- **Expected:** Cover all non-modal columns while any modal entry (`modal_group != 0`) is open (matching `engine/core-engine/src/covered.rs:109-128`), and populate `self.modals` using `modal_group != 0` so pushed modal descendants and full-screen modals keep background chrome blocked and preserve modal inert escape.
