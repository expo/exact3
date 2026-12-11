# `store/collection`: `Reader::patch` returns spurious `Refusal::DamagedStore` after `Engine::reclaim()` deletes a row queued in `lease.points`

**Status:** Closed
**Systems:** store (`store/collection/src/window/read.rs`, `store/collection/src/window/change.rs`, `store/collection/src/window/run.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Cleared `lease.points` and `lease.point_bytes` whenever coverage invalidation sets `lease.coverage = true` (and stopped queuing further points while `lease.coverage` is set) in `store/collection/src/window/change.rs`, and skipped `reader.patch(lease)` when `lease.coverage` is true in `store/collection/src/window/run.rs`; added regression test `window_patch_succeeds_after_hole_mark_and_reclaim_of_gathered_points` in `store/collection/tests/acceptance.rs`.
**Severity:** P1
**Related:** LLP 1184 (two sources of truth, incomplete reset)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

When a collection receives `DeltaEdit::Mark(Mark { span, coverage: Coverage::Hole })`, `Lease::notice` (`store/collection/src/window/change.rs:64-69,178-190`) sets `lease.coverage = true; lease.refresh = true;` without clearing `lease.points`. Later, `run::read` (`store/collection/src/window/run.rs:120`) still unconditionally calls `reader.patch(lease)` even when `lease.coverage == true`. If `Engine::reclaim()` has already reclaimed a row `K` that was queued in `lease.points` as `Body::Gather` (or needing apart-field completion), `Reader::patch` (`store/collection/src/window/read.rs:200-248`, specifically `:234`) reads `None` from the byte store and fails with `Err(Refusal::DamagedStore)` on a completely healthy store.

### Reachable trigger
1. Open a window lease on collection `C` with credit in flight.
2. Commit rows totaling more than `BYTE_CAP` (4 MiB) into `C` so at least one row `K` is queued in `lease.points` as `Body::Gather` (or move a row with an unchanged apart field into the window so `Reader::complete` returns `Ok(None)`).
3. Apply `DeltaEdit::Mark(Mark { span, coverage: Coverage::Hole })` covering `K`.
4. Run `engine.reclaim()` until the hole's reclaim job deletes `K` from the byte store.
5. Call `engine.return_credit(...)` (or `take_receipt` / `move_to`).

### Actual vs. expected
- **Actual:** `engine.return_credit` fails with `Err(Refusal::DamagedStore)` at `read.rs:234`.
- **Expected:** Clear or bypass stale `lease.points` when hole coverage invalidates them (or skip `Reader::patch` when full refresh is already required) and succeed with accurate hole coverage.
