# LLP 1228: `Plan` IR format, bytecode ISA, lowering architecture, and clean Format-7 cutover

**Type:** Research
**Status:** Recorded, 2026-12-07
**Systems:** `plan/`, `contract/`, `engine/core-eval/`, `engine/core-plan/`, `engine/core-link/`, `web/`, `sdui/`, `semantics/`
**Related:** LLP 0000, LLP 1172 (P1, P9, P11, P12, P15, P17, P18, P19), LLP 1177.010, LLP 1191, LLP 1225.000, LLP 1225.002, LLP 1226, LLP 1226.000, LLP 1226.001, LLP 1227, LLP 1227.000, LLP 1227.001, LLP 1227.002, LLP 1227.003

## Summary

[LLP 1226](1226-contract-middle-end-and-lowering-architecture.research.md) audited `contract/*` (`188.6k` src LoC) and [LLP 1227](1227-plan-vm-runner-and-ibex3-execution-boundary.research.md) audited Exact 3's lower-half execution and proof boundary. Both assumed a two-wave cutover that first lowers Contract Slate ([LLP 1225.000](1225.000-contract-slate-v1-language-design.rfc.md)) onto frozen **Format-6 `Plan`** (preserving dual legacy/Slate dialects, a type-informed `exact migrate` rewriter, a temporary `1,500`-line `MIR -> MIR` component flattener, and `+0`-opcode stack-join SSA) before moving to **Format 7**.

This research record empirically audits the **`Plan` IR wire format, relational table layout, bytecode ISA, and every producer/consumer** (`plan/` `10,645` LoC, `contract/lower/` `66,178` LoC, `contract/validate/` `936` LoC, `engine/core-eval/` `2,334` LoC, `engine/core-link/` `2,033` LoC, `web/src/` `72,777` LoC, `sdui/server/` `1,053` LoC, and `semantics/Contract/` `27,249` LoC) under a **clean Exact 3 cutover** where in-tree apps are rewritten cleanly into Contract Slate rather than maintaining dual exact2/exact3 dialects or Format-6 Slate lowering bridges.

**Seven empirical findings emerge directly from the codebase:**

1. **`37%` of `apps/hello.plan` (`164 B` of `442 B`, `41` empty of `45` base tables) is zero counts for empty base tables, beneath three stacked extension hacks:** `plan/tables/format.json` (`2,039` LoC) defines `54` tables (`45` always emitting a `u32` count — `4` populated in `apps/hello`: `stacks`, `stack_members`, `nodes`, `bindings` — `1` `omit_empty_tail`, `1` `format_extension`, `7` `component_extension`) behind three separate digests (`FORMAT_DIGEST`, `EXTENDED_FORMAT_DIGEST`, `COMPONENTS_FORMAT_DIGEST`). One uniform sparse table directory eliminates all three hacks and cuts `apps/hello.plan` to `~255–286 B` while giving every table `0 B` unused cost.
2. **Lack of `StoreLocal` forces two symbolic bytecode decompilers in `web/` (`4,696` LoC), multi-value stack-join gymnastics in `1226.001`, and a live CFG bug:** `web/src/expr.rs` (`1,442` LoC + `1,042` helpers) and `web/src/lowering.rs` (`696` LoC) reverse-engineer `JumpIfFalse`/`Jump` diamonds, `BindLocal`/`DropLocal` nesting, and `&&`/`||` via `Rc::ptr_eq` (`lowering.rs:224-231`); `expr.rs:898` caps branch joins at `0|1` stack values; `lowering.rs:640` refuses conditional `StoreSlot`; and `match_view.rs:138-158` (`MatchPattern::StrLits`) emits `N` `JumpIfFalse`s for `1` `Jump`, breaking `expr.rs`'s 1-to-1 `choices` invariant.
3. **`CollectionPlan` leaks through binary Format-6 byte-patching and triplicates `core-eval`'s interpreter loop:** Because Format 6 has no `CollectionWrite` opcode or `collections` table, `origin.rs:531-557` injects 2-byte no-op markers (`Unit|None; Pop|BindLocal`) indexed by raw `byte_pc`, `plan/src/collection.rs:471-567` implements a hand-written Format-6 binary row-width parser to overwrite `RegionKind::Each` bytes inside encoded `Plan`s (forcing `None` for component links, making collections mutually exclusive with `component_defs`), `engine/core-eval/src/lib.rs:452-553` triplicates the VM loop (`evaluate`, `run_with_locals`, `run_marked`) with per-step `markers.binary_search`, and `web/` has `0` collection support.
4. **Global table IDs inside `ComponentDef` bytecode force both runtime `RowOwner` indirection and custom bytecode relocation:** Encoding global `SlotsId`/`DerivesId`/`ActionsId`/`ResourcesId`/`MutationsId`/`StringsId` inside component bytecode means editing Component A shifts IDs in Components B–Z, requiring `ComponentFragment` bytecode relocation (`LLP 1227.003` D5), runtime `RowOwner` lookup on every slot access, and unstable per-component OTA body digests.
5. **Upward-only view pointers force downstream tree reconstruction, `53` scattered parent walks, and `6` in-place `Plan` mutations in `web/`:** `NodesRow`/`RegionsRow` carry only `(parent, arm, order)`. Consequently `plan/src/lib.rs:842` runs cycle/depth walks, `web/src/plan.rs:457` rebuilds `ChildrenIndex` + `65+` cached `Facts`, `53` call sites in `web/src/` repeat upward `plan.arm(...).region` loops, `sdui/server/src/contract_screen.rs:58` rebuilds `child_nodes`, `web/src/idref.rs:372-392` re-encodes the entire `Plan` and JSON-round-trips `SourceMap` to recover erased component copies, and `web/src/lib.rs:526-620` mutates `Plan` in place six times — including binary-patching 4-byte LE resource indices inside `plan.code` (`sources.rs:1010-1051`).
6. **Legacy inlining and string-convention artifacts pollute Format-6 tables and `sdui/server/`:** `slots.late`, `resources.placeholder`/`placeholder_value`, `resources.gate`'s 2-entry mount hack, `resources.each`, `components.rs`'s synthetic 2-arm root `When` dummy arm (`components.rs:727`), `web/src/expr.rs:489`'s `"@argument:"` derive-name prefix matching, `sdui/server/src/sdk.rs:60`'s `"{name}::"` string stripping, and `sdui/server/src/contract_screen.rs:402`'s raw 6-byte/10-byte bytecode pattern matching all compensate for missing structural metadata.
7. **Lean `semantics/Contract/` has near-zero sensitivity to `Plan`'s 54-table layout:** There is **no `Plan.lean`** in `semantics/Contract/`. Lean models only bytecode (`Vm.lean`, `677` LoC), `Lower.lean` + proofs (`3,757` LoC), `LowerCheck.lean` (`345` LoC over a 7-field `PlanInfo` extracted by `difftest/src/lowering.rs`), and unexpanded source AST components (`CompSem.lean` + `Expand*.lean`, `5,522` LoC, zero `Vm`/`Plan` imports). Redesigning `Plan`'s container, view tables, and def-local indexing breaks **zero** existing Lean proofs; only bytecode opcodes require lockstep updates in `Vm.lean` and `semantics/vm-extract` (which is already being re-anchored onto `engine/core-eval::kernel` in `LLP 1227.000`).

---

## 1. Empirical Census of the `Plan` IR Ecosystem

### 1.1 Exact Size & Surface Area

| Crate / Area | Files | Prod LoC | Test / Asset LoC | Role in IR Pipeline |
|---|---:|---:|---:|---|
| `plan/tables/format.json` + `plan/build.rs` | 2 | 3,531 | — | Single schema (`54` tables, `54` opcodes, `62` stdlib, `7` header fields) & codec generator |
| `plan/src/` | 18 | 9,153 | — | `PlanBuilder` (`1,417`), `collection.rs` + subfiles (`2,226`), validator (`1,371`), `value.rs` (`906`), `asm.rs` (`298`) |
| `contract/lower/src/` | 160 | 62,127 | 4,051 | AST → `Plan` lowering (`64`-field `Lowerer`, `9` prod `thread_local!` blocks / `21` cells) |
| `contract/validate/src/` | 2 | 936 | — | Stage 2 bytecode symbolic DAG verifier (`lib.rs` `738`, `dag.rs` `198`) |
| `engine/core-eval/src/` | 7 | 2,334 | — | Shipping `#![no_std]` fn-pointer VM (`3` duplicated eval loops: `evaluate`, `run_with_locals`, `run_marked`) |
| `engine/core-link/src/` | 7 | 2,033 | — | Build-time `Links` generator matching exact bytecode bodies (`Mode 1`) |
| `web/src/` | 289 | 53,806 | 18,971 | Shipping Web compiler (`4,696` LoC in `2` bytecode decompilers; reads `45/54` tables) |
| `sdui/server/src/{sdk,contract_screen}.rs` | 2 | 1,053 | — | `Plan` → SDUI manifest + screen compiler (raw 6 B/10 B bytecode matching; `0` region reads) |
| `semantics/Contract/` + `vm-extract/` | 72 | 30,123 | — | Lean 4 `Vm.lean` (`677`), `Lower*` (`3,757`), `LowerCheck` (`345`), `CompSem`/`Expand*` (`5,522`), Aeneas (`2,874`) |

### 1.2 Wire Anatomy of Format-6 `Plan` (`plan/build.rs:915-983`)

Every Format-6 `Plan::encode` writes:
- Fixed prefix (`32 B`): `MAGIC` (`4 B`), `FORMAT_VERSION` (`4 B`), `format_digest` (`8 B`), `kernel_schema_digest` (`8 B`), `compiler_identity` (`8 B`).
- `7` header fields: `app_id` (`string`), `router`, `locale`, `format`, `snapshot_entry`, `surface`, `snapshot_refresh` (`6 × u32`).
- `3` pools: `strings` (lexicographically sorted at `plan/build.rs:1095`), `code` (exact-byte deduplicated at `builder.rs:37,162`), `data`.
- **`45` unconditional base tables** (`45 × 4 B = 180 B` of `u32` row counts even when `40+` tables are empty in `apps/hello`, `442 B` total).
- **Three stacked conditional-tail mechanisms:**
  1. `omit_empty_tail` on `query_params` (`plan/build.rs:947`),
  2. `format_extension` on `list_maxima` (`EXTENDED_FORMAT_DIGEST`, `plan/build.rs:953`),
  3. `component_extension` lumping `component_defs`, `component_uses`, `route_params`, `redirects`, `route_guards`, `route_splits`, and `route_windows` under one `self_components` boolean (`COMPONENTS_FORMAT_DIGEST`, `plan/build.rs:915,949`), forcing route-only apps to serialize empty component table counts and vice versa.

Fixed-width row fields (`u8`/`u16`/`u32`/`f64`, `Range = 8 B`, `Code/Bytes = 8 B`) keep `#![no_std]` decoding small and fast, whereas writing `45` unconditional empty counts accounts for `41%` of `apps/hello.plan`.

---

## 2. Seven Audited IR & Lowering Friction Points

### I1. Stack-Only Locals & Jump Diamonds Force Two Web Decompilers (`4,696` LoC) and Complex SSA
Format 6 provides `BindLocal`, `LoadLocal`, `DropLocal`, and `StoreSlot`, with **no `StoreLocal(u16)`** and forward-only raw PC jumps (`Jump`, `JumpIfFalse`, `JumpIfNone`).

- **Two separate Web bytecode decompilers:**
  - `web/src/expr.rs` (`1,442` LoC + `1,042` helpers) reconstructs structured JS control flow by pushing pre-branch `(cond, locals, stack, stmt_pos, base)` snapshots onto `choices` (without recording `JumpIfFalse`'s target PC) and unwinding `joins` on `Jump(end)`. At `expr.rs:898-902`, branch stack deltas other than `0` or `1` return `Err("resource branch stack shape")`. `expr_analysis.rs:73-93` runs a forward `reused()` scan over remaining opcodes on every `BindLocal` to decide inline vs. `var`/`IIFE`.
  - `web/src/lowering.rs` (`696` LoC) implements a second AST-rebuilding decompiler for scalar pages: refuses `StoreSlot` inside any conditional arm (`lowering.rs:640-649`), uses **`Rc::ptr_eq(test, no)` at `lowering.rs:224-231`** to reverse-engineer `&&`/`||` back out of `BindLocal; LoadLocal; JumpIfFalse; DropLocal; ...; LoadLocal; DropLocal`, and peephole-matches `List(1); Call(Length)` (`lowering.rs:547-552`).
- **Live CFG invariant bug exposed by audit:** `contract/lower/src/match_view.rs:138-158` (`MatchPattern::StrLits` with `>= 2` string literals) emits `N` `JumpIfFalse(matched)` instructions paired with only **one** `Jump(done)`, violating `expr.rs`'s 1-to-1 `JumpIfFalse`/`Jump` LIFO invariant (stranding `N - 1` frames on `choices`) and failing `lowering.rs:686`.
- **Cost imposed on Slate sequential turns (`LLP 1226.001`):** Keeping `+0` Format-6 opcodes forced `1226.001` into reverse-LIFO multi-value stack joins across every `Branch`/`Match`/early `Return`, extending `web/src/expr.rs:898` to arbitrary `Some(n)` stack joins, complex `callback.rs` local-depth balancing, and reverse-LIFO stack-join induction in `LowerSeq.lean`. Adding one `StoreLocal(u16)` opcode in Format 7 collapses branch join stack deltas to `0` everywhere.

### I2. `CollectionPlan` Envelope & Byte-Patching Leaks Across Four Crates
Because Format 6 lacks a `CollectionWrite` opcode and `collections` table:
- `contract/lower/src/origin.rs:401-441, 531-557` emits 2-byte no-op markers (`Unit; Pop`, `None; Pop`, `None; BindLocal`) inside action bytecode, records raw `statement_offset = asm.position()`, stores detached argument `Code` blobs, mints synthetic `#collection-add`/`#collection-set` types and `#collection:{pending|current|failure}:*` global slots, and emits an empty `List(0)` for the repeat region's `subject`.
- `plan/src/collection.rs:471-567, 1221-1231` implements a hand-written Format-6 binary row-width parser (`struct Body`) that overwrites `RegionKind::Each` with `COLLECTION_EACH` inside encoded `Plan` bytes, wraps the mutated bytes in four outer envelope digests, copies and un-patches the buffer at decode time, passes `None` for component links (making collections mutually exclusive with `component_defs`, `entry.rs:212`), and re-disassembles action bytecode to validate marker instruction boundaries (`collection.rs:854-868`).
- `engine/core-eval/src/lib.rs:452-553` triplicates the VM loop (`evaluate`, `run_with_locals`, `run_marked`) and executes `markers.binary_search(&(step.pc as u32))` on every VM step while inspecting raw bytecode `code.get(step.pc + 1) == Some(BindLocal)`.
- `web/` refuses collections altogether (`web/src/census_tests.rs:35-50`).

### I3. Global-ID Bytecode vs. Def-Local Position-Independent `ComponentDef`s
In Format 6 (and the initial `LLP 1227.003` D1/D5 draft), every `ComponentDef`'s bytecode embeds global table indices (`SlotsId`, `DerivesId`, `ActionsId`, `ResourcesId`, `MutationsId`, `TimersId`, `StringsId`):
- Editing one slot or string inside `Component A` shifts global IDs in `Components B..Z`, forcing a custom `ComponentFragment` bytecode relocation table and linker pass (`1227.003` D5) to patch bytecode on every incremental build.
- At runtime, `FrameArena` must allocate and index a global `RowOwner` indirection table (`global_id -> (def_id, local_idx)`) on every slot/derive/resource access.
- Cross-component isolation (`owner_def in {None, Some(d)}`) must be checked by range lookup in both `plan/src/lib.rs` and `#![no_std]` `exact-plan-verify`.
- Untouched components churn their exact-body digests for OTA and Fast Reload whenever an unrelated component changes.

By contrast, **0-based def-local indexing** (where `LoadSlot(i)` always addresses `active_frame.slots[i]`, identical for `Root` = frame 0 and any `ComponentFrame`, plus a per-def `const_pool`/`string_refs` slice mapping local constant indices to the global interned pool) makes component bytecode **100% position-independent (PIC)**, removes runtime `RowOwner` indirection, makes cross-component isolation structural (`i < def.slots_len`), and eliminates bytecode relocation patching.

### I4. Upward-Only View Links Force Reconstruction, `53` Walks, and `6` In-Place `Plan` Mutations
`NodesRow` and `RegionsRow` encode only upward `(parent: opt:nodes, arm: opt:arms, order: u32)`:
- `plan/src/lib.rs:842-890` (`validate_site_depth`) and `lib.rs:818-837` (`validate_components`) chase upward pointers to prove acyclicity and depth bounds.
- `web/src/plan.rs:457-489` reconstructs `ChildrenIndex: BTreeMap<(Option<u32>, Option<u32>), (Vec<usize>, Vec<usize>)>` and `65+` cached `Facts`; **`53` sites across `20+` files** in `web/src/` repeat upward `plan.region(plan.arm(id).region)` walks; `sdui/server/src/contract_screen.rs:58-104` independently rebuilds `child_nodes` sorted by `order`.
- `web/src/idref.rs:372-392` (`component_copies`) re-encodes the entire `Plan` (`&plan.encode()`) and JSON-round-trips `SourceMap` solely to reconstruct erased component boundaries.
- `web/src/lib.rs:526-620` runs **six in-place `Plan` mutations** before JS/HTML emission:
  1. `sources.rs:1010-1051` disassembles `plan.code` and **binary-patches 4-byte LE resource indices into `plan.code.to_mut()[offset..offset+4]`**,
  2. `admission.rs:124-155` overwrites deleted native hatch bindings with duplicate `hatch` rows to preserve `SourceMap` indices,
  3. `grouped.rs:51-75` compacts `plan.bindings` and manually rebases `BindingsRange` across `nodes` and `looks`,
  4. `viewport_pointer.rs:224,335,427` and `app_data.rs:291` mutate `code`/`bindings`/`nodes` in place.

### I5. Legacy Inlining Columns, String-Convention Hacks, and Raw Bytecode Matching
Several Format-6 fields and consumer patterns exist only because of legacy inlining and missing structural metadata:
- **Inlining-only table columns:** `slots.late` (root-hoisted child state, `LLP 1017.000`), `resources.placeholder` / `resources.placeholder_value` (legacy `else empty(...)`), `resources.gate`'s 2-entry mount-predicate hack (`LLP 1191 S4b` Slice 1), `resources.each` (`resource ... for x in list`), and `components.rs:727`'s dummy 2-arm root `When` region synthesized solely to mint an `ArmsId`.
- **String-prefix conventions substituting for schema fields:** `web/src/expr.rs:489-493` matches `derive.name.starts_with("@argument:")` to identify `sharing.rs` thunks; `sdui/server/src/sdk.rs:60-71` strips `format!("{name}::")` from global `derives.name` to recover prop names; `contract_screen.rs:54-101` checks `comp_arms` only on top-level `def.arm` (misclassifying inner conditional arms inside a `ComponentDef` as `UNSUPPORTED_CONDITIONAL_ARM`); `contract_screen.rs:402-425` raw-byte matches `bytes.len() == 6` / `10` for `Str`/`LoadSlot`/`LoadDerive`/`Number` + `Return`.
- **Release name strings:** `slots.name`, `derives.name`, `resources.name`, `mutations.name`, and `actions.name` store author symbol strings in release `Plan`s even where only `persist` keys, `sources`, `routes`, and `exported` SDUI symbols have runtime meaning.

### I6. Throwaway Dual-World Bridge Overhead (`exact migrate` + Format-6 Flattener)
Under the previous two-wave cutover plan (`1225.002`, `1226.000`), supporting both legacy v1/vNext and Slate-on-Format-6 required building and later deleting:
- `exact migrate` (`1,200`-line type-informed CST rewriter coupled to frozen legacy `contract/types`),
- a temporary `1,500`-line Format-6 `MIR -> MIR` component flattener + separate flattener cache,
- a Format-6 `slate-preview` feature-refusal matrix refusing bare `string.length`/`<`/`.slice`, `send refreshes`, `optimistic:`, and row-owned state (forcing `string.length -> utf16Length -> length` double churn),
- dual `LowerCheck` and `sdui/server` operating modes, and
- `+0`-opcode stack-join SSA workarounds (`1226.001`).

With agents rewriting in-tree apps cleanly into Exact 3 Contract Slate rather than maintaining dual exact2/exact3 dialects in the repository, this entire Format-6 Slate bridge becomes optional — Slate can target **Format 7 directly** from Day 1.

### I7. Exact Proof & Consumer Sensitivity Map

| Candidate IR / Lowering Change | `semantics/Contract/` (27.2k LoC) | `semantics/vm-extract/` (2.9k LoC) | `engine/core-eval` + `core-plan` | `web/` (72.8k LoC) | `apps/hello` Size Impact |
|---|---|---|---|---|---|
| **Sparse `table_mask` container + prune legacy columns** | **0 lines** (no `Plan.lean`) | **0 lines** | Small codec gen (`plan/build.rs`) | Small (`web/src/plan.rs`) | **`442 B -> ~260–280 B`** (shrinks!) |
| **Add `StoreLocal(u16)` opcode** | `Vm.lean` + `LowerSeq.lean` (**much simpler!**) | `1` trivial Aeneas leaf | `~5` lines in `core-eval::kernel` | **Deletes** multi-value join decompiler in `expr.rs:898` | **`0 B`** on `hello` (`P9` dead-stripped) |
| **First-class `CollectionWrite(u16)` + `collections` table** | `Vm.lean` effect step | `1` leaf (host call) | **Deletes** `run_marked` + `run_with_locals` + `Body` byte-patcher (`~1,200` LoC!) | Unblocks Web collections cleanly | **`0 B`** on `hello` (`table_mask` bit 0) |
| **Def-local PIC `ComponentDef` bytecode + per-def `string_refs`** | **0 lines** (`CompSem.lean` already frame-scoped; `LowerCheck` updates `PlanInfo`) | **0 lines** (`LoadSlot` unchanged) | **Deletes** `RowOwner` indirection + `ComponentFragment` bytecode relocation | Clean per-def JS factories; **deletes** `idref.rs` `plan.encode()` round-trip | **`0 B`** on `hello` (`RootOnlyHost` ZST) |
| **Downward child ranges / structured view tree** | **0 lines** | **0 lines** | Simpler region/node traversal | **Deletes** `ChildrenIndex` + `~53` upward walks + `sdui` child rebuild | Neutral / slight shrink (`-order: u32`) |
| **Replace stack bytecode with full tree Expr IR** | **Full rewrite** (`Vm.lean`, `Lower*.lean`, `LowerCheck.lean`) | **Full rewrite** (`108` theorems) | **Full rewrite** of `core-eval` + `core-link` | Simplifies `expr.rs`/`lowering.rs` (`~3k` LoC) | **High risk** to `hello` `.so` (`80 B` Android margin) |
| **Drop Format-6 Slate target + `exact migrate` + flattener** | Single `LowerCheck` target (Format 7) | Re-anchor once on Format 7 | No Format-6 `slate-preview` shims | Single Format-7 Web emitter | Eliminates `~3k+` LoC throwaway code |

---

## 3. Open Design Questions for Panel Brainstorming (`Q1`–`Q7`)

1. **Q1 (Direct Format-7 cutover, dropping dual-world migration baggage):** Should Contract Slate target **Format 7 exclusively** — eliminating the throwaway `1,500`-line Format-6 `MIR -> MIR` flattener, `exact migrate`, and the Format-6 `slate-preview` feature-refusal matrix — and instead sequence `LLP 1227.000` (single-engine convergence) → clean Format-7 IR + Slate compiler → agent-rewritten in-tree apps → immediate legacy deletion? What is the safest incremental landing path on `main` so CI and `scripts/gate` stay green throughout without carrying bloated dual dialects?
2. **Q2 (Bytecode ISA: `StoreLocal(u16)` + structured control flow vs. flat jumps vs. tree IR):** In Format 7, is adding **`StoreLocal(u16)`** (plus fixing `match_view.rs`'s `StrLits` CFG bug) the right sweet spot, or should Format 7 also replace raw PC `Jump`/`JumpIfFalse`/`JumpIfNone` with **structured control-flow opcodes** (e.g., `If`/`Else`/`End` or `JumpIfFalse` with explicit balanced block markers) and/or unify `web/src/lowering.rs` + `web/src/expr.rs` into one clean Web emitter? Conversely, is a full tree Expr IR worth its Lean/Aeneas/`core-eval` rewrite cost, or clearly a trap?
3. **Q3 (Def-local PIC `ComponentDef`s & `Root = def 0`):** Should `ComponentDef` bytecode use **0-based def-local indices** (`LoadSlot`/`LoadDerive`/`StoreSlot`/`LoadResource`/`Send`) plus a per-def `const_pool`/`string_refs` table (making component bytecode 100% position-independent and deleting `RowOwner` + bytecode relocation), and should `Root` itself be unified as `ComponentDef(0)` (or keep `Root` flat on base tables for `RootOnlyHost` ZST while defs use the exact same 0-based indexing on `active_frame`)? How should root-only globals (`device`/`url`/global collection status slots) be addressed from inside a def cleanly?
4. **Q4 (First-class `CollectionWrite(u16)` + `collections` table in Format 7):** Should Format 7 absorb `CollectionPlan` directly into sparse `Plan` extension tables plus a first-class `CollectionWrite(u16)` opcode (deleting `plan/src/collection.rs`'s `struct Body` binary patcher, `core-eval::run_marked`/`run_with_locals`, and `origin.rs` 2-byte no-op markers)? Are there any `store/collection` / Apple / Android / `core-link` / `P9` constraints we must guard so `apps/hello` still pays `0 B`?
5. **Q5 (Uniform sparse `table_mask` container & legacy column pruning):** Should Format 7 replace the `45` unconditional base-table count words + `3` stacked extension hacks with **one uniform sparse `table_mask` (`u64` or length-prefixed bitset) and one `FORMAT_DIGEST`**, AND prune legacy inlining/placeholder columns (`slots.late`, `resources.placeholder`/`placeholder_value`, `resources.gate` 2-entry hack, `resources.each`, synthetic dummy `component_defs` arms, non-runtime release symbol names, `"@argument:"`/`"{Comp}::{prop}"` string conventions)? What debug/provenance metadata belongs strictly in dev `.sourcemap` vs. release `Plan`?
6. **Q6 (Downward child ranges / pre-order view tree & ending `web/` in-place `Plan` mutations):** Should Format 7 replace upward-only `(parent, arm, order)` pointers on `nodes`/`regions`/`component_uses` with **canonical downward child ranges** (`children: range:child_refs` or contiguous pre-order spans with explicit `Arm.children`), eliminating `ChildrenIndex`, `53` upward walks in `web/`, `sdui`'s child rebuild, and cycle validation — and should `web/`'s `6` in-place `Plan` mutation passes (especially `sources.rs:1010` bytecode patching and `admission.rs:124` binding overwriting) be replaced by clean read-only lowering / `Plan` metadata?
7. **Q7 (Middle-end `HIR`/`MIR` economy & highest-ROI decomposition):** Without legacy v1/vNext compatibility inside the new compiler, what is the cleanest minimal shape for `CST -> HIR -> MIR -> Plan`? Should `HIR` and `MIR` share one typed `Expr`/`Ty`/`Pat` arena so `MIR` stays `< 2,000` LoC, and are there any other high-leverage IR or lowering simplifications across `plan/`, `contract/lower/`, `web/`, `sdui/server/`, or `engine/core-link/` we haven't spotted yet?
