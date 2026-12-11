# `delivered::show` replaces landed HTTP list replies with `Err(Failure::unspecified())`, breaking `Data::is_current`

**Status:** Closed
**Systems:** Core plan settlement and delivered lists (`engine/core-plan/src/state/delivered.rs`, `engine/core-plan/src/state/settlement.rs`, `engine/core-data/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Returned a `landed: bool` flag from `Session::show` into `settle_with_reply` so landed HTTP list deliveries produce `reply_outcome = Ok(())` and `data.spent` updates `held.answered`, preserving `Data::is_current` across refreshes and subsequent failures.
**Severity:** P1
**Related:** LLP 1184 (Two sources of truth, Sentinel confusion), LLP 1017.000, LLP 1240.004

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`Session::show` in `engine/core-plan/src/state/delivered.rs:395-406` overwrites `Ok(list)` with `Err(Failure::unspecified())` so the door skips element-wise type-checking. `engine/core-plan/src/state/settlement.rs:64-68` computes `reply_outcome` from `&reply` before `delivered::stage_reply` recovers the list, producing `reply_outcome = Err(None)`. Line 828 passes `Err(None)` to `data.spent`, which skips `held.answered = held.asked.clone()` (`engine/core-data/src/lib.rs:835-851`).

### Reachable trigger
1. Run a Contract app with a fetched list resource (`resource items = fetchItems() as shape Item[] else empty()`) feeding a keyed `for` loop (`DELIVERED` active) and reading `current(items)`.
2. Deliver HTTP 200 `[{"id":"1","title":"One"}]`. `current(items)` shows `"CURRENT"` via `stage_reply`.
3. Trigger `refresh items` or deliver a subsequent HTTP 500 failure.

### Actual vs. expected
- **Actual:** `after 200` displays `["CURRENT"]`, but during refresh it drops to `["STALE"]` and after HTTP 500 remains `["STALE"]`, even though the same args already succeeded with HTTP 200. This also breaks `is_resource_current` checks for conditional `304` and `kept_seed` (`engine/core-engine/src/data.rs:887`, `engine/core-plan/src/state/data.rs:245`), allowing stale boot `kept_seed` data to overwrite newer live data on refresh.
- **Expected:** Preserve a `landed: bool` flag so `reply_outcome` is `Ok(())` for landed list deliveries and `data.spent` updates `held.answered`.
