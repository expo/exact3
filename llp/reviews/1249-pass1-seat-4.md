Short answer: I have fundamental concerns with Option A, which is the proposed direction. The reason is the bare `{ a: 1 }` literal. The `with { ... }` update is sound, but the way to build it is simpler than the RFC says. The ledger work also should not be in this RFC.

## Fundamental issues

**1. The bare contextual literal inverts the checker, and it fails where records are most often built.**

* The issue: Option A makes `{ a: 1 }` get its shape from the position around it. But [`infer()` in `contract/types/src/lib.rs`](contract/types/src/lib.rs:695) is bottom-up, and it has about 286 call sites. No `TypeInfo` type exists, so the side table in D2 has no home. The context list in D2 also names forms that do not exist, such as `derive x: T = ...`, because a derive cannot take an annotation (see [`type_annotation` in `contract/syntax/src/parser/names.rs`](contract/syntax/src/parser/names.rs:139)).
* Why it is fundamental: Contract types flow from the initializer to the declaration, and unannotated `state`, `derive`, arrow bodies, and list items are the normal case. A bare literal would be refused in those places, so it would work only where the author already wrote the type name nearby. To support it everywhere, the change must thread expected types through `infer()`, or it must build a second top-down walker like [`holes.rs`](contract/types/src/holes.rs:85). That second walker breaks P11, because it would be a second implementation of the typing rules.
* What to do instead: adopt Option B in a stronger form. Let the parser turn `Shape { a: 1 }` into the present `Call` and `NamedArg` nodes, so construction needs no new AST node and no new typing rule. Add one new node for `with { ... }` only, because its shape comes from the base value. Refuse a bare `{ a: 1 }`.

**2. The `Span` side table for resolved shapes is unsafe as written.**

* The issue: D2 stores each literal's shape in a `BTreeMap<Span, String>`. But [`Span` in `contract/syntax/src/lib.rs`](contract/syntax/src/lib.rs:82) compares and hashes only its coordinates, and expansion clones one authored expression into many instances with the same span. The checker also runs on the authored file and on the expanded root, and `infer()` runs again in the derive fixpoint while a base is still unknown.
* Why it is fundamental: the codebase already knows this trap. [`LengthReads` in `contract/types/src/lists.rs`](contract/types/src/lists.rs:41) records a span-keyed fact for Lean, but it refuses one span that resolves in two ways. The RFC has no conflict rule and no rule for deferred passes, so a wrong shape could be lowered silently.
* What to do instead: keep the shape in the AST, never only in a table. Lowering `with { ... }` needs no table at all, because compiling the base returns its `Ty::Record`, as the member case in [`contract/lower/src/expr.rs`](contract/lower/src/expr.rs:297) already does. Only [`lean.rs`](contract/cli/src/lean.rs:795) is scope-free, so it alone may use a span map, with the same conflict refusal as `LengthReads`, and only when the base has settled to a record.

**3. Option A leaves three ways to build a record, and it cannot retire the old one.**

* The issue: Option A would leave `Shape(a=1)`, `Shape { a: 1 }`, and `{ a: 1 }` alive at once, which fights P17. The paren form is also load-bearing below the surface. A collection write is accepted only as a syntactic constructor call in [`check_write`](contract/types/src/collections.rs:644) and again in [`origin_record`](contract/lower/src/origin.rs:561). So the common act of adding a row still demands the paren form, although D2 lists writes as a bare-literal context.
* Why it is fundamental: the RFC does not say which form becomes canonical, and it does not scope the write path. So the new form is either second-class, or the change grows into write and key-generation semantics.
* What to do instead: choose one canonical spelling and one AST form. My choice is the brace form, because `type Name = { ... }` already uses braces. Desugar it to today's `Call`, make the formatter emit it, and retire the paren form with a migrate edit, as Slate v1 retired other forms. If the panel will not retire the paren form, then choose Option C and add no brace construction at all.

**4. The hourly ledger repairs do not belong in this RFC, and one diagnosis is already wrong.**

* The issue: D3 bundles a GPU test, five web tests, and the difftest ledger into a language change. The GPU diagnosis is also imprecise, because [`ring.mjs`](gpu/ring/ring.mjs:233) has two instantiation sites, at line 233 with a comma and at line 258 with imports. The string in [`replay.test.mjs`](gpu/ring/tests/replay.test.mjs:13) ends with a semicolon, so it matches neither site, and a plain `replace` would patch only the first match.
* Why it is fundamental: the difftest ledger is the P11 oracle for this very change, so rebuilding that ledger in the same landed revision hides whether a flipped row came from old drift or from LLP 1249. The GPU test has also failed at load since the drift, so its replay checks have not run at all. Fixing the seam may expose real replay faults that need their own cause and their own revision.
* What to do instead: split D3 into separate targeted changes, and land them first. The language work should start from a green oracle, so a later red row points at the language change.

**5. The zero-cost promise uses the wrong check, so it proves less than it says.**

* The issue: `apps/hello` uses no records, so its 257 B plan proves only that the plan format did not change. The claim also names [`web/src/expr.rs`](web/src/expr.rs:496), but that file works on plan code and never sees an `Expr`. Compile time is not zero either, because a new expression form must be handled in every walk and substitution, and checking already has anti-quadratic machinery such as recorded ternary types.
* Why it is fundamental: the real P9 claim is narrow and true only under one design. Two spellings give the same bytes only when they reach the same [`record()` helper](contract/lower/src/expr.rs:920) in the same field order. Parser desugaring gives that by construction, but a separate literal path must re-prove it.
* What to do instead: state the promise narrowly. Require one fixture that compiles the same program in both spellings and compares the whole plan and the whole web output. Drop the zero compile-time wording, measure compile time on the corpus instead, and remove `web/` from Wave 1 scope.

On the parser traps, I found none that is fundamental if the guards are normative. The guard for `with` must be two tokens, `with` then `{`, inside the postfix loop only. The other `with` sites are safe today because they parse outside `expr()`, as in resource and style declarations. Braces also keep `Newline` tokens in the lexer, so the field parser must skip newlines as the inline `match` parser already does.

## Directions Q1 to Q5

1. **Q1: Option B, with parser desugaring of `Shape { ... }` and no bare literal. Confidence 85/100.** Option C is acceptable if the panel will not retire the paren form, but I would reject Option A.
2. **Q2: `field: expr` inside braces, and no punning. Confidence 90/100.** Braces mean a colon and parens mean equals, and punning would reopen the `{add}` ambiguity.
3. **Q3: admit `{` as a primary only when an identifier and a colon follow, and keep the current JSX hint otherwise. Confidence 85/100.** That rule keeps `press={add}` on the old diagnostic path, because no colon follows.
4. **Q4: one new node for the update only, and no node and no table for the nominal literal. Confidence 80/100.** Lowering takes the shape from the compiled base, and only Lean uses a conflict-refusing span map.
5. **Q5: separate changes, and land the ledger repairs first. Confidence 95/100.**
