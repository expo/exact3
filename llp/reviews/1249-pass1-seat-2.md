**Verdict:** the `with { … }` half is sound and its zero-runtime-cost claim holds. Bare `{ … }` literals assume a compiler this tree does not have, the RFC adds spellings without retiring any, and the ledger repair is in the wrong document. I ran nothing; this is from reading the code.

## Fundamental issues

**1. Bare `{ … }` (Option A) needs an expected-type channel that none of the three consuming passes has.**
- **Checker:** `infer(e, scope, shapes)` is pure and bottom-up (`contract/types/src/lib.rs:695`, about 200 call sites). Context typing today is `?`-holes filled by `unify` (`none`, `[]`), plus `accepts`, which descends with the wanted type only after `infer` has succeeded (`enums.rs:37`). A record literal has nothing to infer first.
- **Lowering:** `compile` returns types bottom-up and keeps no per-expression table (`contract/lower/src/expr.rs:1-4`; `Types` at `lib.rs:533` holds shapes and declaration types only). `Record(ty_id)` needs the shape at the literal, so Plan output would depend on a new side table.
- **Sites:** several of D2's sites have no declared type to expect. A source's signature is built from its call sites (`lib.rs:619`), action params may omit types (`ast.rs:681`), and the plan compiler expands uses without ascription (`inline.rs:280`).

The result is a form admitted at a hand-kept list of positions and refused at `xs.map(t => { … })`, `let`, `derive` and source arguments. That contradicts LLP 1172.013 E2 ("a form works wherever its meaning does") and creates the first-attempt refusals the RFC wants to remove.

Instead: drop D2. If brace construction is the wanted end state, give it its own RFC that first adds a real `check(want, expr)` mode and retires `Type(f=v)`.

**2. The RFC adds spellings and retires none (P17, E2).**
- Its headline property is that `t with { f: v }` lowers to the same bytes as `Shape(t, f=v)`, so by its own statement they are one meaning. E2 calls two spellings of one meaning a defect, with the retired form refused with its edit.
- Option C does not solve the stated problem either. Construction stays `Type(f=v)`, and expression-level field binding gains `:` beside `=`, which D1 already needs two cross-diagnostics to police.
- The "frequent first-attempt errors" premise has no number. A rough regex finds about 17 copy-form sites in the `.contract` corpus, against about 146 constructor calls under `apps/`.

Instead: `with` replaces the copy form. Refuse `Shape(base, …)` with a machine-applicable edit and migrate the sites. The zero-overhead check then becomes concrete and can fail: every corpus Plan digest is unchanged across the migration.

**3. D1.3's Lean claim does not hold as written.**
- `lean.rs` cannot read the base's type from `self.checked.types`. The emitter's `expr(&self, e)` has no scope and never infers (`contract/cli/src/lean.rs:795`).
- The only precedent for type-directed emission is `Shapes::lengths`, a span-keyed set that refuses a site typed two ways (`contract/types/src/lists.rs:41-65`).
- The proposed `BTreeMap<Span, String>` would silently overwrite instead. One authored span is typed once per expansion, and substitution copies an argument's span to every read site (`inline.rs:1025`).
- A typical `Expr` variant is matched in about 25 files, including `contract/validate`, `semantics/difftest` and `session/verify`. The RFC governs four.

Instead: resolve the shape once in the checker. Lowering needs no table for `with`, because `compile(base)` already returns `Ty::Record(shape)`. Only the emitter needs the span record, with the same refuse-on-conflict rule, and one shared helper should feed both `record()` and the emitter (P11).

**4. The ledger repair belongs in separate fixes, landed first.**
- `web/tests/*` and `programs.tsv` are the instruments that would show a regression from Wave 1. "Bit-identical web JS" and difftest parity cannot be established on a red baseline.
- The `Governs` line would make `exact governs gpu/ring/tests/replay.test.mjs` answer with record-syntax properties.
- D3 is a history of commits and PRs, which `llp/AGENTS.md` excludes from a design.
- The replay diagnosis is correct (`gpu/ring/ring.mjs:258` against `replay.test.mjs:13`) and is a one-line seam fix that needs no design.

**5. A trailing `{` collides with the Slate formatter.**
`format_slate` is a line-based rewriter. A trailing `{` on any line other than `use`, `type`, `expect`, `respond` or `match` is treated as a retired brace block and rewritten to `:`, then fails closed with `fmt-slate-tree-change` (`contract/syntax/src/fmt_slate.rs:291-306`, `:465`). As I read it, a multi-line `x = t with {` would make `contract fmt` refuse the file. `with {` needs one more keep-braced rule; bare `= {` forces the rewriter to tell a literal from a legacy block by text.

## Checked and found sound

- **Parser, `with {`:** the two-token rule is unambiguous.
  - Resource `with` is consumed by the declaration parser after `call_args` (`parser/decls.rs:158`).
  - `style X = Base with` reads `Base` through `ident()` (`parser/vnext_decls.rs:290`).
  - `with style(` matches at node start (`parser.rs:1156`).
- **Lexer:** it keeps `Newline` and suppresses `Indent`/`Dedent` inside braces, as inline `match` relies on (`lexer.rs:3-8`).
- **Performance:** no concern. `web/src/expr.rs` reads Plan opcodes, not the AST, and hello builds no record. Compile time gains one token test in the postfix loop.

## Decisions

| Q | Choice | Confidence |
|---|---|---|
| Q1 | Option C, amended: `with { … }` only, replacing `Shape(base, f=v)`; no bare literal, no `Type { … }` | 80/100 |
| Q2 | `field: expr` with the cross-diagnostics | 65/100 |
| Q2 (punning) | Refuse punning | 85/100 |
| Q3 | Keep `{` out of `primary()`, so the JSX hint at `parser/expr.rs:745` is untouched | 85/100 |
| Q4 | One `Expr::RecordUpdate`; shape resolved once in the checker, lowering through `record()`, a span record only for the Lean emitter, nothing in `web/` | 75/100 |
| Q5 | Separate targeted fixes, landed before Wave 1 | 95/100 |
