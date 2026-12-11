# `LayoutJob::txn_set_text_style` and `txn_set_paragraph_limit` call non-local `tree.touch(key)`, corrupting ancestor epochs on rollback

**Status:** Closed
**Systems:** layout (`layout/api/src/incremental.rs`, `layout/api/src/style.rs`, `layout/api/src/style/undo.rs`, `layout/api/src/incremental/rollback.rs`, `layout/api/src/incremental/children.rs`), engine (`engine/core-layout/src/inline.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added `SimpleTree::set_text_style_local` (with `adjust_crossed` and `adjust_child_refusal` ancestor crossing marks) and `SimpleTree::set_paragraph_limit_local` in `layout/api/src/style/undo.rs`, wired `LayoutJob::txn_set_text_style` and `txn_set_paragraph_limit` (`layout/api/src/incremental.rs`) to use them without touching ancestor epochs, and fixed `set_text_style` refusal bitmap propagation in `layout/api/src/style.rs`; added regression test `txn_text_style_and_paragraph_limit_preserve_ancestor_epochs_and_rollback_cleanly` in `layout/api/src/incremental/rollback.rs`.
**Severity:** P1
**Related:** LLP 1184 (incomplete rollback, incomplete dirty propagation, sibling drift), LLP 1190 C5

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Unlike every other `txn_*` method in `layout/api/src/incremental.rs`, `txn_set_text_style` and `txn_set_paragraph_limit` (`incremental.rs:712-752`, called in production from `engine/core-layout/src/inline.rs:617,651,684,698`) record `TxnUndo::Fields { key, snapshot, parent_epoch: None }` (`rollback.rs:252-262`, snapshotting only `child`) and then call `self.tree.set_text_style` / `self.tree.set_paragraph_limit` (`style.rs:1255-1262,1286-1308`). Both call `self.touch(key)`, mutating `epoch = self.turn` on every ancestor up to the root outside the undo log. On live revalidation, `set_text_style` also calls `self.adjust(...)` instead of `adjust_crossed(...)`, failing to mark ancestors dirty when `SubtreeDeps`/`SubtreeHints` or `unsupported_boxes` cross zero, and defeats `asked_above` (`children.rs:438-446`) boundary short-circuiting because `parent.epoch` is bumped without marking `parent` dirty.

### Reachable trigger
Call `begin_txn()` -> `txn_set_text_style(child, ts)` or `txn_set_paragraph_limit(child, limit)` -> `rollback_txn(...)` on a tree with a root and parent above `child`.

### Actual vs. expected
- **Actual:** After `rollback_txn`, `root.epoch` and `parent.epoch` remain permanently bumped (`Epoch(1) -> Epoch(2)` / `Epoch(0) -> Epoch(2)` and `Epoch(2) -> Epoch(3)`), `state_text()` equality fails (violating LLP 1190 C5), and future turns lose `asked_above` isolation.
- **Expected:** Use `*_local` mutations with proper undo capture and `adjust_crossed(...)` propagation matching sibling `txn_*` methods so rollback restores identical tree state and live turns propagate dirty flags accurately.
