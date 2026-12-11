# `contract/validate` fails open on write-allowlist enforcement when `declared.is_empty()`

**Status:** Closed
**Systems:** Contract plan bytecode validator (`contract/validate/src/lib.rs`, `contract/validate/src/dag.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Removed the `declared.is_empty()` bypass in `contract/validate/src/lib.rs` and `contract/validate/src/dag.rs` so empty write allowlists on read-only actions and derives reject any `StoreSlot` with `BodyVerdict::Mismatch`, covered by `empty_write_allowlist_refuses_store_slot_in_actions_and_derives`.
**Severity:** P2
**Related:** LLP 1184 (Fail-open defaults, Boundaries), LLP 1196 D5a

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Both `contract/validate/src/lib.rs:655` and `contract/validate/src/dag.rs:186` skip write-allowlist enforcement when `declared.is_empty()`. This conflates derive bodies (which have no write allowlist because they must never write) with read-only actions whose declared `writes` list is empty (`writes = []`).

### Reachable trigger
Run `validate_plan` on a lowered plan whose read-only action (`writes = []`) or derive body executes a `StoreSlot(s)` instruction.

### Actual vs. expected
- **Actual:** Because `declared.is_empty()` is `true`, allowlist enforcement is skipped and `validate_plan` reports `BodyVerdict::Validated` instead of `Mismatch`.
- **Expected:** Always enforce the write allowlist against every `StoreSlot` (treating an empty allowlist on read-only actions and derives as permitting zero slot writes), returning `Mismatch` if any `StoreSlot` executes.
