# `expr_for_assert` folds `==`, `!=`, `&&`, and `||` at flat equal precedence, mis-evaluating assertions

**Status:** Closed
**Systems:** Contract parser (`contract/syntax/src/parser/vnext_decls.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Delegated `expr_for_assert` in `contract/syntax/src/parser/vnext_decls.rs` to `self.expr()` with a parser flag that stops `binary()` before `===`, preserving standard operator precedence and expression depth caps, covered by `compile_time_assert_respects_operator_precedence_and_depth_cap`.
**Severity:** P1
**Related:** LLP 1184 (Asymmetric pairs, Stack depth), LLP 1223.002 D1, LLP 1223.002 D2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`expr_for_assert` in `contract/syntax/src/parser/vnext_decls.rs:978-1000` uses a custom flat left-to-right loop over `==`, `!=`, `&&`, and `||` rather than delegating to `Parser::binary` / `self.expr()`. In addition to violating standard operator precedence (`==`/`!=` > `&&` > `||`), it also bypasses `self.built` expression-depth capping.

### Reachable trigger
Compile a Contract file containing either compile-time assertion:
- `assert true == true || true == false`
- `assert 1 == 1 && 2 == 2`

### Actual vs. expected
- **Actual:**
  - `assert true == true || true == false` parses as `((true == true) || true) == false` and fails with `[assert-failed] compile-time assertion evaluated to \`false\``.
  - `assert 1 == 1 && 2 == 2` parses as `((1 == 1) && 2) == 2` and fails with `[type-operand] \`And\` needs bools, given \`bool\` and \`number\``.
- **Expected:** Delegate to `self.expr()` (stopping before `===`, which is a distinct token from `==`) so standard operator precedence and depth caps apply uniformly.
