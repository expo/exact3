# LLP 1225: Contract Slate: empirical benchmark, real-corpus audit, and three-repo cross-stack analysis

**Type:** Research
**Status:** Recorded, 2026-12-07
**Systems:** `contract/`, `plan/`, `semantics/`, `engine/core/`, `web/`, `apple/`, `android/`, `tui/`, `cli/`, `studio/`, `forma/`, `color/`, `sdui/`, `session/verify/`, `store/operation/`, `agent/`, `grants/`, `js/`, `gpu/`
**Related:** LLP 0000, LLP 1088, LLP 1115, LLP 1154, LLP 1156, LLP 1172 (P1, P9, P10, P11, P12, P13, P14, P15, P17, P18, P19), LLP 1172.010, LLP 1172.013, LLP 1172.014, LLP 1172.020, LLP 1172.024, LLP 1172.026, LLP 1177.004, LLP 1177.015, LLP 1185.001, LLP 1185.005, LLP 1191, LLP 1196, LLP 1196.000, LLP 1201, LLP 1203, LLP 1203.002, LLP 1206, LLP 1207, LLP 1208, LLP 1209.000, LLP 1209.004, LLP 1209.005, LLP 1209.006, LLP 1209.007, LLP 1209.008, LLP 1209.009, LLP 1210.000, LLP 1211, LLP 1212, LLP 1213, LLP 1214, LLP 1215, LLP 1216, LLP 1217, LLP 1217.000, LLP 1218, LLP 1218.000, LLP 1219.000, LLP 1220.000, LLP 1221.000; sub-RFC LLP 1225.000; principle LLP 1225.001

## Summary

Before freezing Exact 3's 1.0 UI language surface ([LLP 1209.008](1209.008-stability-contract-upgrades-and-migration.rfc.md)), this research record assembles five independent bodies of empirical and architectural evidence to ground the clean-slate **Contract `Slate` v1** specification ([LLP 1225.000](1225.000-contract-slate-v1-language-design.rfc.md)) and its design principles ([LLP 1225.001](1225.001-the-design-of-contract-slate.principle.md)):

1. **Controlled 352-cell, 5-arm UI language benchmark** across 9 realistic authoring and refactoring tasks and 8 models spanning 5 model families (frontier and fast/small tiers).
2. **Large-scale real-app Contract corpus audit** across **499 `.contract` files (111,366 lines, 7.8 MB)** spanning foldable mobile/desktop apps, a 299-file desktop workspace app, animation and design-mode specimens, templates, benchmarks, and terminal apps — combined with the 234-file core bloat census, 235 authoring diaries, 268 pitfalls entries, and 1,561 historical issues.
3. **Verification-first structural analysis** grounded in Exact 3's verification baseline ([LLP 1196](1196-making-verification-fast-and-automatic.rfc.md), [LLP 1196.000](1196.000-verification-performance-baseline.research.md), [LLP 1201](1201-a-verification-spine.rfc.md)).
4. **Seven cross-system Exact 3 seam audits** covering Forma, synced data, server-driven UI (`X3RS`/`X3WD`), terminal/TUI, fast reload, OTA binary-free rollback, and Exact Studio.
5. **Full three-repo architectural reconciliation** surveying live codebases and design records across **`exact3`** (through [LLP 1221.000](1221.000-unified-graphics-gpu-and-game-architecture.rfc.md)), **`ibex3`** (`crates/*` and its VM/`ibex-ts`/verification/agent contracts), and **`snapback6`** (`crates/*`, `apps/*`, and its 50-app / 148-app empirical sync contracts) under [LLP 1154](1154-repo-decoupling-and-open-contracts.principle.md).

**Central finding:** Designing a UI language in isolation — even with a strong empirical benchmark — misses severe real-world failure modes that only surface when auditing 100K+ lines of production Contract code and cross-checking every value, runtime, and verification boundary across `exact3`, `ibex3`, and `snapback6`. The three-repo audit prevented a `+1.31–1.49 MiB` `P9` regression (from dropping declarative HTTP `source`s), resolved a three-way divergence in string ordering/length and integer division across the stack, caught silent lone-surrogate repair and `-0.0`/`NaN` leaks at the JS seam, preserved shipped closed `operation` / routing / gesture / agent-tool / SDUI-v2 / GPU-HUD / Forma contracts, and unlocked direct reuse of `ibex-ts`'s machine-checked Lean 4 linear/float verifier (`0 sorry`) and freestanding C11/JS pure kernels (`0 B` VM/GC).

---

## 1. Controlled 352-Cell, 5-Arm UI Language Benchmark

Four clean-slate candidate compilers (`Slate`, `Pulse`, `Weft`, `Ply`) plus a current-Contract baseline (`Contract`) were implemented over one shared hostless runtime IR (`trials/lang-rethink/`) and benchmarked across **9 tasks** (6 core authoring/layout/async/CRUD/responsive/composition tasks + 3 stress tasks: Task 07 form-disable vs. `readOnly` invariance, Task 08 reduced-motion animation & interaction states, Task 09 full-dashboard refactor/wrapping) and **8 models** spanning 5 families (`352` total cells: 5 arms × 6 core × 8 models + 4 clean-slate × 3 stress × 8 + 16 Contract stress cells).

| Arm | Paradigm | Ref LOC (9 tasks) | Core Pass@1 | Core Pass@4 | Core Silent Defects | Stress Task 07 (Guards) | Stress Task 08 (Motion) | Stress Task 09 (Refactor) | Task 09 Mean Diff | Fix@1T |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`Slate`** | Sparse 2-space indent, `tag#id(props):` | **473** | **89.6%** | **100.0%** | **0.0%** | 12.5% raw (`50%` strict) | 62.5% (`style:` overload) | **100.0%** | **75.0 L** | 92% |
| **`Pulse`** | Bounded TSX subset over `oxc` | 660 (+40%) | 87.5% | 97.9% | 4.2% (2 JS-coercion bugs) | 50.0% | **100.0%** | **100.0%** | 102.3 L | **100%** |
| **`Weft`** | Braced head-modifier DSL | 648 (+37%) | 85.4% | 97.9% | 2.1% | 25.0% | **100.0%** | **100.0%** | 88.4 L | **100%** |
| **`Ply`** | Guarded explicit-snapshot state machine | 591 (+25%) | 58.3% | 89.6% | **0.0%** | **87.5%** (`7/8`) | 75.0% | 87.5% | 106.6 L | 79% |
| **`Contract`** | Current Exact 3 syntax | 644 (+36%) | 39.6% | 77.1% | 8.3% | 18.8% | 18.8% | — | — | 61% |

**Decisive empirical lessons:**
1. **Sparse parenthesized indentation (`Slate`) dominates at equilibrium:** Smallest reference programs (`473` LOC, `30–40%` shorter than alternatives), highest zero-shot core pass rate (`89.6%`), `100%` core Pass@4 with `0%` silent defects, and smallest refactor diffs (`52.6` vs `77.1` lines on core refactors; `75.0` vs `102.3` on Task 09) with **zero silent reparenting** across all 64 runs.
2. **Simultaneous-snapshot handlers (`Ply`) hit an unfixable small-model working-memory cliff:** `old.`/`next`/Phase-2 `new.` reasoning dropped small models to `22%–44%` Turn-1 compile and inflated refactor diffs to `106.6` lines. Yet `Ply`'s **guard-derived `disabled` and `readOnly`** solved Task 07 automatically (`7/8`, zero silent defects). Compiling **sequential-in-source handlers to acyclic SSA** keeps small-model legibility while preserving atomic commit and linear verification.
3. **Two targeted failure causes in raw `Slate` had clean surgical fixes:** Every Task 08 `Slate` miss traced to overloading `:` inside `style` (`color: red` vs `hover:`), fixed by uniform `prop = value` (`=`); Task 07 misses traced to missing guard-derived `readOnly` (`Ply` transplant) and missing compositor-pure `motion:` (`Weft` transplant, `0/8` reduced-motion errors).
4. **False-friend gravity on bounded general-purpose syntax (`Pulse`):** Both observed `Pulse` silent defects came from JS truthiness/coercion habits bleeding in from unconstrained pretraining distributions, confirming that distinct structural syntax paired with aligned pure expressions minimizes long-term repair tax on cheap/distilled models.

---

## 2. Large-Scale Real-App Corpus, Diary, and Issue Audit

### 2.1 499-File, 111,366-Line (7.8 MB) Production Contract Census

Auditing **499 non-test `.contract` files** (`111,366` lines, `7.8 MB`) across production-scale desktop, mobile foldable, animation, design-mode, e-commerce, chat, feed-benchmark, and terminal apps exposed systemic pain points invisible in small benchmarks:

| Corpus Class | Files | Lines | KB | Comps | `style` Decls | `task` | `after(1,...)` | `for .filter` | `calc`/env `` ` `` | Lines >180 | `x=x` | `-exact-*` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Large desktop workspace app | 299 | 80,286 | 5,696 | 1,389 | 89 | 258 | 162 | 120 | 262 | 6,603 | 6,942 | 80 |
| Animation specimens | 23 | 13,454 | 988 | 209 | 0 | 27 | 0 | 0 | 0 | 976 | 50 | 48 |
| Design-mode specimens | 152 | 8,188 | 522 | 160 | 9 | 16 | 13 | 1 | 12 | 320 | 49 | 282 |
| Vehicle companion app (foldable) | 9 | 3,625 | 216 | 47 | 6 | 13 | 10 | 6 | 14 | 189 | 197 | 257 |
| E-commerce template | 1 | 1,619 | 119 | 11 | 12 | 2 | 1 | 6 | 30 | 94 | 30 | 19 |
| Chat template | 4 | 1,378 | 84 | 7 | 11 | 6 | 3 | 3 | 23 | 57 | 44 | 66 |
| Foldable layout lab | 8 | 1,158 | 81 | 18 | 8 | 0 | 0 | 0 | 34 | 76 | 65 | 123 |
| Landmarks gallery template (foldable) | 1 | 790 | 46 | 14 | 0 | 1 | 1 | 13 | 9 | 18 | 40 | 63 |
| Terminal agent harness | 1 | 563 | 24 | 1 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 |
| Feed benchmark app | 1 | 305 | 25 | 2 | 0 | 0 | 0 | 0 | 5 | 48 | 4 | 0 |
| **TOTAL** | **499** | **111,366** | **7,804** | **1,858** | **135** | **323** | **190** | **149** | **389** | **8,390** | **7,421** | **938** |

**Key structural pathologies quantified across the 7.8 MB corpus (plus 234-file 1.97M-char core census, 235 diaries, 268 pitfalls, 1,561 issues):**

1. **466:1 inline-style explosion (`62,919` inline style props vs. `135` `style` decls; `8,390` lines > 180 chars):** Because legacy `style` could not compose or override conditionally, real apps put up to 21 semantic/event/drag/CSS attributes on one line (and wrapped attributes indented at the exact same column as child elements).
2. **`after(1, ...)` 1 ms timer epidemic (`190 / 323 = 59%` of all `task`s!):** Every `after(1, ...)` workaround fell into five missing capabilities:
   - Host/route lifecycle triggers (`on mount`, `on foreground`, `on background`, `on enter`, `on leave`).
   - Settlement reactions on `load` (`on slot.ok(v)`) and **same-turn atomic `on s.ok(r)`** (in legacy Contract, `pending(m)` dropped to `false` for one frame between settlement and `then`, forcing manual `signRequest` flags and 1-second timers to prevent button flicker).
   - **Post-commit `focus #id`** (~30 focus-on-open `after(1, ...)` tasks in the desktop workspace app alone).
   - **Coalescing `send ... latest`** (1 in-flight + 1 coalesced latest write — replacing 11 boolean/draft flags for serialized slider/climate writes) and **coalesced `clock.every`** (preventing missed-tick bursts on background resume).
3. **Prop-drilling collapse & `members` textual includes (`7,421` `x=x` passthroughs; 64 components ≥ 15 props):** One window component took **326 props (157 action callbacks + 169 data props)** while its root spliced **14 `members` include files** into a single 2,632-line component because legacy Contract lacked `context`/`with`, child-owned state/`load`, and typed command unions.
4. **Missing `if let`, `Set`/`Map`, unary `-`, `match` on strings, and optional `event` props:**
   - `149` `for x in xs.filter(...)` / `.slice(0, 1)` loops existed solely to bind a single found record.
   - The flagship feed benchmark emulated `Set<string>` via **pipe-delimited strings** (`likedSet = "|"`, `.replaceAll(\`|${id}|\`, "|")`).
   - `5,455` string-enum comparisons and a 10-level nested `else: if ...` action pyramid in a live terminal app stemmed from missing `match` on strings and `elif` in handlers; `78` `0 - x` expressions stemmed from missing unary `-`; non-interactive views passed bogus dummy callbacks because `event` props could not be optional.
5. **Global string-ID overlay collisions (`425` `showModal`/`popovertarget`/`commandfor` sites):** Global `#id` forced `-${entry}` suffixes across routes, hoisted `state aimed = ""` + 4-layer `menu` prop drilling for context menus, and hoisting confirmation dialogs out of foldable split columns so folding would not dismiss them.
6. **String-interpolated `calc()`/`env()` (`389` instances), token-name strings, and unparameterized `keyframes` (`2,531`-line single file):** Foldable layouts stitched `calc(max(16px, ...))` across 3–4 template layers; 4 apps passed `.forma` token names as raw strings (`ground="pane.primary"`) or hardcoded light/dark RGB tables for alpha washes; an animation specimen duplicated ~150 `keyframes` differing only by stagger delay.
7. **22% character-bloat baseline (`1.97M`-char core census):** Inline quoted CSS (`10.3%`), `testId="..."` (`4.53%`), `"-exact-*"` (`2.31%`), `border-box` (`2,157×`), `min-*: 0` (`1,789×`), `use` single-line spam (`2,716×`, up to 42 lines from one file), and `option<T>`/`as shape` boilerplate (`3.3%`).

---

## 3. Seven Exact 3 Cross-System Seam Audits

Testing the clean-slate language against Exact 3's seven cross-cutting subsystems established mandatory v1 structural locks:

1. **Forma ([LLP 1172.020](1172.020-exact-studio-and-design-mode.rfc.md)):** `.forma` parses through Slate's single lossless CST with a transitive post-parse design-only profile check (`axes:`, `dials:` with whole-RHS-only `inherit` and `forma.inherit-computed`, `theme:`/`tokens:`, `icons:`, `exports:`, `params:`, `style`). **Design tokens and opaque `Color`/`Style` values remain statically unreadable from Behavioral IR**, guaranteeing Exact Studio's ≤ 33 ms paint-only hot-swap.
2. **Synced data & `LLP 1154` decoupling:** Zero repository pin between UI language and sync backends; communication stays strictly over open value/operation/collection-port contracts.
3. **SDUI (`X3RS`) & streamed widgets (`X3WD`, [LLP 1210.000](1210.000-reactive-documents-and-streamed-widgets.rfc.md), [LLP 1219.000](1219.000-declarative-sdui-templates-style-presets-and-agent-repair.rfc.md), [LLP 1220.000](1220.000-sdui-binary-projection-push-streaming-and-contract-lowering.rfc.md)):** Every `export component` carries a stable logical ID (exported name, never file path) and a separate contract fingerprint counted as a reachable root by `0 B` erasure, populating `EnvelopeManifest::from_plan` and lowering cleanly into `compile_plan_to_screen` (`PRJ1`) while `X3WD` stays restricted to `SPT1` presets and `safe.*` tokens.
4. **Terminal & TUI ([LLP 1211](1211-terminal-host-and-tui-apps.rfc.md)):** `ch` (`8px`), `lh` (`16px`), and `fr` in the unit set (per-entry legality refusing `px`/`rem`/`vh`/`cqh`/`cqw` on `surface = terminal` with full reach blame), built-in closed `surface` axis, static `on key(...)` chords, dead erasure of `hover:`/`pressed:`, permanent reduced motion on `motion:`, and `border-box`/flex mins before cell quantization.
5. **Fast Reload ([LLP 1172.010](1172.010-fast-reload-for-exact3.rfc.md)):** Non-positional identity everywhere — cells `(component, declared_name)`, instances `(parent, call_site_anchor, key)`, `load` `(call_site_anchor, args_digest)`, op IDs `(def, send_slot)`. Compatible `(name, type_digest)` preserves live state at turn boundaries (restoring prior Plan on first-turn fault); **`device` cells never silently reset** (`refused(device-migration)`).
6. **OTA Binary-Free Rollback ([LLP 1172.014](1172.014-ota-updates-and-binary-free-rollback.rfc.md)):** `device` records use the numbered unknown-field-preserving codec from v1.0 so rollback-then-rewrite never strips newer fields; signed Plan receipts emit full static reach plus separate read/write durable footprints (and native `ibex3` compatibility digests) gating directional fallback checks across last-good and entry-zero.
7. **Exact Studio ([LLP 1172.020](1172.020-exact-studio-and-design-mode.rfc.md)):** Static-shape `style=[...]` arms (named style, inline literal, or `guard ? style : null`; view-local `let` ≤ 1 hop) guarantee every winning property maps to a concrete CST node; dev-only provenance (`0 B` in release) records winning arm, guard, pseudo-state, `with` axis, token chain, and omitted `inherit` hops; selection identity = `(cst_node, component_instance, loop_key_path)`.

---

## 4. Three-Repo Cross-Architecture Audit (`exact3` × `ibex3` × `snapback6`)

Surveying the live Rust/TS implementations and full LLP records across **`exact3`** (`origin/main` through `LLP 1221.000` + local `contract/`/`plan/`/`engine/`/`session/verify/`/`store/operation/`/`forma/`/`sdui/`/`grants/`), **`ibex3`** (`crates/{ibex-value,ibex-vm,ibex-seam,ibex-ts,ibex-compile,ibex-native-abi,ibex-agent,ibex-verify,ibex-web-core}` and LLPs `0000`–`0022`), and **`snapback6`** (`crates/{wire,schema,core,exact,exact-live,server,cli}`, `packages/snapback6`, `apps/*`, and LLPs `5000`–`5000.016`) uncovered **ten hard conflicts** and **six major synergies**.

### 4.1 Ten Hard Conflicts & Mismatches Found Across the Three Repos

1. **LLP number allocation (`1225`):** `origin/main` already landed `1219.000`–`1219.002` + `1220.000` + `1222.*` (SDUI), `1221.000` (GPU/game architecture), `1223.*` (Contract vNext), and `1224.*` (`cfg` matrix hardening). Contract Slate claims the free **`LLP 1225` / `1225.000` / `1225.001`** family.
2. **Schema authority inversion & `+1.49 MiB` `P9` regression (`exact3` `LLP 1201`/`1208` + `snapback6` `5000.002`/`5000.011`):**
   - Dropping declarative HTTP `source` (`plan.fetches`) forces `apps/notes` and `apps/shop` (which currently ship **`0 B` `ibex3`**) onto `.ts` modules, pulling in `exact-js-ibex` at **`+1.31 MiB` Android / `+1.49 MiB` iOS + 3–7 MiB RSS** (`LLP 1208`), inverting Contract-as-schema-authority (generating `.d.ts`, Rust traits, and `IBSL` `TypedSlab`), and leaving Rust data modules (`LLP 1172.026`) and Snapback 6's no-second-DB Rust collection plugin (`dispatch_wire`) without a seam.
3. **Synchronous `use pure f from "./mod.ts"` violates `LLP 1208` D1 (`E8`):**
   - `LLP 1208` D1 forbids running `ibex3`'s stop-the-world GC on the UI or engine thread, and `ibex-compile`'s `AdmitPolicy` (`crates/ibex-compile/src/admit.rs`) misses `new Date()`, `performance.now()`, `crypto`, `Intl`, and module-level mutable state.
   - Conversely, `ibex3`'s **`ibex-ts` v0.10.1** (`crates/ibex-ts/`, already integrated with `exact3` via `apps/shop` `search_rank.ibx.ts`) compiles `.ibx.ts` to **`3–6 KiB` freestanding C11 / `0.4–1.2 KiB` zero-Wasm JS** with `0 B` VM/GC and exports machine-checked `FnSummary` contracts!
4. **Three-way string ordering & length divergence + silent lone-surrogate repair:**
   - `exact-stdlib` and `IBSL` `TypedSlab` used UTF-16 code units (`U+10000 < U+E000`).
   - `snapback6` explicitly mandates **UTF-8 / Unicode scalar order** (`U+E000 < U+10000`, `crates/wire/src/tier3_wire.rs:126`, SQLite `ORDER BY BINARY`, `GET /fn`), forbids `<` on `Text` in `ClosedFormOp`, and enforces bounds in **Unicode scalars (`char_len`) or UTF-8 bytes (`byte_len`) — never UTF-16**.
   - `ibex-ts` (`emit_c_rt.rs:439, 691-721`) compares strings via raw UTF-8 `memcmp` (scalar order) and traps on `SLAB_FLAG_STRING_OFFSETS_UTF16_CU`.
   - `ibex-seam` calls `String::from_utf16_lossy` across every JS→Rust seam, silently rewriting lone surrogates to `U+FFFD` even though `ibex-vm` already implements `decode_utf16_strict`.
5. **Three-way numeric & integer-division divergence (`div`, `i53`/`i64`, `-0.0`/`NaN`):**
   - **Integer division:** Both `ibex-ts` (`idiv53`/`imod53`) and `snapback6` (`OpInstr::CheckedDiv`) use **truncating-toward-zero division** (`-7 / 2 == -3`), directly conflicting with floor `div` (`-4`) in shared client/server rules.
   - **Integer width:** `exact_plan::Value` is 16-byte locked (`Number(f64)`, 7 `TypeKind`s); `ibex-seam` `ContractShape` has only `Number(f64)`; `snapback6` wire is `i64` and Exact 3's device half stores provisional order sentinels `(i64::MAX - pending_budget + local_slot)` (> `i53`) in `Int` columns.
   - **Float canonicalization:** `snapback6` `CanonicalF64` matches `-0.0 → +0.0` + finite-only, whereas `exact3` `core-eval` (`LLP 1196`/`1201`) and `ibex-seam` / `SlabPublishCache` / `ibex-ts` currently preserve `-0.0` (with `SlabPublishCache` hashing `-0.0` != `+0.0`) and leak `NaN`/`±Inf`.
6. **Prematurely retiring `operation` collides with shipped `store/operation`, `agent/mcp`, and `snapback6` offline semantics:**
   - `exact3` ships `#![no_std]` `store/operation` (`3,616 B`) powering `CommitReceipt`, `ApprovalRequest`, `SessionBudget`, and `McpSession` ([LLP 1213.000](1213.000-operation-dry-run-receipts-and-affordances.rfc.md), [LLP 1216.000](1216.000-nonce-receipts-verified-approvals-and-session-budgets.rfc.md)).
   - `snapback6` requires component-independent `DeclarativeOp` → `ClosedFormOp`, **dependent sequential optimistic folds** (64–512 chained offline ops reading prior pending writes), **durable `KeptRefusal`/`ChangedVerdict`** surviving crashes, and **enqueue-even-if-locally-refused** offline posture.
7. **Value, seam, & zero-copy mismatches (`TypedSlab`, `Disclosed<T>`, `Map`/`Set`, `open` enums, `UserAsset`/`AssetRef`, composite `Key<A, B>`, reserved field numbers, dual digests):**
   - Wording `D6` as mandatory copy would forfeit `ibex-seam`'s immutable zero-copy `TypedSlab`/`SharedBytes` fast path (`0.049 ms` vs `15 ms` on 300-row mobile updates).
   - `ibex-seam` collapses `null`/`undefined` (breaking `Disclosed<T?>` `known(null)` vs `withheld` unless explicitly tagged) and currently lacks `Map`/`Set`/tagged unions.
   - `snapback6` ships distinct `UserAsset` (commit-intent upload) vs `AssetRef` (public CDN) vs `Bytes` + `TextList` + **`open` enums** (requiring verbatim unknown `(tag, payload)` round-trip preservation) + **composite keys `e.key(actor, postId)`** (27/50 apps — blocked if nominal `id`s lack a symmetry-preserving tuple key!) + system-reserved field numbers `10_001..=10_004` + dual schema digests (`logical_digest` vs `storage_layout_digest`).
8. **Engine, lowering, & `.forma` implementation mismatches:**
   - `plan.looks` currently admits static literals only (conditional `hover:` override requires a `plan.looks` extension); `pressed:` currently admits 4 paint props (`background-color`, `color`, `opacity`, `scale`); `focus:` must map strictly to `:focus-visible`.
   - `engine/core-data` runs `mutations.then` in a separate `Due::Then` turn, lacks `latest`/keyed `queue(N)`/dynamic `clock.after(expr)`/optimistic layer stack, and `LoadDerive` reads committed state (requiring SSA inlining of post-write `derive` reads).
   - Shipped `forma/` uses `theme:`, `exports`, `params`, `under scheme=dark`, `step=`/`label=`, `scheme=fixed`, `light-dark(...)`, and `color/` HDR CSS Color 4 (`oklch`, `display-p3`, `color-mix`).
   - `session/verify` still walks `engine/interim` (`CoreEngine::canonical()` is an RC1 verification prerequisite).
9. **Release fault spans & `ibex3` containment faults:**
   - Shipping `cst_span` in release binaries violates [LLP 1209.004](1209.004-fault-capture-symbolication-and-telemetry.rfc.md) D1 (`P9`): release binaries must emit compact opaque `(instance_id, handler_id, site_id, kind, bundle_digest)` symbolicated via `exact symbolicate`.
   - `ibex3` separates uncatchable non-semantic `ContainmentFault` (`TurnTimeout`, `MemoryLimitExceeded`, VM retired) and `CAP_DENIED` from ordinary `SemanticFault`.
10. **Shipped Exact 3 subsystems missing explicit Slate v1 surfaces/hooks:**
    - Full [LLP 1212](1212-declarative-typed-routing.rfc.md) routing (multi-tab, `redirect`, 2-/3-pane `split`/foldables, settled route guards + `auth-fence`, presentations, multi-window, `identity` params, Web SSR `render=`/`activate=`/`paint=`).
    - Shipped [LLP 1215](1215-composable-gestures-arbitration-and-motion-programs.research.md) composable gestures, two-way spring sync, and `reorderdrop` drag-to-reorder.
    - Shipped [LLP 1213](1213-agent-native-apps-and-tool-projections.research.md) / [LLP 1216](1216-agent-runtime-reads-hardening-and-pay-for-use.research.md) `plan.tools`, `query`, and `McpSession::redact_field`.
    - Landed SDUI v2 (`SPT1`, `PRJ1`, `compile_plan_to_screen`), embedded GPU/Game HUD ([LLP 1221.000](1221.000-unified-graphics-gpu-and-game-architecture.rfc.md): container `canvas(surface=world()): <HUD>` + `symbol:` URIs), `grants/` / `CapManifest` / `partition account keep-sealed` / OS Keychain `secret.keep` / `.ts` `redact` taint / 4 `ibex3` OTA native-binary digests, `load ... stream` push-sink + `exact-tui-stub` pull-invalidation, canonical event names (`press=`/`reachend=`/`close=`), and WHATWG C0/tab/newline stripping on `Url`.

### 4.2 Six High-Leverage Cross-Repo Synergies

1. **Direct reuse of `ibex-ts`'s machine-checked Lean 4 verifier (`0 sorry`):** `ibex3/crates/ibex-ts/` already ships `FarkasChecker.lean` (298 LOC, `0 sorry`), `verify_dbm.rs` (`i128` DBM covering `i53`), `FloatInterval` (outward-rounded IEEE-754 finiteness), `repair_packet.rs` (concrete CTI falsifier), and `spec_guard.rs` (`--spec-lock`) — pairing directly with `exact3`'s `contract/certify/` and interval/`SeqFact` refinements to discharge Slate's `i53`, `int[a..b]`, `float`, `when`, and `invariant` checks with zero external SMT (`P18`).
2. **Verified `.ibx.ts` freestanding kernel tier (`use pure`):** Compiles to `3–6 KiB` C11 / `0.4–1.2 KiB` zero-Wasm JS (`0 B` `ibex3` VM/GC, zero `E8` conflict) and imports machine-checked `FnSummary` contracts directly into Slate's verifier instead of opaque uninterpreted barriers.
3. **Full-stack L2 certifying `wp` across Slate × `snapback6`:** Lowering Slate's infix expressions to neutral `DeclarativeOp` / `ClosedFormOp` eliminates verbose fluent-builder syntax in synced mutations AND lets Exact's verifier prove UI `when` guards match server mutation rules, auto-derive `disabled` + refusal tooltips from `predictOp`, verify end-to-end non-disclosure across `visibleToActorFields`/`hiddenWhen`/`redact`, and upgrade `assumes: single-writer` to multi-writer offline-first symmetry receipts.
4. **Unified `.turns` ↔ `ibex-agent` `ReplayBundle` v2 + `ibex-verify` companion:** Reuses `HostScheduleExplorer` + `ddmin`, `check_pure_honesty`, `v1.ibc -> v2.ibc` OTA crash-restart rehearsal, and 7-encoding `CanaryTaintChecker`.
5. **Shipped `exact-plan::i18n`, `symmetry.rs`, & `Option<CstSink>`:** Zero-JS MF2 CLDR plural compilation (`plan/src/i18n.rs`) is already built; Slate's structural `#row` + typed `link` clears `symmetry.rs` Guards (i)–(ii) on `apps/notes` immediately; `Option<CstSink>` delivers zero-alloc compiles with lossless CST on demand.
6. **Route-scoped lazy partition attachment & declarative `UserAsset`:** Scoping partition attachment to Slate route lifetimes yields a `46×` memory reduction (`0.92 ms` / `9.6 KB` vs `837 ms` / `8.75 MB` in multi-room benchmarks) and collapses ~100 LOC of fragile media preview/retry code into a 5-line `load` match.

---

## 5. Cross-Stack Resolution Decisions Feeding `LLP 1225.000`

1. **Canonical `string` order & length (UTF-8 / Unicode scalar truth):** `<`/`<=`/`>`/`>=` compare in **UTF-8 / Unicode scalar code-point order** (`U+E000 < U+10000`, aligning Slate, Rust `str::cmp`, `ibex-ts`, and `snapback6` server/SQLite cursors). `.length` and `text(max)` count **Unicode scalar values** (matching `snapback6` `char_len` / `min_chars` / `max_chars`), with explicit `.utf8Bytes` and `.utf16Length` properties (and grapheme helpers in `P15`). Lone surrogates **always fail ingress validation** (`ibex-seam` switches to `decode_utf16_strict`), and over-max faults without truncating.
2. **Truncating integer `div`/`rem`:** `div` and `rem` truncate toward zero (`-7 div 2 == -3`, `-7 rem 2 == -1`), aligning Slate, Rust, `ibex-ts` `idiv53`/`imod53`, and `snapback6` `CheckedDiv` with zero silent divergence on negative operands; `floorDiv` and `floorMod` live in `P15` math.
3. **Contract-as-schema-authority + declarative HTTP `source` + closed `operation` + `.ibx.ts` pure tier:** Preserves `0 B` `ibex3` on `apps/notes` and `apps/shop`, keeps `store/operation`/`agent/mcp`/`snapback6` closed operations unified onto Slate's infix expressions, restricts synchronous `use pure` to `Plan`-lowered helpers and `.ibx.ts` freestanding kernels, and keeps regular `.ts` async behind `load`/`send` with immutable zero-copy `TypedSlab`/`SharedBytes`.
4. **Reconciled v1 surface & explicit `Plan` v7 / `CoreEngine` budget:** [LLP 1225.000](1225.000-contract-slate-v1-language-design.rfc.md) specifies the complete reconciled language (`D1`–`D10`), including symmetry-preserving composite `Key<A, B>`, `open` enums, `UserAsset`/`AssetRef`, full `LLP 1212.*` routing, `LLP 1215.*` gestures/reorder, `LLP 1213.*`/`1216.*` tools/queries/redaction, `LLP 1219.*`/`1220.000` SDUI v2, `LLP 1221.000` GPU HUD, real `.forma` syntax, opaque release fault `site_id`, and `CoreEngine::canonical()` + `Plan` v7 prerequisites.
