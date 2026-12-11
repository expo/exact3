# `RefinementChecker::eval_fact` drops `record_update_shape` on `(r with { ... }).field` inside `map` callbacks

**Status:** Closed
**Systems:** Contract refinement type checker (`contract/types/src/refinements/eval.rs`, `contract/types/src/refinements/mod.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `RefinementChecker::eval_fact` in `contract/types/src/refinements/eval.rs` to check overwritten fields and fall back to `record_update_shape` on `Expr::RecordUpdate` projections, covered by `refinements_eval_fact_preserves_record_update_shape_inside_map_callback`.
**Severity:** P2
**Related:** LLP 1184 (Incomplete walks, Copy-paste drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`contract/types/src/refinements/mod.rs:930-935` handles `record_update_shape` in `check_expr`, but `RefinementChecker::eval_fact` (`contract/types/src/refinements/eval.rs:175-203`) was not updated with the same handling. As a result, field projections on record-update expressions inside `map` callbacks lose their refinement invariants.

### Reachable trigger
Type-check an expression `items.map((r) => takeQty((r with { price: 2 }).qty))` where `Item.qty: number where 1..100` and `takeQty(q: number where 1..100)`.

### Actual vs. expected
- **Actual:** Compilation fails with a false `[type-refinement-unproved]` diagnostic on `(r with { price: 2 }).qty`.
- **Expected:** Preserve unchanged field refinements across `r with { ... }` in `RefinementChecker::eval_fact` (matching `check_expr` in `refinements/mod.rs:930-935`) so `takeQty((r with { price: 2 }).qty)` type-checks cleanly.
