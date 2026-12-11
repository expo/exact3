# `polls::beat_after` panics in debug (`u64::MAX + 1`) and hangs forever in release for small positive poll periods

**Status:** Closed
**Systems:** Core data polling scheduler (`engine/core-data/src/polls.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rewrote `polls::beat_after` to compute step counts in `f64` with `#![no_std]`-clean `floor_f64` and terminate with `f64::INFINITY` whenever `next` is non-finite or fails to advance strictly past the prior value, eliminating debug `u64` overflow panics and ULP infinite loops.
**Severity:** P1
**Related:** LLP 1184 (Numeric narrowing, Integer overflow, Infinite loop)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`polls::beat_after` in `engine/core-data/src/polls.rs:98-111` (called from `Samples::step` and `Samples::reschedule_live`) converts `((cutoff - nominal) / period)` via `as u64`, adds `1`, and refines `next` with `while next <= cutoff { next += period; }`. For small positive poll periods at large clocks, this overflows `u64` or stalls on floating-point ulp precision.

### Reachable trigger
Declare a module with a small positive poll interval and advance the clock:
- **Case A:** `"poll": {"default": 0.0001}` (`1e-4`) at `cutoff = MAX_CLOCK` (`9_007_199_254_740_991.0`) or at a realistic wall/uptime timestamp around `1.7e12`: `((cutoff - nominal) / period) as u64` saturates to `u64::MAX`, then `+ 1` panics in debug builds or wraps to `0` and enters an infinite loop in release builds.
- **Case B:** `"poll": {"default": 0.5}`, `nominal = 0.5`, `cutoff = MAX_CLOCK`: `steps as f64` rounds to even (`18_014_398_509_481_980.0`), leaving `next = 9_007_199_254_740_990.0 <= cutoff`; then `while next <= cutoff { next += 0.5; }` loops forever in both debug and release because `9_007_199_254_740_990.0 + 0.5 == 9_007_199_254_740_990.0`.

### Actual vs. expected
- **Actual:** Panics on `u64::MAX + 1` in debug builds, or hangs indefinitely in release (and in both modes for the `0.5` ULP rounding case).
- **Expected:** Compute step counts in `f64` with `floor` and guard `next <= prev` / `!next.is_finite()`, matching `engine/core-plan/src/state/timers.rs:189-198, 222`.
