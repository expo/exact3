# `store/web` native part-table traversals omit child-level validation, allowing infinite loop, stack overflow, or OOM on cyclic pages

**Status:** Closed
**Systems:** store (`store/web/src/native/parts/table.rs`, `store/web/src/native/runs/budget.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced `level <= 32` in `Decoded::written` and strictly decreasing `parent.level - 1` child-level checks across `Table::lookup`, `Table::groups`, `Table::parts`, `Table::pages`, `Table::edit`, `Table::reaches` (`store/web/src/native/parts/table.rs`), and `Parts::prepare_tables` (`store/web/src/native/runs/budget.rs`), returning `Err(Refusal::CannotRecover)` on any violation; added regression tests in `store/web/tests/native_parts/tables.rs` and `store/web/tests/native_parts/advice.rs`.
**Severity:** P1
**Related:** LLP 1184 (copy-paste drift, self-aliasing and cycles, unbounded recursion)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

While `Walk::next` (`store/web/src/native/parts/table.rs:509-515`) verifies `parent.level.checked_sub(1) == Some(page.level)` and `store/reader/src/native.rs:1180-1181` checks `level.is_some_and(|l| page[0] != l) || page[0] > 32`, six sibling traversals omit child-level and maximum-level validation:

- `store/web/src/native/parts/table.rs:144-167` (`Decoded::written`)
- `store/web/src/native/parts/table.rs:233-263` (`Table::lookup` — infinite loop)
- `store/web/src/native/parts/table.rs:266-292` (`Table::groups` — unbounded recursion / stack overflow)
- `store/web/src/native/parts/table.rs:295-316` (`Table::parts`, `Table::pages` — infinite loop + OOM)
- `store/web/src/native/parts/table.rs:338-398` (`Table::edit`, `Table::reaches` — unbounded recursion / stack overflow)
- `store/web/src/native/runs/budget.rs:74-108` (`Parts::prepare_tables` — unbounded loop)

### Reachable trigger
Open a native partition with a damaged or forged CRC-32C run-file part table containing a two-page cycle (`P1(level = 1) -> P2(level = 1) -> P1`, forgeable because CRC-32C is linear) and call `get`, `get_many`, or `maintain`.

### Actual vs. expected
- **Actual:** Traversal hangs in an infinite loop (`lookup`, `prepare_tables`), overflows the stack (`groups`, `edit`, `reaches`), or exhausts memory (`parts`, `pages`).
- **Expected:** Enforce strict strictly-decreasing child levels (`page.level == parent.level - 1`) and `level <= 32` across all part-table traversals, returning `Err(Refusal::CannotRecover)` on any mismatch.
