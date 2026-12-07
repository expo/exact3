# Panel Review Synthesis: LLP 1226 (Contract Middle-End) and LLP 1227 (Plan VM, Runner & `ibex3` Boundary)

**Date:** 2026-12-07
**Scope:** Blind 6-seat independent review of `llp/1226-contract-middle-end-and-lowering-architecture.research.md` and `llp/1227-plan-vm-runner-and-ibex3-execution-boundary.research.md` alongside `llp/1225.000-contract-slate-v1-language-design.rfc.md` against `origin/main` (`4acda2683`, pinned `ibex3` `3916be4`).

---

## 1. Executive Consensus

All six seats converged strongly on the core architectural direction while surfacing **seven code-verified traps** that materially tighten our RFC sequencing and design:

- **Keep `Plan` + `core-eval` + `CoreEngine` as the UI reactive VM; close `ibex-vm`-as-UI-VM permanently (6/6).** Keep `ibex-vm` strictly off-thread for async `.ts` (`LLP 1208`), defer `ibex-ts` C11 kernels (`52k` LoC; cannot ship over OTA or SDUI), land strict seam ingress (`decode_utf16_strict`, finite floats, `i53` range) now, and borrow `ibex3`'s proof/verification assets (`FarkasChecker.lean`, `FloatInterval`/DBM, `falsify.rs`, verified-decoder discipline) at `0 B` runtime cost.
- **Take a Hybrid cutover; NEVER force legacy v1 through a brand-new shared `HIR`/`MIR` (6/6).** Keep legacy v1 frozen on `Expanded` until corpus migration deletes it (`W5`), use Plan-byte-identity + turn-trace oracles across every step, and land Phase 0 byte-identical cleanups immediately (`21` `thread_local!`s → explicit `DesignContext`, `ExprEmitter`, `PURE` in `format.json`, reversing `runner/src` `#[path]` includes + `exact_runner::vm::instructions`, freezing `runner/` and `host/web-js`).
- **Do NOT make `ComponentDef` / `LLP 1191 S4b` Slice 2 a prerequisite for Slate (6/6).** Per-instance request ownership is about **instance identity** (keyed paths), not compiled code sharing, and format-6 `plan/src/lib.rs:807` restricts `ComponentDef` to depth-1 root definitions anyway. Delete `components.rs`'s dead 15-gate selective re-inliner (retaining direct `HIR → Plan.component_defs` strictly for exported SDUI islands), keep `DefId` + instance-path identity in `HIR`/`MIR`, and inline cleanly at backend choice.
- **Use SSA locals for Slate sequential reads — NOT VM scratch reads — WITH strict safety invariants (6/6).** Never emit phantom `StoreSlot`s on untaken branches; fix the live `contract/validate` false-positive discrepancy (`validate` reads `st.writes` while `core-eval` reads committed snapshots!); verify `Map`/`Filter` outer-local capture (`callback.rs:21`); preserve `CollectionPlan` PC/local captures (`plan/src/collection.rs:27`); keep an independent pre-SSA sequential source oracle for `LowerCheck`; handle multi-body turns in `core-plan`'s journal layering.
- **Freeze `runner/` and `host/web-js` NOW; retire `runner/` + re-anchor Aeneas on `core-eval` per-opcode pure leaves (not a monolithic `match` that breaks LLVM `-Oz` dead-stripping!) in parallel with Slate's syntax cutover and BEFORE new runtime semantics or `Plan` v7 (6/6).**
- **Start Slate compiler slices on format-6 `Plan` (6/6), and resolve one genuine split before stamping stable `slate = 1`:** UTF-8 scalar `.length`/`<` vs. UTF-16 host/IME compatibility (3 seats keep UTF-8 scalars in `Plan` v7 and keep `slate = 1` unstable until v7 lands; 2 seats amend D7 to UTF-16 `.length` + named scalar sort; 1 seat removes bare `.length` in favor of explicit `.utf16Length`/`.scalarCount`/`.utf8Bytes` + opaque `TextPos`/`TextRange`).

---

## 2. Seven Critical Code-Verified Traps Surfaced by the Review

1. **OTA Exact-Body Admission Trap (`engine/core-link/src/lib.rs:381`, `delivery/src/lib.rs:460`):** Native products match *exact bytecode bodies*, so even a format-6 SSA rebuild with identical opcodes can be refused by an installed native binary over OTA unless `delivery/` preflight verifies the installed product's actual admission contract (or OTA-capable products decode against their linked opcode subset).
2. **`CollectionPlan` Bytecode PC & Local-Index Captures (`plan/src/collection.rs:27`):** Collection writes attach to exact bytecode offsets and capture live local indices (and inspect the instruction after a marker for generated keys). Naive SSA scheduling or DCE can silently break collection writes unless collection effects are explicit `MIR` sites resolved after final scheduling.
3. **`contract/validate` False-Positive Bug (`contract/validate/src/lib.rs:359,617,716` vs `engine/core-plan/src/state/actions.rs:38`):** Both the source and bytecode evaluators inside `contract/validate` read earlier writes in the same body (`slot_vals` and `st.writes`), whereas `core-eval` reads the committed pre-turn snapshot — previously hidden only by `rereads.rs`. A buggy SSA emitter emitting `LoadSlot x` after `StoreSlot x` would pass `contract/validate` (`y = 1`) while failing at runtime (`y = 0`). Fix with a forward-dataflow invariant ("no `LoadSlot s` after `StoreSlot s`, at most one `StoreSlot s` per path") and a seeded W1 refusal test.
4. **Format-6 `ComponentDef` Depth-1 Limit (`plan/src/lib.rs:807`):** Format-6's validator rejects nested `ComponentUse` inside a `ComponentDef` and requires definitions at the root. General nested compiled-once components require bounded frame-depth and admission design, not just wiring existing tables.
5. **Shipping `web/` Decodes Bytecode via `exact_runner::vm::instructions` (`web/src/lowering.rs:537`):** Moving the bytecode decoder into `plan/` alongside reversing the 4 `runner/src/` `#[path]` includes (`format/`, `lists.rs`, `strings.rs`, `margin.rs`) is Step 0 of `runner/` retirement.
6. **LLVM `-Oz` Dead-Stripping Trap on Aeneas Re-Anchoring:** Wrapping one monolithic 54-arm `match` step kernel in `P9` fn pointers risks pulling all 54 opcodes into iOS `apps/hello` (`773 KiB`). Factor **per-opcode pure `no_std` leaf functions** (`exec_*`, generic over `Scope` with no `dyn`/closures) called directly by both the `P9` fn-pointer table and an extractable dispatcher, verified on a 1-family spike against the `hello` byte ratchet.
7. **Unmentioned Schedule & Budget Cliffs:**
   - `contract/cli/tests/` holds **`140,679` LoC** of inline `.contract` strings in Rust tests — needs explicit triage (delete v1-syntax-only tests, auto-migrate Plan/runtime tests under byte-identity).
   - `android/hello` `.so` sits at **`3,903,408 B`** (`80 B` headroom to its `3,903,488 B` library ceiling; APK `3,928,410 / 3,932,160 B` = `3,750 B` headroom) — audit before adding any engine code.
   - `IBSL` v1 `TypedSlab` (`ibex-seam/src/slab.rs:300`) is fixed-stride (5 scalar kinds, ≤ 64 fields), whereas `js/ibex/src/wire.rs` supports recursive values and ordered JS getters — use IBSL for compatible flat row batches, keep typed value path for recursive calls.
   - Native `.ibx.ts` C11 kernels compiled into native binaries **cannot ship over OTA or SDUI**.
   - `LowerCheck` skips arm-owned rows (`semantics/README.md:120-128`), which Slate relies on heavily (`match`, `if let`, overlays).

---

## 3. Question-by-Question Consensus Tally

| Q | Topic | Tally & Consensus | Key Nuance / Open Call |
|---|---|---|---|
| **Q1** | Middle-end shape & sequencing | **6/6 Hybrid** (reject v1+Slate shared HIR; freeze v1) | 4 seats build Slate-only typed `HIR`/`MIR` directly on format-6 (with thin-slice W4 rollout + golden Plan oracle); 2 seats cut over syntax via a v1-subset CST→`File` adapter first for a 1,350-file byte-identity oracle, then swap in `HIR`/`MIR`. |
| **Q2** | `ComponentDef` vs `MIR` inlining | **6/6 NOT a prerequisite** | Keep `DefId` + instance-path identity in `MIR`; delete `components.rs` 15-gate heuristic (preserve direct `HIR → Plan.component_defs` only for exported SDUI islands); decouple `S4b` Slice 2 ownership from code sharing. |
| **Q3** | SSA sequential writes | **6/6 SSA over VM scratch**, with 4 mandatory constraints | Exact path write sets (no phantom stores), fix `contract/validate` + independent pre-SSA source oracle, verify `Map`/`Filter` `LoadLocal` capture & `CollectionPlan` PC captures, journal layering for multi-body turns. |
| **Q4** | `40k` LoC non-core `contract/lower` | **6/6 Kill 21 `thread_local!`s + `ExprEmitter` + `PURE` now; delete > relocate** | Report deletions, relocations, and skipped check-path work separately; do not chase an artificial `15k` target by churning crates mid-cutover; keep mandatory a11y refusals (`warnings.rs:54`) enforced. |
| **Q5** | `ibex3` boundary & `ibex-ts` | **6/6 `ibex-vm` off-thread only; 6/6 DEFER `ibex-ts` C11 kernels** | Land strict seam ingress (`decode_utf16_strict`, finite floats, `i53`) early; use `IBSL` for flat row batches; borrow `FarkasChecker.lean` / `FloatInterval` / `falsify.rs` / verified-decoder discipline without adopting the C11 toolchain; delete `75k` LoC `js/{vm,builtins,compile,syntax}` corpse. |
| **Q6** | `runner/` retirement & Aeneas | **6/6 Freeze `runner/` now; converge in parallel; finish `CoreEngine::canonical()` + per-opcode Aeneas spike BEFORE new runtime semantics / v7** | Move 4 `#[path]` files + `exact_runner::vm::instructions` out of `runner/` first; point `difftest` at `core-eval`; port `runner/` semantic tests before deleting `259k` LoC. |
| **Q7** | `Plan` v6 vs v7 & string semantics | **6/6 Start Slate slices on v6; SPLIT (3 / 2 / 1) on `.length`** | **Requires explicit user call:** (A) keep UTF-8 scalar `.length`/`<` in v7 and gate stable `slate = 1` on v7 (3/6), (B) keep `.length` UTF-16 + named scalar order (2/6), or (C) remove bare `.length` in favor of explicit `.utf16Length`/`.scalarCount`/`.utf8Bytes` + opaque `TextPos`/`TextRange` (1/6). Also add OTA format-skew policy & float-determinism rule. |
| **Q8** | Dual Web JS emitters & `ComponentDef` | **6/6 Freeze `host/web-js`; audit non-emitter consumers; verify shipping `web/` directly** | Two shipping Web checks: shared Plan-expression/handler JS diff (covering both `lowering.rs` and `expr.rs`) + prerender-vs-hydration DOM parity; keep Web inlining by default. |

---

## 4. Converged Minimal RFC Lineup & Dependency Order

### Phase 0 — Immediate Pre-RFC Prep & Measurements (Byte-Identical on `main`, Zero Syntax Risk)
1. **Measurements:** `exact check` / build timings on `apps/shop`; `android/hello` `3.90 MiB` `.so` composition; `host/web-js` consumer audit (`typed-slab.js`, Studio, paint tests); Apple `inline=false` / `component_defs` audit; `core-eval` `Map`/`Filter` `LoadLocal` capture check; `StoreSlot` last-writer-wins & `-0.0` formatting check across `runner`/`core-eval`/`web`.
2. **Byte-identical queue commits:** Freeze `runner/`, `engine/interim/`, and `host/web-js`; delete dead `75k`-LoC `js/{vm,builtins,compile,syntax}`; remove all `21` `thread_local!`s + `cli/retained.rs::PROGRAM` via explicit `DesignContext`; split `ExprEmitter`; move `PURE[42]` into `plan/tables/format.json`; memoize parses within one `exact check` and skip Plan encode/SVG/warnings on check-only runs; move the 4 `#[path]` files + `exact_runner::vm::instructions` out of `runner/`.

### Wave 1 — Two Parallel Tracks on Format-6 `Plan` (Zero Double Implementation)

| RFC | Track | Scope | Exit Gate |
|---|---|---|---|
| **`LLP 1225.002`** — Slate Edition, Oracles, & Migration Contract | 1A | Manifest edition (`slate = 1`), resolved D7 string/caret decision, golden Plan-byte + turn-trace oracle, `exact migrate` (apps + triaged `contract/cli/tests/`), sunsetting v1/vNext. | Every migrated v1-equivalent corpus file matches byte-identical Plan or allowlisted diff; v1/vNext deleted on completion. |
| **`LLP 1226.000`** — Typed Module `HIR`, Component Uses & Explicit Design Context | 1A | Module-scoped typed `HIR` (`ExprId → Ty`, stable non-positional `DefId`s, `ModuleInterface` with grants/taint), Slate lossless CST → `HIR` → format-6 `Plan` (thin slice: `hello` `442 B`, `notes`, `shop`), `DefId`-based `MIR` instantiation + direct SDUI island `ComponentDef`, delete `components.rs`, `MIR` → Lean single-compile emission + arm-owned `LowerCheck`. | `apps/hello == 442 B`; `0` external `infer` calls; `lean.rs` single compile; incremental `exact check` measured on `apps/shop`. |
| **`LLP 1226.001`** — Sequential Turn `MIR`, SSA Lowering & Validation | 1A | Reads-only SSA locals with exact path write sets (no phantom `StoreSlot`), dirty-cone CSE `derive` forwarding, `CollectionPlan` PC/local `MIR` sites, `contract/validate` forward-dataflow invariant + independent pre-SSA source oracle + Lean sequentialization lemma, delete `rereads.rs`. | Seeded wrong-`LoadSlot`, phantom-store, overwritten-trap, and collection-capture tests refused; `rereads.rs` deleted. |
| **`LLP 1227.000`** — Single Engine Convergence, Per-Opcode Aeneas, & Shipping Web Difftest | 1B *(parallel)* | `CoreEngine::canonical()`, last 3 census admissions + `CurrentResource` + 10 stdlib entries, migrate `web/` prerender / `session/verify` / `assert_scenarios` / `difftest` onto `CoreEngine`, per-opcode `core_eval::kernel::exec_*` Aeneas extraction spike + repoint (`108` theorems), shipping `web/` expression diff + prerender/hydration parity, strict `ibex-seam` ingress (`decode_utf16_strict`, finite/`i53`), delete `runner/` (`184.5k`) + `engine/interim/` (`74.7k`) + duplicate `host/web-js` emitter. | `97/97` corpus plans on `CoreEngine`; `108` Aeneas theorems on `core-eval` within `hello` byte ratchets; shipping Web difftest green; legacy trees deleted. |

### Wave 2 — Runtime Semantics & `Plan` v7 (Implemented & Proved ONCE, After `1227.000`)

| RFC | Scope | Depends On |
|---|---|---|
| **`LLP 1227.001`** — `Plan` v7 Value Domain, OTA Admission Contract & `IBSL` Bulk Wire | Checked `i53` (eliding `certify`-proved checks), canonical `+0.0` formatting / float-determinism rule, resolved string semantics + Web pay-per-use helpers, `store/operation` parity, installed-product OTA admission/format-skew policy, `IBSL` bulk row batches. | `1227.000`, `1225.002` |
| **`LLP 1227.002`** — Slate Turn Settlement & Instance-Owned Work (`S4b` Slice 2) | Same-turn `on` settlements via `core-plan` journal layering, re-keyed refresh (`A → B` drops stale `current`) + `.refreshing`, `send latest`/keyed `queue`, `optimistic:` layers, dynamic `clock.after`, `focus #id`, instance-path request ownership inside `for`/`match`/`if`. | `1226.001`, `1227.000` (uses `1227.001` for v7 wire fields) |

### Parked Behind Explicit Empirical Triggers (Unnumbered Until Earned)
- **General nested `ComponentDef` v2** (under `LLP 1191`): open only if measured Plan bytes, Brotli bytes, or build time exceed stated thresholds on `apps/shop`.
- **`ibex-ts` synchronous `.ibx.ts` kernels** (under `LLP 1208`): open only when a shipping app needs heavy sync compute beyond `Plan` expressions AND has an accepted native-delivery/OTA policy.
- **Residual `contract/lower` crate splits (`contract-lint`, `contract-assets`)**: execute after v1 sunset with explicit W2 ceilings, reporting deletions vs. relocations separately.
