**Verdict: proceed to implementation. Confidence 85/100.** The r2 direction is sound, but two claims in the RFC text do not hold against the code and should be corrected first; a third point is a representation choice worth deciding deliberately. Everything below is from reading the code; nothing was run.

## Remaining issues, most serious first

**1. The span-to-shape table is load-bearing for refinement checking, not only for `lean.rs`.**
- D2.2 says only `lean.rs` lacks a type environment. `RefinementChecker::check_expr` also lacks one where it matters: it scopes arrow parameters and enum-match bindings as `Ty::Unknown` (`contract/types/src/refinements/mod.rs:860`, `:871`).
- Today the shape comes from the callee name (`mod.rs:880`), so `rows.map(r => Row(r, qty=-1))` is always checked.
- With `r with { qty: -1 }`, D2.3's "via `infer(base)` or the span table" yields `Unknown` from `infer(base)` inside a callback, which is the most common update site. If `infer` is tried first, the `where` predicate is silently skipped.
- **Fix:** make the table the single authority for every consumer without a full scope, treat a missing entry as a refusal and never a skip, and add a refinement violation inside a `map` callback to the W1 list. Conflict refusal then becomes a real typing rule, and the RFC should state it as one.

**2. D1.3's formatter rule misses the layout every migrated site uses.**
- D1.3 keeps lines ending in `with {`. A single-line update that ends its line, such as `p = p with { x: p.x + 1 }`, takes a different path: step 3 of `rewrite_single_line_header` (`contract/syntax/src/fmt_slate.rs:448-462`, via `split_single_line_brace_block` at `:852`).
- The head contains no `match `, so the line is rewritten to `p = p with:` plus an indented row, and `format_canonical` fails closed.
- Most of the roughly 36 authored copy sites migrate to exactly this form.
- **Fix:** a small guard in step 3, but the normative text needs it; pass 1 only raised the multi-line case.

**3. A new `Expr::RecordUpdate` variant versus reusing `Expr::Call` with `NamedArg`s (about 60% that reuse is better).**
- A comparable variant, `Expr::Match`, is matched at 140 sites in 70 files, so D1.2's wiring list is large.
- The parser already desugars into `Call` with internal names: `x.length` (`parser/expr.rs:359`) and composite keys (`parser/collections.rs:37`).
- An internal callee carrying `[base, NamedArg…]` would leave substitution, inlining, sharing and the difftest's record-field mutations (`semantics/difftest/src/types.rs:375-403`) working unchanged. About six passes would need a special case.
- The cost is a string-keyed special case and losing compiler-enforced exhaustiveness. I did not audit which existing walkers have wildcard arms over `Expr`.

## Checked and found sound
- **Grammar:** the two-token `with {` guard is unambiguous; existing `with` clauses are parsed by dedicated paths, not through `postfix()`.
- **Lowering:** `compile(base)` already returns the precision `.field` requires, and `record()` is reusable as is.
- **Lean:** span-keyed tables have two precedents (`reads_length_field`, `prints_id_to_string`), and the difftest's refused-mutant path carries them through `original.types.clone()`.
- **Writes:** `put` and `add` already refuse a base (`collections.rs:660`), so retiring the copy form leaves collection writes alone.
