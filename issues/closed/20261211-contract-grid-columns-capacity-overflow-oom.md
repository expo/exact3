# Contract `@grid(columns=1e30)` panics with `capacity overflow` or OOMs the compiler

**Status:** Closed
**Systems:** Contract syntax normalization (`contract/syntax/src/normalize_vnext/view.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Validated `@grid(columns=...)` in `contract/syntax/src/normalize_vnext/view.rs` as a finite integer in `1..=64` before allocating the column template, emitting `lower-grid-columns` otherwise, covered by `grid_columns_rejects_overflow_large_and_fractional_values`.
**Severity:** P1
**Related:** LLP 1184 (Numeric narrowing, Unbounded allocation before validation), LLP 1223.001 D3, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`lower_list_sections` in `contract/syntax/src/normalize_vnext/view.rs:731-739` matches `Expr::Number(n, _) if n >= 1.0 => Some(n as usize)` without checking finiteness, integrality, or an upper bound, then immediately allocates `vec!["minmax(0, 1fr)"; cols]`.

### Reachable trigger
Run `contract check` or `exact check` on:

```contract
list:
  @grid(columns=1e30):
    for x in xs key=x:
      text x
```

(Or pass a large finite value such as `columns=1e9`, or a fractional value such as `columns=2.7`.)

### Actual vs. expected
- **Actual:** `1e30 as usize` saturates to `usize::MAX` and panics with `capacity overflow` (`exit 101`); smaller large literals like `1e9` OOM-kill the compiler; fractional values like `2.7` silently truncate.
- **Expected:** Validate that `columns` is a finite positive integer within a bounded cap (e.g. `1..=64`) before allocating, and emit a syntax/lowering diagnostic otherwise.
