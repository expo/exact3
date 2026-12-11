# LLP 1254: Contract Authoring Ergonomics — Expression `if`, Lexer Line Continuations, and Termination Remedies

**Type:** RFC
**Status:** Revised after Panel Pass 1, 2026-12-11
**Scope:** Address the authoring-ergonomics friction points surfaced by `apps/fieldbook/app.contract` (`LLP 1248`) while preserving Contract's single-spelling discipline (`LLP 1172.013` E2), Chrome CSS parity (`LLP 1177.020`), and zero-runtime-cost lowering (`P18`).
**Systems:** `contract/syntax/`, `contract/lower/`
**Related:** LLP 0000, LLP 1172 (P11, P13, P15, P17, P18), LLP 1172.013, LLP 1177.020, LLP 1217.000, LLP 1234, LLP 1248, LLP 1249, LLP 1254.000, LLP 1254.001

## Summary

Panel review of the six `apps/fieldbook` authoring papercuts separated real language/tooling gaps from existing features that only lacked discoverability:

| Papercut | Panel Verdict | Resolution |
|---|---|---|
| 1. No `if`/`elif`/`else` in `fn` bodies | **Real gap (5/5 agreed)** | Implement in `LLP 1254.000` D1: indented `if`/`elif`/`else` in `fn` bodies desugaring to `Expr::Ternary` + `Expr::Let`. |
| 2. Line-continuation after binary ops | **Real gap — fix in lexer (4/5 agreed)** | Implement in `LLP 1254.000` D2: lexer-level trailing-operator continuation (`||`, `&&`, `??`, `+`, `-`, `*`, `/`, `==`, `!=`, `<=`, `>=`) amending `LLP 1217.000` D1. |
| 3. Top-level `const` | **Unify with `data` (`LLP 1234`)** | Defer to `LLP 1254.001` D1: inline initializer on `data` (`data NAME: T = expr`) using `static_data`'s single root derive rather than duplicating zero-arg `fn`s. |
| 4. Inline style verbosity & `border-box` | **Already solved (`style`, `theme:`); `LLP 1177.020` owns reset** | Drop language change. Refactor `apps/fieldbook` with `style` and `theme:` tokens. |
| 5. Dynamic SVG icon selection | **Hoist `if`/`elif` outside `<svg>` (no enum gate)** | Scope in `LLP 1254.001` D2: distribute `<svg>` over non-constant conditional children in `contract/lower/src/svg.rs` with bounded arm expansion and zero host/baker changes. |
| 6. Noisy `lower-termination-bound` on `state` arrays | **`T[N]` already exists!** | Implement in `LLP 1254.000` D3: update `termination/warnings.rs` to recommend `state name: T[N] = …` when the unbounded input is a state slot, and migrate `apps/fieldbook` to `Entry[256]`. |
