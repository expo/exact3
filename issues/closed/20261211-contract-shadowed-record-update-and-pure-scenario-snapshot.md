# Shadowed `RecordUpdate` base bypasses `analyze-read-after-assign`, and `PureScenario` violates action snapshot semantics

**Status:** Closed
**Systems:** Contract analyzer and pure scenario runner (`contract/analyze/src/rereads.rs`, `contract/cli/src/assert_scenarios.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Passed active `bound` names into `copied()` in `contract/analyze/src/rereads.rs` so shadowed `RecordUpdate` bases are treated as full slot writes, and split `PureScope` into immutable `read_slots` (`&self.slots`) and mutable `write_slots` (`&mut next_slots`) in `contract/cli/src/assert_scenarios.rs` to match action snapshot semantics, covered by `shadowed_record_update_triggers_read_after_assign_and_pure_scenario_uses_snapshot` and `pure_scenario_act_reads_pre_action_snapshot_not_pending_writes`.
**Severity:** P1
**Related:** LLP 1184 (Shadowing, Asymmetric runtime semantics), LLP 1172.013 Q9, LLP 1249 D2, LLP 1223.002 D2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two coupled bugs affect record updates and action-body reads:
1. **`contract/analyze/src/rereads.rs:24-41, 100-105`:** Line 90 checks `!bound.contains(&n.as_str())`, but `copied(target, expr)` (line 104) ignores `bound`. When an action parameter or `match` binding shadows a state slot `p`, `p = p with { a: 30 }` uses the shadowed binding as its base (overwriting `p.b` as well), yet `rereads.rs` falsely records `fields: Some({"a"})` and omits `analyze-read-after-assign` on subsequent `p.b` reads.
2. **`contract/cli/src/assert_scenarios.rs:48-54, 79-91, 210-220`:** `PureScope::slot` reads mutated `&mut next_slots` instead of the pre-action snapshot `saved`, violating action snapshot semantics (`LLP 1172.013` Q9) and diverging from `CoreSession` and Lean.

### Reachable trigger
Check and run an assertion on:

```contract
type Pair = { a: number, b: number }
component App:
  state p = Pair(a=1, b=2)
  state opt: Pair? = some(Pair(a=10, b=20))
  state out = 0
  action act:
    match opt:
      some(p):
        p = p with { a: 30 }
      none:
        out = 0
    out = p.b
```

Run `assert App(): do act; expect out === 2` alongside `exact test` checking `out == "2"`.

### Actual vs. expected
- **Actual:** `contract check` fails to emit `analyze-read-after-assign` on `out = p.b` (and likewise when `action act(p: Pair)` shadows `p`). Under `exact test`, `out` evaluates to `2` (snapshot read), whereas `assert App()` (`PureScenario::act`) evaluates `out` to `20` and fails (`expected 2, got 20`).
- **Expected:** Pass `bound` into `copied` and return `None` whenever `bound.contains(&from.as_str())`; in `PureScenario::act`, read slots from immutable pre-action `&self.slots` while writing updates into `&mut next_slots`.
