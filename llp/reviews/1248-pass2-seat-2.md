**Verdict: not ready to implement as written.** r2 fixes the Pass‑1 traps: one AST, one backend, one component ABI, the value domain deferred, and Format‑7 as a container change only. That core direction is sound. Five structural problems remain, each checked against `6751e53d9`.

**1. It replaces a settled syntax without superseding it, and outside the one grammar table.**
- LLP 1217.000 (accepted in direction) settled F1 as Option A′:
  - no block colons;
  - `tag(attrs…)`;
  - one brace-free `Pattern =>` match with no `case`.

  It also pre-registered what would reopen F1 (escaped silent mis-nesting defects) and has its own migrate-once Wave 3B.
- LLP 1223.000, whose properties all hold, already built the shared `lex_raw`, the `Option<CstSink>` CST and `fmt --canonical` with AST-equivalence gating. That is the machinery 1247 rebuilds in a new crate.
- LLP 1209.009 D1 admits syntax changes only as amendments to LLP 1172.013. `llp/1243-…research.md:239` records the Slate rewrite as unwaived and keeps the 1223 syntax.
- Slate departs from F1 (block `:`, `elif`, `Pattern:` arms, `type X = {…}`, `tag#id`), yet 1247 has no `Supersedes:` line.
- Its evidence is Pass@1 from `63beefd18`. That commit is not reachable from `main`, there is no `trials/` in the tree, and Pass@1 is not the metric 1217.000 pre-registered.
- P15/P17 require every form to enter through `contract/syntax/src/grammar_table.rs`, which the lexer, parser, CST and the waived editor grammar (`contract/lower/src/editor_grammar.rs`) all read. The RFC never says `contract-slate` reads that table, and `type` and `elif` are not in it.
- **Fix:**
  - Make 1247 an explicit supersession or amendment, stated in both documents: 1217.000 D1/F1, 1223.000, 1172.013, and 1243.002's "no Format‑7" statement.
  - Land the benchmark in the tree.
  - Drive the Slate lexer from `grammar_table`.

**2. Wave 2 moves the corpus to Slate before the tools that read and write Contract text are ported, and Wave 3 deletes what those tools run on.**
- `session/src/edit.rs:523` (checked source edits, LLP 1172.020 E3) appends ` {property}={value}` after a legacy-style element header. It finds values through the parser's `names.expression` and `extents` (`:481`, `:508`).
- `contract/cli/src/forma_contract.rs:358,526` writes `style` blocks through `contract_syntax::fmt::format`.
- `cli/src/ops/fmt.rs:22-24` (`exact fmt`) is the legacy formatter.
- `contract/cli/src/edits.rs` builds `--fix` text in legacy spelling. P13 fix prose in the type, analysis and lowering passes is also legacy-spelled (e.g. `contract/lower/src/symbols/tint.rs:192`).
- `semantics/difftest/src/gen/*` emits legacy source (`gen/view.rs:139`). That generator is P11's own Lean check: `random`, `types`, `lowering` and `quick` all depend on it.
- `contract/lib/{motion,content}.contract` are `include_str!`'d into every compile (`contract/cli/src/resolve.rs:13-14`) but convert only in Wave 3. So Wave 2 apps import legacy modules, which needs per-file syntax dispatch.
- The RFC never specifies that dispatch. It only says it will delete `contractEdition`, which does not exist on `main`.
- **Fix:**
  - List every producer and consumer of Contract text and port each one in or before Wave 2.
  - Make dispatch an explicit per-file or per-package marker, not sniffing.
  - Check the generator by converter equivalence before the legacy parser (the oracle) is deleted.

**3. D1 promises constructs the "same AST, unchanged semantics" pipeline cannot carry, and D2's AST boundary does not exist as described.**
- `with { … }` record update and record literals have no `contract_syntax::Expr` variant (`contract/syntax/src/ast.rs:1158-1278`). LLP 1172.013 admits a new construct only with its semantics row, which is Lean work 1247 defers. With no legacy form to compare against, the differential gate cannot check them either.
- `File` keeps semantic content in parser side tables:
  - `File.names.vnext` holds `data` declarations, `pages=`, prop defaults, fragments, asserts, previews and api aliases (`ast/vnext.rs:132-163`).
  - `collections` and `ExpressionRanges` are `pub(crate)`.
  - `Span.expression` is private, set only by a `pub(crate)` function.
- So "depends on AST types only" is false: an external crate cannot build an equal `File`.
- `erase_spans` over the Span-keyed `BTreeMap`s collapses their entries (`spans.rs:57-67`), so "exact AST equality" is not yet defined.
- **Fix:**
  - Move record update and record literals to the semantics follow-up RFC.
  - Specify a public construction API.
  - Define which side tables count as semantics and which as provenance, with W1 seeded mutations for the equivalence check.

**4. Wave 4 misses three places that depend on Format‑6, so "delete Format‑6 in the same wave" and "EXCL intact" cannot both hold.**
- `plan/src/collection.rs:1221-1276` hand-walks the dense v6 layout. It reads a count for every `ROW_WIDTHS` table and accepts only the `FORMAT` and `EXTENDED` digests. It must be generated for the sparse directory; otherwise Format‑6 parsing survives (W5) or `apps/notebook-auth` breaks.
- Per-product decode selection (P9) already exists: `Links::component_decoder()` → `ComponentPlanLink` → `decode_from::<const bool>` (`engine/core-plan/src/lib.rs:135-144`, `plan/build.rs:1462`). `decode_admitted::<MASK>` must replace it, not sit beside it (P11).
- LLP 1242's prebuilt host manifest pins the `{standard, extended, components}` digests by exact equality (`apple/stamp/src/host_manifest.rs:18-31,214`). A prebuilt host cannot be specialised per product, so the manifest needs a core digest plus the set of optional tables it admits.
- The only Wave 4 check, `decode(encode(p)) == p`, passes even if a decoder silently skips a table it did not admit. W1 and P13 need seeded refusals.

**5. Wave 1 is a big-bang, not a thin slice (W4).** Its gate needs the whole legacy and vNext surface (`contract/syntax` is about 26k lines) to convert and match across 425 files before anything lands. That is the shape `llp/1243…:239` says piled up 34 blockers on the earlier branch.
- **Fix:**
  - Get Slate working end to end on `apps/hello` first.
  - Widen by construct family, with the equivalence gate as a ratchet over the files that pass.
  - Convert apps slice by slice in Wave 2.

**Confidence in this verdict: 85.** Each issue is verified in code.
