# LLP 1227: Plan VM, runner convergence, formal verification, and `ibex3` execution boundary

**Type:** Research
**Status:** Recorded, 2026-12-07
**Systems:** `plan/`, `engine/core/`, `engine/core-eval/`, `engine/core-plan/`, `engine/core-engine/`, `engine/stdlib/`, `runner/`, `semantics/`, `js/ibex/`, `web/`, `host/web-js/`, `apple/`, `android/`, `host/terminal/`, `sdui/`, `store/operation/`
**Related:** LLP 0000, LLP 1088, LLP 1154, LLP 1172 (P1, P9, P11, P12, P13, P15, P17, P18), LLP 1172.005, LLP 1172.024, LLP 1186, LLP 1189, LLP 1190, LLP 1191, LLP 1207, LLP 1208, LLP 1213, LLP 1216, LLP 1223, LLP 1224, LLP 1225, LLP 1225.000, LLP 1226

## Summary

Alongside the middle-end audit in [LLP 1226](1226-contract-middle-end-and-lowering-architecture.research.md), this research record audits Exact 3's entire lower-half execution, verification, and scripting stack on `origin/main` (`4acda2683`, with pinned `ibex3` at `3916be4`) to answer two foundational questions ahead of the Contract Slate cutover RFCs:

1. **Is Exact 3's lower-half `Plan` / `core-eval` / `CoreEngine` / runner / proof stack in the ideal spot, or where are the highest-leverage architectural wins?**
2. **Now that `ibex3` (`3916be4`) has matured (`12/15` SDK matrix, `~33 µs` pooled resets, hardened `.ibc` verifier, `ibex-ts` freestanding kernels), should `ibex3` be used as the Contract VM — or for specific parts of it?**

**Central findings:**
- **Do NOT replace `Plan` / `core-eval` with `ibex-vm` as the UI reactive VM.** Measured facts disqualify it across every core invariant: `#![no_std]` iOS `apps/hello` is **`773,304 B`** total today (all six `exact_core*` crates combined = **`167,588 B`**), whereas `ibex-vm` + `ibex-heap` adds **`+1,565,304 B` (`1.49 MiB`) iOS / `+1,371,240 B` (`1.31 MiB`) Android** (`no_std = false`, `std` + `mmap` + C11 `dispatch.c`, breaking `1190/hello-bytes` `≤ 2 MiB` and `P9` `Links` dead-stripping), introduces a stop-the-world generational copying GC (`1.28–1.38 ms` pauses, `4.7–11.5 MiB` RSS cage, violating `E8`), swaps a `2,334`-line `#![forbid(unsafe_code)]` terminating 54-opcode VM for a `120k`-line C+Rust VM with `2,415` `unsafe` blocks and an unproved C dispatch kernel + moving GC, breaks the `879`-theorem Lean 4 `Contract` semantics + `LowerCheck`, and does not fit Web (`118 B` Brotli `apps/hello` over the browser's own JS engine).
- **DO expand `ibex3`'s sibling tooling on two clean boundaries:** (1) wire upstream `ibex-ts` (`52,302` LoC already in pinned `3916be4`, currently unused in `exact3`) to compile synchronous `use pure` `.ibx.ts` kernels into `3–6 KiB` freestanding C11 / `0.4–1.2 KiB` JS (`0 B` `ibex-vm`/GC, with machine-checked `FnSummary` + `FarkasChecker.lean` `0 sorry`), and (2) unify `exact-plan` / `js/ibex` / `ibex-seam` onto one `IBSL` v1 `TypedSlab` + strict UTF-8/finite/`i53` codec boundary.
- **The actual massive wins in the lower half are six structural cleanups already within reach:** (1) finish retiring `259k` LoC of legacy `runner/` + `engine/interim/` onto `CoreEngine` (already `94/97` corpus plans admitted), (2) **re-anchor Aeneas formal extraction (`108` theorems, `0 sorry`) from retiring `runner/src/machine.rs` onto a pure step kernel shared with shipping `engine/core-eval`**, (3) implement compiled-once `ComponentDef`/`ComponentUse` execution in `engine/core-plan` and `web/`, (4) **collapse the two separate Web JS codegen stacks** (`web/` `58.8k` LoC vs. `host/web-js/` `42.1k` LoC, fixing `difftest --js` verifying a different emitter than what ships), (5) fix re-keyed refresh settlement (`A -> B` dropping stale `current`) and `.refreshing`, and (6) settle the `Plan` v6 (`f64`/UTF-16) vs. `Plan` v7 (`i53`/canonical finite `float`/UTF-8 scalar) value-domain split explicitly.

---

## 1. Lower-Half Execution Map, LoC Census & Measured Budgets

### 1.1 Crate Census (`4acda2683`, `.rs`/`.lean`/`.swift`/`.kt`/`.ts`/`.js`)

| Crate / Subsystem | Files | Total LoC | Src LoC | `#![no_std]`? | Status & Role |
|---|---:|---:|---:|---|---|
| `plan/` (`exact-plan`) | 33 | 16,055 | 11,177 | `cfg(exact_core_no_std)` | Single table/opcode/stdlib authority (`plan/tables/format.json`), 16 B `Value`, validating decoder |
| `engine/core/` (`exact-core`) | 96 | 38,765 | 22,327 | Always `#![no_std]` (`forbid(unsafe_code)`) | Demand graph, slots/generations, keyed nibble trie + `SumTree`, completion door, undo journal, scene delta |
| `engine/core-eval/` | 8 | 2,622 | 2,334 | `cfg(exact_core_no_std)` (`forbid(unsafe_code)`) | `P9` fn-pointer-threaded Plan evaluator (`53/54` opcodes, `52/62` stdlib) |
| `engine/core-plan/` | 83 | 33,328 | 21,576 | `cfg(exact_core_no_std)` | Format-6 Plan admission, settlement, regions, windowed lists, tabs, routes, actions |
| `engine/core-engine/` | 155 | 64,618 | 17,762 | `cfg(exact_core_no_std)` | Shipping `CoreEngine` over `core-plan` + `core` + `core-layout` + opt-in `ibex-carrier` |
| `engine/core-{data,route,regions,layout,link}` | 114 | 34,769 | 14,093 | `core-link` `std`; rest `no_std`-capable | Plan-selected requests/mutations, routes, regions, layout driver, build-time `EXACT_CORE_LINKS` |
| `engine/stdlib/` | 5 | 549 | 395 | `cfg(exact_core_no_std)` | Plan-free leaf stdlib (`number`, `text`, `time`; depends only on `exact-num` + `libm`) |
| `runner/` (`exact-runner`) | 466 | 184,545 | 120,769 | `std` | **Retiring** exact2 runner (`machine.rs` 831 L, `vm.rs` 1,316 L, `vm/` 2,523 L, `stdlib.rs` 922 L, `runner/` 87,606 L) |
| `engine/interim/` | 210 | 74,739 | 23,621 | `std` | **Retiring** `engine/api` wrapper over `runner/` + `kernel/` + `taffy` (`LLP 1207 D2`) |
| `semantics/Contract/` | 52 | 27,249 | 27,249 | Lean 4 | Formal Contract semantics, soundness, lowering, `LowerCheck` (`879` theorems, `0 sorry`) |
| `semantics/vm-extract/` | 21 | 2,880 | 2,880 | Lean 4 + Rust | Charon/Aeneas extraction & proof of **`runner/src/machine.rs`** (`108` theorems, `0 sorry`) |
| `semantics/difftest/` | 41 | 15,926 | 14,268 | `std` | Differential fuzzer comparing `runner`, Lean, and `host/web-js` |
| `store/operation/` | 4 | 1,942 | 1,942 | `#![cfg_attr(not(test), no_std)]` | Closed data-plane `operation` evaluator (`3,616 B` compiled; `LLP 1213/1216`) |
| `js/ibex/` + `js/ibex-compile/` | 24 | 14,186 | 5,488 | `std` | Production native `ibex3` runtime carrier + build-time `.ibc` wrapper |
| `js/{vm,builtins,compile,syntax}` | 212 | 74,988 | 58,311 | `std` | Stopped & excluded `LLP 1189` pure-Rust JS VM (`Cargo.toml` `exclude`) |
| `web/` (`exact-static-web`) | 428 | 128,261 | 58,794 | `std` | **Shipping Web target:** build-time `runner` prerender + specialized HTML/CSS/minimal JS (`0 B` UI WASM) |
| `host/web/` + `host/web-js/` | 333 | 89,284 | 76,496 | `std` | Shared DOM/CSS projection + **second** AOT Plan→ES compiler (`code.rs` 921 L + `rt.js` 966 L, used by `difftest --js`) |
| `apple/` + `android/` + `host/terminal/` | 545 | 184,915 | 79,083 | iOS core `no_std`-capable | Android & Terminal `100%` `CoreEngine`; iOS shipping products `CoreEngine`, legacy/dev/`canvas-draw` still on `interim` |
| `sdui/` (`wire`/`host`/`server`) | 47 | 29,462 | 20,343 | `sdui/wire` `#![no_std]` | Lowers static `Plan` screens + `ComponentDef` islands to `X3RS`/`X3WD` + standalone `WidgetCellGraph` |

### 1.2 Format-6 `Plan` & Measured `apps/hello` Baseline

- **Format (`plan/tables/format.json`):** `MAGIC = b"EXPL"`, `FORMAT_VERSION = 6`, `7` header fields, `54` relational tables (including `component_defs` & `component_uses`), `54` opcodes (`0..=53`), `62` stdlib entries (`0..=61`), `12` enums, `3` pools (strings, bytecode, data), domain-separated SHA-256 `FORMAT_DIGEST`. Forward-only jumps (`BadJump` on backward jump); no general closures (only inline `Map`/`Filter` sub-ranges); statically bounded (`MAX_STRING = 64 MiB`, `MAX_VALUE_DEPTH = 64`, `MAX_LIST_STEPS = 65,536`, `CallDepth = 64`).
- **Value model (`plan/src/value.rs`, `plan/src/shared.rs`):** Size-locked **16-byte `Value`** (`Number(f64)`, `Bool`, `InlineStr` ≤ 14 UTF-8 bytes, `HeapStr` `ArcStr`, `Unit`, `Option`, `List`, `Record`). Numbers are IEEE-754 `f64` (`conforms()` rejects non-finite at boundaries; no distinct `i53`). Strings store UTF-8 bytes but compare, index, measure (`length`), and slice in **UTF-16 code units** (`runner/src/strings.rs`, lone surrogate cuts repaired to `U+FFFD` per `LLP 1088`). Actions read a **pre-turn snapshot** (`StoreSlot` stages writes without mutating reads).

| Target / Artifact | Measured | Budget / Ceiling | Reference |
|---|---:|---:|---|
| Format-6 `hello.plan` | **442 B** | 1,024 B (Apple) / 4,096 B (Android) | `android/ledger.toml:12` |
| Web `apps/hello` (`exact-static-web`) | **286 B raw / 118 B Brotli** (`0 B` script) | 286 / 118 B | `web/ratchets/hello.toml` |
| iOS `#![no_std]` `CoreEngine` `hello` (minimal / post-1221 config) | **773,304 B** (`167,588 B` all 6 `exact_core*` crates) / **1,012,176 B** | `≤ 2,000,000 B` (`1190/hello-bytes`) | `llp/1190:26,382-403`, `llp/1224:43` |
| iOS retiring `engine/interim` `hello` (`runner`+`kernel`+`taffy`) | **3,856,680 B** (`5.0×` larger than `CoreEngine`) | 3,866,624 B | `llp/1190:384-403`, `apple/ledger.toml:4` |
| Android arm64 APK (`android/hello`, `CoreEngine`) | **3,928,410 B** (`3,903,408 B` `.so`, `892 B` dex, `442 B` plan) | 3,932,160 B | `android/ledger.toml:7-23` |
| iOS cold launch (iPhone SE `iPhone12,8`) | **128.277 ms** `CoreEngine` vs `132.893 ms` `interim` | Parity / faster | `llp/1190:26,416` |
| **`exact-js-ibex` stripped runtime-only delta** | **`+1,565,304 B` (`1.49 MiB`) iOS / `+1,371,240 B` (`1.31 MiB`) Android / `+1,317,376 B` (`1.26 MiB`) macOS** | `0 B` when unused (`P9`) | `llp/1208:173-176` |

---

## 2. Six Lower-Half Fault Lines & Half-Finished Convergence

### L1. Dual-Engine Split (`runner/` `184.5k` + `engine/interim/` `74.7k` = `259.3k` LoC Still Live)
- `exact-runner` still has **`38` normal `[dependencies]`** (`56` manifests including dev-deps): build-time `web/` prerendering, `host/web*`, `engine/interim`, Apple non-core/`canvas-draw`, `session/verify`, `contract/cli`, `semantics/difftest`, `engine/core-link`, and dev-only `engine/core-engine/src/development.rs`.
- `engine/core-eval` and `engine/core-plan` **literally `#[path]`-include four files directly out of `runner/src/`**: `runner/src/format/mod.rs` (`711` L + `locale.rs` `477` L), `runner/src/lists.rs` (`325` L), `runner/src/strings.rs` (`407` L), and `runner/src/instance/collection/margin.rs`.
- Yet `CoreEngine` is nearly at parity: on the image catalogue (`engine/core-plan/tests/census-images.tsv`), **`94/97` corpus plans are already admitted**! Only `3` plans fail (`caltrain/app`: `node.Head=1`; `web-fixture/app`: `node.Head=8, prop.headTitle=8, regions.arm-shape=1`; `web-fixture/long-list`: `value.prop.href=1`). Remaining gaps to delete `runner/` + `engine/interim/`: those 3 admissions, `1` opcode (`CurrentResource`), `10` stdlib entries (`t`/locale + geometry queries), `CoreEngine::canonical()` (for `session/verify` and `web/` prerender), and `ComponentDef` execution.

### L2. Orphaned Formal Extraction (`semantics/vm-extract` Proves the Retiring VM!)
- `semantics/Contract/` proves `879` Lean 4 theorems (`0 sorry`) over modeled `Contract.Vm` + `LowerCheck` translation validation.
- `semantics/vm-extract/` (`108` theorems, `0 sorry`) runs Charon (`c8f15d7d`) + Aeneas (`557eff83`) on **`runner/src/machine.rs`** (`831` L, generic `match op` loop over `Val`/`Host` traits with zero closures/trait objects).
- **Critical proof gap:** The **shipping** VM, **`engine/core-eval` (`2,334` L)**, duplicates the 53-opcode dispatch loop, callback stack, bounds meter, `native_props`, and 52 stdlib wrappers using `fn(&mut Frame, &Step)` function pointers and `&mut dyn Scope` trait objects (specifically to let LLVM dead-strip unused opcodes for `P9`) — **both unsupported by Charon/Aeneas** (`runner/src/machine.rs:4-6`). As a result, `engine/core-eval` is only diff-tested against `runner/`, and deleting `runner/` without extracting a shared `#![no_std]` pure step kernel inside `core-eval` would sever Exact 3's end-to-end Rust-to-Lean proof chain.
- Additionally, `vm-extract` proves soundness of returning runs only (panic freedom, `bounds`, `stdlib`, and concrete `Val`/`Host` remain in the TCB), and `LowerCheck` does not yet validate arm-owned rows (`semantics/README.md:120-128`).

### L3. Missing `ComponentDef` / `ComponentUse` Execution in `engine/core-plan` & `web/`
- `component_defs` and `component_uses` (`LLP 1191 S4a`) are already encoded in `plan/tables/format.json` and executed by `runner/src/instance/component.rs` and `sdui/server/`, **but `engine/core-plan` has zero `component_defs`/`component_uses` support**, and `host/web` + `host/web-js` explicitly refuse them.
- This directly causes the upstream whole-program inlining bloat documented in [LLP 1226](1226-contract-middle-end-and-lowering-architecture.research.md) F2 and blocks `LLP 1191 S4b` Slice 2 (component-instance owner columns for requests/mutations).

### L4. Dual Web JS Codegen Stacks (`web/` vs. `host/web-js/`)
- Shipping Web (`web/`, `exact-static-web`, `58.8k` src LoC, `web/src/expr*.rs` `3,417` L) compiles Contract/Plan directly to specialized HTML/CSS + minimal JS (`118 B` Brotli `apps/hello`).
- A **second** AOT Plan→ES compiler lives in `host/web-js/` (`exact-web-js`, `code.rs` `921` L + `rt.js` `966` L, `42.1k` src LoC). **`semantics/difftest --js` (`corpus --js`) tests `host/web-js`, NOT `exact-static-web`**, leaving a verification blind spot while maintaining two JS emitters.

### L5. Value-Domain & Settlement Alignment (`Plan` v6 vs. Slate `LLP 1225.000`)
- **Numbers & Strings:** `Plan` v6 / `core-eval` / Lean `Binary64`+`Value` use IEEE `f64` (preserving `-0.0` in `Number.lean`) and UTF-16 `.length`/`.slice`/`<` (`LLP 1088`), whereas `LLP 1225.000` D7 specifies checked `i53` `int`, quarantined finite `float` (`-0.0 → +0.0`), and UTF-8 Unicode scalar `.length`/ordering (matching Rust, `ibex-ts`, and `snapback6`).
- **Settlement & Re-keying:** `core-plan/src/state/{data,settlement}.rs` needs surgical support for re-keyed `refreshes` (dropping stale `current` to `Pending` when args change `A → B` in one coalesced request while retaining stale `current` + `.refreshing = true` on same-key reloads), same-turn `on s.ok`/`on s.err`, `send latest`/keyed `queue`, dynamic `clock.after(expr)`, and UI `optimistic:` layers.

### L6. Fragmented Value/Wire Boundaries (`exact_plan::Value` vs. `IBSL` v1 `TypedSlab` vs. `store/operation`)
- `js/ibex/src/wire.rs` currently translates `exact_plan::Value` bytes ↔ `ibex-vm` heap per value via `get_prop_result`, while `ibex-seam` / `store/collection-host` / `host/web-js/typed-slab.js` speak `IBSL` v1 `TypedSlab`, and `ibex-seam` still repairs lone surrogates lossily instead of strict UTF-16/UTF-8 ingress validation (`decode_utf16_strict`).

---

## 3. Honest Deep-Dive on `ibex3` (`3916be4`) as Potential VM or Sub-Component

### 3.1 Verified Facts About Pinned `ibex3` (`3916be4` + Commit `7a7fc1c60`)

- **Codebase & Runtime Model:**
  - `ibex-vm`: **`100,375` Rust LoC + `13,307` C/H LoC** (`dispatch.c` computed-goto interpreter + `dispatch_abi.h`), **`2,026` `unsafe`**, `no_std = false` (`std`, `mmap`, `libc`, `Instant`).
  - `ibex-heap`: **`6,332` Rust LoC**, **`389` `unsafe`**, `no_std = false` — contiguous `mmap` cage (`cage_base + offset32`, Darwin `MADV_FREE_REUSABLE`), **stop-the-world generational copying GC** (bump nursery + two-semi-space old gen + external >16 KiB list).
  - `ibex-bc` (`96` opcodes, hardened `verify_ibc_bytes` in `7a7fc1c60`), `ibex-value` (64-bit NaN-boxed `Value` + 32-bit `SmallValue`), `ibex-seam` (`13,210` Rust + `71` C LoC, `184` `unsafe`, `TypedSlab` + `SharedBytes`).
  - **`ibex-ts` (upstream `3916be4`, NOT yet wired in `exact3/Cargo.toml`):** **`52,302` Rust LoC**, compiles pure freestanding `.ibx.ts` functions to **`3–6 KiB` C11 / `0.4–1.2 KiB` zero-WASM JS** with **`0 B` `ibex-vm`/GC**, `#![no_std]`-compatible output, and machine-checked `FnSummary` (`FarkasChecker.lean` `0 sorry` + `i128` DBM + `FloatInterval`).
- **Measured Performance, Matrix & Verification (`llp/1208:166-197`, `js/ibex/sdk-matrix-ledger.toml`, `VERIFICATION.json`, `TCB.md`):**
  - **Size delta (runtime-only, zero `ibex-compile`/Oxc, zero `intl`):** `+1.49 MiB` iOS / `+1.31 MiB` Android / `+1.26 MiB` macOS (`0 B` in `apps/hello`).
  - **Latency & GC:** `RealmTemplate` pooled resets `~33 µs`; 120 s macOS soak = `8.02M` turns (`p50 = 12.29 µs`, `p99 = 23.00 µs`, **`1.28 ms` max major GC pause**, `7.52 MiB` steady RSS); physical Android SD845 = `zod4` `14.18 ms` med (`101.5 ms` cold), `convex` `11.01 ms` med (`52.7 ms` cold), 30k stateful turns `0.061 ms` med (**`1.38 ms` minor GC pause**).
  - **Compatibility:** **`12/15` SDK matrix pass** (`7a7fc1c60`; `effect`/`rpc` fail on class-field arrow capture in `ibex-compile`; `protobuf` refused by capability-safe design); checked-in 482-file Test262 lockdown sample `329/397` (`82.9%`, full ES2024 checkout pending).
  - **Security proofs:** `285` Verus obligations (`value_core`, `ept_core`, `verify_core`, `package_policy_core`, `cap_table_core`), `42` Lean 4 headline theorems (`0 sorry`), `5` Z3 `QF_FPBV` proofs, `11` CBMC proofs — **while the `13,307`-line C dispatch kernel (`dispatch.c`) and moving GC (`gc.rs`) remain unproved in the TCB (`TCB.md` §4)**.

### 3.2 Architecture Comparison Matrix

| Criterion | Option (a): `ibex-vm` as UI Reactive VM | Option (b): `Plan`/`core-eval` UI VM + `ibex-vm` Off-Thread Async + `ibex-ts` Pure Kernels | Option (c): Pure `Plan`/`core-eval` (No `ibex-ts`, `ibex-vm` Async-Only) |
|---|---|---|---|
| **iOS `apps/hello` size (`≤ 2.0 MiB`)** | **`~2.4+ MiB` (FAILS `1190/hello-bytes`)**; forces `libstd` & kills `Links` stripping | **`773 KiB` (`0 B` `ibex-vm`, `0 B` `ibex-ts` when unused)** | **`773 KiB`** |
| **UI-thread GC / determinism (`E8`)** | **Violates `E8`** (`1.28–1.38 ms` STW pauses, `4.7–11.5 MiB` cage on UI/engine thread) | **Holds** (`core-eval` has zero GC; `ibex-vm` stays off-thread; `.ibx.ts` is stack/arena C11) | **Holds** |
| **Termination & safety TCB (`V4`)** | `120k` C+Rust, `2,415` `unsafe`, Turing-complete, unproved `dispatch.c` + GC | `2.3k` `#![forbid(unsafe_code)]` terminating VM + `879` Lean + `108` Aeneas theorems | Same as (b) |
| **Web target (`118 B` `hello`)** | **Incompatible** (`mmap`/C11, no `wasm32`, duplicates browser JS engine) | **Native fit** (`exact-static-web` + `0.4–1.2 KiB` JS `.ibx.ts` output) | Native fit (heavier pure TS must stay async) |
| **Heavy sync pure compute ergonomics** | Easy, at fatal `P9`/`E8`/safety cost | **Solved via `ibex-ts`** (`3–6 KiB` C11 / `0.4–1.2 KiB` JS, `FnSummary` verified) | Limited to Contract expressions + async `.ts` |
| **Reactive granularity & 10k-row speed** | Worse (boxing/GC roots/serialization across every demand cell) | **Optimal** (`CoreEngine` demand graph + nibble trie + `SumTree`, `1.095–1.170×` flat 10→10k rows) | Optimal |
| **Closed synced `operation`** | Wrong fit (`1.5 MiB` vs `3.6 KiB` `#![no_std]` `store/operation`) | Keep `#![no_std]` `store/operation` (`3,616 B`) | Keep `store/operation` |

---

## 4. Proof-Impact Matrix for Proposed Lower-Half Changes

| Change | Stays Intact | Requires Proof / Extraction Update |
|---|---|---|
| **Retire `runner/` + re-anchor Aeneas onto `core-eval` pure step kernel** | All `879` `semantics/Contract/*.lean` theorems & `Contract.Vm` | Factor pure `match`/step kernel inside `core-eval` (thin-wrapped by `P9` fn pointers), point `vm-extract` at it (`108` theorems preserved!) |
| **Sequential writes lowered to SSA locals (`BindLocal`/`LoadLocal` + `StoreSlot`)** | **`Vm.lean`, `VmRows.lean`, `vm-extract` (`108` theorems), `core-eval`, `StoreSlot`** | Source-level `Runtime.lean`, `Big.lean`, `Axiomatic.lean`, `LowerStmt.lean`, `LowerCheck.lean` (or desugared Lean emission during transition) |
| **Add `ComponentDef` execution in `core-plan` + `web/`** | `Vm.lean`, `vm-extract`, `Binary64Facts`, `SortFacts` | `Contract/Expand*` vs frame-execution proofs (extends existing `runner/src/instance/component.rs` model) |
| **Checked `i53` + `-0.0→+0.0` finite `float` (`Plan` v7)** | `Binary64Facts`, `SortFacts`, `contract/certify-validator` (already `2^53 - 1`!) | `Value.lean`, `Number.lean`, `Eval.lean`, `Vm.lean` (`2–3` new opcodes), `ExecArith.lean` |
| **UTF-8 scalar `.length` / `<` order (`Plan` v7)** | All VM control-flow, frame, transaction, type-soundness, and numeric proofs | `Value.lean` (`Str.lt`/length/slice), `Eval.lean`, `VmExtract/Model.lean`, `strings.rs`, `engine/stdlib/text.rs`, and Web JS scalar helpers |

---

## 5. Open Architectural Questions for Review

- **Q5 (`ibex3` boundary & `ibex-ts`):** Confirm keeping `ibex-vm` strictly off-thread for async `.ts` (`LLP 1208`) and NOT as the UI VM — and evaluate whether wiring `ibex-ts` (`52k` LoC in `3916be4`) for synchronous `use pure` `.ibx.ts` kernels + unifying `js/ibex/src/wire.rs` onto `IBSL` v1 `TypedSlab` + `decode_utf16_strict` is worth prioritizing in the Slate RFC wave or deferring until after `.contract` cutover.
- **Q6 (Retiring `runner/` + re-anchoring Aeneas on `core-eval`):** Should retiring `runner/` (`184.5k` LoC) + `engine/interim/` (`74.7k` LoC) and extracting a shared `#![no_std]` Aeneas-verified step kernel inside `engine/core-eval` run **in parallel with** or **before** Slate's `Plan` v7 changes (so new opcodes and settlement semantics are only ever implemented and proved **once**, not twice in `runner/` and `core-eval`)?
- **Q7 (Value domain: `Plan` v6 now vs. `Plan` v7 `i53`/finite-float/UTF-8 scalars):** Should Slate install on **format-6 `Plan` (`f64`/UTF-16 runtime with static `int`/finiteness checking)** first and ship `Plan` v7 (`i53`, `-0.0 → +0.0`, UTF-8 scalar strings) as a follow-on RFC — OR should `Plan` v7 land together with Slate so `.contract` never ships with a temporary JS `f64`/UTF-16 mismatch against `LLP 1225.000` D7? (Note especially the Web JS cost of UTF-8 scalar `.length`/`<` vs. browser UTF-16 strings!)
- **Q8 (Unifying the two Web JS emitters & `ComponentDef` in `core-plan` + `web/`):** Should we retire `host/web-js` (`42.1k` LoC) by pointing `semantics/difftest --js` directly at shipping `web/` (`exact-static-web`), and implement compiled-once `ComponentDef` execution in both `engine/core-plan` and `web/` so `contract/lower` never needs `inline.rs` + `components.rs` double-expansion again?
