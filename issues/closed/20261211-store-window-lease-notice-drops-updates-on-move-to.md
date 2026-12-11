# `store/collection`: Window `Lease::notice` drops commit/mark/ticket notices during an in-flight `move_to`, serving stale rows and `head`

**Status:** Closed
**Systems:** store (`store/collection/src/window/change.rs`, `store/collection/src/window/mod.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Stored `selection_prefix` on `Lease` (`store/collection/src/window/mod.rs`) and tracked notices in `Lease::notice` and `update_tickets` (`store/collection/src/window/change.rs`) against `lease.selection` / `lease.selection_prefix` rather than dropping notices whenever in-flight `lease.demand` points elsewhere; added regression test `window_lease_delivers_commits_across_in_flight_move_to_round_trip` in `store/collection/tests/acceptance.rs`.
**Severity:** P1
**Related:** LLP 1184 (implicit state machines, two sources of truth, under-keyed cache), LLP 1172.026.005

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

While a window receipt is in flight (`lease.selection == A`), calling `Engine::move_to` (`store/collection/src/window/mod.rs:134-150`) to a different collection or prefix `B` updates `lease.demand = demand_B` while leaving `lease.selection == A`. Subsequent commit, mark, or ticket notices for `A` hit `Lease::notice` (`store/collection/src/window/change.rs:30-49`, specifically `:36-40`), which checks `lease.demand.collection != id || prefix_key(&lease.demand.prefix) != Some(&lease.selection.1)` and returns early, dropping all notices for `A`. If the caller moves back to `A` before credit returns, `return_credit` -> `prepare_view` (`window/mod.rs:188-247`) sees `active.refresh == false` and reuses the stale pre-commit `prior.view` and `head`.

### Reachable trigger
1. `let r1 = engine.open(demand_A)?;` on collection/prefix `A` (keeping receipt `r1` in flight).
2. `engine.move_to(r1.lease, demand_B)?;` to a different collection or prefix `B`.
3. Commit edits (e.g., `seq = 2`, updating `row5` to `"UPDATED-5"`), `Mark(Hole)`, or `begin_page` on `A` via `source_grant(...).apply(...)`.
4. Before returning credit, call `engine.move_to(r1.lease, demand_A2)?;` back to `A`.
5. Call `engine.return_credit(r1.lease, r1.next)?;`.

### Actual vs. expected
- **Actual:** `return_credit` reuses pre-commit `prior.view` and reports `receipt.head == 1` with `row5 == "v0-5"` while the store holds `head == 2` and `"UPDATED-5"`.
- **Expected:** Track notices against `lease.selection` (or invalidate `prior.view` / force `refresh = true` whenever `move_to` leaves and returns to `selection`) so window coherence holds and `receipt.head == 2` with `"UPDATED-5"` is served.
