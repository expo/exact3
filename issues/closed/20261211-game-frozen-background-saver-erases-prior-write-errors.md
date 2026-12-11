# `game/core/save/frozen`: `BackgroundSaver` erases earlier durable write failures whenever a later queued op succeeds

**Status:** Closed
**Systems:** game (`game/core/src/save/frozen.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Latched the first unacknowledged durable write failure in `QueueState::latched_error` so later succeeding operations never clear earlier failures, surfacing it from `poll_status()` and consuming/reporting it in `flush()`, with a partial-failure regression test in `game/core/tests/frozen_snapshot_018.rs`.
**Severity:** P1
**Related:** LLP 1184 (swallowed errors, halfway failure)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `game/core/src/save/frozen.rs:286-296,377-387`, line 291 unconditionally resets `state.last_error = None` whenever a queued background storage operation returns `Ok(())`. If an earlier write in the queue failed, any subsequent succeeding operation (such as writing a different slot or dropping a temp key) wipes out the failure before the caller calls `flush()` or `poll_status()`.

### Reachable trigger
Enqueue `submit_keep("slot-a", snap)` (or `submit_put_raw("slot-a", ...)`) where `store.put` fails, followed by `submit_put_raw("slot-b", ...)` (or `submit_drop("tmp")`) which succeeds, then call `flush()` and `poll_status()`.

### Actual vs. expected
- **Actual:** `flush()` returns `Ok(())` and `poll_status().last_error` is `None`, even though `"slot-a"` was never durably saved (`slot-a_saved = false`).
- **Expected:** Latch and surface every unacknowledged write failure (or track failures per slot/batch until explicitly reported to `flush()` / `poll_status()`) so a later unrelated success never hides an earlier durable save error.
