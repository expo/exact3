# LLP 1226: Contract middle-end and lowering architecture: empirical audit of `contract/*` and clean-slate cutover opportunities

**Type:** Research
**Status:** Recorded, 2026-12-07
**Systems:** `contract/`, `plan/`, `web/`, `apple/`, `android/`, `sdui/`, `session/`, `session/verify/`, `semantics/`, `forma/`, `cli/`
**Related:** LLP 0000, LLP 1115, LLP 1172 (P1, P9, P11, P12, P13, P15, P17, P18, P19), LLP 1191, LLP 1196, LLP 1207, LLP 1217, LLP 1218, LLP 1218.000, LLP 1223, LLP 1223.000, LLP 1223.001, LLP 1223.002, LLP 1223.003, LLP 1225, LLP 1225.000, LLP 1225.001, LLP 1227

## Summary

Before installing Contract Slate ([LLP 1225.000](1225.000-contract-slate-v1-language-design.rfc.md)) in place as the canonical `.contract` syntax on `origin/main` (`4acda2683`, after [LLP 1223](1223-contract-vnext-superpowers-gaps-and-path-to-nine.research.md) and `LLP 1191 S4b` Slice 1), this research record audits every crate in `contract/` (`188,553` source lines across `8` crates and `445` files; `338,312` lines including tests).

**Central finding:** The production Contract compiler is heavily skewed toward syntax superposition, whole-program AST rewriting, and non-core subsystems packed into `contract/lower`. Inside the `66,489`-line `contract/lower` crate, **only `10.9%` (`7,220` lines)** implements core table, expression, statement, and bytecode emission, while **`60.3%` (`40,061` lines)** is interleaved lint/warning/termination passes (`14,031` lines), Forma theme/token retention (`7,290` lines), inline SVG/icon/symbol tables (`3,519` lines), component anatomy/param rewrites (`5,178` lines), grouped-list/swipe lowering (`3,763` lines), and CSS shorthand/value/state folding (`6,280` lines) coordinated through a 69-field `Lowerer` struct and **`21` production `thread_local!` statics** (`P12` debt). Meanwhile, the absence of a typed, name-resolved intermediate representation between `contract/types` and `contract/lower` forces `20` external re-inference calls, `31` scope rebuilds, whole-program AST flattening (`7,000` lines), full component inlining (`6,880` lines), a second selective-inlining fixpoint (`components.rs`) that disqualifies `8/9` real components in `apps/shop/parts.contract`, and up to three full parses on a single `exact check`.

Installing Slate in place creates a one-time opportunity to keep the proven lower-half `Plan` format ([LLP 1227](1227-plan-vm-runner-and-ibex3-execution-boundary.research.md)) and reuse `~12,000` lines of battle-tested `LLP 1223` verification/tooling infrastructure (`refinements/`, `HANDLERS`, `asserts.rs`, `sharing.rs`, `match_view.rs`, `a11y_merge.rs`, `chrome.rs`, `certify/`, `previews.rs`, `why`/`fix`) while introducing a typed, module-scoped `HIR`/`MIR`, lowering Slate sequential writes to existing transactional `Plan` slots via SSA locals (`+0` Plan opcodes), decomposing `contract/lower` from `66.5k` to `~15k` lines, and deleting `~45–48k` lines of dual-dialect and whole-program-inlining debt once legacy syntax retires.

---

## 1. Complete LoC Census & Anatomy of `contract/*`

### 1.1 Crate Census (`4acda2683`)

| Crate | `src/` Total | `src/` Prod | `src/` Tests | `build.rs` / Other | `tests/` | All `.rs` | `src/` Files |
|---|---:|---:|---:|---:|---:|---:|---:|
| `contract/syntax` | 33,577 | 31,987 | 1,590 | 0 | 2,417 | 35,994 | 79 |
| `contract/types` | 20,877 | 20,040 | 837 | 0 | 1,107 | 21,984 | 59 |
| `contract/analyze` | 5,239 | 5,159 | 80 | 0 | 0 | 5,239 | 11 |
| `contract/validate` | 936 | 936 | 0 | 0 | 0 | 936 | 2 |
| `contract/lower` | 66,178 | 62,127 | 4,051 | 311 | 3,047 | 69,536 | 160 (+1) |
| `contract/cli` | 60,480 | 55,304 | 5,176 | 0 | 140,679 | 201,159 | 130 |
| `contract/certify` | 957 | 957 | 0 | 0 | 0 | 957 | 3 |
| `contract/certify-validator` | 309 | 309 | 0 | 0 | 0 | 309 | 1 |
| `contract/tests/` (helpers) | — | — | — | 2,198 | — | 2,198 | — |
| **Total** | **188,553** | **176,819** | **11,734** | **2,509** | **147,250** | **338,312** | **445** |

Crate DAG: `contract-syntax` (leaf) ← `contract-types` ← `contract-analyze` ← `contract-lower` ← `contract` (`contract/cli`); `contract-validate` depends on `contract-syntax` + `exact-plan`; `contract-certify` depends on `contract-syntax` + `contract-analyze` + `contract-certify-validator` (leaf).

### 1.2 Functional Breakdown of `contract/lower` (`66,489` LoC across `161` files)

| # | Functional Bucket | LoC | Share | Files | Primary Files |
|---|---|---:|---:|---:|---|
| 1 | **Core driver, tables, expressions, statements & bytecode** | **7,220** | **10.9%** | 20 | `lib.rs` (1,482), `expr.rs` (1,042), `match_view.rs` (817), `fetches.rs` (632), `sharing.rs` (565), `stmts.rs` (498), `entry.rs` (352), `resource_args.rs` (262), `tagged_enums.rs` (242), `asserts.rs` (167), `handlers.rs` (143) |
| 2 | **View nodes, tags, controls, menus, tables, media & native views** | **10,972** | **16.5%** | 30 | `nodes.rs` (1,489), `tags.rs` (1,488), `controls.rs` (1,251), `menus.rs`+`menu_rows.rs` (801), `atoms*` (609), `dataset.rs` (580), `native.rs` (523), `a11y_merge.rs` (441), `layout_trial.rs` (435), `tables.rs` (338), `native_typed.rs` (311), `buttons.rs` (303) |
| 3 | **Styles, CSS values, shorthands, states, fonts, motion & layout** | **7,579** | **11.4%** | 22 | `values*` (1,776), `shorthands.rs` (1,117), `states.rs` (774), `fonts*` (639), `keyframes.rs` (503), `style_names.rs` (473), `motion.rs` (422), `class.rs` (373), `containment.rs` (333), `overflow.rs` (242), `box_transform.rs` (237) |
| 4 | **Theme, Forma design system, tokens, icons, symbols & inline SVG** | **10,809** | **16.3%** | 19 | `theme*` (5,395 across 8 files), `svg.rs` (1,480), `icon_svg.rs` (838), `var_tokens.rs` (772), `icons*` (633), `control_roles.rs` (585), `symbols*` (568), `type_tokens.rs` (318), `scale.rs` (220) |
| 5 | **Component anatomy, library rules, params & compiled-once components** | **6,208** | **9.3%** | 7 | `anatomy*` (3,192 across 4 files), `params*` (1,986), `components.rs` (1,030) |
| 6 | **Routing & chrome** | **1,751** | **2.6%** | 2 | `routes.rs` (1,282), `chrome.rs` (469) |
| 7 | **Lists, grouped lists, swipe rows & collection/origin ports** | **5,295** | **8.0%** | 15 | `grouped*` (2,856 across 10 files), `origin*` (983), `swipe_rows.rs` (833), `collection.rs` (549), `cells.rs` (74) |
| 8 | **Warnings, static lints & termination/multiplicity analysis** | **14,031** | **21.1%** | 39 | `warnings*` + `warning_rank.rs` (9,601 across 30 files, 45 `lower-*` IDs), `termination*` (3,531 across 7 files), `lint.rs` (899) |
| 9 | **Dev provenance, source sites, selection, vocab, edits & editor grammar** | **2,624** | **3.9%** | 7 | `selection.rs` (648), `vocab.rs` (535), `edits.rs` (387), `sites.rs` (352), `build.rs` (311), `editor_grammar.rs` (306), `spelling.rs` (85) |

### 1.3 Sub-Bucket Breakdown of Sibling Crates

- **`contract/syntax` (`33,577` LoC):** Core v1/shared parser `8,540` (25.4%); AST/CST/walk/spans `7,595` (22.6%); **whole-program AST inliner `inline*.rs` `6,880` (20.5%)**; dual formatters + migrators `2,745` (`fmt.rs` 1,109 + `fmt_canonical.rs` 1,022 + `migrate*` 614); vNext normalization `2,631` (`normalize_vnext*`); vNext parser `2,558` (`parser/vnext*.rs`); multi-file renaming `1,569` (`scope*.rs`); lexer/raw lex `1,059`.
- **`contract/types` (`20,877` LoC):** Core inference & component checks `8,274` (39.6%); routes/collections/lists/persistence/payloads `4,930` (23.6%); vNext/holes/match/enums/ids/owned `3,745` (`holes.rs` 1,397, `vnext.rs` 992, `match_arms.rs` 824); refinements & properties `2,235` (`refinements/` 1,972); domain checks `1,693`.
- **`contract/analyze` (`5,239` LoC):** `lib.rs` (720), `footprint.rs` (669), `rereads.rs` (638), `sends.rs` (601), `suggestions.rs`+`values.rs` (778), `arity.rs` (545), `shortcuts.rs` (449), `vnext.rs` (402), `gates.rs` (312), `properties.rs` (125).
- **`contract/cli` (`60,480` LoC):** Forma CLI & design server `11,999`; manifest/modules/packages/grants `11,337`; multi-file loader/resolver/symbols `10,380` (`sources*` alone `5,431`); codegen/Lean/schema/vocab/gallery `9,186`; core driver `7,451`; widgets/Live Activities `4,774`; vNext CLI (`assert_scenarios`, `previews`, `edits`, `why`) `4,688`; `tests_json.rs` `665`.

---

## 2. End-to-End Compilation Pipeline Today

### 2.1 Nine-Stage Pipeline (`contract/cli/src/sources.rs` → `lowered.rs` → `contract/lower/src/entry.rs`)

1. **Raw multi-file parse (`sources::load_partial`):** Recursively resolves entry `.contract`, `use` imports, packages, and `.forma` files; lexes via `lex_raw::scan` → `Lexer` → `parse_source_partial_raw` (skipping `normalize_merged`; CST built only when `Some(CstSink)` is passed by `fmt` / `parse_cst`).
2. **Pre-scope AST rewrites (layering inversion):** `sources.rs:265-334` calls directly into `contract_lower::params::{owned, rewrite, unused, tokens, collisions, design_tokens, identities}`, `contract_lower::motion::tokens`, and `contract_lower::var_tokens::Tokens::of` **before** scope merging or typechecking.
3. **Whole-program merging & alpha-renaming (`sources.rs:1032` → `scope::rescope`):** Flattens every imported unit into one giant `File` by renaming every component, call, style, decoration, atom, keyframes, and timeline declaration to a program-unique flat identifier.
4. **Post-merge vNext normalization (`normalize_merged`):** Reorders `app Root uses [...]` to `file.components[0]`, resolves `TypeExpr::Infer` and string-vocab enums, flattens `style Child = Base with`, synthesizes root `@ExactRM` / `@exact_rm = exactViewport()` for `@media (prefers-reduced-motion: reduce)`, expands `fragment`s, `style=[...]`, and `list` `@section`s, hoists gated resource `when` clauses into `__gate_<r>` derives, and runs hygienic `Outcome` rewriting; then `cli/src/modules::desugar` runs.
5. **Type checking + whole-program inlining (`contract/types/src/lib.rs:1342` `check_with_sites`):** Checks declarations (`Shapes`, accepting `contract_lower::tags::style` as a callback), expands intra-component action calls (`inline::calls`), checks children, runs **`contract_syntax::expand_checked`** (`6,880` LoC) to inline every `Node::Use`, slot fill, `provide`/`inject`, and component-owned request (`inline/owned.rs`) into one synthetic root `Expanded`, checks the expanded root to fixpoint (`vnext::check_root`), runs `refinements::check`, and alpha-renames action locals (`hygiene`). Returns `Checked { file, types, expanded }`, where `Types` holds declaration signatures only — **no expression-level type table**.
6. **Static analysis (`contract/analyze/src/lib.rs:220` `check_all`):** Runs capability closure, task/mutation checks, send/gate/control/arity checks, and snapshot `rereads::check` (`analyze-read-after-assign`). Returns **`Analysis {}` — a zero-field empty struct** (`analyze/src/lib.rs:155`).
7. **Build-time `assert` & scenario evaluation (`lowered.rs:490-491`):** Evaluates top-level `assert`s via `contract_lower::asserts::compile_assert_plan` on `exact-core-eval`, and component scenarios via `assert_scenarios::eval_scenarios` by synthesizing a 1-use wrapper `File`, re-running `types` → `analyze` → `lower`, and stepping `exact_runner::Runner::boot` for up to `64` turns (`0 B` shipped).
8. **Lowering to format-6 `Plan` (`entry.rs:164` `lower_for_port` → `lib.rs:380` `lower_with_sites`):** Runs fail-closed `check_no_typed_holes`, clones `checked.expanded` to run `chrome::lower_chrome` and `a11y_merge::lower_a11y_merge`, runs `components::prepare` (which selectively re-inlines in a fixpoint loop and **re-runs `chrome` and `a11y_merge` a second time** on `sel_ex`), initializes the 69-field `Lowerer`, populates all 54 `Plan` tables, runs 28 warning passes + `termination` + `warnings::refusals`, encodes `CollectionPlan` if an `Origin` port is present, and runs `lint_unused`.
9. **Post-lowering finish (`lowered.rs:227-324`):** Attaches `package_views`, native implementation imports, manifest reach, and builds `SourceMap`.

### 2.2 Downstream Target Consumption

- **Web (`web/src/lib.rs:405`):** Consumes `(Plan, SourceMap)` via `compile_publication(..., port=false, target=Some("web"))`, which **hardcodes `inline = !port = true` (`lowered.rs:120`)** so Web never emits `component_defs`. Also imports `contract_syntax::{parse_source, Lexer}`, `contract_types::url`, and `contract_lower::{forma_vocab, SurfaceType}`.
- **Apple (`apple/tool/src/build/origin.rs:43`):** Consumes `PortCompiled` (`Plan` or `CollectionPlan`) + `SourceMap` via `port=true` (`inline=false` when `origin.is_none()`, forced `false` when `origin.is_some()`).
- **Android (`android/tool/src/build.rs:244`):** Invokes `contract build` to stage raw `.plan` bytes (`android/ledger.toml:12` pins `apps/hello` at `442 B`).
- **SDUI (`sdui/server/src/contract_screen.rs:42`):** Purely `Plan`-driven (`compile_plan_to_screen(&plan)`), zero `contract_syntax` dependency.
- **Session / Studio (`session/src/`):** Full in-memory recompiles on every live text or design edit via `compile_path_mapped[_with_omissions]`, plus direct calls into `contract_lower::{style_names, vocab, forma_vocab}`.
- **Verifier (`session/verify/src/`):** Runs `contract_validate::validate_plan` (Stage 2 bytecode DAG validation against `Expanded`) and `contract_certify` / `contract_certify_validator` (`SAFE_INT_MAX = 2^53 - 1` Farkas/frame certificates).
- **Lean / Difftest (`contract/cli/src/lean.rs`, `semantics/difftest/`):** Compiles `Plan` for execution, then **`lean_source` (`lean.rs:49-53`) re-parses, re-inlines, and re-typechecks a second time** to emit `Contract.Program` for Lean 4 + `LowerCheck`.

---

## 3. Six Audited Structural Fault Lines

### F1. Absence of a Typed, Name-Resolved IR (`HIR`/`MIR`)
`Checked` stores declaration types (`Shapes` + `ComponentTypes`) and a raw `Expanded` AST, with no `ExprId → Ty` or `Ident → DefId` map:
- `contract_types::infer(...)` is re-invoked at **`20` external call sites** (`analyze/src/lib.rs` ×3, `lower/src/collection.rs` ×7, `lower/src/values.rs` ×4, `lower/src/expr.rs` ×2, `lower/src/match_view.rs` ×2, plus 6 others), and `expr::compile` re-infers every subexpression during bytecode emission.
- `types.component_scope(...)` (cloning every component member into a fresh `Scope`) is rebuilt at **`31` call sites** across `types`, `analyze`, and `lower`.
- `contract_analyze::check_all` traverses the whole AST only to return an empty `Analysis {}`, ignored by `contract_lower`.
- Pre-expansion AST variants (`Node::{Empty, Section, Slot, Hole, Use}`) survive in the same enum all the way into `contract/lower`, requiring fail-closed runtime rejections.
- Layering inversions run in both directions: `sources.rs` invokes `contract_lower::{params, motion, var_tokens}` before typechecking, and `contract_types` takes `contract_lower::tags::style` as a function pointer.

### F2. Whole-Program Flattening (`7,000` LoC) + Inlining (`6,880` LoC) vs. Effectively Dead Compiled-Once Components (`1,030` LoC)
- `contract/syntax/src/inline*.rs` (`6,880` LoC) expands the entire component tree syntactically before typechecking, generating `name#n` lifted members and `Thunk` records that `sharing.rs` later tries to deduplicate.
- `contract/lower/src/components.rs` (`1,030` LoC) attempts to undo inlining after the fact via a fixpoint `expand_selective` loop (`components.rs:646-671`) and a second pass of `chrome` + `a11y_merge` (`entry.rs:222-229`).
- **Empirical audit of `apps/shop/parts.contract`:** `components.rs` enforces 15+ disqualifying gates (`use_count < 2`; ANY `contextTarget` anywhere in the app disables compiled-once globally at `components.rs:563`; any `state`/`action`/`resource`/`mutation`/`task`/`sequence`/`provide`/`inject`/`params`/`anatomy`; any `Ty::Action` prop; any tag outside the 6-tag `BODY_TAGS = ["view", "column", "row", "text", "image", "hr"]`; any nested `Node::Use`, slot, `WithStyle`, `MatchArms`, `a11y-merge`, event handler, `@exact_rm`, non-`Number` style prop, or `origin.is_some()`). Consequently, **8 of 9 reusable components in `apps/shop/parts.contract` (`Icon`, `BackIcon`, `Spinner`, `ProductCard`, `MiniCard`, `ErrorState`, `Price`, `MotionSkeleton`) fail multiple gates and are inlined**; only 3-line `Skeleton` qualifies, and on Web even `Skeleton` is forced inline (`lowered.rs:120`).
- **Interaction with `31c73d81b` (`LLP 1191 S4b` Slice 1, component-owned requests):** Slice 1 adds `0` Plan columns by lifting child resources/mutations inside `inline/owned.rs` (`266` LoC) and emitting a 2-entry mount predicate via `set_resource_mount` (`resource_args.rs:64-75`). Because it relies on whole-program inlining, it permanently disqualifies request-owning components from `components.rs`, forbids requests inside `for` rows, `match` arms, or tab panels, forbids mutations under `if` or route `outlet`s, and forbids `if`-mounted component resources from reading their own arm-owned `state` (`owned.rs:103-142`).

### F3. Dual-Dialect Superposition (`18,197` LoC Across 25 vNext Files)
- Two syntax dialects coexist inside one parser (`parser.rs`/`view.rs`/`decls.rs` vs. `parser/vnext*.rs` `2,558` LoC), two formatters (`fmt.rs` `1,109` vs. `fmt_canonical.rs` `1,022`), a `2,631`-line AST-to-v1 normalizer (`normalize_vnext*.rs`), `614` lines of migration shims, `165` legacy attribute rewrites in `tags.rs`, and `1,117` lines of CSS string-splitting `shorthands.rs`.
- Across the `49` app files in `apps/`, only `4` files currently use vNext syntax (`apps/shop/{helpers,parts}.contract`, `apps/caltrain/{app,widget}.contract`); the remaining `45` files and `~1,300` test/corpus fixtures are v1.

### F4. The 69-Field `Lowerer` God-Object & `21` Production `thread_local!` Statics (`P12` Debt)
- `contract/lower/src/lib.rs:234-353` packs bytecode emission, theme/Forma state, font stacks, SVG nesting, popover/nav/route context, library anatomy checks, and compiled-component swapping into one 69-field struct. Compiling a single `assert 1 + 1 == 2` (`asserts.rs:49-119`) requires manually initializing all 69 fields.
- `contract/lower` holds **`21` production `thread_local!` `RefCell`/`Cell` statics across `10` files** (`theme.rs` ×8, `theme/retained.rs` ×4, `icons.rs` ×3, `theme/rows.rs` ×2, plus `var_tokens.rs`, `control_roles.rs`, `native_typed.rs`, `scale.rs`, `theme/packages.rs`), plus `PROGRAM` in `contract/cli/src/retained.rs`. Entry points must manually scrub stale thread-local state left behind by earlier compiles (`components.rs:422-439`, `lib.rs:390-392`).

### F5. Zero Incremental Compilation & Up to Three Full Parses per `exact check`
- `exact check` (`edits.rs:643-704`) invokes `compile_path_all_warned` — running the entire whole-program merge, inline, typecheck, analyze, `assert`/scenario runner, full `Plan` lowering, icon SVG parsing, and all 28 warning passes.
- If any `?` hole is present, `edits.rs:666` invokes `collect_typed_holes` (`edits.rs:1215-1233`), which **re-reads every file, re-runs `normalize_merged`, and re-runs full typechecking + inlining a second time**. If `contract-use-missing` fires, `edits.rs:688` re-parses via `sources::collect_use_fixes` a third time.
- The sole cache (`contract/cli/src/retained.rs`, `264` LoC) is a Forma-server-only `thread_local!` keyed on full merged `File` equality; any 1-byte `.contract` edit triggers a complete whole-program rebuild.

### F6. Duplicated Subsystem Tables & Cross-Crate Scatter
- Routing spans `7` files across `3` crates (`4,995` LoC); Collections span `6` files across `3` crates (`3,255` LoC); Controls/Events span `6` files across `3` crates even after `LLP 1223.002` unified `HANDLERS: [&str; 89]` in `contract/types/src/payload.rs`.
- `contract/lower/src/resource_args.rs:133-176` maintains a separate hand-written `PURE: [&str; 42]` stdlib allowlist outside `plan/tables/format.json`.

---

## 4. Reuse Audit, Candidate Redesign Levers & Hard Compatibility Gates

### 4.1 High-Value `LLP 1223` Components Reusable Nearly Verbatim (`~12,000` LoC)

| Subsystem | Location & Size | Reuse Strategy |
|---|---|---|
| Sound refinements | `contract/types/src/refinements/` (1,972 LoC) | Keep domain/narrowing logic; re-target to typed `HIR`, folding Slate's sequential-write `derive` re-transfer & guarded `CallHandler` rules (`LLP 1225.000`). |
| Canonical event table | `contract/types/src/payload.rs` (`HANDLERS`, 412 LoC) | Extend single `P15` table with guard-derivation rule (`disabled` / `readOnly` / `none`) and allowed control tags. |
| Canonical `assert` & scenarios | `contract/lower/src/asserts.rs` (167) + `cli/src/assert_scenarios.rs` (1,111) | Keep `exact-core-eval` + wrapper-root `0 B` lowering; simplify once `ExprEmitter` splits from 69-field `Lowerer`; switch scenarios from `Runner` to `CoreEngine` ([LLP 1227](1227-plan-vm-runner-and-ibex3-execution-boundary.research.md)). |
| Shared thunks | `contract/lower/src/sharing.rs` (565 LoC) | Keep `Opcode::LoadDerive` thunk sharing for view `let` and shared subexpressions. |
| Exhaustive `match` lowering | `contract/lower/src/match_view.rs` (817 LoC) | Keep right-nested binary `RegionKind::When` (`+0` Plan opcodes, preserves `Owner::Arm`). |
| `a11y-merge` & `chrome` | `contract/lower/src/{a11y_merge,chrome}.rs` (910 LoC) | Keep post-expansion algorithms; evolve `chrome.rs` to Slate ancestor `fill` while reusing `overflow.rs`. |
| Certifying verifier | `contract/certify/` + `-validator` (1,266 LoC) | Verbatim — already enforces `SAFE_INT_MAX = 2^53 - 1` (`i53`), Farkas certificates, and `FrameOnlyWrites`. |
| Tooling (`previews`, `why`, `fix`, `explain`) | `cli/src/ops/{explain,fix*}.rs`, `contract/cli/src/previews.rs` (~2,600 LoC) | `explain`/`fix` are language-agnostic over `exact-diag`; `previews` adds Slate `mock` seeds; `why` gets simpler over resolved `HIR`. |
| Stage 2 bytecode validator | `contract/validate/` (936 LoC) | Validate `MIR` (post-SSA) → `Plan` bytecode directly. |

### 4.2 Four Structural Redesign Levers

1. **Lever M1 — Module-Scoped Typed `HIR` & Resolved `MIR`:**
   - Parse each module once (lossless `Option<CstSink>`), resolve imports against exported `ModuleInterface` summaries (deleting `7,000` LoC of whole-program `sources.rs` + `scope.rs` AST flattening), typecheck once into `HIR` (`ExprId → Ty`, `Ident → DefId/LocalId/SlotId`), and lower to a closed `MIR` where `Hole`/`Empty`/`Section`/`Slot`/`fragment` no longer exist.
   - Enables `< 20 ms` incremental `exact check` (dirty module + reverse deps only, skipping `Plan` encoding/warnings/SVG parsing on check-only runs, and eliminating the 2nd/3rd re-parse on holes and missing imports).
2. **Lever M2 — Zero-Opcode SSA Lowering of Slate Sequential Writes:**
   - Format-6 `Plan` already has `BindLocal`/`LoadLocal`/`DropLocal`, forward-only jumps, and buffered atomic `StoreSlot`.
   - Lowering loop-free Slate `def`/`on` bodies to SSA locals in `MIR` (inlining dependent `derive`s over active local shadows and merging modified slots across `if`/`match` joins via one `BindLocal`) implements Slate's sequential-in-source atomic turn semantics (`LLP 1225.000` D2) with **`+0` new Plan opcodes**, deletes `contract/analyze/src/rereads.rs` (`638` LoC), and keeps `Plan` / `core-eval` / `Contract.Vm` intact.
3. **Lever M3 — Decompose `contract/lower` (`66.5k → ~15k` LoC) & Eliminate All `21` `thread_local!`s (`P12`):**
   - Split non-core subsystems into focused crates with explicit session-scoped contexts: `contract-lint` (`14.0k` LoC of warnings/lint/termination run over `HIR`/`Plan`), `contract-forma` (`9.3k` LoC with explicit `DesignContext`, zero `thread_local!`), and table-driven `P15` domain schema packages (`~16k` LoC of SVG/icons/symbols/grouped/swipe/anatomy). Extract a lean `ExprEmitter` decoupled from view/theme state.
   - True deletions once legacy braced/v1 syntax sunsets after automated CST migration (`exact migrate`): `~45–48k` LoC across `contract/{syntax,types,analyze,lower}` (shrinking core compiler crates from `126k` to `~43.5k` LoC, with `~32–35k` cleanly modularized out of `contract/lower`).
4. **Lever M4 — Real Compiled-Once `ComponentDef` (Replacing `inline.rs` + `components.rs`):**
   - Reserve `0 B` compile-time inlining strictly for component-private `fragment`s (and tiny literal specializations `<= 512 B`). Compile reusable components directly from `HIR` to `ComponentDef` once `engine/core-plan` and `web/` implement `ComponentDef` execution + `LLP 1191 S4b` Slice 2 owner columns ([LLP 1227](1227-plan-vm-runner-and-ibex3-execution-boundary.research.md)).

### 4.3 Hard Compatibility Gates & Risks

1. **`apps/hello == 442 B` & `fixtures/plan-bytes.txt`:** Enforced in 7 tests/ledgers (`copied/contract.toml:115`, `android/ledger.toml:12`, `contract/cli/tests/plan_bytes.rs`, and `vnext`/`llp1223_*` suites). `MIR` → `Plan` must preserve deterministic source-order row emission and `0 B` extension omission (`P9`).
2. **Conditional `StoreSlot` on Web (`web/src/lowering.rs:640-643`):** The fast Web path rejects `StoreSlot` inside conditional arms (falling back to `web/src/expr.rs`). SSA hoisting naturally moves unconditionally written slots to turn exit; conditionally written slots must either preserve conditional dirty-marking on `web/src/expr.rs` or guard persistence/observers against no-op self-writes.
3. **`contract/validate` & Lean `LowerCheck`:** `contract/validate` (`936` LoC) and `contract/cli/src/lean.rs` currently assume 1:1 `Stmt::Assign → StoreSlot` snapshot semantics and `Expanded` AST input. Emitting Lean from `MIR` (or desugaring SSA `let`s into `Contract.Program`) eliminates `lean.rs`'s double compile while keeping `LowerCheck` green during transition.
4. **Corpus Migration Scale:** Replacing `.contract` in-place covers `49` files in `apps/` and `~1,300` test/corpus `.contract` files. A CST-driven `exact migrate` pass plus short-lived edition gating (`slate = 1` vs legacy v1 during migration, then deleting legacy per `W5`) avoids a flag-day cliff.

---

## 5. Open Architectural Questions for Review

- **Q1 (Middle-end shape & sequencing):** Should we build the typed `HIR`/`MIR` + `contract/lower` decomposition (Levers M1–M3) **first** (with both legacy v1 and Slate lowering into the same `HIR`/`MIR` during migration, then deleting v1), or bolt Slate onto the existing `Expanded` AST first and refactor `contract/lower` afterward?
- **Q2 (Inlining vs. compiled-once `ComponentDef`):** Given `components.rs` currently compiles almost nothing in real apps (`1/9` in `apps/shop/parts.contract`, `0/9` on Web) and `31c73d81b` deepens whole-program inlining, should `LLP 1191 S4b` Slice 2 + `CoreEngine`/Web `ComponentDef` execution be a prerequisite for Slate's new middle-end, or should Slate launch with `fragment` + clean `MIR` inlining and move to `ComponentDef` in a follow-on RFC?
- **Q3 (SSA lowering of Slate sequential writes):** Is lowering sequential writes to `BindLocal`/`LoadLocal` + final `StoreSlot` (`+0` Plan opcodes, zero VM change) strictly superior to adding mid-turn scratch reads to the VM, including for conditionally written slots (`web/src/lowering.rs:642`), `contract/validate`, and Lean `Axiomatic.lean`?
- **Q4 (What else should be cut or simplified while touching `contract/lower`?):** Are there specific subsystems in the `40k` LoC non-core portion (`anatomy/`, `params/`, `shorthands.rs`, `grouped/`, `theme/` thread-locals, `warnings/`) that should be retired outright or folded into `.forma`/`P15` packages during the Slate cutover rather than merely moved?
