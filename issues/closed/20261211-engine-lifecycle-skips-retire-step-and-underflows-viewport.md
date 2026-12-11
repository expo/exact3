# `Lifecycle<E, P>` omits `Engine::retire_step` delegation and can underflow `events_before_viewports` in `post_viewport`

**Status:** Closed
**Resolution:** Delegated `Engine::retire_step` to `self.engine.retire_step()` in `Lifecycle<E, P>` (`engine/core-engine/src/lifecycle.rs`) and reconciled `events_before_viewports` and queued viewport event counters against actual pending counts without underflowing.
**Systems:** Core engine lifecycle wrapper (`engine/core-engine/src/lifecycle.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Dropped plumbing, Two sources of truth)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `retire_step` reproduced by running; `post_viewport` underflow verified by reading).

`Lifecycle<E, P>` in `engine/core-engine/src/lifecycle.rs` has two defects:
1. `impl Engine for Lifecycle<E, P>` (`lifecycle.rs:321-426`) does not implement `retire_step`, inheriting the trait's default no-op `true` instead of delegating to `self.engine.retire_step()`.
2. `post_viewport` (`lifecycle.rs:304-318`) computes `pending - self.events_before_viewports` at line 314, while `run_next` (`lifecycle.rs:257-266`) decrements `events_before_viewports` by a hardcoded `1` and direct draining via `engine_mut()` does not update it at all.

### Reachable trigger
- **`retire_step`:** Wrap `CoreEngine` in `Lifecycle::select(core)`, open `"/"`, and call `Engine::retire_step()` (as in `engine/worker`'s shutdown loop).
- **`post_viewport` underflow:** Post an event (`posted_len == 1`), call `post_viewport(vp1)` (`events_before_viewports = 1`), drain the event via `lifecycle.engine_mut().run()`, `take_posted()`, or a `LifecyclePublisher::run` consuming more than 1 queued event, then call `post_viewport(vp2)`.

### Actual vs. expected
- **Actual:**
  - After `Engine::retire_step()` on `Lifecycle`, `still_open == true` and `live_clock` returns `Accepted`; the wrapped engine is never retired.
  - In `post_viewport(vp2)`, `0 - 1` panics with subtraction underflow in debug builds or wraps to `usize::MAX` in release builds.
- **Expected:** Delegate `retire_step` to `self.engine.retire_step()` (so `still_open == false`, `live_clock` returns `Verdict::Ended`, and bounded layout retirement executes), and clamp/track `events_before_viewports` against actual pending event counts without underflowing.
