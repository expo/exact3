# `formatTime` and localized time formatters output `"12:00 PM"` or `"24:00"` for tiny negative wall times

**Status:** Closed
**Resolution:** Reduced remainders `>= 86_400_000.0` to `0.0` in `engine/core-eval/src/format/locale.rs`, `engine/stdlib/src/time.rs`, and `engine/core-plan/src/live_time.rs` so tiny negative wall times wrap to midnight (`12:00 AM` / `00:00`) rather than hour 24.
**Systems:** Core eval and stdlib time formatting (`engine/core-eval/src/format/locale.rs`, `engine/stdlib/src/time.rs`, `engine/core-plan/src/live_time.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1184 (Numeric precision, Boundaries, Cross-platform parity)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `engine/core-eval/src/format/locale.rs:341-370`, `engine/stdlib/src/time.rs:91-107` (reached via `engine/core-eval/src/calls.rs:280`), and `engine/core-plan/src/live_time.rs:197`, negative wall-time remainders in `(-2^-28, 0)` add `86_400_000.0` in IEEE-754 `f64`, which rounds up to exactly `86_400_000.0` and yields `hour = 24`.

### Reachable trigger
Evaluate `formatTime(0, -1e-15, "short")` (or any `wall` in `(-2^-28, 0)` with 12-hour or 24-hour localized formatting).

### Actual vs. expected
- **Actual:** `formatTime(0, -1e-15, "short")` returns `"12:00 PM"` (noon) while `formatDate(0, -1e-15, "iso")` returns `"1969-12-31"` and Web JS (`web/src/expr_helpers.rs:73`) returns `"12:00 AM"`. Localized 24-hour formats emit `"24:00"`.
- **Expected:** Reduce any remainder `rem >= 86_400_000.0` to `0.0` (wrapping the day if needed) so `hour` is always in `0..24` and matches `"12:00 AM"` / `"00:00"`.
