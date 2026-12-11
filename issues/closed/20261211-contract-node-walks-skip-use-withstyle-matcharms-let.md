# Incomplete `Node` walks in `assert_scenarios` purity check and `snapshot` check skip `Use`, `WithStyle`, `MatchArms`, and `Let`

**Status:** Closed
**Systems:** Contract CLI assert scenarios and snapshot checker (`contract/cli/src/assert_scenarios.rs`, `contract/cli/src/snapshot.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced `_ =>` wildcards with exhaustive `Node` matches covering `Use`, `WithStyle`, `MatchArms`, `Let`, and `Section` in `contract/cli/src/assert_scenarios.rs` and `contract/cli/src/snapshot.rs`, covered by `assert_scenarios_purity_checks_use_args_and_with_style_attrs` and `snapshot_check_inspects_match_arms_let_and_with_style`.
**Severity:** P2
**Related:** LLP 1184 (Incomplete walks, Closed vocabularies)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `assert_scenarios` reproduced by running; `snapshot.rs` verified by reading).

Two view `Node` walkers use `_ =>` wildcards and miss AST variants:
1. **`contract/cli/src/assert_scenarios.rs:554-571`:** `_ => false` skips `Node::Use { args }` and `Node::WithStyle { attrs }`, missing impure expressions passed into child components or style attributes.
2. **`contract/cli/src/snapshot.rs:161-232`:** `_ => {}` skips expression checks on `Node::MatchArms.subject`, `Node::Let.value`, and `Node::WithStyle.attrs`, bypassing `snapshot-fn` and `snapshot-request` restrictions.

### Reachable trigger
1. Run an `assert App()` scenario on a component `App` whose view passes `top(nav).name` via `Child(label=top(nav).name)` (or inside `Node::WithStyle.attrs`).
2. Place a forbidden snapshot function or request expression inside `Node::MatchArms.subject`, `Node::Let.value`, or `Node::WithStyle.attrs` in a snapshot-checked component.

### Actual vs. expected
- **Actual:**
  1. `App` evades `assert-component-impure` and fails late inside wrapper compilation with `[assert-eval] failed to typecheck ...: declare routes to use top`.
  2. Expressions in `MatchArms.subject`, `Let.value`, and `WithStyle.attrs` bypass `snapshot-fn` / `snapshot-request` checks.
- **Expected:** Replace `_ =>` wildcards with exhaustive `Node` matches covering `Use`, `WithStyle`, `MatchArms`, and `Let` in both `assert_scenarios.rs` and `snapshot.rs`.
