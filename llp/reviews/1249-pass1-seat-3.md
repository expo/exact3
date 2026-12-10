I'll read the draft RFC and the code it depends on, then report only fundamental issues and a choice for each of Q1–Q5.The RFC is loaded. Next I’ll check how inference, parsing, and lowering actually work so the Q1–Q5 calls rest on the code.Bare `{ a: 1 }` resolved from an expected type and stored in a `BTreeMap<Span, String>` does not fit this compiler. Ship `base with { ... }` only. Keep construction as `Ticket(field=...)`.

## 1. Contextual record literals are the wrong approach

`contract/types` never types an expression against an expected type. `infer(expr, scope, shapes)` is bottom-up. Call sites infer first and only then call `accepts_expr` or `fits` (`state_type`, `fn` returns, calls, component arguments). `accepts_expr` pushes an expected type only into enums, `some`, lists, and list maxima. A record falls through to `can_unify`, and `Ty::Unknown` unifies with every type. `Expr::Typed` does not fix this: both `infer` and `compile` type the inner expression before ascription.

`none` and `[]` only look contextual because their opcodes carry no nominal id and `?` is filled in by unify. `Opcode::Record` carries a `ty_id`. Lowering will not infer again. The comment on `contract/lower/src/expr.rs` says a re-inference at every node was quadratic, so each construct emits from types already on the tree. `Expr::Typed` compiles the inner value before `ascribe`, which is too late to choose that `ty_id`.

Inlining makes a span table the wrong place to keep the answer. `check_with_sites` expands first, and `subst_expr` clones a replacement with its original span onto every read. `Span`'s `Eq`/`Ord`/`Hash` are `(line, col, end_col, source_id)` only. The type documents that the expression occurrence on a rewritten span is unspecified. `.length` already refuses one span that resolves two ways rather than storing one answer. The shape that survives this is the one stored in the node, as `Expr::Call`'s name and `Expr::Typed` already are.

`base with { ... }` fits. Its type is `infer(base)`, including a base that expansion has wrapped in `Expr::Typed`, and it lowers through the existing `record()` helper (`BindLocal`, `LoadLocal`/`Field`, `Record`, `DropLocal`). That path really is the same Format-7 bytes, the same CoreEngine steps, and the same web JS, because `web/src/expr.rs` prints opcodes and `Opcode::Record` has no source span. `apps/hello` stays 257 B / 286 B as long as hello's source does not change.

If brace construction is required later, spell `Ticket { a: 1 }` with the shape name in the AST and desugar it to the same call. There is still no expected-type parameter and no span table.

## 2. The hourly ledger repairs are a different problem

D3 and `1249/ledger-and-gate-hygiene` make unrelated red tests part of the language change. The replay failure is real and local: `gpu/ring/tests/replay.test.mjs` still replaces `const wasm=new WebAssembly.Instance(module).exports;`, while `gpu/ring/ring.mjs` now constructs the instance with an optional `imports` argument. The web fixtures and `engine/core-difftest/tests/programs.tsv` are the same kind of drift. Repair each one in its own change after a root-cause audit. Land record updates against the gates as they are.

Parser traps do not break `with`. `if`, `for`, `match`, `style ... with`, and `with style(...)` all reject a following `{` after the expression or declaration parse, as a retired brace block. `resource ... with ctx` only takes `with` when the next token is not `{`. `press={add}` stays the JSX diagnostic as long as a record literal requires `ident :` and punning stays out. The lexer keeps `Newline` inside `{ ... }`, so the `ident :` test has to skip those newlines. That is an implementation detail.

## Q1–Q5

**Q1. Option C, `with { ... }` only.** Confidence 82/100. Option A needs a bidirectional checker and a span identity this compiler does not have. Option B is safe only when the type name sits in the AST. It is a second spelling of `Ticket(...)`, which is the construction form nominal bottom-up inference already has. The type name is redundant on update, and that is the case C fixes.

**Q2. `field: expr`, no punning.** Confidence 90/100. That matches `type Ticket = { ... }` and keeps `{ add }` out of `press={add}`.

**Q3. Keep today's JSX diagnostic unless the brace is `ident :`.** Confidence 88/100. Refusing punning is the disambiguation. The existing `if` / `for` / `match` / `style` / `resource` braces stay outside this rule.

**Q4. One `Expr::RecordUpdate { base, fields, span }`, lowered only by `record()`.** Confidence 91/100. Lean emits the existing `(.record shape (.some base) fields)`. No new Lean constructor, no side table, no second inference at lower time.

**Q5. Separate changes.** Confidence 93/100.
