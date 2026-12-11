# `contract-certify` has two soundness holes producing validated false `CertVerdict::Checked` proofs

**Status:** Closed
**Systems:** Contract proof certifier and certificate validator (`contract/certify/src/lib.rs`, `contract/certify/src/vc.rs`, `contract/certify-validator/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Made `stmts_call` in `contract/certify/src/lib.rs` traverse `Stmt::MatchArms` exhaustively, fixed `record_safe` in `contract/certify/src/vc.rs` to multiply the non-constant operand interval for `k * x`, and independently verified claimed operand intervals against declared domains and inequalities in `contract/certify-validator/src/lib.rs`, covered by `contract/certify/tests/soundness_regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (Incomplete walks, Numeric narrowing, TCB validator soundness), LLP 1196 D3b

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, both triggers reproduced returning `CertVerdict::Checked`).

Two soundness holes allow invalid programs to be certified as `CertVerdict::Checked` and accepted by `contract-certify-validator`:
1. **`contract/certify/src/lib.rs:288-299` (`stmts_call`):** Uses a fallback wildcard that misses `Stmt::MatchArms`, so calls to actions with `requires` preconditions inside `match` arms are invisible to `requires_discharged`.
2. **`contract/certify/src/vc.rs:312-316` (`record_safe` for `const * var`) + `contract/certify-validator/src/lib.rs:141-175` (`check_arith`):** For `k * x`, `record_safe` extracts `k = la.1` (`3`) and multiplies `lhs` (`[3, 3]`) by `k` (yielding `[9, 9]`) instead of multiplying `rhs` (`x`'s interval `[0, 2^53 - 1]`). Meanwhile `check_arith` in `contract/certify-validator/src/lib.rs:141-175` never binds `c.lhs`/`c.rhs` to `ctx.domains` bounds, so the validator approves the bogus certificate.

### Reachable trigger
1. Declare `action helper` with `requires n >= 10` and `requires n <= 100`, `action safe` discharging those preconditions, and `action unsafe` calling `helper()` inside `match mode: A: helper()` without checking `n >= 10`. Certify `after "helper" "nonneg": expect n >= 0`.
2. Certify `if x >= 0: if x <= 9007199254740991: x = 3 * x` (compare `x * 3`).

### Actual vs. expected
- **Actual:**
  1. `requires_discharged` returns `true` and `certify_property` returns `CertVerdict::Checked` even though `unsafe` can call `helper()` with `n = 0`.
  2. `3 * x` returns validator-approved `CertVerdict::Checked` despite overflowing IEEE-754 safe-integer range `+/-(2^53 - 1)` (while `x * 3` returns `Unknown("cannot prove binary64 safe-integer bound")`).
- **Expected:** Traverse `Stmt::MatchArms` exhaustively in `stmts_call`, multiply `rhs`'s interval by `k` in `record_safe` for `const * var`, and independently check `c.lhs`/`c.rhs` against `ctx.domains` inside `contract-certify-validator`.
