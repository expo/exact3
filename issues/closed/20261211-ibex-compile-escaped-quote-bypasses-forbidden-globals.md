# Escaped quote bypasses `check_forbidden_globals` in `exact_js_ibex_compile::compile_module`

**Status:** Closed
**Systems:** JS prelude and Ibex compiler (`js/prelude/src/lib.rs`, `js/ibex-compile/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Replaced the ad-hoc quote-counting scanner in `exact_js_prelude::check_forbidden_globals` with `exact_js_admit::admit_source`, tracking full ECMAScript string/template/comment/escape lexing and failing closed on syntax anomalies so backslash-escaped quotes and Unicode escapes cannot bypass forbidden-global checks.
**Severity:** P1
**Related:** LLP 1184 (Escaping, Trust boundary), LLP 1198 D3, LLP 1172.005 E17

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`check_forbidden_globals` in `js/prelude/src/lib.rs:44-52` (called by `js/ibex-compile/src/lib.rs:22, 51`) decides whether a forbidden global identifier appears inside a string literal by counting quote characters in `line_prefix` and checking `count % 2 == 1`, without accounting for backslash-escaped quotes (`\"` or `\'`).

### Reachable trigger
Call:

```rust
exact_js_ibex_compile::compile_module(
    "bypass.ts",
    r#"const s = "\""; export function run() { return window; }"#,
)
```

### Actual vs. expected
- **Actual:** `line_prefix` contains 3 `"` bytes (`"` + `\"` + `"`), so `count % 2 == 1` misclassifies `window` as inside a string literal and `compile_module` returns `Ok(CompiledModule)`.
- **Expected:** Use a real lexer/AST check (matching `exact_js_admit`) or track string/template/comment state with backslash escaping so unguarded `window`, `document`, `navigator`, and `self` references are rejected.
