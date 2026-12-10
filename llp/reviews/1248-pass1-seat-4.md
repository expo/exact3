I have fundamental concerns, so I would not approve the RFC as written. Its counts check out, because I found the same 398 overlapping files and the same 975 `.contract` files. But three load-bearing claims do not check out, and they change the plan.

The benchmark claim also needs care. The 89.6% score came from a trial prototype over a hostless trial runtime, not from the shipped Slate compiler. The same study gave Slate only 12.5% raw on the guard stress task, so the core score alone does not prove the design.

**1. The five waves cannot land green in the stated order.**

Format-7 is not only a new container. The old format drops `parent`, `arm`, and `order` from `nodes` and uses a pre-order `view` stream instead. It adds about 20 tables and 22 opcodes, and it turns collections into generated tables, but `main` still uses a separate collection envelope. So Wave 1 needs the compiler backend, the engine, the web reader, bake, and SDUI readers to change at once. That is one flag day, and the later waves cannot de-risk it.

I would split the format work in two. First keep the current tables and opcodes and add only the sparse directory and the specialized decoders, then measure `apps/hello` on current `main`. The old 442-byte baseline came from the old base, so the 260-byte gate is unproven today. Treat the `view` stream as its own later step with its own gate.

**2. Framed components and PIC are two different ABIs, not two spellings of one table set.**

The framed design on `main` uses global arms and global slots and its own format digest. PIC uses def-local slices across about 35 tables plus `def_imports`. The old full-stack backend never emitted PIC, because only pure modules used the direct PIC path. So converging the two designs in Wave 1 means inventing a third component ABI before any user sees a benefit.

I would carry the four frame tables into Format-7 unchanged. They already cost nothing when a plan does not use them, because the sparse directory omits empty tables. Converge the two ABIs after 1.0 only if a measurement demands it.

**3. The integer and string change is an unbuilt proof project, not a port.**

The old branch left its Lean v7 work in a pending folder outside the Lean build. On `main`, Lean still has one number type, and the value, VM, and lowering proofs all rest on it. The extracted VM also still describes the deleted runner, so that proof link is already stale. Splitting numbers into `Int` and `Float` breaks those proofs, the differential arithmetic oracle, and web checks that assume one finite JS number.

I would keep the current `Number` value for the first cutover. Slate can still ship, and Format-7 can still ship. Give the integer split its own wave later, with a costed Lean plan written before any code moves.

**4. Path 5B is right, but the RFC understates what it keeps and what it must build.**

The old bridge does not build a typed tree. It prints legacy text and parses that text again with `parse_source_partial_raw`. A typed adapter must rebuild parser behaviour by hand, such as partial files and hidden declarations on the load path. And `contract/types`, `contract/analyze`, and `contract/lower` still consume the legacy `File` tree, while Lean defines a program as the tree after legacy expansion. So Path 5B keeps the legacy language as the internal language of the compiler.

That trade is still correct, because Path 5A would rewrite about 69,500 lines in `contract/lower` alone, not the 35,000 the RFC states. I would build the typed adapter early and prove it against the string bridge by plan equality over the whole corpus. Then rename the legacy tree as an internal IR in the docs, and delete only the legacy lexer, parser, and formatter.

**5. Converting every fixture at the end destroys the only independent check, if it is done in the stated order.**

The semantics corpus and the copied oracle are not spare fixtures. They hold captured behaviour and 245 typed rejection cases, and they gate the build today. A new converter plus a refreshed `expectations.json` would let the new compiler grade its own work. Many inline test strings also test legacy rejection text, so a mechanical conversion changes what those tests mean. No such converter exists in the old tree.

I would keep the legacy parser for tests only through Wave 4 and use it as a differential oracle. Compile each app both ways and compare plans and behaviour. Convert the semantics corpus last, and refresh expectations only after the old expectations pass on Slate-built plans. Then delete the parser, so the shipped end state still has one language.

**Fork choices**

1. Path 5B over Path 5A. Confidence 80.
2. Keep the framed tables in Wave 1 over PIC convergence. Confidence 85.
3. Complete fixture conversion at the end, but with a temporary test-only oracle first. Confidence 70.
4. Defer the `Int` and `Float` split out of this cutover. Confidence 75.

Key files: [1247 RFC](llp/1248-contract-slate-and-format7-cutover.rfc.md), [format.json](plan/tables/format.json), [components_frames.rs](contract/lower/src/components_frames.rs), [Value.lean](semantics/Contract/Value.lean), [sources.rs](contract/cli/src/sources.rs:794)
