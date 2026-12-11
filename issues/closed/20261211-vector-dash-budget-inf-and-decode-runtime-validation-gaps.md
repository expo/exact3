# `vector`: `check_dash_budget` allows `period` overflow to `f32::INFINITY`, and `decode_runtime` accepts invalid `align_byte`, non-group parents, and unvalidated `row_count` preallocation

**Status:** Closed
**Systems:** vector (`vector/src/record.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected non-finite summed dash `period` in `check_dash_budget` and rejected `align_byte > 9`, non-group (shape) parent nodes, `row_count > (bytes.len() - at) / 5` before `Vec::with_capacity`, and trailing bytes in `decode_runtime`, covered by `seeded_dash_period_overflow_and_decode_runtime_header_tree_row_guards`.
**Severity:** P2
**Related:** LLP 1184 (boundaries, trust boundaries), LLP 1210.000 D6.2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Four validation gaps exist in `vector/src/record.rs`:

1. **`check_dash_budget` overflow (`record.rs:395-408`, verified by running):** Summing `period += d` overflows to `f32::INFINITY`, making `len / period == 0.0` and bypassing the dash-count budget check.
2. **Out-of-range `align_byte` (`record.rs:449-450`, verified by running):** `decode_runtime` accepts `align_byte >= 10`, constructing `Align::Fit(x, y)` with `y > 2` in violation of the `0..=2` invariant documented at `record.rs:31-32`.
3. **Non-group parents, unvalidated preallocation, and trailing bytes (`record.rs:488-502,628`, verified by reading):** `decode_runtime` allows a shape node (`kind != 0`) to be named as `parent` of a child node, pre-allocates `Vec::with_capacity(row_count)` up to 65,535 before checking remaining bytes, and silently ignores trailing bytes.

### Reachable trigger
1. Call `check_dash_budget(&g, &[f32::MAX, f32::MAX])`.
2. Call `decode_runtime` with `align_byte = 250`, a shape node referenced as a `parent`, or a short payload claiming `row_count = 65535`.

### Actual vs. expected
- **Actual:** `check_dash_budget` returns `Ok(())`; `decode_runtime` returns `Ok(Align::Fit(0, 83))`, permits shape parents, allocates up to 65,535 rows before bounds-checking, and ignores trailing bytes.
- **Expected:** Reject `!period.is_finite()` in `check_dash_budget`; reject `align_byte > 9`, non-group parents, `row_count * 5 > remaining_bytes` before allocation, and trailing bytes in `decode_runtime` per LLP 1210.000 D6.2.
