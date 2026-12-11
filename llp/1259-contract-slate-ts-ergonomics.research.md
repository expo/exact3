# LLP 1259: Contract Slate and TypeScript Authoring Ergonomics Audit (164 Dogfood Apps + In-Tree Apps)

**Type:** Research  
**Status:** Complete, 2026-12-11  
**Systems:** `contract/syntax`, `contract/types`, `contract/lower`, `contract/cli`  
**Related:** LLP 1172 (P9, P13, P17, P18), LLP 1172.013, LLP 1248, LLP 1249, LLP 1254, LLP 1259.000, LLP 1259.001, LLP 1259.002, LLP 1259.003, LLP 1259.004, LLP 1259.005  
**Scope:** Empirical audit of authoring, readability, and agent-reasoning pain points across 164 dogfood apps (Rounds 6–16: 188 `.contract`, 33 `.ts`, 13 `.forma`) and the in-tree apps (`apps/`), building on `LLP 1248`, `LLP 1249`, and `LLP 1254`.

## 1. Method

Every `.contract`, `.ts`, `.forma`, and app `.rs` file across 164 dogfood apps and the in-tree `apps/` directory was inspected for recurring boilerplate, error-prone idioms, workarounds, and multi-layer schema duplication. Findings already solved by `LLP 1254.000` (`fn` indented `if`/`elif`/`else`, trailing binary-operator line continuations, `T[N]` termination remedies) or by existing features (`button "Label" press=...`, `??`, `?.`, CSS box shorthands) were separated from genuine remaining language and tooling gaps.

## 2. Empirical Findings

| # | Pain Point | Observed Frequency | Root Cause | Sub-RFC |
|---|---|---|---|---|
| 1 | **`Option<T>` & string dispatch verbosity:** 117 multi-`?` ternary chains across 70 apps, 112 flat `if e.name == "..."` blocks across 37 apps, `match x { case some(_) => true, case none => false }` in `caltrain`/`studio`, dummy `none:\n  text ""` view branches, and `for w in xs.filter(...)` single-item lookup hacks. | 70+ dogfood apps + `studio`, `caltrain`, `panel-monitor`, `vim` | No `isSome()`/`isNone()`, view `match` requires a `none:` arm even when empty, and `match` refuses plain `string` subjects even though the parser already parses string-literal patterns. | [LLP 1259.000](1259.000-option-and-string-match-ergonomics.rfc.md) |
| 2 | **Scalar-to-string coercion noise:** `` text `${qty}` `` and `` navigationKey=`${e.id}` `` solely to stringify numbers. | 138 occurrences across 57 apps | `values::check_prop_value` rejects `Ty::Number` on `PropId::Text` and `PropId::NavigationKey` even though `Stdlib::ToString` already exists and is emitted for ARIA booleans. | [LLP 1259.001](1259.001-scalar-text-and-nav-key-coercion.rfc.md) |
| 3 | **Bounded-list `T[N]` update ceremony:** `[i].concat(xs.slice(0, 31))` and 4-line `if xs.includes(i): xs.filter(...).slice(0, 32) else: [i].concat(xs.slice(0, 31))` with frequent off-by-one (`31` vs `32`) errors. | 176 `.slice(0, N)` calls across 99 apps; 48 `[x].concat(xs.slice(0, N-1))` | No collection update helpers (`.prepend`, `.append`, `.toggle`) that compose cleanly with bounded `T[N]` slots. | [LLP 1259.002](1259.002-bounded-list-collection-helpers.rfc.md) |
| 4 | **Trivial 1-line setter actions:** `action setQ(v: string): q = v` repeated for every `input`/`textarea`/`select` field. | 276 of 670 actions (41.2%) across 128/164 apps + `duo-lab` | Controls require a named action for every field with no `bind=slot` two-way shorthand. | [LLP 1259.003](1259.003-control-bind-shorthand.rfc.md) |
| 5 | **Built-in host resource shape duplication:** Every app using `exactTime()` or `exactAccount()` re-declares `type Clock = { epochAtZero: number }` / `type Account = { state: string, subject: string, error: string }`. | Every `exactTime`/`exactAccount` app in `apps/` | No built-in `ExactTime` / `ExactAccount` shapes or default shape inference when `as shape ...` is omitted. | [LLP 1259.004](1259.004-builtin-host-resource-shapes.rfc.md) |
| 6 | **TypeScript `app.ts` schema duplication:** 32 of 33 TS dogfood apps (97%) duplicate every Contract `type` verbatim in `app.ts`. | 32/33 TS dogfood apps + `apps/vim` | `contract/cli/src/typescript.rs` emits anonymous `type T0 = ...` aliases in `app.d.ts` instead of preserving authored Contract `type` names as exported types. | [LLP 1259.005](1259.005-named-contract-types-in-app-dts.rfc.md) |

## 3. Observed Pain Points Intentionally Deferred or Already Solved

- **Inline style verbosity (`light-dark(...)`, `appearance="none"`):** `style` blocks, `app.forma` tokens, and CSS box/border shorthands already exist (`LLP 1254` §Summary #4). Same-color `light-dark(#fff, #fff)` is a narrow warning-carveout question for `lower-colour-one-scheme` rather than a syntax gap.
- **`button "Label" press=...`:** Already supported by `contract/syntax/src/parser/vnext.rs::finalize_element` (agents simply under-used it).
- **Pure `app.ts` calls in `derive` and Rust `Value::record` derive macros:** Larger cross-layer architecture work (VM/runtime boundary and proc-macro/codegen crates) deferred to dedicated future RFCs.
