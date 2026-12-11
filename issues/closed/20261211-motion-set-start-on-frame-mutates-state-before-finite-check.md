# `motion::Engine::set_start_on_frame` mutates `self.shown` and `self.now` before checking `at.is_finite()`, wedging the engine

**Status:** Closed
**Systems:** motion (`motion/src/engine/first_frame.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Validated `at.is_finite()` at the top of `Engine::set_start_on_frame` in `motion/src/engine/first_frame.rs` before mutating `self.shown`, `self.now`, or `self.start_on_frame`, covered by `set_start_on_frame_rejects_non_finite_without_mutating_clock_state`.
**Severity:** P1
**Related:** LLP 1184 (halfway failure, mutating state before error check)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `motion/src/engine/first_frame.rs:31-47,60-63`, `Engine::set_start_on_frame` assigns `self.shown = f64::NEG_INFINITY; self.now = self.now.max(at);` at lines 39-40 before calling `self.start_pending(at, true)?` at line 41, which performs the `at.is_finite()` validation. Passing `f64::INFINITY` poisons `self.now` to `inf` before returning `Err(EngineError::NonFinite)`, and passing `f64::NAN` clobbers `self.shown = f64::NEG_INFINITY` before returning `Err(EngineError::NonFinite)`.

### Reachable trigger
```rust
engine.set_start_on_frame(true, 0.0)?;
engine.present_frame(1.0)?;
let _ = engine.set_start_on_frame(false, f64::INFINITY);
engine.advance(2.0)
```

### Actual vs. expected
- **Actual:** `set_start_on_frame` returns `Err(NonFinite)` while leaving `sample_time() == inf`, causing every subsequent `advance(2.0)` to fail permanently with `Err(ClockWentBackwards)`.
- **Expected:** Validate `at.is_finite()` before mutating `self.shown` or `self.now` so `Err(EngineError::NonFinite)` leaves the engine state unchanged.
