The direction is sound: one authored syntax and smaller Plans. But the plan as drafted would not give Exact 3 one language. It carries two compilers, two async runtimes and three component formats (ABIs) under one syntax, and it repeats the conditions that sank the prior draft. I checked each claim below against HEAD `6751e53d9` and `63beefd18`. The local `main` ref is stale at `04a1fbe1f`, so I used HEAD, which matches `origin/main`.

## Fundamental issues

### 1. The end state is one syntax over duplicated semantics

**Issue.** Deleting the old parser leaves the parallel models the prior branch built, and nothing in the RFC schedules their removal:
- **Plan tables:** the prior branch's Format-7 `plan/tables/format.json` keeps the old `mutations.mode` beside the new `mutation_policies` and `load_settlements` tables. It also keeps `component_defs`/`component_uses` beside `pic_defs`/`def_imports`/`slot_outlets`/`slot_fills`. `main` adds a third component format: LLP 1243.002's four frame tables.
- **Values:** the prior `plan/src/value.rs:34` has `Number(f64)` beside `Int(i64)` and `Float(f64)`.
- **Web runtime:** the prior `web/src/slate_settlement.rs` picks a second async runtime per plan (`uses_slate(plan)`). On `main`, `web/src/tx_opt.rs:138-147` writes the old async model into the JS it emits (`newest`/`queue`/`parallel`, caps of 64, `land()`).
- **Compiler:** the prior `contract/cli/src/slate_desugar.rs:36` sends simple ("pure") modules to a separate direct-PIC emitter and everything else through `contract_lower`. Adding a single `load` moves a module to the other compiler. Slate's checks H010–H031 also run before `contract_types`, so there are two type checkers.

Wave 5 deletes only the parser, `contractEdition` and the "Format-6 shims", and the property `1248/single-syntax-single-format` checks only those. D2.5 (keep `tx_split`/`tx_opt` intact) also contradicts Wave 2, because `tx_opt` is the web's specialized version of the old settlement.

**Why it is fundamental.** P11 and P17 ask for one meaning per construct and one implementation of it. This plan ships one syntax that compiles to parallel Plan models and runtimes, and they never converge.

**Instead.** Make a convergence table the RFC's central decision. For each pair, name which one survives, the wave that moves everything onto it, and the wave that deletes the other. The pairs are: numbers, `load`/`resource`, `send`/`mutation`, component format, compiler backend and type checker. The single-format property should check that the losers are gone: no superseded table in `format.json`, one emitter, one number model.

### 2. Four separable changes are bundled behind the riskiest one, without independent checks, on a long-lived lane

**Issue.** The syntax, the value and async semantics, the Plan container and the component format can each change on its own.
- **Format-7 is not needed for P17.** `main` already has a single container: Format 6, with tiered digests. Format-7's case is size (P9). The prior `contract/cli/tests/cutover_oracle.rs:265` records hello at 250 B on Format-7 with the old front end.
- **The benchmark only supports the syntax.** Prior LLP 1225 §1 compiled every candidate syntax to one shared trial IR. That justifies the syntax change, not Format-7, i53 integers or PIC.
- **The order is backwards.** Wave 1 changes Format-7 in every decoder, and the syntax cutover you want comes last. Both syntaxes would coexist for the whole program.
- **`main` moves fast.** It landed 170 commits in about 31 hours, and 27 commits in the last three days touched `.contract` files in the old syntax.
- **D6 accumulates waves on `lane/llp-1248-slate-format7`.** That is how the prior draft died; `main`'s LLP 1243 research (line 239) records the prior branch's 34 blockers.

The check on the conversion is also circular, because the conversion changes meaning, not only syntax:
- The prior `apps/notes` changed `Id<Note, number>` to `Id<Note, int>`, and changed `resource` to `load` with a `.value` projection.
- The prior `contract/slate/src/hir.rs:357` maps `number` to `Ty::Int`.
- So Plans cannot stay equal. The `observe_plan` check (boot texts, routes, persist keys) is shallow.
- Wave 5 then converts the tests themselves, including `semantics/corpus`, which feeds the Lean difftest. The check changes along with the code it checks.

**Instead.** Reorder so each change has its own check, and land each on `main` through the queue as soon as it passes:
1. **Syntax first.** The Slate parser builds the existing AST. Check the converter by AST equality with positions ignored: parsing `f` as old syntax must equal parsing `convert(f)` as Slate, for all 975 files and the inline test strings. Plans stay byte-identical. Make the compiler refuse old syntax in new files straight away, then delete the old parser. This touches only `contract/`, sources and docs.
2. **Semantics next.** Land each change (int/float, Unicode string ordering, settlement) as one language change, on both runtimes and in Lean together, with seeded failure checks (W1) and per-app review of converted code.
3. **Format-7 last**, as a pure encoder/decoder swap. Check that decoding an encoded plan returns the same plan for every corpus app, and that host behaviour is unchanged. Delete the Format-6 codec in the same wave (W5).

### 3. The target design is not on `main`, and its LLP numbers collide

**Issue.** The Slate grammar, value domain, settlement, Format-7 wire format and PIC format are specified in about 25 LLPs on the prior branch (1225.000 to 1231.001). On `main`, every one of those numbers belongs to a different document: 1229 is the Rust reload policy, 1228.002 is volumetric sky, 1225.000 is the shader bundle.
- **Citations would point at the wrong documents.** Code being ported cites the old numbers; for example, the prior `plan/src/value.rs:37` cites "LLP 1229.001 D3.2".
- **RFC 1247 specifies nothing itself.** It cites none of those LLPs, and specifies no grammar, wire layout or semantics. D3 is a bullet list.
- **It reverses a recorded decision without saying so.** `main`'s LLP 1243 chose Format 6 extension tables over a Format-7 PIC format (research line 271; 1243.002 Summary says "no Format-7 rewrite"), and calls the Slate rewrite "unwaived" (line 239).

**Why it is fundamental.** The panel is being asked to approve a cutover to a design it cannot read, and that design has never been reconciled with LLPs 1234, 1235, 1240, 1243.002 or 1245.

**Instead.** Before Wave 1, land the reconciled designs on `main` under new numbers (for example 1247.000 for the language, 1247.001 for values and settlement, 1247.002 for the wire format). Rewrite citations as code is ported, and state why 1243's decision is being reversed.

### 4. Keeping Lean and `vm-extract` in step is new proof work, not a port

**Issue.** None of the prior branch's Lean work is in the built library; it sits unbuilt in `semantics/v7-pending/`. The built model is entirely the old one:
- **Syntax and numbers:** `semantics/Contract/Syntax.lean` defines `Shape`, `ResourceDecl`, `MutationDecl` and `ActionDecl`, and numbers live in `Number.lean` and `Binary64*.lean`.
- **Proofs:** `LowerCorrect`, `Soundness`, `TypeInvariant` and `SettleSound`/`SettleComplete` rest on that model, and changing the value domain reopens them.
- **`vm-extract`:** `semantics/vm-extract/src/machine.rs` landed on `main` after the fork. It proves each opcode steps as `Vm.lean` does. Each new opcode (`Int`, `I53*`, `StringScalarCompare`, `StoreLocal`, `AbortTurn`) needs its own Lean step and proof. `StoreLocal` also adds frame-local state the machine does not model.
- **Settlement has no Lean check.** `DEFERRED.md` defers Lean proofs of asynchronous behaviour, so the 5-step settlement, written once in Rust and once in JS, has nothing to be checked against.
- **D3 names a file that doesn't exist on `main`:** `semantics/Contract/LowerSeq.lean`.

**Why it is fundamental.** Wave 2's gate ("lake build, 0 sorry") is the program's largest unknown, and the RFC presents it as a port.

**Instead.**
- Keep the AST fixed through the syntax cutover, so Lean is untouched by it.
- Scope the value-domain proof changes theorem by theorem, in their own wave.
- For settlement, run one shared table of cases against both Core and web on every commit.

## Directional questions

**Q1 (D4), Path 5B or 5A: choose 5B, stricter than drafted. Confidence 80.**
- **No fatal flaw in 5B.** Bypassing `contract/types`/`lower` (5A) would be the flaw. `contract/lower/src` is 69.5K lines, not ~35K; `contract/types/src` is 23.9K. Between them they hold everything `main` added after the fork.
- **The verified chain rests on that AST.** `semantics/difftest/src/types.rs:435-437` runs `contract_syntax::parse` then `contract_types::check_all`, and `Syntax.lean` mirrors the AST. Keep the AST and you keep the check.
- **What "strict" means.** The drafted 5B still keeps a second backend (direct-PIC) and a second type checker. Instead:
  - The Slate lexer, syntax tree (CST) and formatter feed a parser that builds the AST directly.
  - Extend the AST so every Slate construct is a real AST node, not side tables like the prior `attach_slate_metadata`.
  - Fold H010–H031 into `contract/types`; `analyze` and `lower` stay as they are.
  - Don't port DefIr, SSA, `emit_format7_plan`, or the `slate_desugar` text bridge (which re-parses its own printed output at prior `slate_desugar.rs:219`).
- **Hello's size changes.** Without the direct-PIC path, hello comes out around 250 B, not 228 B, so the Wave 3 gate should say so.
- **The AST passes in `contract/syntax` survive:** `inline.rs`, `scope.rs`, `normalize_vnext.rs`.
- **Dropping the direct-PIC backend: confidence 85.**

**Q2 (Wave 1), framed components or PIC tables: keep LLP 1243.002's frame tables (with their `component_defs`/`component_uses` base) as the only component format. Carry them into Format-7 as ordinary optional tables, and don't port PIC at all. Confidence 80.**
- **Frames already ship end to end on `main`:** Core, Apple, Android, and the web factories at 42.71 B per use, with 29 uses in `apps/shop` and closed-interface checking without expansion up to depth 16.
- **PIC is narrower.** It only served the direct-PIC compiler's simple modules.
- **"Converge in Waves 1–3" hides a redesign** of Core's component arena, the web factories and closed checking, inside the container wave.
- **If PIC saves measurable bytes,** propose it later as a change to that one format.

**Q3 (Wave 5), convert everything or keep a test-only shim: convert everything; no shim. Confidence 85.**
- **A test-only parser keeps a second language alive.** About 600 test files would keep testing through a syntax nobody writes, and the difftest corpus would drift from the shipped language.
- **Conversion is cheap if it is syntax-only** against an unchanged AST, checked by AST equality. Include `semantics/corpus`, so the Lean comparison stays exactly the same.
- **Semantic upgrades go in separate changes.**
- **The 245 rejection fixtures** in `copied/contract.toml` each need a Slate replacement and fix for their diagnostic id (P13).

**Q4, hidden invariants: yes.**
- **`vm-extract`:** each new opcode needs its own proof (item 4).
- **`tx_opt`:** its emitted JS hard-codes the old async model, and `scalar()` (`web/src/tx_opt.rs:224`) accepts any finite JS number, with no i53 check.
- **Converted apps:** mapping `number` to `Int` silently changes division and rejects fractional literals.

**Q5, rule violations: yes.**
- **P11 and P17:** the parallel models in item 1, during and after the program.
- **W5:** the Format-6 codec and old runtimes stay through Waves 1–4. Each wave should delete what it replaces.
- **Scope (`RULES.md` §Scope, `DEFERRED.md`):** no trade or waiver is recorded, and LLP 1243 already calls this rewrite unwaived. You, as owner, would need to record one, as was done for LLPs 1234 and 1235, before any code lands.
- **P9:** it holds if the new tables cost 0 B when unused. But the per-plan runtime switch that achieves that is itself the dual runtime from item 1.

**Syntax first or Format-7 first: syntax first. Confidence 70.**
