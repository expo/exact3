# `ActorDoor::sign_out()` fails to clear `ordering_cursors` and saturates `account_partition_epoch` at `u64::MAX`

**Status:** Closed
**Systems:** Data actor API door (`data/actor-api/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Cleared `ordering_cursors` in `ActorDoor::sign_out()` and handled `account_partition_epoch.checked_add(1)` overflow by cancelling existing streams and draining all queued frames at `u64::MAX`; added regression test in `data/actor-api/tests/explorer.rs`.
**Severity:** P2
**Related:** LLP 1184 (Incomplete reset, Boundaries), LLP 1192 D1

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`ActorDoor::sign_out()` (`data/actor-api/src/lib.rs:634-643, 763-771`) does not clear `ordering_cursors` across account transitions and advances `account_partition_epoch` using `saturating_add(1)`.

### Reachable trigger
1. Sign in as Account A, fill `ordering_cursors` up to `max_ordering_cursors`, and call `door.sign_out()`.
2. Sign in as Account B and apply a delta with a new ordering key (or probe an ordering key previously used by Account A).
3. Repeat sign-out when `account_partition_epoch == u64::MAX`.

### Actual vs. expected
- **Actual:** Account B's first delta with a new ordering key fails with `Err(BudgetExceeded { field: "max_ordering_cursors" })` (cross-account DoS), while reusing an ordering key from Account A succeeds (leaking key presence across accounts). At `u64::MAX`, `saturating_add(1)` leaves `account_partition_epoch` unchanged so queued frames are not cleared.
- **Expected:** Clear `ordering_cursors` in `ActorDoor::sign_out()` and handle epoch advancement without silently leaving queued frames intact at `u64::MAX` (e.g., always drain queued frames on sign-out and use a non-saturating or guarded epoch transition).
