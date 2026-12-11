# `Session::failure_read_target` and `canonical_encode` check `Value::Bool(true)` on mutation failure slots holding `Value::Option(Some(Record))`

**Status:** Closed
**Resolution:** Updated `Session::failure_read_target` and `Session::canonical_encode` in `engine/core-plan/src/state/hooks.rs` to check `matches!(s.value, Value::Option(Some(_)))` on mutation failure slots, matching `Image::mutation` and `state/data.rs`.
**Systems:** Core plan verification hooks (`engine/core-plan/src/state/hooks.rs`, `engine/core-plan/src/state/data.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Two sources of truth, Type representation mismatch)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Mutation failure cells store `Value::Option(Some(Record))` (`engine/core-plan/src/state/data.rs:73-75`), never `Value::Bool(true)`. However, `Session::failure_read_target` (`engine/core-plan/src/state/hooks.rs:647-652`) and `canonical_encode` (`engine/core-plan/src/state/hooks.rs:893-895`) check for `Value::Bool(true)`.

### Reachable trigger
1. Run an app with a mutation `m` and a visible node reading `if failed(m) text "Error!"`.
2. Fail mutation `m` with HTTP 500 so `err_node` becomes visible.
3. Call `CoreEngine::failure_read(&[err_node], None, Some(0))` (used by `session/verify/src/call_failures.rs:104`).

### Actual vs. expected
- **Actual:** `engine.failure_read(&[err_node], None, Some(0))` returns `Ok(false)`, and `canonical_encode` at `hooks.rs:894` always writes `0`.
- **Expected:** Match `matches!(s.value, Value::Option(Some(_)))` in both `failure_read_target` and `canonical_encode`, consistent with `Image::mutation` (`engine/core-plan/src/state.rs:1055-1058`), so `failure_read` returns `Ok(true)`.
