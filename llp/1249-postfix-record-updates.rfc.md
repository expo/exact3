# LLP 1249: Contract Slate postfix record updates (`base with { ... }`)

**Type:** RFC
**Status:** Implemented and verified (r3, revised after 2-pass panel review), 2026-12-10
**Scope:** Complete Contract Slate v1's record-update ergonomics deferred from `LLP 1248` by introducing postfix `base with { field: expr, ... }` as the single canonical record-update syntax, retiring `Shape(base, field=expr, ...)` with a 1-turn actionable diagnostic (`P17`), keeping `Shape(field=expr, ...)` as the single nominal constructor, adding zero new Plan opcodes, zero Format-7 digest changes, zero runtime performance regression, and full Lean `Contract.Expr.record` + recorded differential-gate parity. Bare contextually typed `{ field: expr }` literals and unrelated hourly ledger repairs are explicitly excluded from this RFC.
**Systems:** `contract/syntax/`, `contract/types/`, `contract/analyze/`, `contract/lower/`, `contract/cli/`, `contract/validate/`, `contract/certify/`, `semantics/`, `session/`, `apps/`
**Governs:** `contract/syntax/src/ast.rs`, `contract/syntax/src/parser/expr.rs`, `contract/syntax/src/fmt_slate.rs`, `contract/types/src/records.rs`, `contract/lower/src/expr.rs`, `contract/cli/src/lean.rs`
**Related:** LLP 0000, LLP 1035.005.000, LLP 1172 (P9, P11, P13, P15, P17, P19), LLP 1172.013, LLP 1177.010 (W1–W9), LLP 1248

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1249/single-record-update-syntax` | Postfix `base with { field: expr, ... }` is the single canonical record-update syntax (`P17`), supporting chained updates, member access, single-line and multi-line/trailing-comma formatting in `format_slate`, and field-refinement checks (including inside `map` callbacks), while retiring `Shape(base, field=expr, ...)` with a 1-turn actionable diagnostic (`P13`, `P19`). | `cargo test -p contract --test llp1249_record_updates` | holds |
| `1249/zero-overhead-identical-lowering` | `base with { field: expr, ... }` lowers through the existing `record()` helper to the exact same `BindLocal` / `LoadLocal` / `Field` / `Record` / `DropLocal` Format-7 bytecode sequence as `Shape(base, field=expr, ...)`, yielding bit-identical Format-7 Plans and emitted `exact-static-web` JS on active record-update programs with overrides, zero new Plan opcodes, `apps/hello == 257 B` Plan / `286 B raw / 118 B Br / 0 JS` web, and linear `O(N)` type inference and bytecode emission on chained updates (`P9`, `P11`). | `cargo test -p contract --test llp1249_record_updates` | holds |
| `1249/lean-and-difftest-parity` | `contract lean` and `RefinementChecker` resolve `base with { ... }` through a single conflict-refusing span-to-shape record populated during type checking (matching `LengthReads`), `contract lean` emits existing `Contract.Expr.record shape (.some base) fields`, and the migrated `records/build-copy.contract` executes in the fixed `contract-difftest -- gate` alongside `cd semantics && lake build` (`0 sorry`) (`P11`, `P16`). | `cargo test -p contract-difftest --test recorded_gate` | holds |

## Summary

`LLP 1248` converged Exact 3 onto Contract Slate v1 (`type Ticket = { id: string, status: string }`) and Plan Format-7 (`apps/hello.plan` `442 B -> 257 B`), leaving record updates on the pre-Slate function-call copy form `Ticket(t, status=nextStatus(t.status))`.

This RFC replaces `Shape(base, field=expr, ...)` with postfix **`base with { field: expr, ... }`** (`t with { status: nextStatus(t.status) }`), giving Contract Slate v1 one clear, zero-redundancy syntax for each operation (`P17`):
- **Record construction:** `Ticket(id="T-1", status="open", ...)` (nominal bottom-up inference; works identically in unannotated `state`, `derive`, arrow bodies, list literals, and `write col.add(...)`).
- **Record update:** `t with { status: nextStatus(t.status) }` (base expression carries its nominal `Ty::Record(shape)` bottom-up, eliminating repeated type names on updates and nested updates like `box with { size: box.size with { y: box.size.y * 2 } }`).

Bare `{ a: 1 }` literals are **not** admitted here: `contract/types::infer` is bottom-up and `Opcode::Record` carries a nominal `TypesId`, so bare literals would either fail in unannotated `state`/`derive`/arrows or require a second bidirectional checker. Keeping `{` out of `primary()` also preserves the JSX mistake diagnostic (`button press={add}`) intact without heuristics.

Unrelated hourly ledger repairs (`gpu/ring/tests/replay.test.mjs`, `web/tests/*`, `engine/core-difftest/tests/programs.tsv`) are outside this RFC and land independently.

---

## 1. Normative Specification (D1–D4)

### D1. Surface Grammar, Disambiguation & Formatter (`contract-syntax`)

1. **Postfix `with { ... }` expression (`contract/syntax/src/parser/expr.rs`):**
   - Recognized exclusively inside `postfix()` under a strict two-token guard: `TokenKind::Ident("with")` immediately followed by `TokenKind::Punct("{")` (skipping no newlines before `{`, so `resource r = src() with ctx`, `style Child = Base with:`, and `with style(...):` are completely unaffected).
   - Parses left-to-right at postfix precedence alongside `.field` and `?.field`:
     - Chaining: `a with { x: 1 } with { y: 2 }`
     - Member access: `(t with { x: 1 }).x` and `t with { x: 1 }.x`
     - Nested updates: `box with { size: box.size with { y: box.size.y * 2 } }`
   - Inside `{ ... }`:
     - Skip `TokenKind::Newline` tokens before/after entries (since the lexer preserves `Newline` inside braces for inline `match`), admitting both single-line `t with { status: "ready" }` and multi-line layouts with optional trailing commas.
     - Each entry is `field: expr` (explicit `:` required; field punning `{ status }` is refused with a 1-turn diagnostic naming `status: status`).
     - Writing `=` instead of `:` inside `{ ... }` (`t with { status = "ready" }`) emits `syntax-record-field-colon` ("record update fields use `:`, not `=`").
     - Empty updates (`t with {}`) are refused with `syntax-record-empty-update` ("provide at least one field to update, or use the base expression directly").
     - `/-` slashdash inside `{ ... }` discards one `field: expr` entry cleanly via `Parser::discarding`.
   - **`{` stays out of `primary()`:** `button press={add}` and other JSX-style brace mistakes continue to hit `syntax-expected-expression` with the existing JSX handler hint.
2. **AST Representation (`contract/syntax/src/ast.rs`):**
   - Add one expression variant:
     ```rust
     /// `base with { field: expr, ... }`: immutable nominal record update (`LLP 1249` D1).
     RecordUpdate {
         /// Base record expression (inferred as `Ty::Record(shape)`).
         base: Box<Expr>,
         /// Updated fields stored as `Expr::NamedArg(field, value, field_span)` in source order.
         fields: Vec<Expr>,
         /// Span covering the update expression (anchored at `with`).
         span: Span,
     }
     ```
   - Storing `fields: Vec<Expr>` (each `Expr::NamedArg(name, value, span)`) lets `Expr::scoped_operands` / `operands_mut`, `walk.rs`, `subst`, `derives`, `records::infer_fields`, and `lower::expr::record` iterate child expressions directly with zero auxiliary wrapper allocations while keeping compiler-enforced exhaustiveness across every `Expr` match in `contract/*`, `semantics/difftest`, and `session/verify`.
3. **Formatter & Editor Grammar (`contract/syntax/src/fmt_slate.rs`, `contract/lower/src/editor_grammar.rs`):**
   - `format_slate` preserves **both** forms of `with { ... }`:
     - Multi-line: lines ending with `with {` enter `BraceKind::KeepBraced` (just like `type ... = {` and inline `match ... {`).
     - Single-line: `rewrite_single_line_header` step 3 (`split_single_line_brace_block`) explicitly skips heads ending with `with` (e.g. `p = p with { x: p.x + 1 }`), preventing false conversion to `p = p with:` + indented body and `E_FMT_AST_DRIFT`.
   - `contract/syntax/src/grammar_table.rs` already contains `"with"`, so TextMate/Tree-sitter grammars stay synchronized without drift.

### D2. Type Checking, Single Span-to-Shape Table, Refinements & Retirement (`contract/types/`)

1. **Bottom-up Type Inference (`contract/types/src/records.rs`):**
   - `infer_record_update(base, fields, span, scope, shapes)`:
     - Infer `base_ty = infer(base, scope, shapes)?`.
     - If `base_ty == Ty::Unknown` (unsettled derive or unannotated empty list before a write establishes its element type), defer (`Ok(Ty::Unknown)`). Note: if an unannotated `state rows = []` previously relied solely on `rows.map(r => R(r, x=1))` to name `R`, authors annotate `state rows: R[] = []` explicitly.
     - Require `base_ty == Ty::Record(shape)` with `records::is_record_call(&shape, shapes)` (declared `type` or `COMPILER_RECORDS`, never `Router` or `Geometry`). Otherwise refuse with `type-record-base`.
     - Record `(span -> shape)` in `Shapes::record_updates` (conflict-refusing; see D2.2).
     - Validate `fields` through the shared `infer_fields` logic: every updated field must exist on `shape` (`type-record-unknown-field`), no duplicate field names (`type-record-duplicate`), and every value must satisfy `checks::accepts_expr(want, value, &t, scope, shapes)` (`type-argument`).
     - Return `Ok(Ty::Record(shape))`.
2. **Conflict-Refusing Span-to-Shape Record (`Shapes::record_updates`):**
   - Mirrors `Shapes::lengths` (`contract/types/src/lists.rs`): `Shapes` owns a session-local `Mutex<RecordUpdateShapes>` (`P12`) mapping `Span -> String`.
   - **Normative conflict rule:** If a single authored `Span` resolves to two distinct shapes across two component expansions, `infer_record_update` refuses with `type-record-base` ("`with { ... }` here updates two different record types across uses: declare the prop's type").
   - Every consumer that operates without a full expression type environment — **both `contract/cli/src/lean.rs` AND `contract/types/src/refinements/mod.rs`** — reads `shapes.record_update_shape(span)` as its single authority (`P11`). Lowering (`contract/lower/src/expr.rs`) requires no table because `compile(base)` directly returns `Ty::Record(shape)`.
3. **Refinement Checking (`contract/types/src/refinements/mod.rs`):**
   - `RefinementChecker::check_expr` handles `Expr::RecordUpdate { base, fields, span }` by checking `base` and all field values, then reading `let shape = self.types.shapes.record_update_shape(*span)` (never relying on `infer(base)` which yields `Ty::Unknown` for arrow parameters inside `rows.map(r => r with { qty: -1 })`) and verifying every updated field against any `RefinementTarget::ShapeField { shape, field }` predicate. A missing shape entry for a checked update fails closed rather than silently skipping refinement checks.
4. **Retiring `Shape(base, field=...)` (`P17`, `P13`):**
   - Migrate every in-tree `.contract` file (`apps/`, `semantics/corpus/`, `contract/corpus/`, test fixtures) and inline Rust test string from `Shape(base, field=...)` to `base with { field: ... }` (and any zero-field `Shape(base)` copy to `base`).
   - Retire positional-base copy calls (`Shape(base, ...)` and `Shape(base)`) in `contract/types/src/records.rs` with `type-legacy-record-copy`: "`Shape(base, ...)` was retired in Contract Slate (LLP 1249): write `base with { field: value, ... }` (or `base` directly when updating no fields)". The repair requires a base of the named record type and valid field overrides. A base of a different type gets `type-record-base` at the base expression, even when the two records declare identical fields. The repair points to the constructor and preserves the grouping of the base expression, the field values and comments inside the call. `contract migrate` applies this repair in the named component or declaration file, checking nested copies from the inside out. The project migration checklist previews the same edits.
   - Keep `Shape(field=value, ...)` (zero positional arguments) as the sole nominal record constructor, leaving `write col.add(...)` / `write col.put(...)` untouched.

### D3. Zero-Overhead Lowering & Lean Emission (`contract/lower/`, `contract/cli/src/lean.rs`)

1. **Plan Lowering (`contract/lower/src/expr.rs`):**
   - `compile_record_update(l, asm, base, fields, span, scope, locals)`:
     1. Compile `base` once: `let base_ty = compile(l, asm, base, scope, locals)?;`
     2. Extract `Ty::Record(shape)` directly from `base_ty` (zero re-inference — strictly `O(N)` in chain length for type inference and bytecode emission).
     3. Emit `asm.bind_local()`, emit each declared field of `shape` in declaration order via the shared `record_fields` helper (compiling the override expression from `fields` if present, else `asm.load_local(local)` + `asm.field(i)`), emit `asm.record(ty_id)`, and emit `asm.drop_local()`.
   - **Performance guarantee:** For every record update with overrides, `base with { field: expr, ... }` emits the **bit-for-bit identical** Format-7 `.plan` bytecode and `exact-static-web` emitted JS as `Shape(base, field=expr, ...)`, adding zero Plan opcodes, zero Format-7 digest changes, and zero bytes to `apps/hello` (`257 B` Plan, `286 B raw / 118 B Br / 0 JS` web).
2. **Lean Emission & Fixed Differential Gate (`contract/cli/src/lean.rs`, `semantics/difftest/src/gate.rs`):**
   - `lean.rs` emits `Expr::RecordUpdate { base, fields, span }` as existing `(.record "<shape>" (.some <base>) [(<k>, <v>), ...])` using `shapes.record_update_shape(span)`.
   - Zero changes to `semantics/Contract/*.lean` or `vm-extract`; every existing Lean proof (`EvalR.recordBase`, `StepSound`, `LowerProof`) covers `with { ... }` automatically (`0 sorry`).
   - Add `records/build-copy.contract` (migrated to `with { ... }`) to `PROGRAMS` in `semantics/difftest/src/gate.rs` and refresh `semantics/gate/expectations.json` with fresh Lean observations so the fixed gate actively verifies `lean.rs` emission of `base with { ... }` on every run.

### D4. Verification & Performance Ratchets (`W1`, `P9`)

1. **Bit-identical Plan & Web JS equivalence test:** Verify on active record-update fixtures (chained updates, nested updates, and `map` callbacks) that:
   - Lowered bytecode emits exactly `1` `BindLocal`, `1` `Record`, and `1` `DropLocal` per update with zero redundant reads.
   - Format-7 `.plan` bytes and `exact-static-web` emitted HTML/JS match the pre-migration `Shape(base, field=...)` baseline byte-for-byte on active apps (`apps/caltrain`, `apps/duo-lab`, `apps/web-fixture/src3-constructors`).
   - Inference and lowering scale linearly on a 32-deep chained `r with { x: 1 } with { y: 2 } ...` expression.
2. **W1 Seeded refusal tests:**
   - Unknown field (`type-record-unknown-field`), duplicate field (`type-record-duplicate`), wrong field type (`type-argument`), non-record base (`type-record-base`), `Router` base (`type-record-base`), empty update `x with {}` (`syntax-record-empty-update`), `=` instead of `:` (`syntax-record-field-colon`), field punning `x with { a }` (`syntax-record-field-colon`), legacy copy form `Shape(base, field=...)` / `Shape(base)` (`type-legacy-record-copy`), JSX `button press={add}` (`syntax-expected-expression`), conflicting span resolution across component expansions (`type-record-base`), and field refinement violation inside a `map` callback (`rows.map(r => r with { qty: -1 })`).
3. **Ratchets:** `apps/hello.plan == 257 B`, `apps/hello` static web `286 B raw / 118 B Br / 0 JS`, `cd semantics && lake build` (`0 sorry`), `cargo test -p contract-difftest --test recorded_gate` (including `records/build-copy.contract`), and `scripts/gate --base origin/main` green.
