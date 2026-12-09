# LLP 1231: Contract Slate v1 post-Wave-4a audit: lossless token formatting, fail-closed PIC lowering, bridge fidelity, and Slate diagnostics

**Type:** Research
**Status:** Recorded, 2026-12-08
**Systems:** `contract/`, `cli/`, `diag/`, `apps/`
**Related:** LLP 0000, LLP 1116.010, LLP 1172 (P9, P11, P12, P13, P15, P17, P19), LLP 1177.010, LLP 1209.009, LLP 1223, LLP 1223.000, LLP 1223.003, LLP 1225.000, LLP 1228.003, LLP 1229, LLP 1229.000, LLP 1229.001, LLP 1229.002, LLP 1229.004

## Summary

Auditing the live Contract Slate v1 implementation at `37ae95714` (`contract/slate/`, `contract/cli/`, `contract/syntax/spec/`, and the Wave 4a conversions of `apps/hello`, `apps/notes`, and `apps/shop`) against `rules/RULES.md`, `rules/DEFERRED.md`, and [LLP 1229.001](1229.001-slate-v1-canonical-grammar-value-domain-and-edition-contract.rfc.md)–[LLP 1229.004](1229.004-single-path-web-sdui-oracles-slate-middle-end-and-app-cutover.rfc.md) isolates **one structural boundary** and **four concrete, verified defect clusters (`G1`–`G4`)**:

- **The two-path architecture at `37ae95714`:** `can_compile_direct_pic` (`contract/cli/src/slate_desugar.rs:23-71`) dispatches simple Format-7 PIC apps (`apps/hello` and unit PIC fixtures) through `contract_slate::check_modules -> DefIr -> emit_format7_plan`, while full-stack apps (`apps/notes`, `apps/shop`) compile through `parse_slate_to_syntax_file` (`slate_desugar.rs:173-239`) into `contract_types` — which already owns the 2,037-line monotonic refinement analyzer (`contract/types/src/refinements/`, including sound `clamp` at `eval.rs:250-266`) and bidirectional `?` holes (`contract/types/src/holes.rs`, wired into `edits.rs:98`). Keeping `contract_types` as the single semantic authority (`P11`) for full-stack apps until `contract/slate/` can compile `apps/notes` prevents dual-checker divergence, provided the direct-PIC path is strictly fail-closed and module-graph-aware.

Four verified defect clusters at `37ae95714` require closure before `slate-1` freezes:

1. **`G1` — Formatter ternary spacing, dropped trivia, non-recovering lexing, and missing multi-file `SlateFix` edits:**
   - `CstSink` (`contract/slate/src/cst.rs:40`) records only non-trivia tokens and drops `//` comments (`lexer.rs:58-62,144-148`).
   - `format_slate` (`fmt.rs:11-55`) passes `None` for `CstSink`, strips the space before every `:` (`fmt.rs:97-98`, formatting `c ? a : b` as `c ? a: b`), does not canonicalize operator or `style:` vs `(prop=val)` spacing, and checks no AST/raw-body preservation.
   - `parse_module` (`cst.rs:750-753`) returns `Err` on the first lexical diagnostic before parsing, blocking multi-error reporting and partial recovery.
   - `SlateDiag.fix` (`cst.rs:19`) is prose-only `Option<String>`, `contract/cli/src/edits.rs` harvests zero machine-applicable `exact_diag::Fix` edits for Slate diagnostics (`S001..S019`, `H001..H026`), and `slate_bridge.rs:167` attributes imported-module HIR diagnostics to the entry file instead of resolving `Span.module` to the imported file.
2. **`G2` — Silent miscompilations and unbound identifiers on the direct-PIC `contract/slate` path:**
   - `can_compile_direct_pic` (`slate_desugar.rs:23-71`) checks only the entry module before loading imports (so an `assert`, `style`, or unsupported construct in an imported module can bypass evaluation or enter the wrong backend), overlooks top-level `styles`, and never gates on expression forms.
   - `def_ir.rs` and `ssa.rs` silently miscompile unsupported forms instead of failing closed (`P13`): `ssa.rs:204-206` compiles every non-length field read to field index `0`; `ssa.rs:235-238` pushes arguments and drops calls outside seven stdlib names; `ssa.rs:247-254` drops record construction; `def_ir.rs:412-421` drops method receivers; `def_ir.rs:437-441,506-509,798-801` lower `Expr::Match`, `Stmt::Match`, and `ViewNode::Match` to `arms.first()` and replace lambdas with their bodies; `ssa.rs:79-81` lowers unresolved identifiers to `Unit`; `def_ir.rs:321` ignores style `when` blocks; and `def_ir.rs:584-601` ignores `style=[Name]`.
   - `hir.rs:388,448-458` never rejects `Resolution::Unresolved` on `Expr::Ident` (whereas `Stmt::Assign` already refuses undeclared targets with `H017` at `hir.rs:1005-1013`), and `hir.rs:572-576` returns `Ty::Unit` for missing fields on known record types.
3. **`G3` — Silent semantic loss in `slate_desugar` (`when` style dispatch) and unparsed `preview` raw spans:**
   - `slate_desugar.rs:816-817` lowers every `style:` `when` block to `@media (prefers-reduced-motion: reduce) {` while discarding its condition expression, silently miscompiling `when env.scheme == "dark":` as a reduced-motion rule.
   - `parser.rs:249-262` skips `PreviewDecl` via `skip_slashdash()` into an unparsed `raw_span` text blob spliced verbatim at `slate_desugar.rs:604`, and `slate.ebnf:372` does not even admit the `(width=..., height=..., scheme=..., text-scale=..., reduced-motion=...)` options used by `apps/shop/parts.contract:116-133`.
   - `slate_desugar` loses exact `?` hole column mapping when lowering `ViewNode::Hole`/`Expr::Hole` into `contract_types::holes`.
4. **`G4` — Stale legacy `vocab/card.md`:**
   - `contract/cli/src/vocab/card.md:70-120` still teaches braced legacy Contract (`action`, `number`, `s.length`, `` `${e.id}` ``) instead of Slate v1.

This audit scopes two tightly focused, zero-duplication compiler-lane RFCs (`+0` Plan opcodes, `+0` CLI verbs, `apps/hello <= 249 B` Plan, zero `exact-core-engine` Cargo cycle):

- **[LLP 1231.000](1231.000-lossless-slate-cst-packed-formatter-and-indent-fixes.rfc.md):** Zero-release-cost trivia tokens in `CstSink`, `parse_module_recovering`, token-stream canonical formatter fixing `fmt.rs:98` and gated by span-insensitive `SlateModule` AST equality plus exact byte-for-byte preservation of unparsed `test`/`property` raw blocks (`E_FMT_AST_DRIFT`), typed `SlateFix` byte edits including `S001` wrapped-subtree realignment, accurate multi-file `ModuleId` attribution (`slate_bridge.rs:167`), and `exact check --json | exact fix -` Slate repair integration.
- **[LLP 1231.001](1231.001-sound-slate-hir-refinements-motion-and-verified-assert-preview.rfc.md):** Fail-closed direct-PIC backend gating (`can_compile_direct_pic` over the full import graph + expression allowlist, `E003` refusal of every silent fallback in `def_ir.rs`/`ssa.rs`, multi-arm literal/wildcard `Match` lowering across `Expr::Match`/`Stmt::Match`/`ViewNode::Match`, and `H027`/`H030` HIR refusals), full-stack `slate_desugar` fidelity (`when` style dispatch with reduced-motion / literal `"light-dark(...)"` string / `H031`, first-class parsed `PreviewDecl` AST, and exact `?` hole span parity into `contract_types::holes`), and a CI-verified `<= 12 KB` Slate v1 `vocab/card.md`.

## 1. Verified Evidence Table (`37ae95714`)

| Gap | Exact File & Lines (`37ae95714`) | Measured Defect | Resolution RFC |
|---|---|---|---|
| `G1a` | `contract/slate/src/cst.rs:40`, `lexer.rs:58-62,144-148` | `CstSink` drops `//` comments and whitespace trivia | `1231.000` D1 |
| `G1b` | `contract/slate/src/cst.rs:750-753` | `parse_module` aborts on first lexer diagnostic before running parser | `1231.000` D1 |
| `G1c` | `contract/slate/src/fmt.rs:11-55,97-98`, `parser.rs:264-292` | Line scanner turns `c ? a : b` into `c ? a: b`; no AST or raw-block preservation gate | `1231.000` D2 |
| `G1d` | `contract/slate/src/cst.rs:19`, `edits.rs:251-310`, `slate_bridge.rs:167` | Prose-only `SlateDiag.fix`; 0 Slate fixes in `edits.rs`; imported HIR errors attributed to entry file | `1231.000` D3 |
| `G2a` | `contract/cli/src/slate_desugar.rs:23-71`, `slate_bridge.rs:84,130` | Direct-PIC selector inspects entry module only before imports, overlooks top-level `styles`, and ignores expression forms | `1231.001` D1 |
| `G2b` | `contract/slate/src/def_ir.rs:321,412,437,506,584,798`, `ssa.rs:79,205,235,247` | Silent miscompilation fallbacks: field index 0, dropped calls/records/methods/styles, first-arm-only `Match` across expr/stmt/view | `1231.001` D1 |
| `G2c` | `contract/slate/src/hir.rs:388,448-458,572-576` | Unbound `Expr::Ident` and missing record fields silently infer `Ty::Unit` | `1231.001` D1 |
| `G3a` | `contract/cli/src/slate_desugar.rs:816-817` | Every style `when` block discards condition and emits `@media (prefers-reduced-motion: reduce)` | `1231.001` D2 |
| `G3b` | `contract/slate/src/parser.rs:249-262`, `slate.ebnf:372`, `slate_desugar.rs:604` | `PreviewDecl` skipped as unparsed `raw_span`; `slate.ebnf:372` omits preview options used by `apps/shop/parts.contract:116-133` | `1231.001` D2 |
| `G4` | `contract/cli/src/vocab/card.md:70-120` | Agent vocab card still teaches legacy braced Contract (`action`, `number`, `s.length`, `` `${e.id}` ``) | `1231.001` D3 |

## 2. Explicit Scope Boundaries and Deferrals (`rules/DEFERRED.md`, `LLP 1229.001` D2.3)

1. **Single semantic authority (`P11`):** `contract_types` (including `contract/types/src/refinements/` and `contract/types/src/holes.rs`) remains the single typechecker, refinement analyzer, and hole engine for full-stack Slate files until `contract/slate/` can compile `apps/notes` natively. `LLP 1231` adds neither a second type system nor a second refinement/hole engine.
2. **Honor `LLP 1229.001` D2.3 `v1.x` deferrals (`P17`, `DEFERRED.md`):**
   - `mock <load> = pending | err(...) | ok(...)`, `motion:` style blocks, scenario `assert` grammar expansion, and `expect disabled(#id)` stay deferred (`LLP 1229.001` D2.3, `DEFERRED.md`, and `LLP 1229.004` Phase 5 `Runner` retirement).
   - Bridge-side guard derivation (`def ... when` -> `disabled`/`readOnly` + `AbortTurn` on forwarded child emits) waits for unified Format-7 guard lowering so no half-implemented bridge-only guard diverges from `guard_domain` (`LLP 1229.002` D3); correspondingly, `H023` removal stays `PossiblyWrong` on bridge files until `at_capacity` auto-withdrawal is active there.
3. **Zero Wave-4b formatting churn:** The formatter fixes spacing and enforces AST/raw-block preservation while keeping existing intentional multi-line breaks intact.
4. **Acyclic Cargo DAG and zero bloat (`P9`):** Zero `exact-core-engine` dep in `contract/cli`, `+0` Plan opcodes, `+0` CLI verbs, and `apps/hello <= 249 B` Plan.
