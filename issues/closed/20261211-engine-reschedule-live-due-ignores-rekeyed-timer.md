# `Session::reschedule_live_due` re-anchors re-keyed repeating timers to their discarded `nominal` phase

**Status:** Closed
**Resolution:** Tracked `rearmed_live` on `TimerSlot` in `engine/core-plan/src/state/timers.rs` and delegated `Session::reschedule_live_due` to `timers::reschedule_live` so a repeating timer re-keyed or re-armed during firing keeps its fresh `done + interval` anchor instead of reverting to `beat_after(old_nominal, ...)`.
**Systems:** Core plan live timer rescheduling (`engine/core-plan/src/state.rs`, `engine/core-plan/src/state/timers.rs`, `engine/core-engine/src/data.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Two sources of truth, Out of order, Copy-paste drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

When a repeating timer fires and its action updates the timer's `key`, `timers::step` (`engine/core-plan/src/state/timers.rs:234-246`) detects `slot.current_key != old_key` and schedules a fresh interval from the completion time. Immediately afterward, `CoreEngine` (`engine/core-engine/src/data.rs:525, 661`) calls `Session::reschedule_live_due` (`engine/core-plan/src/state.rs:651-664`), which ignores the key change and overwrites `slot.next_ms` with `beat_after(old_nominal, interval, done)`, violating `timers::step` and Lean `gateTimer` semantics (`semantics/Contract/Runtime.lean:830-845`).

### Reachable trigger
1. Run a Contract app with `task pulse key=phase` -> `every(1000, tick)` where `tick` increments `phase`.
2. Attach a `live_clock`, advance the live clock to `1950.0`, and fire the initial `1000.0` deadline via `post_deadline(arm, 1950.0)`.
3. Inspect the next armed deadline.

### Actual vs. expected
- **Actual:** `timers::step` sets the re-keyed deadline to `1950.0 + 1000.0 = 2950.0`, then `reschedule_live_due` overwrites it with `beat_after(1000.0, 1000.0, 1950.0) = 2000.0` (firing 50 ms later on the discarded old phase).
- **Expected:** Preserve `old_key` / re-arm state in `reschedule_live_due` (matching `timers::step:239-243`) so a re-keyed timer remains scheduled at `done + interval` (`2950.0`).
