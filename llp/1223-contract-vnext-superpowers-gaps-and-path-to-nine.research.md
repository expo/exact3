# LLP 1223: Contract vNext superpowers, audited gaps, and the path to 9+

**Type:** Research
**Status:** Recorded, 2026-12-06
**Systems:** `contract/syntax/`, `contract/types/`, `contract/analyze/`, `contract/lower/`, `contract/cli/`, `engine/core-eval/`, `apps/`
**Related:** LLP 0000, LLP 1115, LLP 1172 (P9, P11, P12, P13, P15, P17, P18, P19), LLP 1172.013, LLP 1172.020, LLP 1172.024, LLP 1172.025, LLP 1177, LLP 1206, LLP 1207, LLP 1209.008, LLP 1209.009, LLP 1217, LLP 1217.000, LLP 1218, LLP 1218.000

## Summary

[LLP 1218](1218-declarative-ui-language-paradigms-for-agents.research.md) and [LLP 1218.000](1218.000-contract-vnext-ergonomics-and-safety.rfc.md) landed a zero-opcode ergonomic and algebraic upgrade across `contract/syntax`, `contract/types`, `contract/analyze`, `contract/lower`, and `contract/cli` while holding `apps/hello` at `442 B` and adding zero new Plan opcodes (`P9`, `P11`).

A direct code-level audit of the shipped compiler against Exact 3's values ([LLP 1206](1206-exact3-values.principle.md)) and binding rules (`rules/RULES.md`, `rules/DEFERRED.md`) establishes two clear findings:

1. **The architectural core is genuinely frontier-leading.** Contract combines bounded total execution (`LIST_STEP_LIMIT = 65_536`), single-owner state and effect footprints (`P12`), three-way Rust/Web/Lean semantic parity (`P11`), static capability closure, zero-bloat build-time verification (`assert ===`, `preview`, fail-closed release typed holes), and modern declarative ergonomics (`T?`/`??`/`?.`, `Outcome` projections, `style=[...]`, `fragment`, `for ... empty`, `@section` slots, `api`, `query`, and brace-delimited Option B blocks).
2. **The remaining distance to 9+/10 for both human and autonomous-agent authoring is concentrated in five concrete, auditable defect classes — not missing VM capabilities:**
   - **G1. Surface dialect superposition and broken vNext formatting** (`P17` violation: dual indent/brace grammars, partial Option B omissions, unmigrated shipping apps, and a pre-vNext formatter).
   - **G2. Silent-drop and shallow view/style desugarings** (`P13` violation: `@media (prefers-reduced-motion: reduce)` dropped on the floor, `@grid` dropping `@empty` and stripping virtualization, unwired `chrome` dataset attributes, pre-expansion `a11y-merge`, text-only `with style`, local-only `out`, and expression-cloning `let` that skips handlers).
   - **G3. Semantic parity and soundness seams** (`P11` / `P13` violation: a fourth ad-hoc `assert` interpreter diverging from `engine/core-eval` and `engine/stdlib`, literal-only `where` refinements bypassed by expressions and JSON ingress, unhygienic `Outcome` rewriting under lexical shadowing, incomplete `check_no_typed_holes` entrypoints, hardcoded 6-event handler arity, and opt-in/incomplete capability checks).
   - **G4. Decoupled CST and heuristic-only static tooling** (`P19` / `LLP 1209.009` gap: bracket-only CST unused by parser or formatter, heuristic post-hoc `?` hole inference, and single-file `contract why` / `contract previews` blind to multi-file `use` graphs).
   - **G5. Zero corpus dogfooding of vNext** (shipping apps `apps/shop`, `apps/notes`, `apps/caltrain` still carry pre-1218 repetition and do not exercise vNext end to end through the hosts).

This document records the measured superpowers, catalogs every concrete gap with exact compiler locations, states the non-negotiable invariants any fix must preserve, and frames the design space for closing the gap to 9+/10.

---

## 1. Baseline Rubric & Measured Standings

Evaluated across five orthogonal engineering lenses (compiled UI DSL design, document/config grammar & CST craft, autonomous-agent edit-verify ergonomics, cross-platform native/web product practicality, and formal soundness & verification):

| Dimension | Pre–LLP 1218 | Post–LLP 1218 | Target Bar (9+) |
|---|---:|---:|---|
| **Human UI authoring** | 5.6 / 10 | **7.5 / 10** | **>= 9.0 / 10** — one clean canonical syntax, zero silent drops, formatter that never breaks valid source, full multi-file tooling |
| **Agentic UI authoring** | 6.5 / 10 | **8.2 / 10** | **>= 9.2 / 10** — single canonical form (`P17`), exact-parity `assert ===` (`P11`), sound refinements/holes/capabilities, CST-backed formatting and multi-file provenance (`P19`) |
| **Plan opcode budget** | ~54 opcodes | **~54 opcodes (+0)** | **+0 opcodes** unless a measurement proves zero-opcode lowering cannot express a sound primitive (`P11`) |
| **`apps/hello` Plan bytes** | `442 B` | **`442 B` (+0 B)** | **`442 B` (+0 B)** (`P9`) |

---

## 2. Verified Superpowers (Keep and Amplify)

Every subsequent change must preserve these six structural strengths without regression:

### S1. Zero-opcode, zero-bloat stratification (`P9`, `P11`)
Every Contract vNext construct lowers onto the existing ~54-opcode Plan IR (`contract/cli/tests/vnext.rs:838-862`). Static verification constructs (`assert ===`, `preview`, `app ... uses [...]`) erase completely to `0 B` in emitted Plans. `apps/hello` remains `442 B`, preserving exact parity across Rust, Web, and Lean executors without widening the runtime attack surface or VM binary footprint.

### S2. Bounded totality and single-owner state isolation (`P12`)
- Static termination bounds (`contract/lower/src/termination.rs:30-31`, `LIST_STEP_LIMIT = 65_536`) and acyclic `fn` / `fragment` / `style` / `derive` dependency graphs eliminate infinite reactive loops and non-terminating render paths.
- Explicit `in-out` two-way binding refusal (`contract/syntax/src/parser/vnext.rs:1154-1160`), `EffectFootprint` frame checks (`contract/analyze/src/footprint.rs:22-96`), `analyze-read-after-assign`, and typed `action(T...)` signatures enforce unidirectional dataflow across every component boundary.

### S3. Algebraic boundary hygiene
- Postfix `T?` paired with explicit `T??` refusal (`syntax-nested-optional`) prevents silent double-optional collapse while keeping `option<option<T>>` explicit.
- `??`, `?.`, `.find`/`.some`/`.every`, nominal `Id<T>`, default string-enum vocabularies (`enum Sort = *"featured" | ...`), and `Outcome` projections (`.ok`/`.err`/`is Ok|Failed|Pending|Idle`) eliminate repetitive boilerplate without reintroducing untyped nulls or runtime exceptions.

### S4. Capability-closed application boundaries
Top-level `app Root uses [http("origin"), routes, timers, storage]` (`contract/analyze/src/vnext.rs`) makes external authority visible in the first lines of an app and verifiable at compile time rather than discovered at runtime.

### S5. Empirically validated edit geometry (Option B `{ ... }` + `/-` + lossless CST)
- `measure_edit_geometry` (`contract/syntax/src/cst.rs:421-435`) demonstrates that 2-space indentation slips silently reparent siblings in indent-only Option A′, whereas brace-delimited Option B `{ ... }` turns the same slip into a hard compile error with exact spans and reduces multi-line wrap diff churn.
- `#![forbid(unsafe_code)]` lossless CST round-tripping (`parse_cst(src).text() == src`) passes across every file in `apps/**/*.contract`, establishing a clean foundation for lossless formatting and tool rewrites.
- Slashdash `/-` lets authors and agents toggle subtrees or attributes with a single two-character prefix.

### S6. Build-time verification and ergonomic locality
- Compile-time `assert ===` checks pure expressions and `fn` logic during check/build with `0 B` runtime cost (`P18`).
- Non-cascading typed holes `?` keep unfinished work inspectable during authoring while failing closed in release builds (`lower-typed-hole`, `P13`).
- `api` transport groups, bounded `query` pipelines, local `fragment`s, `for ... empty`, `style ... with`, parameterized `style`, and `style=[...]` keep related logic, structure, and presentation inside one compact lexical window.

---

## 3. Audited Gaps Holding Contract Below 9+

Every gap below was directly observed in the current compiler source. Each violates a specific principle in `rules/RULES.md` or degrades agent/human authoring loops.

### G1. Surface dialect superposition and broken vNext formatter (`P17`, `P13`)

1. **Overlapping parallel syntaxes violate `P17` ("one way to say each thing"):**
   - Views accept bare indented elements (`text "hi"`), parenthesized indented elements (`text("hi")`), and braced blocks (`column(gap=8px) { ... }`), plus HTML aliases (`div`/`a`/`img` alongside `view`/`link`/`image`).
   - Component headers accept three distinct prop forms (`props` block, inline `component Foo(a: T)`, and `in`/`event`/`out` members).
   - Braced Option B is incomplete: `brace_node_inner` (`contract/syntax/src/parser/vnext.rs:715-797`) omits `match` expressions, `::part(...)` / `:state(...)` style hooks, and top-level/declaration brace forms (`component`, `action`, `chrome`, `api`, plain `style Name` at `vnext_decls.rs:329`), while relaxing `paren_touching` (`vnext.rs:786`) inconsistently relative to indent mode (`parser/view.rs:318-320`).
2. **`contract fmt` corrupts valid vNext syntax:**
   - `contract/syntax/src/fmt.rs` predates LLP 1218.000 and bypasses the CST:
     - `fmt.rs:508` inserts a space before `(` on element tags, breaking `paren_touching` (`parser/view.rs:318-320`).
     - `fmt.rs:652-699` splits physical unit literals (`14px` → `14 px`, `300ms` → `300 ms`) and compound tokens (`/-` → `/ -`, `===` → `== =`, `??` → `? ?`).
     - `fmt.rs:91` pushes every `?` (`T?`, `??`, `?.`, `?` typed hole) onto the ternary `? :` spacing stack, corrupting downstream `:` formatting.
     - `fmt.rs::file()` drops or ignores vNext-only declarations (`file.vnext()`): `api`, `assert`, `preview`, `app ... uses`, `fragment`, `query`, `chrome`, `style ... with`, parameterized `style`, and brace blocks.
   - There are zero vNext round-trip formatting tests in `contract/syntax/tests/it/fmt.rs`.
3. **Slashdash `/-` is partial rather than universal:**
   - `/-` works inside views and parenthesized argument lists (`parser/vnext.rs:63-88`, `vnext.rs:556`), but fails in top-level declarations, component members (`state`/`derive`/`action`), `style` property rows, `match` arms, and `api` blocks.

### G2. Silent-drop and shallow view/style lowerings (`P13`, `P12`, `LLP 1115`)

Several vNext features parse cleanly and pass tests only because their lowering silently drops or miscompiles edge cases — directly violating `P13` ("Check before acting, fail loudly"):

1. **`@media (prefers-reduced-motion: reduce)` is silently dropped:**
   - Parsed into `ParamStyleDecl.reduced_motion` (`contract/syntax/src/parser/vnext_decls.rs:505-531`), then never read or lowered anywhere in `normalize_vnext` or `contract/lower`. Motion overrides compile with zero warning and zero effect.
2. **`@grid` and list slot lowering drops `@empty`, strips virtualization, and breaks scroll containment:**
   - `normalize_vnext/view.rs:631-746` lowers `@grid` inside `list` into a `<scroll>` container with CSS grid, silently stripping `virtualized` and `estimated-item-height` and **never emitting `empty_nodes`** (`@empty` vanishes on grids).
   - `normalize_vnext/view.rs:795-848` hoists `@header`, `@sticky`, and `@footer` *outside* `<list>`, so headers/footers do not scroll with list content and `@sticky` has no sticky scrolling behavior.
3. **Half-wired `chrome` lowering:**
   - `apply_chrome` (`normalize_vnext/view.rs:886-956`) emits `data-chrome-tab-bar` (unwired to native/web tab bars and colliding with `app.json` dataset allowlisting in `contract/lower/src/dataset.rs:8`), silently no-ops when the first view node is not `Node::Element`, and fails to traverse `Node::Use` for `scroll-edge = primary` (so route wrapper components like `ProductRoute` → `ProductScreen` cannot propagate `chrome`).
4. **Brittle `a11y-merge=true`, `with style(...)`, conditional `style=[...]`, `let`, and `out`:**
   - `a11y-merge=true` (`normalize_vnext/view.rs:855-883`) walks raw pre-expansion AST `text` nodes: it concatenates *both* `if`/`else` branches into one static label, ignores `h1`–`h6`/`p`, and misses text inside child components/fragments.
   - `with style(color=...)` (`normalize_vnext/view.rs:350-356`) applies `color` only to `text`, skipping headings (`h1`–`h6`), `p`, `link`, and `button`.
   - Conditional `style=[cond ? A : B]` mishandles pseudo-state rows (`is_state_row` unconditionally emits one branch) and forfeits static class sharing for static prefixes.
   - `wrap_let_in_nodes` (`normalize_vnext/view.rs:16-119`) substitutes by cloning `val` into every referencing expression (re-evaluating expensive expressions multiple times, breaking `P1`) and skips event handler attributes (so `let` locals fail inside `press=fn(x)` or inline action arguments).
   - `out name: T = expr` (`parser/vnext.rs:1217-1240`) lowers only to a component-local `derive` that parents cannot read or bind to — making `out` a misleading alias rather than a real exported observation or failing loudly where unsupported.

### G3. Formal soundness and semantic parity seams (`P11`, `P13`)

1. **`assert ===` uses a fourth ad-hoc interpreter that diverges from the canonical VM/Lean semantics (`P11`):**
   - `contract/cli/src/vnext.rs:194-548` implements a standalone AST evaluator that diverges from `engine/core-eval` (`engine/core-eval/src/expressions.rs:94-98`) and `engine/stdlib` (`engine/stdlib/src/number.rs`, `engine/stdlib/src/text.rs`):
     - `x / 0` yields `0.0` instead of IEEE `Inf` / `NaN`.
     - `.length`, `.slice`, and `<` operate on Rust UTF-8 scalar counts/bytes instead of ECMA-262 UTF-16 code units (`"😀".length` evaluates to `1` instead of `2`).
     - `round`, `min`, `max`, `trim`, and `parseNumber` call Rust `std` instead of `exact_stdlib`'s `js_round` / `js_min` / `is_js_space` / `parse_number`.
   - `contract/cli` already links `exact-plan` and `exact-runner` (and `exact-stdlib` / `exact-core-eval` are `#![forbid(unsafe_code)]` workspace crates with zero circular runtime dependency), so `assert ===` can execute through the canonical `exact-stdlib` / `engine/core-eval` semantics directly.
2. **Literal-only `where` refinements (`types/src/vnext.rs:480-592`):**
   - `check_expr_against_refinement` inspects only `Number`, unary `-Number`, and `Str` literals. Constant-foldable expressions (`age = 100 + 100`), variables, positional shape constructors, `fn` arguments/returns, `state` writes in `action`s, and decoded HTTP/JSON `source` ingress all fall through `_ => {}` with neither static propagation nor boundary enforcement.
3. **Unhygienic `Outcome` desugaring under lexical shadowing:**
   - `rewrite_outcome_expr` (`contract/syntax/src/normalize_vnext.rs:538-664`) rewrites bare `r.ok`, `r.err`, and `r is Ok|...` by matching resource names without tracking lexical binders (`let`, `for`, `match`, `fn` params, lambda params). A local variable `r` shadowing a resource `r` is unsoundly rewritten into `pending(r)`/`failed(r)`.
4. **Incomplete enforcement seams:**
   - `lower_with_collection_port` and `lower_with_collection_port_and_state` (`contract/lower/src/entry.rs:245-322`) bypass `check_no_typed_holes`, allowing `?` holes to leak into collection-backed release builds.
   - `check_handler_expr` (`contract/types/src/vnext.rs:391-396`) hardcodes 6 payload-1 event names instead of reading the single source of truth `contract_analyze::handler_arity` (88 events; `P11`/`P15`).
   - `check_capabilities` (`contract/analyze/src/vnext.rs:11-132`) is opt-in only, skips dynamic/interpolated and relative URLs, ignores `AppCapability::Named` (such as native modules/effects), and does not cover host commands or timers declared via component children.
   - Side-table AST sentinels (`?hole`, `__infer__`, `@section:` in `VNextSyntax` attached to `NameSpans`) create fragile stringly-typed coupling across parser, normalizer, and typechecker instead of explicit typed AST variants.

### G4. Decoupled CST, heuristic typed holes, and single-file CLI tooling (`P19`, `LLP 1209.009`)

1. **CST is a decoupled bracket-grouper:**
   - `contract/syntax/src/cst.rs:18-26` defines `SyntaxKind::Block` and `SyntaxKind::Line` but never constructs them; `parse_cst` uses a separate `lex_cst` that diverges from `lexer.rs` and only nests `()[]{}` tokens. Neither the parser nor `fmt.rs` consumes the CST.
2. **Typed holes `?` are post-hoc heuristics, not bidirectional inference:**
   - `contract/types/src/vnext.rs:869-1240` lowers `?` to `Ty::Unknown` and runs a separate heuristic walker: `for` and `match` binders report `?`, view-position `?` desugars to `text(?hole)` (misreporting `expected 'string'` instead of `expected view node`), unknown attributes default to `string`, and holes in `fn` returns, binary operands, or `action` arguments lose expected types.
3. **Single-file CLI introspection blind spots:**
   - `contract why` and `contract previews` (`contract/cli/src/main.rs:154-219`) invoke `contract_syntax::parse` on a single file without running the multi-file `use` loader (`contract::load_tree`) or typechecker. On real multi-file apps (`apps/shop`, `apps/notes`, `apps/caltrain`), cross-file components, styles, types, and provenance disappear.
   - Note on scope (`rules/DEFERRED.md`): full `exact lsp` remains explicitly deferred until `LLP 1207 D6` settles; however, table-generated editor basics, CST-backed `contract fmt`, multi-file `contract check --json` (with exact-span machine-applicable quick-fixes and bidirectional typed holes), multi-file `contract why --json`, and `contract previews --json` are explicitly in scope under `LLP 1209.009` D3.

### G5. Zero dogfooding in shipping apps (`LLP 1207`)

None of `apps/shop/app.contract`, `apps/notes/`, or `apps/caltrain/` currently exercise Contract vNext features (`api`, `Outcome`, `query`, `style=[...]`, `fragment`, `for ... empty`, typed `action(T...)`, `app ... uses [...]`, `assert ===`, Option B `{ ... }`, or `contract fmt` round-tripping). Without at least one real app or verified canonical showcase exercising every vNext feature through the full check → lower → host pipeline, subtle interactions between vNext lowering and routing, styles, datasets, and native hosts remain under-tested.

---

## 4. Non-Negotiable Invariants for Any Path to 9+

Any proposal adopted to close G1–G5 must satisfy all of the following hard constraints:

1. **Zero unused-app cost (`P9`):** `apps/hello` remains `442 B` (0 B delta). Build-only constructs (`assert`, `preview`, `app`, provenance, CST) emit `0 B` into shipped Plans.
2. **One semantics, one implementation (`P11`, `P15`):** No second unchecked expression interpreter, no duplicated event-arity tables, and zero new Plan opcodes unless a measured gap proves zero-opcode lowering is unsound.
3. **Fail loudly (`P13`):** Zero silent drops. Every parsed construct either lowers with full, tested semantics or fails compilation with a named diagnostic ID and actionable fix.
4. **One canonical way to say each thing (`P17`):** Converge toward a single canonical grammar, canonical formatter output, and automated migration path (`contract fmt --canonical` / `contract migrate`) while preserving backward compatibility for legacy corpus fixtures until migrated.
5. **Respect `rules/DEFERRED.md`:** Do not build deferred subsystems (`exact lsp`, unlinked speculative crates, `engine/interim` investments) without a recorded trade or waiver.
6. **Repository hygiene (`AGENTS.md`):** Every source file stays `<= 1,500` lines after `rustfmt`; `#![forbid(unsafe_code)]` on fresh syntax/CST/eval glue; W1 seeded failure tests kept in tree for every claimed guarantee.

---

## 5. Open Design Questions for Brainstorming

To move Contract from **7.5 human / 8.2 agentic** to **9.0+ human / 9.2+ agentic**, the design exploration must resolve six high-leverage questions:

1. **Canonical syntax & migration (`G1`):** How should Contract bless one canonical syntax (Option B `{ ... }` + `tag(...)` + unified headers) while keeping existing apps and exact2 corpus tests green during transition, and what should `contract fmt` do by default vs. with a canonicalization pass?
2. **CST-unified parser & formatter (`G1`, `G4`):** What is the lightest `#![forbid(unsafe_code)]` grammar-aware CST architecture that shares a single lexer with `contract-syntax`, drives `contract fmt` losslessly (preserving comments, blank lines, and `/-` slashdash), and powers range-accurate edits without blowing the 1,500-line file cap?
3. **Zero-silent-drop lowering (`G2`):** For each shallow feature (`@media (prefers-reduced-motion: reduce)`, `@grid` + `@empty` + `@header`/`@sticky`/`@footer`, `chrome`, `a11y-merge`, `with style`, `let` in views/handlers, `out`), which ones should be lowered cleanly onto existing Plan/host mechanics vs. tightened to explicit compile-time refusals where the runtime lacks a truthful primitive?
4. **Canonical evaluation & airtight soundness (`G3`):** How should `assert ===` execute on `engine/core-eval` + `exact-stdlib`, how far should static + boundary `where` refinement checking go without an SMT solver, how should `Outcome` rewriting become hygienically scope-aware, and how should capability closure and `check_no_typed_holes` be sealed across every entrypoint?
5. **Bidirectional typed holes, multi-file provenance, and machine-applicable fixes (`G4`):** How can `?` holes become genuinely bidirectional (knowing view vs. expr vs. pattern vs. action context and reporting exact bindings in scope), and how can `contract check --json`, `contract why`, and `contract previews` work seamlessly over full multi-file `use` graphs with deterministic autofix patches?
6. **Expressiveness multipliers that unlock 9+ ergonomics without breaking totality:** Are there 1–2 small, zero-opcode, high-leverage language upgrades beyond bug fixes (e.g., universal lexical `/-`, exhaustive `match` on `Outcome` / `Option` / enums inside `{ ... }`, structured `test` / `assert` on component actions/state transitions, or `contract fmt --check` + dogfooding in real apps) that push human & agent craft past 9/10?

---

## 6. Aggregated Design Decisions, Explicit Cuts, and Sub-RFC Program

Synthesizing across all six open design questions yields four interlocking zero-opcode slices (`LLP 1223.000`–`LLP 1223.003`) and nine explicit scope cuts.

### 6.1 Selected High-Leverage Mechanisms (Adopted)

| Mechanism | Gap Closed | Zero-Opcode / `P9` Mechanism | Sub-RFC |
|---|---|---|---|
| **Single-source `grammar_table.rs` + zero-copy `lex_raw.rs` + `Vec<Delim>` brace-newline stack** | G1, G4.1 | Deletes duplicate `lex_cst`; keeps `Newline` while suppressing `Indent`/`Dedent` inside `{ ... }`; shares one keyword/operator/unit table across lexer, parser, CST, and editor grammars (`P11`, `P15`). | `1223.000` |
| **Complete Option B `{ ... }` + universal `/-` with `Parser::discarding`** | G1 | Unifies `brace_node_inner` into `node_inner` (`match`, `:state`, `::part`, consistent `paren_touching`), adds `block_or_brace` across declarations, isolates `/-` side-table writes so disabled holes never leak. | `1223.000` |
| **Zero-cost `CstSink` grammar-aware CST + CST-backed `contract fmt` & `--canonical`** | G1, G4.1 | `Option<CstSink>` (`None` during normal compile → 0 overhead) records pre-normalization grammar nodes; rewrites `fmt.rs` over CST with AST-equivalence gate and opt-in `--canonical` Option B migrator (`P13`, `P17`). | `1223.000` |
| **First-class typed AST variants (delete sentinel strings & `VNextSyntax` bag)** | G2, G3, G4.2 | Promotes `Expr::Hole`, `Node::Hole`, `Expr::OutcomeIs`, `Node::Let`, `Node::Empty`, `Node::Section`, `Node::WithStyle`, `TypeExpr::Infer`, and unified `StyleDecl`. | `1223.001` |
| **Zero-silent-drop `@media (prefers-reduced-motion: reduce)`, `list`/`@grid`, post-inlining `chrome` & `a11y-merge`, inherited-only `with style`, `class.rs`-backed `style=[...]`, `Lowerer`-level shared `Node::Let` (89 events), and `out` refusal** | G2 | Moves cross-file/root normalization post-`scope.rs`; synthesizes root `exactViewport` (`prefersReducedMotion == true`, already mapped to `matchMedia` in `runner/src/viewport_reads.rs`) only when referenced (`0 B` on `apps/hello`); lowers non-virtualized `@grid`/`@empty`/`@sticky` inside `<scroll><column>` and refuses virtualized collisions loudly; runs `a11y-merge` + `with style` post-inlining before `components::prepare` & `warnings::names`; wires `chrome` using `entry_var` + `overflow.rs` and root-only `tablist`; lowers `Node::Let` in `contract/lower` via `sharing.rs` thunks; refuses `out`. | `1223.001` |
| **Hygienic scope-aware `Outcome` + exhaustive `match` on `Outcome`/tagged `enum`/string `enum`** | G3, Expressiveness | Tracks lexical shadowing across all binders, hoists gated `when` into the declaring component's `derives`, lowers exhaustive `match` across views (right-nested binary `Owner::Arm` / `RegionKind::When`), actions, and expressions with `+0` opcodes. | `1223.001` |
| **Canonical `exact-core-eval` `assert ===` + pure component state-transition `assert`** | G3, Expressiveness | Compiles pure `assert` via `contract_lower::expr::compile` and executes on `exact-core-eval` + `exact-stdlib` (deleting ~530 LOC of ad-hoc interpreter, achieving 100% IEEE-754/UTF-16/Lean parity); extends `assert` to bounded pure component `do`/`expect` scenarios via canonical wrapper-root + `Runner` with `0 B` emitted to Plans. | `1223.002` |
| **IEEE-754/NaN-sound finite interval & `SeqFact` `where` refinements + transitive honest ingress** | G3 | Constant folding, NaN-safe arithmetic/`min`/`max`/`rem` transfer (`max(lo, min(hi, x))`), 1-level NaN-safe guard narrowing, three-valued `Proved`/`Refuted`/`Unproved` (killing `_ => {}`), and `type-refinement-untrusted-ingress` refusal on transitively reachable refined fields in external `source`/`resource`/`mutation`/`collection` shapes. | `1223.002` |
| **Sealed enforcement seams (`lower_for_port` hole gate, single 89-event `HANDLERS` table, full `check_capabilities`)** | G3 | Moves `check_no_typed_holes` to `lower_for_port`; consolidates 89-event table into `contract/types/src/payload.rs` (`P15`, fixing `submit` arity); places shared `normalize_http_origin` in `contract/types/src/url.rs`, validates `AppCapability::Named` (exempting UI-local commands), checks `expanded.root`, and enforces root-only `app`. | `1223.002` |
| **True bidirectional typed holes `?` + multi-file verified tooling (`check`/`exact fix -`/`why`/`previews --verify`), synchronized `vocab`/`editor_grammar`, and `apps/shop` canonical Option B dogfooding** | G4, G5 | Deduplicated `BTreeMap` `Expected` inference in `holes.rs`; attaches `"sha256:"` `exact_diag::Fix` edits to multi-file `check --json` wired into `exact fix -` with registered finding-class `diag` IDs; runs hostless `Runner::boot` + `lint_at` + `set_root_font_size(16 * text_scale)` + optional `provide { ... }` on `contract previews --verify`; dogfoods canonical Option B vNext in `apps/shop/` (updating `shop_slice.rs` anchor) + surgical `assert`/`preview` slice in `apps/caltrain/` (`61728 B` unchanged) while holding `apps/hello == 442 B` and keeping `apps/notes/slice.toml` intact. | `1223.003` |

### 6.2 Explicit Cuts and Refusals (Rejected to Protect `P9`, `P11`, `P12`, `P13`, `P17`, and `DEFERRED.md`)

1. **No `exact lsp` server daemon:** Explicitly deferred by `rules/DEFERRED.md` (`LLP 1209.009` D3) until `LLP 1207` D6 settles; stateless multi-file `check --json --stdin`, `exact fix`, `why --json`, `previews --verify`, and single-table TextMate/Tree-sitter grammars deliver fast human and agent loops without daemon state.
2. **No external SMT solver, dependent types, user-defined generics, general recursion, or new Lean proof layers:** Preserves `P18` (zero external solver binaries, deterministic builds), flat monomorphized Plan tables (`P9`), bounded termination (`LIST_STEP_LIMIT = 65_536`), and `rules/DEFERRED.md` (`LLP 1207` D7).
3. **No new Plan VM opcodes or speculative unlinked crates:** Preserves `P9`, `P11` (3-way Rust/Web/Lean parity), and `rules/DEFERRED.md`.
4. **No `out` component outputs or `in-out` two-way bindings:** Preserves `P12` (single-owner unidirectional state) and `P17`.
5. **No virtualized multi-column `@grid` or virtualized `@header`/`@sticky`/`@footer` hacks:** Refuse loudly (`P13`) rather than silently stripping `virtualized` or breaking row-key stability.
6. **No general CSS `@media` responsive query engine inside `style`:** Admit only boolean preference facts already provided by `exactViewport` (`prefers-reduced-motion`; `prefers-color-scheme` uses `light-dark(...)`).
7. **No full CST→AST parser rewrite and no `.contractfmt.toml` formatting knobs:** Zero-cost `CstSink` delivers lossless CST + formatting with minimal churn; one canonical formatter style upholds `P17`.
8. **No DWIM fuzzy auto-correcting parser:** Always fail loudly with exact spans and explicit `MachineApplicable` fixes (`P13`).
9. **No churn to `apps/hello/app.contract` (`442 B` ratchet) or `apps/notes/app.contract` (pinned by `apps/notes/slice.toml`).**

### 6.3 Sub-RFC Series

| Sub-RFC | Title | Primary Systems |
|---|---|---|
| [LLP 1223.000](1223.000-canonical-syntax-shared-cst-and-formatter.rfc.md) | Canonical Option B syntax, shared-lexer lossless CST, universal slashdash, and idempotent formatter | `contract/syntax/`, `contract/lower/`, `contract/cli/` |
| [LLP 1223.001](1223.001-typed-ast-honest-lowering-and-exhaustive-match.rfc.md) | First-class typed AST, zero-silent-drop view/style/chrome lowering, shared `let`, and exhaustive `match` | `contract/syntax/`, `contract/types/`, `contract/lower/` |
| [LLP 1223.002](1223.002-canonical-eval-sound-refinements-and-sealed-seams.rfc.md) | Canonical `core-eval` assertions, sound interval refinements, and sealed enforcement seams | `contract/types/`, `contract/analyze/`, `contract/lower/`, `contract/cli/`, `engine/core-eval/` |
| [LLP 1223.003](1223.003-bidirectional-holes-multifile-tooling-and-dogfooding.rfc.md) | Bidirectional typed holes, multi-file verified tooling (`check`/`fix`/`why`/`previews`), and real-app dogfooding | `contract/types/`, `contract/cli/`, `cli/`, `apps/shop/`, `apps/caltrain/` |

