# `GridLineNames::resolve_nth` and `resolve_span_from` panic on `i32::MIN` / `i32::MAX` overflow instead of returning `Err("grid-line")`

**Status:** Closed
**Systems:** layout (`layout/grid/src/named_lines.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced unchecked negation, addition, and subtraction in `GridLineNames::resolve_nth` and `GridLineNames::resolve_span_from` (`layout/grid/src/named_lines.rs`) with checked signed arithmetic returning `Err("grid-line")` on overflow; added regression test `resolve_pair_and_span_from_refuse_signed_overflow_without_panicking`.
**Severity:** P1
**Related:** LLP 1184 (boundaries, unchecked signed arithmetic overflow)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`layout/grid/src/named_lines.rs:193,200,251,253,268,270` perform unchecked negation, addition, and subtraction on `i32` line indices and `explicit_tracks` (`tracks + 2` at `:251`), despite neighboring lines using `checked_add` / `checked_sub` and returning `Err("grid-line")`.

### Reachable trigger
Call public `GridLineNames::resolve_pair` with any of:
1. `resolve_pair(["-2147483648 foo", "auto"], 2, true)`
2. `resolve_pair(["2147483647", "span 1 foo"], 2, true)`
3. `resolve_pair(["span 2 foo", "2147483647"], 0, true)`
4. Or `explicit_tracks == i32::MAX`.

### Actual vs. expected
- **Actual:** All three probe calls panic in debug (`attempt to negate/add/subtract with overflow` at `named_lines.rs:193`, `:251`, and `:270`) and silently wrap to wrong grid lines in release builds.
- **Expected:** Use checked signed arithmetic across `resolve_nth` and `resolve_span_from` and return `Err("grid-line")` on overflow.
