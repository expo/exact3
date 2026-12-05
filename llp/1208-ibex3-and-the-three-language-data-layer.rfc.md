# LLP 1208: ibex3, the three-language data layer, and direct native carrier adoption

**Type:** RFC
**Status:** Accepted in direction, 2026-12-04 (amended from Draft: moving straight to `ibex3` as Exact 3's native JS/TS carrier and retiring Thin Hermes; implementer: `ibex3` and `js/` maintainers; shipping app consumer: offline Notes and feed apps, `LLP 1207` D1, D3, `LLP 1198.001` D5).
**Systems:** `js/api/`, `js/value/`, `js/ibex/`, `js/ibex-compile/`, `vendor/ibex3/`, `store/collection-api/`, `store/collection-host/`, `data/actor-api/`, `host/web-js/`, `web/`
**Governs:** `js/ibex/`, `js/ibex-compile/`, `vendor/ibex3/`
**Related:** LLP 1172 (P1, P3, P9, P11, P12, P14, P15, P16), LLP 1172.005 (E8, E14, E17, E19, E20), LLP 1172.017, LLP 1172.026, LLP 1177.010, LLP 1177.023, LLP 1189, LLP 1189.000, LLP 1189.002, LLP 1189.004, LLP 1192, LLP 1196, LLP 1198, LLP 1198.000, LLP 1198.001, LLP 1203, LLP 1203.002, LLP 1206, LLP 1207

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1208/web-first-app-contract` | App-visible TypeScript collection, store, and mixed Rust+TypeScript APIs stay coarse, door-checked, and asynchronous on both native and web, with zero synchronous user-authored cross-language shared memory (D1). | — | unmeasured |
| `1208/canonical-byte-frame-seam` | Native JavaScript carriers exchange canonical shape-keyed byte/slab frames without per-field cross-engine traits, and any engine-private slot fast path matches `LLP 1198.001` D2 ordinary `[[Get]]` semantics on getters, proxies, mutated shapes, and exact integer bounds (D2). | `cargo test -p exact-js-ibex --no-fail-fast` | holds |
| `1208/web-typed-slab` | On the web, flat Contract-shaped record batches cross Rust WebAssembly ↔ TypeScript via one deterministic 8-byte-aligned packed binary slab (`TypedSlab`: `wasmMemory.buffer` within a worker, Transferable `ArrayBuffer` across workers with direct viewport reads to the collection worker, zero `COOP`/`COEP` required), unified across native and web and refusing malformed headers, mismatched schema hashes, non-finite numbers, and out-of-bounds slices (D6). | `cargo test -p exact-js-value --no-fail-fast && bun test ./host/web-js/typed-slab.test.mjs --timeout 15000` | holds |
| `1208/template-stateless-burst` | Stateless calls reset from an in-memory snapshot template (including external `ArrayBuffer` resets and `BoundCallback` preservation) match fresh `.ibc` evaluation on values, exceptions, and host effects across all three pinned SDK bundles without cross-call leakage (D3). | `cargo test -p exact-js-ibex --no-fail-fast` | holds |
| `1208/ibex3-production-readiness` | `ibex3` behind `js/api` clears all eight production readiness bars before public beta (settled ES2024 Test262 ledger, 15-fixture real-SDK matrix, prelude/`Intl`/Darwin `MADV_FREE_REUSABLE` reclamation, physical-phone Pairs A–C, burst/containment/stateful retention, OTA `.ibc` fuzzing/versioning/source-mapped debugging, P9 zero-cost unused linking, and seam semantic parity) (D4, D5). | `cargo test -p exact-js-ibex --no-fail-fast` | unmeasured |
| `1208/pay-for-use` | Apps declaring no TypeScript data module link zero optional JS carrier code and incur zero incremental binary size or startup work over baseline `hello` and declared-source builds (P9, D5). | `cargo test -p exact-js-ibex --no-fail-fast` | holds |

## Summary

Exact 3's data layer separates responsibilities across three languages (`LLP 1172.026`, `LLP 1192`, `LLP 1198.001`, `LLP 1203`, `LLP 1207`): Contract declares schemas, sources, collections, and closed write rules; Rust owns the store, collection engine, sync client, and host capabilities; and TypeScript provides app logic and npm SDK integration.

On 2026-12-04, Exact 3 decided to **move straight to `ibex3` as its native JavaScript/TypeScript carrier** rather than finishing M2 on Thin Hermes and maintaining two native JS carriers (`LLP 1207` D3). `ibex3` (developed in its sibling repository, completely distinct from the stopped safe-Rust `js/vm` prototype of `LLP 1189`) already delivers ~1.37 MiB stripped runtime size, 3.0–3.6 MiB RSS, ~2× faster geomean than Hermes on Linux x86-64 and 2.15× faster on Pixel 5, ~33 µs pooled `RealmTemplate` resets, and 0.049 ms single-row updates on Pixel 5 over `TypedSlab` — removing the C++/CMake Hermes patch stack while keeping binary size, RSS, and Pair B/C latency aligned with `LLP 1206`.

Because official ES2024 Test262 and unmodified real npm SDK bundles (`zod@4.6.7`, `effect@4.0.5`, `convex@1.49.0`, and `js/conformance/matrix.toml`) have not yet been run end-to-end on `ibex3`, moving directly to `ibex3` makes **closing compliance, soundness, and mobile-readiness bars immediately** the top priority on the JS track — while preserving Exact 3's architectural invariants and Web parity:

- **D1. Keep the three-language division and Web-first app contract unchanged.** App-visible collection and store APIs stay coarse, asynchronous, and door-checked across both Web (Worker 1 ↔ Worker 2) and Native (module thread ↔ store thread). `ibex-seam` is an **engine-private optimization**, never a synchronous app-facing store API or a user-authored cross-language memory seam.
- **D2. Keep `js/api` narrow over canonical shape-keyed byte/slab frames; keep Rust value models distinct.** Do not introduce per-field `RowSink`/`RowReadView` traits into `js/api`. Eliminate `StatelessDispatcher::answer`'s redundant `bytes → exact_plan::Value → wire bytes` round-trip directly on the shipping path. Keep `exact_plan::Value` and `exact_collection_api::Value` separate. Inside `ibex3`, finish real ordinary `[[Get]]`/`[[Set]]` accessor invocation shared by bytecode and `ibex-seam` before relying on `&'a Vm` slot fast paths on proven plain data-property shapes.
- **D3. Sound in-memory snapshot templates for Pair C bursts; stateful `explore/` deferred.** `VmSnapshotTemplate` / `RealmTemplate` must reset a pre-mapped reusable cage, allow fixed static realm-prelude host-binding slots rebound on reset (while forbidding *invoking* host capabilities during init), reset/copy any reachable mutable external `ArrayBuffer` backing stores, preserve or reject `BoundCallback` tables soundly, and support multi-module loading (or native Rust `js/prelude`). Stateful `explore/` VM checkpointing stays deferred outside this RFC.
- **D4. Direct `ibex3` bring-up; stop Thin Hermes work and clean up `js/ibex`.** Stop investing in Thin Hermes (`js/hermes`, `js/hermes-sys`, `tools/hermes-thin`) and retire it once `ibex3` takes over behind `js/api`. Immediately remove the accidental `js/ibex` crate (`315a0e4860`) and `loop/tables/units/js-ibex.toml` — which wrapped the **stopped** `js/vm` (`LLP 1189`) under the `ibex3` name — and replace it with the real `ibex3` carrier. Run the Gate 0 compliance baseline (ES2024 Test262 + unmodified `zod`/`effect`/`convex`) first so every language/runtime gap is mapped before broad app wiring.
- **D5. Eight-point production readiness bar for `ibex3`.** Moving straight to `ibex3` removes the "keep Thin Hermes as fallback" delay, not the quality bar: before public beta, `ibex3` must clear all eight bars (real 15-fixture SDK matrix, settled ES2024 Test262 ledger, prelude/`Intl`/Darwin `MADV_FREE_REUSABLE`, physical-phone Pairs A–C, burst/containment/stateful retention, OTA `.ibc` fuzzing/versioning/source-mapped debugging, P9 zero-cost unused linking, and seam semantic parity).
- **D6. Web parallel to `ibex-seam` + one canonical `TypedSlab` wire format (zero `COOP`/`COEP`).** Keep 2-Worker Transferable `ArrayBuffer` with direct viewport reads to Worker 2 (`store/collection-host/collection-worker.mjs` + `view-frame.mjs`, `0.115 ms` burst scroll p99, `crossOriginIsolated = false`). **Use IBSL v1 as the canonical `TypedSlab` wire format** shared by `ibex-seam`, `js/value`, and `host/web-js/typed-slab.js`. Flat collection view projections use this format on the direct view port.

---

## 1. Decisions (D1–D6)

### D1. Three-language responsibilities and the Web-first app contract

Owning a Rust JS/TS VM changes how fast the *native engine boundary* can decode and encode values, not the programming model an app sees across platforms:

| Language | Owns in the data layer | Standing under `ibex3` |
|---|---|---|
| **Contract** | Single schema authority (`Plan::types` → Rust types, TS `.d.ts`, and engine-internal shapes), declared HTTP/collection sources (`LLP 1198.001` D1), collection/window declarations, UI bindings, and closed synced write rules (`LLP 1203.002`). | **Unchanged.** `ibex-seam` relies on static Contract shapes to pre-build `ShapeId`s once per realm. Unread bulk feeds still stay out of every JS heap (`0 ms` via declared sources). Synced write rules stay closed Contract `operation`s for build-time static read/write/step bounds. |
| **Rust** | `store/`, `store/collection/`, `sync/`, `loader/`, decoders, host capabilities (`fs/`, `secrets/`, `js/intl/`), games (`game/`), and heavy/shared user compute crates. | **Unchanged.** Exact owns durable storage, crash-cut atomicity, windows, and account-partition fencing once (P11). |
| **TypeScript** | Default app data logic, orchestration, custom sync/fetch adapters, transforms over bounded windows, and npm SDKs. | **Unchanged in surface; powered natively by `ibex3`.** Targets Pair B (loop throughput/RSS), Pair C (burst isolation), and eliminating the C++ Hermes patch stack without inventing a native-only dialect. |

**Web-first boundary invariants:**
1. **Asynchronous, batch-oriented store access on every host:** On Native, `store/collection` runs on its own partition store thread while TypeScript runs on the module thread (`LLP 1172.026` §2.2, `LLP 1198` D3). On Web, `store/collection` runs in Worker 2 while TypeScript runs in Worker 1 behind `MessageChannel` (`LLP 1192` D1). Therefore, app-visible TypeScript APIs for collection windows, queries, and transactions are **coarse, asynchronous, and door-checked** on every platform—matching `LLP 1198.001` D3 (opaque handles, projections, bounded window copies) and `LLP 1192` D1 (turn-boundary batches verified against `(correlation, grant_id, account_partition_epoch)`). Native never exposes a synchronous in-heap `RowCursor` or live `&Vm` store transaction that Web cannot match without `SharedArrayBuffer` / cross-origin isolation.
2. **Coarse mixed Rust + TypeScript composition:** App-authored mixed Rust and TypeScript code continues to meet through declared sources, collections, and follower cursors (`LLP 1172.026` §3.2, `data/src/mixed.rs`). Exact does not expose synchronous user-authored Rust ↔ TypeScript shared memory, avoiding re-entrancy, GC-safepoint coupling, and native-vs-Web cliffs.
3. **Off-UI, off-engine thread (`LLP 1172.005` E8):** `ibex3`'s stop-the-world generational GC runs strictly on the session's module/actor thread, never on the UI thread or engine owner thread.

### D2. Canonical shape-keyed byte/slab frames; distinct Rust value models; real `[[Get]]` in `ibex3`

1. **Keep `js/api` narrow — canonical shape-keyed byte/slab frames in and out:**
   - Remove `StatelessDispatcher::answer`'s redundant `bytes → exact_plan::Value → wire bytes` round-trip (`js/api/src/lib.rs:274`) directly rather than introducing per-field `RowSink` / `RowReadView<'a>` traits on `js/api` (which would leak VM borrow lifetimes across `js/api`).
   - Inside `ibex3`, `ibex-seam` translates directly between canonical byte/slab frames (`SharedBytes`, `TypedSlab`, `FrameBuffer`, `OpaqueHandle`) and the VM heap without building intermediate `exact_plan::Value` trees; on Web, Worker 1 and Worker 2 exchange the same `TypedSlab` / `ArrayBuffer` frames.
2. **Keep `exact_plan::Value` and `exact_collection_api::Value` distinct:**
   - `exact_plan::Value` (`Number | Bool | String | Unit | Option | List | Record`, size-locked at 16 bytes) and `exact_collection_api::Value` (`Null | Unsigned(u64) | Signed(i64) | Number(f64) | Boolean(bool) | Text(String) | Bytes(Vec<u8>)`) serve different layers and stay separate.
   - `ibex-seam` does **not** invent `BigInt` fields or a new `Enum` value variant ahead of Contract/`exact_plan` (`BigInt` throws under `JSON.stringify` and lacks a Contract/Web round-trip rule).
   - Collection rows project to Contract-declared shapes at the door (`plan/src/collection.rs`); payload-bearing enums cross as `LLP 1196`'s tagged records (one pre-registered `ShapeId` per variant); raw binary bodies remain host-owned `ArrayBuffer`s obeying `BufferOwnership::DetachedOnReturn` (`LLP 1198` D3); and exact integer fields enforce `LLP 1198.001` D1's refusal rule (`|n| ≤ 2^53 - 1`, never silently rounding `2^53 + 1`).
3. **Real `[[Get]]`/`[[Set]]` prerequisite inside `ibex3` (`LLP 1198.001` D2 parity):**
   - `LLP 1198.001` D2 requires reading a JS object by declared shape via one ordinary property read per declared field, in declared order—which may run getters or `Proxy` traps and throw.
   - Implement **one ordinary `[[Get]]`/`[[Set]]` operation** (returning `Result<Value, Value>`, setting `SHAPE_FLAG_HAS_ACCESSOR`, invoking getters and `Proxy` traps along the prototype chain) shared by bytecode and `ibex-seam`. `ibex-seam` takes its `&'a Vm` direct-slot fast path only on proven plain data-property `ObjectCell`s (`!may_have_accessor` on receiver and prototype chain).
   - Zero-copy `intern_borrowed_ascii` (`FLAG_HOST_ARENA`) stays strictly scoped to a synchronous turn where `end_seam_turn` promotes or collects all nursery cells before the Rust input slice is released (`LLP 1198` D3).

### D3. Sound in-memory `VmSnapshotTemplate` / `RealmTemplate` for Pair C; stateful `explore/` deferred

1. **Stateless v1 burst isolation (`VmSnapshotTemplate` / `RealmTemplate`):**
   - Serialized `IBS0` file restore (`Vm::from_snapshot`) allocates a new mmap cage, rebuilds tables, and reloads `.ibc`; reusable-cage `RealmTemplate` resets (~33 µs) are the Pair C mechanism.
   - Three soundness requirements bind reusable-cage template resets in `ibex3`:
     1. **Prelude `HostCap` bindings & multi-module loading:** `exact3/js/prelude/src/prelude.js` closes over five static host capability callbacks (`__exact_console`, `__exact_random_bytes`, `__exact_random_uuid`, `__exact_sha_digest`, `__exact_url_parse`). `ibex3` must support multi-module `Vec<LoadedModule>` dispatch or provide `js/prelude` as native Rust builtins, and template reset must allow fixed static realm-prelude host-binding slots (rebound to the active call's `host_cap_handler` on each reset) while forbidding **invoking** any host capability during top-level template init and forbidding user-minted capability handles.
     2. **External mutable allocations (`ArrayBuffer`s) & `BoundCallback`s:** External `ArrayBuffer` backing bytes and Rust-side `BoundCallback` entries live *outside* the GC cage. Every reachable mutable external allocation and callback table must have an explicit reset/copy rule (counted in burst timing), or disqualify the module so it falls back cleanly to fresh `.ibc` evaluation.
     3. **Equivalence proof:** Eligibility is checked across all three pinned SDK bundles (`zod`, `effect`, `convex`), reporting eligibility for each, measuring fresh-evaluation fallback for any ineligible bundle, and verifying differential equivalence (return values, exceptions, and host effects) between template-reset and fresh evaluation.
2. **Stateful `explore/` actors deferred (outside this RFC):**
   - `LLP 1192` D1's eleven actor schedules remain on the hostless door explorer + `store/faults` (`LLP 1207` D3); deterministic TS actor heap exploration (via prefix replay or joint `(VmState, CapSlotTable, ActorDoor)` checkpoints) is deferred to a later RFC.

### D4. Direct `ibex3` bring-up; stop Thin Hermes work and clean up `js/ibex`

- **Single native JS carrier track (`LLP 1207` D3):** Exact 3 moves directly to `ibex3` behind `js/api` and stops investing in Thin Hermes (`js/hermes`, `js/hermes-sys`, `tools/hermes-thin`). `js/hermes` and `js/hermes-sys` are deleted once `ibex3` passes `exact3`'s hostless `app.ts` and phone Notes/feed integration tests.
- **Separate build-time compiler from mobile runtime:** Production iOS and Android binaries link ONLY `ibex-vm` + `ibex-value` + opted-in crates (`ibex-seam`, `ibex-web-core`, `ibex-intl`); `ibex-compile` / Oxc stays strictly in build/dev tooling (`js/ts-build`, CLI).
- **Clean up `js/ibex`:** Commit `315a0e4860` added `js/ibex` and `loop/tables/units/js-ibex.toml` described as `ibex3`, but wired against the **stopped** `js/vm` (`LLP 1189`). Remove that `js/vm`-backed wrapper and its hourly unit, and wire `js/ibex` (and `game/native-ui`) to the real `ibex3` crate instead.
- **Compliance baseline first (S0a):** Immediately run `ibex3` against `exact3/js/test262` (settled ES2024 denominator) and unmodified bundled `zod@4.6.7`, `effect@4.0.5`, and `convex@1.49.0` to produce an exact failure taxonomy and burn down compliance gaps in priority order rather than discovering them late during app integration.

### D5. Eight-point production readiness bar

Moving directly to `ibex3` commits Exact 3 to `ibex3` as the shipping carrier; all eight readiness bars below remain binding before public beta:

| # | Bar | Requirement |
|---|---|---|
| 1 | **Real-SDK matrix** | Start with unmodified bundled `zod@4.6.7`, `effect@4.0.5`, and `convex@1.49.0` (`LLP 1198.000` §5); clear the full pinned 15-fixture `js/conformance/matrix.toml` (including `convex/browser` subscriptions with recorded socket/timer traffic) in `ibex3`'s hardened profile (`lockdown_intrinsics`, `eval` disabled), matching Node answers and per-workload throughput/memory budgets. |
| 2 | **Settled ES2024 Test262 ledger** | Pin `exact3/js/test262` (`4db99ac`) to ES2024 strict-module scope with an explicitly published denominator: Stage-3 `Temporal` (6,656 files, outside ES2024) and explicitly disabled `eval`/`Function` under the hardened profile marked unsupported (never narrowed to SDK features). Reach `≥ 98%` overall on the settled ES2024 denominator with every remaining failure classified and zero failures in features used by the 15-fixture SDK matrix, plus `IBEX_GC_STRESS=1` and Clang ASan/UBSan green. |
| 3 | **Host runtime, `Intl`, & iOS reclamation** | Deterministic Unix-epoch host clock (fixing `Date.now()` and `new Date()`), seeded `AgentStream` crypto, `ArrayBuffer` detach (`BufferOwnership::DetachedOnReturn`), multi-module or native `js/prelude`, `js/intl` (`icu4x` `BufferProvider` — never linking duplicate ICU tables), and Darwin `MADV_FREE_REUSABLE` reclamation (replacing `MADV_DONTNEED`, which does not reduce iOS `ri_phys_footprint`/Jetsam charge). |
| 4 | **Physical-phone Pairs A–C (`LLP 1198.001` D5)** | Release builds of **Rust** and **`ibex3`** side by side on physical iPhone 12/SE and mid-range Android phones for Pairs A–C (plain feed, compute/loop, and bursty SDK calls), recording linked binary delta (including `js/prelude` + `js/intl`), peak `ri_phys_footprint` / RSS, and wall time, with unread bulk payloads incurring zero JS-heap growth. |
| 5 | **Pair C burst, containment, & stateful retention** | All three pinned SDK bundles tested on 20-call bursts (reporting template eligibility and fresh-eval fallback); all `LLP 1198` Step 3 containment tests pass (memory cap incl. `ArrayBuffer`s, runaway fuel/watchdog, 0 retained dead VMs); and a multi-minute stateful actor retention run on iPhone + Android verifies `ri_phys_footprint` and p99 major-GC pause under the two-semi-space old gen. |
| 6 | **OTA security & developer operations** | Fuzz-tested `.ibc` verifier and `dispatch.c` over malformed/adversarial OTA bytecode (zero UB/crashes); explicit versioned `.ibc` compatibility contract and `.ibc` `requires` profile verification (`requires ⊆ target_profile`); source-mapped JS/TS stack traces and basic debugger/profiler support for app developers. |
| 7 | **Pay-for-what-you-use (P9)** | Zero linked optional JS carrier code and zero incremental binary size or startup work over baseline `hello` and declared-source builds (preserving shared `exact_js_value::declared::project` used by Rust fetch paths). |
| 8 | **Seam semantic parity** | Seeded tests prove real `[[Get]]`/`[[Set]]` and `ibex-seam` match `LLP 1198.001` D2 on getters, `Proxy` traps, mutated shapes, exact-integer refusal (`2^53 + 1`), and detached host buffers. |

### D6. Web parallel to `ibex-seam`: one unified `TypedSlab` + 2-Worker Transferable `ArrayBuffer` (zero `COOP`/`COEP`)

Large mixed Rust + TypeScript web applications (such as a multi-channel chat client with 64,000 messages across 2,000 channels) face two distinct crossings on the web:

1. **Same-worker Rust WebAssembly ↔ TypeScript** (pure compute: markdown/mention scans, diffing, search filtering, compression, crypto): both already share `wasmMemory.buffer` synchronously with zero cross-origin isolation headers.
2. **Cross-worker App TypeScript (Worker 1) ↔ Store / Collection Rust WebAssembly (Worker 2) ↔ UI (Main thread):** must keep 60/120 fps scroll viewport fills unblocked while Worker 1 processes incoming multi-hundred-message network bursts.

Three web architectures were prototyped and measured in Chrome (64,000 8-field Unicode `Message` records across 2,000 channels; 1,000-message concurrent gateway bursts; `crossOriginIsolated = false` verified for A and B, `5 µs` timer for apples-to-apples comparison):

| Measurement (Chrome) | 1-Worker (`wasmMemory`) | 2-Worker Transferable *(via App Worker)* | **2-Worker Transferable *(direct to Store Worker)*** | 2-Worker `SharedArrayBuffer` (`Atomics`) |
|---|---:|---:|---:|---:|
| Requires `COOP`/`COEP`? | No | No | **No** | Yes |
| Heavy burst (~13.3 ms) scroll p99 (50 rows) | 13.765 ms | 13.655 ms | **0.115 ms** (120× lower) | 0.240 ms (`waitAsync`) |
| Worker 1 ↔ Store RPC (50 rows, decoded JS) | 0.009 ms mean | — | **0.024 ms mean** (0.020 med) | 0.014 ms (`wait`) / 0.017 ms (`waitAsync`) |
| Worker 1 ↔ Store RPC (2,000 rows, ~340 KB) | 0.227 ms mean | — | **0.299 ms mean** (0.265 med) | 0.258 ms (`wait`) / 0.283 ms (`waitAsync`) |

Same-worker Rust WebAssembly ↔ TypeScript marshaling over `wasmMemory.buffer` (8-field `Message` records with ASCII + Unicode/emoji):

| Batch & Direction | `TypedSlab` (`SlabView`) | `TypedSlab` (JS objects) | Per-field FFI | JSON over `wasmMemory` | `TypedSlab` vs JSON |
|---|---:|---:|---:|---:|---:|
| 50 rows Rust → JS | **0.004 ms** | **0.004 ms** | 0.010 ms | 0.021 ms | **5.3× faster** |
| 50 rows JS → Rust | — | **0.010 ms** | 0.017 ms | 0.029 ms | **2.9× faster** |
| 4,096 rows Rust → JS | **0.480 ms** | **0.445 ms** | 0.940 ms | 2.060 ms | **4.6× faster** |
| 4,096 rows JS → Rust | — | **0.920 ms** | 1.440 ms | 2.655 ms | **2.9× faster** |

**Design consequences settled by measurement:**

1. **Two-worker Transferable `ArrayBuffer` with direct viewport reads is the web default (zero `COOP`/`COEP`).** This directly validates `store/collection-host/collection-worker.mjs` + `view-frame.mjs`: viewport reads travel on their own `MessagePort` straight to Worker 2 without queuing behind Worker 1's JavaScript bursts, achieving `0.115 ms` p99 under burst load (`120×` better than 1-worker or via-app routing) with `crossOriginIsolated = false`.
2. **`SharedArrayBuffer` is not required.** Over real 50-row and 2,000-row payloads, `SAB` + `Atomics` saves only `7–10 µs` per 50-row RPC while imposing `COOP: same-origin` + `COEP` (which breaks third-party embeds per `LLP 1172.017`, OAuth popups, and Safari's lack of `credentialless`), preventing Worker 2 from servicing direct `postMessage` reads while blocked in `Atomics.wait`, and triggering extra copies around WHATWG's `TextEncoder`/`TextDecoder` `SAB` restriction. Because `TypedSlab` is a plain byte buffer, `SAB` stays an optional engine-private transport only when an origin is already isolated.
3. **TypedSlab v1 uses the IBSL layout across native, Rust and Web (P11).** The little-endian 64-byte header holds magic and version (u32), schema and slab IDs (u64), row count, stride, flags, directory offset, row offset, string-pool offset, UTF-8 pool byte length and UTF-16 pool code-unit length (u32), then total buffer bytes (u64). Sections and each row start on an 8-byte boundary. Writers pad the buffer to a multiple of eight bytes; readers check section starts and declared lengths, not that padding. Each row has a directory entry holding the key hash and row revision (u64), flags (u32) and four reserved bytes. The writer zero-fills entries when no metadata is supplied. The computed schema ID is FNV-1a over the little-endian u32 field count followed by each field's kind and nullable bytes, little-endian u32 UTF-8 name length and name bytes.
   - Fields occur in schema order at their natural alignment. Number and exact signed integer cells occupy eight bytes. Boolean and unsigned 32-bit cells occupy four. A string cell holds two u32s. A Unit field is a schema constant with no cell. An optional field makes the first eight row bytes a null bitmap indexed by schema field. In an optional Unit field the Web writer takes null as the Unit value and undefined, including a missing field, as None, and the Web reader returns them the same way, so a decoded row encodes to the same bytes. Column kinds and names belong to the agreed schema identified by the header.
   - String spans index the UTF-8 pool by bytes unless the UTF-16 offset flag is set. In that mode the Web decoder decodes the pool once and slices by code-unit boundaries. Both readers refuse malformed headers, mismatched schemas, out-of-bounds or split-character spans, non-finite numbers, integers outside the JavaScript safe range, and invalid booleans.
   - A direct collection view can select a declared flat row projection. Its receipts transfer one slab for inserted, updated or reset rows on the view port, alongside receipt metadata. The slab transfer prefixes the IBSL payload with the grant and lease as big-endian u64s. The payload's slab ID is the receipt revision. A projected open uses a separate Wasm operation that carries its request ID and returns the confirmed lease alongside the receipt, even when there is no slab. That operation and its correlated cancel are in the projected collection Wasm only; a publication without a projection links the canonical build, which refuses them (P9). The receiver checks the full binding before publishing and retires a lease whose projected receipt it rejects. A view with nested fields or nullable Unit uses the collection's canonical receipt bytes. A view that selects no slab fetches neither the projection selector nor the codec (P9).
   - The projected inline collection ceiling adds the projection allowance to the canonical collection ratchet under LLP 1172.026.005 §8. The macOS release builds use Rust 1.97.0 with `--profile web --target wasm32-unknown-unknown`. The store-only Wasm is built on its own, and the canonical and projected collection Wasm as link-time-optimized cdylibs; the viewport delta includes the projected build's bytes over the canonical one. Bun 1.4.2 minifies the worker and frame with `build --no-bundle --minify`. Count each reachable asset once per selection, including dynamically loaded scripts, and compress each asset separately with Brotli quality 11 and window 22.

     | Publication | Reading | Ceiling |
     |---|---:|---:|
     | Store-only | 62,366 B | 62,513 B |
     | Collection worker and static imports | 3,060 B | 3,882 B |
     | Shared worker and frame scripts | 5,264 B | 5,742 B |
     | Viewport projection delta | 7,913 B | 7,950 B |
     | Canonical collection | 130,838 B | 133,059 B |
     | Projected collection | 138,751 B | 141,009 B |
     | Shared worker and frame source | 602 lines | 602 lines |

---

## 2. Execution Order (`LLP 1177.010`)

| Slice | Location | Scope | Exit Gate |
|---|---|---|---|
| **S0a (Compliance baseline)** | `ibex3` repo | Plug `ibex3` into `exact3/js/test262` (settled ES2024 denominator) and run unmodified bundled `zod@4.6.7`, `effect@4.0.5`, and `convex@1.49.0` through `ibex-compile` + `ibex-vm`. Publish exact baseline pass rates and failure taxonomy. | Published compliance ledger and prioritized fix list. |
| **S0b (Language, runtime & seam prerequisites)** | `ibex3` repo | Close blockers surfaced by S0a and review: (1) ordinary `[[Get]]`/`[[Set]]` accessor invocation (`SHAPE_FLAG_HAS_ACCESSOR`, `Result<Value, Value>`) shared by bytecode and `ibex-seam` + safe-int refusal (`\|n\| ≤ 2^53 - 1`), (2) general rest-parameter lowering & missing ES2024 built-ins needed by SDKs/Test262, (3) deterministic Unix-epoch host clock (`Date.now()` / `new Date()`), `ArrayBuffer` detach, and Darwin `MADV_FREE_REUSABLE`, (4) multi-module `Vec<LoadedModule>` (or native `js/prelude`) + `js/intl`, and (5) sound `VmSnapshotTemplate` / `RealmTemplate` resets (prelude slot rebinding, external `ArrayBuffer` reset, `BoundCallback` preservation, fresh-vs-restored equivalence tests). | Settled ES2024 Test262 ≥ 98% (or tracked ratchet), `zod`/`effect`/`convex` green, seam parity green, `IBEX_GC_STRESS=1` + Clang UBSan green. |
| **S1 (In-tree `exact3` carrier wiring & `TypedSlab` unification)** | `exact3`: `js/`, `engine/`, `host/web-js/`, `apple/`, `android/` | Replace the accidental `js/vm`-backed `js/ibex` crate with the real `ibex3` carrier behind `js/api` (using canonical byte/slab frames, eliminating `StatelessDispatcher::answer`'s double conversion); remove `loop/tables/units/js-ibex.toml` pointing at `js/vm`; unify `TSL1` and `IBSL` into one canonical `TypedSlab` wire format and wire `store/collection-host/`; wire `ibex3` into `contract build` (`app.ts`), `engine/core`, `apple/`, and `android/`, unblocking `app.ts` + origin collections in one session; retire `js/hermes` / `js/hermes-sys` / `tools/hermes-thin`. | Offline Notes (`app.ts` + origin collection) and hostless `app.ts` suites pass on `ibex3` with `0` incremental carrier bytes on `hello` (P9). |
| **S2 (Phone qualification & production hardening)** | `exact3` + `ibex3` | Clear full 15-fixture `js/conformance/matrix.toml`; run physical-phone Pairs A–C + 20-call bursts + multi-minute stateful actor retention on iPhone 12/SE and mid-range Android; fuzz `.ibc` verifier and `dispatch.c`; freeze versioned `.ibc` + `requires` profile manifest and source-mapped stack traces. | All 8 bars of D5 hold on physical iOS and Android devices before public beta. |

### Recorded qualification measurements (2026-12-04)

- **S1 (End-to-end carrier wiring):** `js/ts-build` emits precompiled `app.ibc` (`compile_to_ibc`) and `contract build` stages, publishes, and rolls back `app.ibc` atomically alongside `app.bundle.mjs`, `app.bundle.json`, and `app.plan`. Runtime-only, session-owned `IbexAppCarrier` (`js/ibex/src/carrier.rs`) drives `engine/js-carrier` (`hostless_ibex.rs`) and opt-in `ibex-carrier` features on `engine/core-engine` (`CoreEngine::open_ibex_carrier` + `drive_ibex_calls`), `apple/` (`AppleIbexCarrier` + C-ABI entrypoints), and `android/session/` (off-UI-thread `AndroidIbexWorker`).
- **Bar 1 (15-fixture real-SDK matrix):** `14/14` functional fixtures (`zod4`, `zod3`, `effect`, `rpc`, `rest`, `realtime`, `convex`, `graphql`, `dates`, `markdown`, `query`, `count`, `bell`, `tide`) pass bit-for-bit in capability-safe mode (`disable_eval = true`, `lockdown_intrinsics = true`); `protobuf` is refused by design (`Function constructor is disabled in capability-safe mode`).
- **Bar 2 (ES2024 Test262, GC stress, & Clang UBSan):** Synced `vendor/ibex3/` to `ibex3` `680aa72`. Stratified strict ES2024 sample (`js/test262/tests/sample`, `321` runnable files / `302` strict ES2024 capsec-compatible files excluding `19` post-ES2024 proposals, `$262` cross-realm, dynamic-import fixtures, and runtime `eval`/`Function` tests) reached **`298/302 (98.7%)`** on the strict ES2024 capsec denominator (`298/321 = 92.8%` raw stratified sample) with `0` `NEG_WRONG`, `0` crashes/timeouts, `100%` on `Object` (`27/27`), `Promise` (`6/6`), `RegExp` (`14/14`), `Date` (`4/4`), `DataView` (`5/5`), `Proxy`, `Reflect`, `Set`, `Symbol`, `NativeErrors`, and `literals`, `43/43` `tests/conformance.mjs`, full `IBEX_GC_STRESS=1` green, and **Clang UBSan** (`-fsanitize=undefined -fno-sanitize-recover=all -g -O1` over `dispatch.c` and the VM) green with `0` findings across all `57` VM unit/integration tests, `43/43` conformance tests, and all `321` Test262 sample executions.
- **Bar 3 (Host runtime, `Intl`, & Darwin reclamation):** Deterministic Unix-epoch `HostClock::Fixed` verified across `RealmTemplate` resets; opt-in `exact-js-ibex --features intl` links `exact-js-intl-catalogue` (`PostcardBlobProvider`, zero `compiled_data`); Darwin `MADV_FREE_REUSABLE` wired in `ibex-heap/src/cage.rs`.
- **Bar 4 & 5 (Linked binary delta, physical Android hardware, iOS Simulator UIKit, & 120 s soak):**
  - **Stripped runtime-only linked binary delta (`exact-js-ibex`, zero `ibex-compile`/Oxc, `opt-level=3`, `lto="thin"`, `strip="symbols"`):**
    - `aarch64-linux-android`: **`1.31 MiB`** (`1,371,240` B delta; `1,684,416` B full vs `313,176` B baseline).
    - `aarch64-apple-ios`: **`1.49 MiB`** (`1,565,304` B delta; `1,631,792` B full vs `66,488` B baseline; `__TEXT = 1.42 MiB`, `__DATA = 16 KiB`).
    - `aarch64-apple-darwin`: **`1.26 MiB`** (`1,317,376` B delta; `1,656,400` B full vs `339,024` B baseline).
  - **Physical Android (`Galaxy Note 9`, `SM-N960U`, Snapdragon 845, Android 10, `aarch64-linux-android` release):**
    - Baseline `VmRSS`: `2.59 MiB`.
    - Pair A (`IBSL` v1 `TypedSlab`, 4,096 rows, 494 KiB): `0.455 ms` encode med, `2.122 ms` decode med, `0 ms` JS-heap cost (`VmRSS = 4.70 MiB`, peak `5.36 MiB`).
    - Pair B (1M-iter compute loop): `30.968 ms` med (`16` `RealmTemplate` resets) vs `0.304 ms` Rust.
    - Pair C (20-call bursts, `20/20` `RealmTemplate` resets, `0` fallbacks, differential equivalence verified against fresh evaluation): `zod@4.6.7` (311 KiB `.ibc`) `14.176 ms` steady med / `16.684 ms` p99 (`101.477 ms` cold, `VmRSS = 7.24 MiB`), `effect@4.0.5` (1,092 KiB `.ibc`) `9.039 ms` steady med / `11.741 ms` p99 (`1,710.988 ms` cold, `VmRSS = 11.20 MiB`, peak `26.92 MiB`), `convex@1.49.0` (185 KiB `.ibc`) `11.012 ms` steady med / `13.785 ms` p99 (`52.703 ms` cold, `VmRSS = 6.71 MiB`).
    - Bar 5 containment: `ArrayBuffer` OOM refused (`MemoryLimitExceeded`, `live_vm_count = 0`); runaway timeout halted (`TurnTimeout`, `live_vm_count = 0`).
    - Bar 5 stateful retention (`30,000` turns + `6×` large allocations): `0.061 ms` med, `0.211 ms` p99, `93` minor GCs (`1,379 µs` max pause), `0` major GCs, `VmRSS` reclaimed from `11.49 MiB` to `4.90 MiB` on VM drop.
  - **iOS UIKit Simulator (`aarch64-apple-ios-sim`, `iPhone SE` 2nd gen simulator, ad-hoc signed UIKit harness, `task_vm_info.phys_footprint`):**
    - Baseline `phys_footprint`: `4.38 MiB`.
    - Pair A (`IBSL` v1 `TypedSlab`, 4,096 rows, 494 KiB): `0.102 ms` encode med, `0.365 ms` decode med, `0 ms` JS-heap cost (`5.64 MiB`).
    - Pair B (1M-iter compute loop): `8.575 ms` med (`16` resets) vs `0.061 ms` Rust (`4.80 MiB`).
    - Pair C (20-call bursts, `20/20` resets, `0` fallbacks, `equiv=PASS`): `zod@4.6.7` `2.098 ms` med / `2.171 ms` p99 (`5.91 MiB`), `effect@4.0.5` `1.995 ms` med / `2.137 ms` p99 (`7.74 MiB`), `convex@1.49.0` `1.828 ms` med / `2.003 ms` p99 (`4.99 MiB`).
    - Containment: `ArrayBuffer` OOM and runaway timeout both pass with `live_vm_count = 0`.
    - Stateful retention (`30,000` turns + `6×` large allocations): `0.012 ms` med, `0.014 ms` p99, `93` minor GCs (`158 µs` max pause), `phys_footprint` reclaimed immediately from `11.31 MiB` to `4.66 MiB` (`-6.65 MiB` via `MADV_FREE_REUSABLE`) on VM drop.
  - **Physical iOS (`iPhone SE`, 2nd gen, `iPhone12,8`):** Cross-compiled `aarch64-apple-ios` Mach-O linked delta measured at `1.49 MiB`; signing and launching on physical hardware remains blocked solely by a locked macOS login keychain in non-interactive SSH sessions (interactive unlock required).
  - **120-second continuous stateful actor soak (`aarch64-apple-darwin` release, `task_vm_info.phys_footprint`):** `8,021,676` continuous turns (`66,847` turns/s) + `401` `allocBig` bursts over `120.00 s`; turn latency `p50 = 12.29 µs`, `p99 = 23.00 µs`; `26,030` minor GCs and `15` major GCs (`1,279 µs` = `1.28 ms` max major pause); `phys_footprint` plateaued at `7.52 MiB` with `0.00 MiB` drift across the entire second minute (`[7.17, 7.52] MiB`, peak `7.52 MiB`) and dropped immediately to `3.52 MiB` (`-4.00 MiB`) on VM drop.
- **Bar 6 (OTA security & debugging):** 2,048-payload deterministic `.ibc` verifier/VM fuzzer (`js/ibex/tests/ota_fuzz_and_profiles.rs`) hardened `verify_module_header` string/template bounds and checked template `Vec` allocation capacity (0 panics/UB); versioned `IBC0` header, `requires` runtime profile checks (`PROFILE_INTL` refused on `CORE`), and TypeScript `file:line:col` stack traces verified.
- **Bar 7 (P9 pay-for-what-you-use & D4/D6 completion):** `cargo tree -e normal` on default `exact-runner`, `exact-core-engine`, `exact-apple-session`, and `exact-android-session` links zero `ibex`/`oxc`/`intl` crates; `--features ibex-carrier` and `exact-js-ibex` link zero `oxc`/`ibex-compile`/`compiled_data` crates; legacy Thin Hermes crates (`js/hermes`, `js/hermes-sys`, `tools/hermes-thin`), unit/owner/piece rows, and stale `js/hermes-sys` references in `js/bench/` are removed, and `engine/js-carrier/tests/hostless_hermes.rs` is renamed to `hostless_ibex.rs`. Unified `IBSL` v1 `TypedSlab` viewport projection is wired into `store/collection-host/` (`projected-view.mjs`, `viewport-slab.mjs`, `view-frame.mjs`, `collection-worker.mjs`) with Transferable `ArrayBuffer` worker handoff and zero `COOP`/`COEP`. On a retained 16-row run with one row edited, the worker encodes one row because the engine supplies only the changed body in its incremental edit receipt.
- **Bar 8 (Seam semantic parity):** Ordinary `[[Get]]`, getter exception propagation, `Proxy` trap calls without `ownKeys`, mutated shapes, non-finite refusal, and `DetachedBufferScope` verified in `js/ibex/tests/`.
- **Pre-beta host & shell wiring:** `js/ibex` routes `Math.random()` (`HostEnv.rng`) through `SessionCrypto` + `entropy_draws` (disqualifying `RealmTemplate` caching if module top-level init draws entropy) and exposes `globalThis.Intl` (`NumberFormat`, `DateTimeFormat`, `PluralRules`, `ListFormat`, `RelativeTimeFormat`) under `--features intl` over immutable `.postcard` `IntlProvider` blobs with zero `compiled_data`. Apple Swift (`apple/swift/IbexCarrier.swift`, opt-in `Links.swift`/`Links.h` generation in `apple/tool/src/build/`) and Android JNI/Java (`android/session/src/jni.rs` `ExactJni_ibexCarrier*`, `android/session/java/dev/exact/core/Exact{Jni,IbexCarrier}.java`) shells execute compiled `app.ts` off the UI thread (`apple/tests/ibex_carrier.rs`, `android/session/tests/ibex_carrier.rs`) with zero bytes/symbols in default `Hello` builds (`P9`, `P12`).

---

## 3. What changes in other documents

- **`LLP 1207`:** D3 is amended to move directly to `ibex3` and stop Thin Hermes investment; `js/vm` (`LLP 1189`) remains stopped/quarantined and the `js/vm`-backed `js/ibex` wrapper is retired.
- **`LLP 1198.001`:** D1 (declared sources bypass JS heap), D2 (ordinary field-read semantics), and D3 (handles, projections, window copies, whole-collection ops in Rust) stand unchanged and run over `ibex3` + unified `TypedSlab`. Eliminating `StatelessDispatcher::answer`'s redundant `bytes → Value → bytes` round-trip lands directly in S1.
- **`LLP 1198`:** D3 (stateless isolation, containment, detached buffers) and D4 (`icu4x` `BufferProvider` `Intl`) stand unchanged; D5's carrier is `ibex3` (replacing Thin Hermes).
- **`LLP 1172.026`, `LLP 1192`, `LLP 1203`, `LLP 1203.002`:** Unchanged in programming model and data boundaries.

---

## 4. Not proposed

- Per-field `RowSink` / `RowReadView` traits on `js/api`, or widening `ibex-seam` with `BigInt` / non-Contract types ahead of `exact_plan`.
- Keeping two separate `TypedSlab` wire formats (`TSL1` and `IBSL`) once web consumers wire in.
- Synchronous app-facing collection cursors, live `&Vm` store transactions, or synchronous user-authored Rust ↔ TypeScript shared memory.
- Requiring `SharedArrayBuffer` or `COOP`/`COEP` cross-origin isolation headers for standard web apps.
- Running `ibex3` on the Web target, on the UI thread, or on the engine owner thread.
- Linking `ibex-compile` / Oxc into production mobile runtime binaries.
- Replacing `LLP 1192`'s door-based explorer schedules with `IBS0` heap snapshots, reviving stopped `js/vm` (`LLP 1189`), or replacing `LLP 1203.002`'s closed Contract `operation` rules.
