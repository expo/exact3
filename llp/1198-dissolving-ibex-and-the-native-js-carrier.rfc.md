# LLP 1198: Dissolving vendor/ibex and building exact3's native JavaScript carrier

**Type:** RFC
**Status:** Accepted in direction, 2026-11-25. Steps 1, 2, 3a, 3b, and 5 are implemented; Step 4's macOS arm64 real-SDK matrix and iOS arm64 static-link deltas are recorded in `LLP 1198.000` §5; D5's Thin Hermes default stays provisional pending physical iPhone 12 (A14) and mid-range Android hardware runs.
**Governs:** `fs/`, `js/api/`, `js/intl/`, `js/intl-collator/`, `js/intl-pack/`, `js/prelude/`, `js/runtime/`, `process/`, `secrets/`, `store/raw-sqlite/`
**Systems:** `vendor/ibex/`, `grants/`, `data/`, `data/host/`, `js/`, `store/`, `loader/`, `contract/cli/`, `runner/`, `apple/tool/`, `loop/`
**Related:** LLP 1198.000 (empirical audit and carrier trial), LLP 1172 (P1, P2, P3, P9, P11, P12, P13, P14, P16), LLP 1172.000, LLP 1172.003, LLP 1172.004, LLP 1172.005 (E4, E7, E8, E11, E12, E13, E14, E17, E19, E20, step 9), LLP 1172.006 (E1, E4, E8, E9, E10, E12, step 13), LLP 1172.009 (E1, E4, E5, E7, E11, E13, E14), LLP 1172.010, LLP 1172.011, LLP 1172.013, LLP 1172.014, LLP 1172.017, LLP 1172.024, LLP 1172.025, LLP 1172.026 (§3.1), LLP 1172.026.004, LLP 1177, LLP 1177.002, LLP 1177.010 (W1–W10), LLP 1177.023, LLP 1185, LLP 1185.002 (D1, D4, §4 Q3), LLP 1027, LLP 1027.001, LLP 1027.002, LLP 1029, LLP 1030.002, LLP 1047.001, LLP 1069.010.000, LLP 1115, LLP 1156.006

## Summary

`LLP 1198.000` audited `vendor/ibex/` across exact2 (`9c0431fd5`) and exact3 (`b1ad7fd5c`) and measured three native JavaScript engine candidates stripped of Ibex. Carrying `vendor/ibex/` (70,468 lines, 60 local patch sections, four nested workspaces) into `exact3` would reintroduce two duplicated JS runtime layers, process-wide mutable statics (violating P12), blocking HTTP/1.1 transport (violating `LLP 1172.000` E1/E2), unencrypted non-Apple secret stores (violating `LLP 1172.009` E5), and a coupled `Host` struct (violating P9).

This RFC sets six decisions (**D1–D6**) to dissolve `vendor/ibex/` cleanly and build `exact3`'s native TypeScript runtime without duplicating existing `exact3` seams:

1. **Dissolve and delete `vendor/ibex/` with a complete disposition of every caller and gate unit (D1):** Replace or extract every remaining `vendor/ibex/` consumer—including `data/host/` (`app_fs`, `fs_image`, `fs_more`, raw SQLite, `ibex2::grant`), `contract/cli/` (`storage.d.ts`, `ibex2_sqlite::link()`), `apple/tool/src/build/catalogue_inputs.rs`, `copied/` (including `copied/semantics.toml:41`), `loop/`, `pieces.toml`, and `owners.toml`. Keep `grants/tests/parity.rs` until the last `ibex2::grant` caller migrates (P11).
2. **Extract OS crates cleanly onto existing `exact3` traits and account for every process-wide static on touched seams (D2):** Extract app-confined FS (`fs/`, starting from exact2 `9c0431fd5`, distinct from tooling-only `filesystem/`), desktop process supervision (`process/`), platform secret backends (`secrets/` implementing existing `exact_data::secrets::Backend` rather than a second trait), and an opt-in raw-SQL crate (`store/raw-sqlite/` over `rusqlite` directly, outside `js/runtime/`, keeping `store/sqlite/` strictly as `LLP 1172.026.004`'s byte store). Give every process-wide static on touched seams an explicit disposition, recording `held.rs:54` (`static FILES`) as an OS-ownership exception.
3. **Build a single-layer native JavaScript runtime (`js/runtime/`, distinct from `engine/carrier`) in two explicit phases, closing `LLP 1177.023` §5.2's TypeScript stateless profile (D3):** **v1** is strictly stateless and one-shot, bound directly to `engine/api::Call`, `Reply::Called`, `Calls::take_calls`, and `Engine::deliver` (mapping containment faults onto `CallFailureKind::Unavailable` with structured diagnostics, zero forked envelope under P11). To prevent silent cross-call state leakage (`let` bindings, mutated `const` objects/maps, and captured closure state) and make VM replacement unobservable, v1 enforces **fresh per-call execution context/realm instantiation unconditionally** from immutable serialized bytecode, drains the microtask queue within the turn, and refuses any unsettled promise or pending microtask remaining on return. **v2** (stateful actors, stream deltas, `fetch`/`WebSocket`/timers, and `LLP 1172.026` §3.1 `W5` pass-through with explicit owned/detached buffer lifetimes) waits for `LLP 1177.023` §5.1's shared contract.
4. **Unify cross-platform `Intl` on ONE `BufferProvider`-based `icu4x` catalogue (`js/intl/`, D4):** Avoid a `compiled_data` vs. `BufferProvider` build matrix (`LLP 1172.006` E8). Link one prebuilt `js/intl` catalogue under `LLP 1177.002` (with narrow entry points separating base formatting from `Collator`) reading a baked `icu.postcard` asset—defaulting to all world locales with full CLDR calendars reachable via `-u-ca-` extensions and IANA time zones for browser parity (`LLP 1172.005` E14), and automatically pruning whenever `app.json` declares `locales`.
5. **Keep Thin Hermes (without `vendor/ibex/`) as the *provisional* default native JS engine, with explicit E10 profile parity, reversal criteria, and QuickJS-NG `-O3` as the W3 interim/CI backend; permanently reject `JavaScriptCore` public API (D5):** Because the JS VM is optional (`0 B` on declared-source and Rust apps), opt-in JS apps run real TypeScript work where Hermes leads QuickJS-NG `-O3` by **2.89× instructions / 1.70× wall** on pure JS compute and **1.47×–1.65× instructions** on `W1`–`W4`, at +679 KiB linked iOS delta (`1,632` vs. `952 KiB`). However, Hermes `MinSizeRel` (`-Os`) is currently an unmeasured E10 exception against `-O3`, retains **+7.81 MiB** after 500 calls (vs. QuickJS-NG's **+2.23 MiB**), fails `ArrayBuffer` OOM containment (134.88 MiB bypass), and requires patched native archives; D5 therefore stays **provisional** with explicit reversal criteria on Step 3's allocator patch and Step 4's physical-device real-SDK matrix (including Hermes `-O3` vs. `MinSizeRel` under `LLP 1172.006` E10).
6. **Enforce single-source mixed routing and zero-native-engine web builds (D6):** Aligns with `LLP 1185.002` D4 so web builds never compile, fetch, or depend on native JS crates.

## 1. Diagnosis

`LLP 1198.000` documents why `vendor/ibex/` does not fit `exact3`:

- **Two sandwiches on the JS path:** Exact2's `js/` (17,236 lines) uses only four of `ibex2`'s 14 binding groups, disables `ibex2/crypto`, re-implements `structuredClone` and the C++/JSI bridge, deletes globals Ibex installed, monkey-patches Apple Hermes `Intl`, regex-parses Ibex error strings, and casts raw pointers into `ibex2::task::RuntimeState`.
- **Duplicate grant parsers:** `grants/` (2,279 lines) and `ibex2/src/grant.rs` (1,122 lines) parse the same grant grammar independently, checked by `grants/tests/parity.rs:4,10`.
- **Wrong seams for exact3:** Blocking `ureq` HTTP/1.1 violates `LLP 1172.000` E1/E2; process-global statics (`stdlib/fs.rs:505` `ROOTS`, `fs_more.rs:19` `LOCKS`, `sqlite.rs:60` `PROVIDER`) violate P12 and `LLP 1172.009` E7; unencrypted non-Apple `FileStore` secrets (`secrets/mod.rs:423–434`) violate `LLP 1172.009` E5; the coupled `Host` struct (`host.rs:35`) violates P9; and maintaining 60 local patches across four nested workspaces adds continuous operational drag.
- **Hidden build/test edges in exact3:** Beyond `data/host/` and `grants/`, `vendor/ibex/` is still wired into `contract/cli/src/typescript.rs:42` (`storage.d.ts`), `contract/cli/src/logic.rs:89–235` (`ibex2_sqlite::link()` at `:112`), `runner/src/uses.rs:128,279`, `apple/tool/src/build/catalogue_inputs.rs:41`, `copied/contract.toml:16`, `copied/runner.toml:170–247`, `copied/semantics.toml:41`, `loop/tables/units.toml:16–19,62–65`, `loop/tables/units/ibex-sqlite.toml`, `loop/src/table_tests.rs:376`, `loop/src/hourly/cargo_admission_tests.rs:281`, `loop/src/hourly/recorded.jsonl`, `loop/src/hourly/dispatcher-baseline.jsonl`, `pieces.toml:1331`, `owners.toml:72`, and `loop/tables/privacy-exemptions.toml:33,99,105`.

## 2. Decisions (D1–D6)

### D1. Dissolve and delete `vendor/ibex/` with complete caller disposition

`exact3` treats `vendor/ibex/` strictly as a reference (`LLP 1177` D1). Every OS extraction starts from **exact2 `9c0431fd5`** (naming the source commit and oracle in `copied/*.toml` per `AGENTS.md`, since exact2 carries patches 44–53, `fs_known_windows.rs`, and Windows Job Objects absent from exact3's frozen patch-43 copy).

| Subsystem / reference in `vendor/ibex/` | Disposition in `exact3` | Owner |
|---|---|---|
| HTTP & WebSocket transports (`transport/`, `rustls_http.rs`) | **Replaced** by `loader/` and native async multiplexed platform carriers (`LLP 1172.000`) | `loader/`, host transport crates |
| Byte store SQLite (`LLP 1172.026.004`) | **Already replaced** by `store/sqlite/` (`CREATE TABLE kv`, private connection) | `store/` |
| Raw app-facing SQL (`ibex2-sqlite`, `runner/src/uses.rs:128,279`, `contract/cli/src/logic.rs:89–235`) | **Replaced** by opt-in `store/raw-sqlite/` directly over `rusqlite` + `held.rs` + authorizer (`D2`); never linked into base `js/runtime/` | `store/` |
| Grants parser (`ibex2/src/grant.rs`) | **Replaced** by `grants/` as single implementation; **keep `grants/tests/parity.rs` until `data/host` migrates off `ibex2::grant`** (P11). `env.read` and `storage.kv` arms (`grants/src/lib.rs:515,536`) remain parsed until explicitly retired. | `grants/` |
| Confined app FS & chosen documents (`app_fs_*`, `windows_*`, `fs_known_windows.rs`, `documents.rs`) | **Extracted** from exact2 `9c0431fd5` into `fs/` (`exact-fs`), unified with `data/src/documents.rs` (`D2`) | `fs/` |
| `fs_image` (`compressImage`/`transformImage`, `data/host/src/native.rs:9,157–359`) | **Moved** into `data/src/image/` reusing Exact's image codec path rather than `ibex2::stdlib::fs_image` | `data/` |
| `fs_more` (`access`, `chmod`, `symlink`, `digest`, `flock`) | **Split:** stateless ops + streaming `digest` into `fs/`; `flock` lock handles owned per session/runtime (`D2`) | `fs/` |
| `storage.d.ts` (`contract/cli/src/typescript.rs:42`, `apple/tool/src/build/catalogue_inputs.rs:41`) | **Moved** to first-party `data/storage.d.ts`; update `typescript.rs`, `catalogue_inputs.rs`, and `copied/contract.toml` | `data/` |
| Desktop process supervision (`ibex2/src/process/`) | **Extracted** from exact2 `9c0431fd5` into desktop-only `process/` (`exact-process`) (`D2`) | `process/` |
| Secrets (`secrets/darwin_keychain.mm` + fallbacks) | **Extracted & completed** into `secrets/` (`exact-secrets`), implementing `exact_data::secrets::Backend` (`D2`) | `secrets/` |
| Lean Hermes archive linker (`hermes-lean-sys`) | **Reduced** to minimal standalone `js/hermes-sys/` (`≤ 1,500` LOC, zero Ibex dependency) (`D5`) | `js/` |
| Ibex JS bindings, C++/JSI layer, WinterTC JS | **Replaced** by single-layer `js/runtime/` + `js/prelude/` + `js/crypto/` + `js/intl/` (`D3`–`D5`) | `js/` |
| Unused Ibex pieces (`KV`, `BLOB`, `TIMERS`, `CONSOLE`, `ENV`, `Host` struct, nested workspaces) | **Dropped** | — |

### D2. Extract first-party OS crates onto existing `exact3` traits and account for every process-wide static on touched seams

Each extracted crate has one narrow responsibility, zero dependency on any JS engine or HTTP client, a recorded ceiling (`LLP 1177.010` W2), and zero link cost for apps that do not reach it (P9).

1. **`fs/` (`exact-fs`, ceiling ≤ 3,900 lines, extracted from exact2 `9c0431fd5`):**
   - Distinct from `filesystem/` (`exact-filesystem`), which stays tooling-only for owned-directory build/publish locks (`LLP 1030.002`).
   - Carries Unix (`O_DIRECTORY | O_NOFOLLOW`, symlink checks) and Windows (`windows_directory.rs`, `windows_fs.rs`, `windows_path.rs`, `app_fs_windows.rs`, `fs_known_windows.rs`) confinement, `Staged::publish_if`, `DocumentLease` (`LLP 1069.010.000`), and `fs_more` stateless ops + streaming `digest`.
   - Exposes a typed `FsError` enum (`NotFound`, `IsDirectory`, `PermissionDenied`, `Locked`, `OutsideRoot`, `Unavailable`, `Io`; `LLP 1172.009` E11), eliminating string-regex error parsing, and adds crash-point hooks (`LLP 1172.009` E13).
2. **`process/` (`exact-process`, ceiling ≤ 1,700 lines, extracted from exact2 `9c0431fd5`):**
   - Carries desktop process supervision (`posix_spawn`, `PR_SET_PDEATHSIG`, `waitid(WNOWAIT)`, `pidfd`, Windows Job Objects) gated behind `grants/` process grants. Linked only on desktop hosts whose plan declares process execution.
3. **`secrets/` (`exact-secrets`, ceiling ≤ 1,500 lines):**
   - **Implements `exact_data::secrets::Backend`** (no second trait or second lease implementation, honoring P11). Extends `Backend` with a typed `SecretError` enum distinguishing `UnavailableBeforeFirstUnlock` from `NotFound` and `Io` (`LLP 1172.009` E5, E11).
   - **Apple:** carries `darwin_keychain.mm` (already using `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` at `:217–218` and `errSecItemNotFound` at `:183–184`), mapping `errSecInteractionNotAllowed` to `UnavailableBeforeFirstUnlock`.
   - **Android:** Keystore-wrapped encrypted storage excluded from `fullBackupContent` and `dataExtractionRules`.
   - **Windows:** Windows Credential Manager (`CredReadW` / `CredWriteW` / `CredDeleteW`), replacing Ibex's unencrypted `FileStore`.
   - **Linux:** Secret Service over D-Bus where present, else a `0600` file explicitly logged in the journal (`LLP 1172.009` E5).
4. **Opt-in raw SQL (`store/raw-sqlite/`, ceiling ≤ 1,000 lines):**
   - Replaces `ibex2-sqlite` directly over `rusqlite` (keeping `store/sqlite/` strictly as `LLP 1172.026.004`'s KV byte store). Carries `held.rs` and the SQL authorizer so existing `runner/src/uses.rs:128,279` and `contract/cli/src/logic.rs:89–235` pay-for-use SQLite linking keeps passing the gate without touching `js/runtime/` by default. Reactive app data still belongs in `LLP 1172.026` collections.
5. **Process-wide static disposition table across Ibex and touched `data/` seams (P12 / `LLP 1172.009` E7):**

| Existing static | Disposition in `exact3` |
|---|---|
| `ibex2/stdlib/fs.rs:505` (`static ROOTS` via `set_roots`, `home:/`/`bundle:/`) | **Eliminated:** replaced by session-owned `FsRoots` passed into every `exact-fs` call. |
| `data/src/documents.rs:56` (`TABLE`) & `documents/kept.rs:169,172` (`STORES`, `FORGOTTEN`) | **Eliminated:** moved to session-owned `DocumentTable` unified with `exact-fs`. |
| `ibex2/stdlib/fs_more.rs:19` (`static LOCKS` for `flock` handles) | **Eliminated:** lock handles live on the owning session/runtime and drop on teardown. |
| `ibex2/stdlib/sqlite.rs:60` (`static PROVIDER: OnceLock`) | **Eliminated:** raw SQLite provider injected via generated registry / session construction (`LLP 1177.002`). |
| `data/src/crypto.rs:193` (`AGENT` process-global `"rust"` stream) | **Bypassed for JS / eliminated on new seams:** `js/crypto` holds a **session-owned `AgentStream`** initialized with the `"typescript"` executor label and preserves device-dependent/non-bake randomness marking (`LLP 1172.005` E20; `LLP 1172.009` E1). |
| `data/src/secrets.rs:475` (`BROKER`, process-wide 256-lease job queue & worker thread at `:432–585`) | **Eliminated on new seams:** replaced by session/store-scoped lease injection in Step 1 when hosts adopt `exact-secrets`. |
| `data/src/image/platform.rs:100` (`PLATFORM`) | **Write-once host capability binding:** replaced by session/registry injection when hosts link by use (`LLP 1177.002`); carries no mutable per-session state. |
| `ibex2/process/mod.rs:376–378` (`WAITS`/`OWNER` `atexit`) | **Eliminated** on normal teardown (sessions reap children explicitly); retained only as a recorded OS `atexit` safety exception if desktop crash-exit requires it. |
| `ibex2-sqlite/src/held.rs:54` (`static FILES` POSIX per-inode lock guard) | **Recorded OS-ownership exception to P12:** POSIX `fcntl` record locks belong to the process per inode (`close()` releases every lock on that inode across the process); the guard is an OS invariant, not app state. |

### D3. Single-layer native JavaScript runtime (`js/runtime/`), in two explicit phases

To avoid confusion with `engine/carrier` (`exact-engine-carrier`, which runs Rust data crates and owns `1172.005/app-calls-in-session`), the TypeScript runtime lives under `js/` (`js/api/`, `js/runtime/`, `js/prelude/`, `js/crypto/`, `js/intl/`).

- **Phase 1 — v1 stateless, one-shot calls (closing `LLP 1177.023` §5.2's open TypeScript enforcement profile):**
  - **Engine seam:** Binds directly to **`engine/api::Call`**, **`Calls::take_calls`** (`engine/api/src/lib.rs:458–460`), **`Reply::Called`** (`:200`), and **`Engine::deliver`** (`:327`)—zero forked envelope under P11, preserving `1172.005/app-calls`, `app-calls-in-session`, and `app-calls-by-use`. `CallFailureKind` stays closed at `{UnknownSource, BadArguments, Unavailable}` (`:221–225`); containment faults (`MemoryLimitExceeded`, `TurnTimeout`, `ForbiddenGlobal`, `RuntimeError`) map to `CallFailure { kind: CallFailureKind::Unavailable, message }` with a structured diagnostic prefix and typed `js/api` record in the session turn log.
  - **Stateless execution contract (making VM replacement unobservable):** Freezing intrinsics or banning mutable `let` bindings does not stop mutated `const` objects/maps (`const state = { n: 0 }`) or captured closure variables (`export const f = (() => { let n = 0; return () => ++n })()`) from carrying state across calls and disappearing on fault retirement. v1 therefore enforces **fresh per-call execution isolation unconditionally**:
    - Every v1 call executes in a **fresh execution context/realm** initialized from immutable serialized bytecode (`.hbc` / `.qjsb`) with frozen shared intrinsics and prototypes (`JS_NewContext` over a retained `JSRuntime` in QuickJS-NG; fresh `HermesRuntime` over pre-validated `.hbc` in Hermes), and discards that context when the call ends. `globalThis` itself stays extensible within the single call so libraries such as `zod` 4 and `effect` can initialize their per-realm registries (`globalThis.__zod_globalRegistry`, `GlobalValue`), while fresh-context teardown discards every global write after the call. Before returning, v1 drains the turn's microtask queue and fails the call if any promise or microtask remains unsettled as a refused async/stateful side effect. Modules needing persistent in-memory state or amortized top-level initialization across calls enter Phase 2 (`LLP 1177.023` §5.1). Per-call initialization cost shared by both engines is bounded by E17's 100 ms publication refusal below; Step 4 prices D5's engine choice under this exact per-call fresh-context execution model.
  - **Time enforcement (aligning with `LLP 1177.023` §5.2):** Publication measures normal call latency (including fresh context creation) against `LLP 1172.005` E17's **100 ms** bar on the mobile profile and refuses builds that exceed it; at runtime, the watchdog enforces a **seconds-scale runaway backstop** (default **2,000 ms**, configurable down to 20 ms in tests) so a correct 150 ms call on a slow phone still completes while an infinite loop is stopped cleanly, matching `LLP 1177.023` §5.2 on native and web alike.
  - **Thread and value encoding:** Runs on a dedicated session-owned module thread off the UI and engine owner threads (`LLP 1172.005` E8, E20, step 9). Arguments and answers cross in the plan's binary value encoding (`js/value/` + `engine/api`), avoiding JSON double-serialization (`LLP 1198.000` §4.3 `W4`).
  - **Admitted v1 stateless prelude:** `URL`, `URLSearchParams`, `TextEncoder`/`TextDecoder`, `atob`/`btoa`, `structuredClone`, `queueMicrotask` (drained within the turn only), `AbortController`/`AbortSignal`, `EventTarget`, `console` (session log), `crypto` backed by a **session-owned `exact_data::crypto::AgentStream`** (`"typescript"` label, marking device-dependent randomness reads so calls reading randomness are excluded from build-time baking under `LLP 1172.005` E20 and `LLP 1172.009` E1), and `Intl` (`D4`).
- **Phase 2 — v2 stateful actors, stream deltas, and `W5` pass-through (gated on `LLP 1177.023` §5.1):**
  - Stateful actors, long-lived stream deltas, effectful host bridges (`fetch`, `Headers`/`Request`/`Response`, `Blob`, `ReadableStream`, `WebSocket` over `loader/`, plus `setTimeout`/`setInterval`/`performance.now` on the agent clock per `LLP 1172.005` E13 and `LLP 1185.002` D4), and `LLP 1172.026` §3.1 `W5` collection pass-through enter **only** after `LLP 1177.023` §5.1 settles sequence identity, backpressure, terminal outcomes, queued-call disposition on retirement, and durable-write recovery.
  - **Pass-through buffer ownership contract:** Every byte buffer handed from Rust into JS (`W5` or binary replies) must either be **copied into allocator-accounted owned backing** or **deterministically detached before the synchronous callback returns**—never an undetached borrowed pointer into Rust memory (`LLP 1198.000` §4.4). Verified by a seeded use-after-return test.
- **Guarded-global admission (`LLP 1172.005` E17; `LLP 1185.002` D4):**
  - `window`, `self`, `navigator`, and `document` are intentionally omitted (an explicit documented deviation from browser/WinterTC globals). Build admission accepts guarded feature checks (`typeof window !== "undefined"`, `typeof process !== "undefined"`) and fails loudly by name only on unguarded or executed forbidden calls.
- **Unforgeable containment and retirement semantics (`LLP 1172.005` E17):**
  - Hard per-VM memory cap (default **64 MiB**, configurable to 16 MiB in tests) covering **both** JS heap objects and external `ArrayBuffer`/`TypedArray` backing stores, tracked in the native allocator (never via JS constructor wrappers).
  - OOM detection reads an **unforgeable native allocator flag** (never string-matching `"out of memory"` or checking `JS_IsNull`).
  - Release builds disable `eval` and `Function` constructors and freeze shared intrinsics/prototypes.
  - **VM retirement on containment fault:** An OOM or runaway backstop marks that VM dead, fails the running call via `CallFailureKind::Unavailable` naming the limit, and tears the VM down; the host process survives and spawns a fresh VM for subsequent eligible calls (stateless v1) or retires that actor generation (stateful v2). Tests verify **both** the exact allocator-accounted byte ceiling and OS `ri_phys_footprint` within an explicit headroom tolerance (for page rounding and allocator metadata).
- **Split piece ceilings (`LLP 1177.010` W2):**
  - `js/api/` (`exact-js-api`): `≤ 400` LOC
  - `js/runtime/` (`exact-js-runtime`): `≤ 1,500` LOC Rust + `≤ 600` LOC per C/C++ engine shim
  - `js/prelude/` (`exact-js-prelude`): `≤ 1,500` LOC
  - `js/crypto/` (`exact-js-crypto`): `≤ 2,200` LOC (over session-owned `exact_data::crypto`)
  - `js/intl/` (`exact-js-intl-catalogue`): `≤ 2,500` LOC (ECMA-402 adapter + `icu4x` `BufferProvider` + cache)
  - `js/hermes-sys/` (`exact-hermes-sys`): `≤ 1,500` LOC (archive fetcher/linker; upstream Hermes C++ source/patches tracked separately)

### D4. Cross-platform `Intl` on ONE `BufferProvider`-based `icu4x` prebuilt catalogue (`js/intl/`)

`exact3` replaces Hermes's platform-divergent `Intl` backends (Apple Foundation, Android/Windows system ICU, missing Linux `Collator`) and exact2's `js/src/intl.js` monkey-patches with one Rust `icu4x` ECMA-402 adapter (`js/intl/`) shared across iOS, macOS, Android, Windows, and Linux (`LLP 1172.005` E14, P11):

1. **One `BufferProvider` architecture (no build matrix under `LLP 1172.006` E8 and `LLP 1177.002`):** Rather than compiling two configurations (`compiled_data` vs. `BufferProvider`), `js/intl/` uses `BufferProvider` uniformly in **one shared fat-LTO prebuilt catalogue** with narrow link entry points, reading a baked `icu.postcard` data asset at runtime. Author machines run zero `rustc` (`LLP 1177.002`).
2. **Honest calendar, time-zone, and collation reachability:**
   - Static reachability in `app.ts` cannot exclude non-Gregorian calendars for an all-locale app because both CLDR default calendars (`th` → Buddhist, `fa` → Persian) and Unicode `-u-ca-` locale extensions (such as an iOS user selecting the Japanese calendar) reach calendars at runtime on plain `new Intl.DateTimeFormat()`. Therefore, the default all-locales `icu.postcard` asset includes the full CLDR calendar set reachable via locale extensions plus IANA time-zone data for browser parity (`LLP 1172.005` E14).
   - Whenever `app.json` declares an explicit `locales` list (and optional calendar set), the build automatically runs `icu4x-datagen` to emit a pruned `icu.postcard` asset carrying only the declared locales/calendars.
   - `Intl.Collator` (~1,137 KiB UCA weights in `LLP 1198.000` §4.1) stays behind a separate narrow entry point and separate `icu-collator.postcard` blob, linked/bundled only when `app.ts` reaches `Intl.Collator` or `localeCompare` (or links it ahead in `app.json`).
3. **Formatter caching and qualification gate:** Cache resolved formatters by `(locale, options)` inside `js/intl/`. Before freezing D4, qualify the actual JS→`icu4x` ECMA-402 adapter (admitted constructors/options, IANA time-zone conversion, locale fallback, `toLocaleString`, `localeCompare`, `toLocaleUpperCase`) and measure ONE unchanged prebuilt catalogue linked against both the default all-locales asset and an `en-US`-pruned asset, counting adapter code, `BufferProvider`, time-zone tables, and `.postcard` bytes.
4. **`HERMES_ENABLE_INTL=0` deferred (settled):** Credit **0 KiB** of savings from disabling Hermes's built-in `Intl` until Step 4 measures both the linked delta and parity across `toLocaleString`, `localeCompare`, and `toLocaleUpperCase`.

### D5. Native JS engine selection: Thin Hermes (*provisional* default), QuickJS-NG `-O3` as W3 interim/CI backend, JSC public API rejected

This decision establishes a **provisional** default (`LLP 1177` §7a) answering `LLP 1172.006` step 13 and `LLP 1185.002` §4 Q3 while preserving `LLP 1172.005` E14's separation of contract from engine choice.

| Criterion (`LLP 1198.000` readings) | Thin Hermes (`MinSizeRel`, no Ibex) | QuickJS-NG (`-O3`) | Apple JSC (public C API) |
|---|---|---|---|
| Linked iOS delta (`aarch64-apple-ios`) | +1,632 KiB *(includes Hermes `Intl`)* | **+952 KiB** | +2.3 KiB (Apple only) |
| Pure JS compute (insns / wall) | **274.0M / 29.0 ms (1.00×)** | 793.0M / 49.3 ms (2.89× / 1.70×) | 629.2M / 34.5 ms (2.30× / 1.19×) |
| JSON-heavy carrier (`W1`–`W4`, insns / wall) | **1.00×** (`W1` 19.4M / 1.36 ms) | 1.47×–1.65× / 1.42×–1.51× | 0.74×–0.86× |
| `W5` 1 MB `ArrayBuffer` crossing overhead | ~3.8M (~0.1 ms) | ~3.8M (~0.1 ms) | ~3.8M (~0.2 ms) |
| Cold start wall (isolated) | 3.04 ms (26.2M insns) | **2.66 ms** (33.3M insns) | 6.21 ms |
| Loaded / post-500-call footprint delta | +3.47 MiB / **+7.81 MiB** (10.08 MiB total) | **+2.13 MiB / +2.23 MiB** (4.50 MiB total) | +5.64 / +5.89 MiB (peak 19.81) |
| Bytecode size (103.8 KB JS) | 72.4 KB `.hbc` (`hermesc`) | **56.1 KB** `.qjsb` (in-process, 3.7 ms) | 103.8 KB source |
| 16 MiB OOM: objects + `Uint8Array` | Objects PASS / **`Uint8Array` FAIL (134.9 MiB)** | **PASS both** (21.9 / 10.4 MiB) | **UNSUPPORTED** |
| 20 ms watchdog interrupt | **PASS (0.137 ms)** | **PASS (0.058 ms)** | **UNSUPPORTED** |
| ES2023+ compliance (`for (const x of)`, `toSorted`, `queueMicrotask`) | **4 FAIL (`260318099.0.4`)** | **All PASS** | 3 PASS / 1 FAIL |
| Build & distribution cost | 11-target C++/CMake/LLVM archive pipeline + allocator patch | **4 pure C files**, any C11 compiler | System framework (Apple only) |

**Why Thin Hermes is the *provisional* default, and E10 profile consistency:**

- Under `LLP 1172` P9 and `LLP 1172.005` E19, the JS VM is strictly optional (`0 B` on declared-source and Rust apps). Apps opting into `app.ts` run real TypeScript and third-party JS SDKs (`LLP 1185.002` D4), where Hermes's 1.47×–2.89× instruction advantage (1.42×–1.70× wall) outweighs the 679 KiB linked iOS size delta over QuickJS-NG `-O3`.
- **E10 profile symmetry (`LLP 1172.006` E10):** Exact's pinned Hermes archive was built `MinSizeRel` (`-Os`), whereas E10 requires the hot path at `-O3` ("Size is not bought with speed"). Step 4 must therefore measure **both** Hermes `MinSizeRel` (`-Os`) and Hermes `-O3` (linked bytes, SDK latency, and `LLP 1047.001` D9 chat replay) beside QuickJS-NG `-O3`; Hermes `MinSizeRel` is kept only as a recorded E10 exception if `-O3` adds material bytes for negligible SDK gain, otherwise `-O3` governs both engines symmetrically.
- **Mandatory prerequisites before Thin Hermes leaves provisional status:**
  1. **`InitHeapSize` clamping (`LLP 1198.000` §4.4):** Configure `withInitHeapSize(std::min(max_heap, 4 MiB))` so limits under 32 MiB take effect.
  2. **Native backing-allocator `ArrayBuffer` cap (settled):** Enforce `MaxHeapSize` across external `ArrayBuffer` backing allocations (including carrier-supplied buffers) inside the native backing allocator in `js/hermes-sys/`—never via JS constructor wrappers, which `structuredClone`, `TextEncoder`, `.slice()`, and captured intrinsics bypass. Verify with the `runOomBuffers` seeded test.
  3. **ES2023+ compliance:** Shim `Array.prototype.toSorted`, `Uint8Array.prototype.toSorted`, and `queueMicrotask` in `js/prelude/`, and test whether `hermesc` block-scoping flags or an upstream Hermes bump fix `for (const x of ...)` closure binding before adding a bundler lowering pass.
  4. **Price the patched-Hermes build pipeline and v1 stateless isolation cost:** Measure rebuild time, archive size, maintenance overhead across all native targets in `js/hermes-sys/`, and v1's per-call stateless isolation overhead (`D3`).

**Explicit reversal criteria (flipping default to QuickJS-NG `-O3`):**

Reverse D5 to QuickJS-NG `-O3` if **either**:
1. The native external-`ArrayBuffer` allocator cap cannot be maintained as a small, clean cumulative-limit patch (or accepted upstream) by Step 3 without rebuilding a growing multi-patch Hermes fork; **or**
2. Step 4's physical iPhone 12 (A14) + mid-range Android real-SDK release matrix (`eval`/`Function` disabled, E17, evaluated under v1's chosen stateless execution model and comparing E10-symmetric `-O3` builds) shows QuickJS-NG `-O3` meets the 100 ms turn / 200 ms interaction bars within **1.35×** of Thin Hermes's wall time while saving **≥ 4 MiB** steady-state footprint against the 20 MB M1 memory bar (`LLP 1172.006` E1).

**Role of QuickJS-NG (`-O3`, complying with `LLP 1172.006` E10):** QuickJS-NG compiles at `-O3` behind the narrow `js/api` `JsEngine` trait strictly as the **W3 interim and hostless CI backend** (`LLP 1177.010` W3/W5). It does not ship as a second production product unless either the reversal criteria trigger or an explicit size-tier surface requests it.

**Permanently rejected — Apple `JavaScriptCore.framework` public C API:** Provides neither a heap limit nor a watchdog interrupt under Apple's public API (`LLP 1198.000` §4.4), violating `LLP 1172.005` E17 and Exact's public-API-only rule (App Review Guideline 2.5.1), while adding an Apple-only engine split with 6.21 ms cold start and 19.81 MiB peak footprint.

### D6. Single-source mixed routing and zero-native-engine web builds

Implementing `LLP 1185.002` D4 cleanly alongside `D3`:

- Mixed Rust + TypeScript apps compute one `RUST_SOURCES` / `TS_SOURCES` routing table in the compiler and emit it into the compiled plan; native and web consume that identical table and refuse any source claimed by both (`LLP 1172.026` §3.2).
- `web/` and `js/runtime/` have zero Cargo dependency edge between them: a web build of a TypeScript or mixed app never fetches Hermes archives, never compiles QuickJS-NG or `js/intl/`, and never links any native host crate (`LLP 1172.011` E1).

## 3. Build order, ceilings, and verification (`LLP 1177.010` W1–W10)

Every fresh piece follows `LLP 1177.010`: a check seen to fail with seeded mutations (`W1`), a source ceiling (`W2`), a fixed interface crate first (`W3`), one thin end-to-end slice (`W4`), deletion of replaced code (`W5`), and a counted cost law at two sizes (`W10`).

- **Step 1 (Extract `fs/`, `process/`, `secrets/`, and `store/raw-sqlite/`):**
  - Extract from exact2 `9c0431fd5` with copy records in `copied/*.toml`: `fs/` (`≤ 3,900` LOC), `process/` (`≤ 1,700` LOC), `secrets/` (`≤ 1,500` LOC implementing `exact_data::secrets::Backend`), and opt-in `store/raw-sqlite/` (`≤ 1,000` LOC over `rusqlite` + `held.rs` + authorizer). Move `storage.d.ts` to `data/storage.d.ts` and move `fs_image` out of Ibex into `data/src/image/`.
  - Migrate `data/host/` off `ibex2` (app FS, `fs_image`, `fs_more`, raw SQLite, `ibex2::grant`) and migrate `contract/cli/src/logic.rs` from `ibex2_sqlite::link()` to `store/raw-sqlite/`. **Only in that same change** (once `data/host` no longer calls `ibex2::grant`) remove `ibex2` from `grants/Cargo.toml` and delete `grants/tests/parity.rs` (P11).
  - Seeded mutations (`W1`): two sessions in one process leaking `home:/`/`bundle:/` roots or `doc:/` handles (targeting the old `set_roots` / `TABLE` globals); one session exhausting its 256 secret leases blocking a sibling session (targeting `data/src/secrets.rs:432–585` `BROKER`); `ENOENT` conflated with permission/lock/pre-unlock errors; Android backup config omitting secret exclusion; `hello` linking any `fs/`/`process/`/`secrets/`/`raw-sqlite` symbol.
- **Step 2 (Fix `js/api/` interface, `W3`):**
  - Define `JsEngine`, v1 stateless one-shot dispatch bound directly to `engine/api::Call` / `Calls::take_calls` / `Reply::Called` / `Engine::deliver`, `CallFailureKind::Unavailable` structured error mapping for containment faults (`MemoryLimitExceeded`, `TurnTimeout`, `ForbiddenGlobal`, `RuntimeError`), fresh-context stateless isolation rules, and the owned/detached binary buffer contract.
- **Step 3 (Implement v1 `js/runtime/`, `js/prelude/`, `js/crypto/`, `js/intl/`, and `js/hermes-sys/`):**
  - Stand up the full v1 stateless conformance and containment suite first over the **QuickJS-NG `-O3` W3 interim backend** (unforgeable `JSMallocFunctions` OOM flag, fresh per-call context isolation, zero external archive dependency), then bring up **Thin Hermes (`js/hermes-sys/`)** with `D5`'s mandatory prerequisites (`InitHeapSize` clamp, native `ArrayBuffer` backing-allocator cap, ES2023+ parity).
  - Qualify `js/intl/` (`BufferProvider` + `icu.postcard` + ECMA-402 option resolution + IANA time zones + `-u-ca-` calendars) as ONE prebuilt catalogue under `LLP 1177.002` with default all-locales and `en-US`-pruned assets.
  - Seeded mutations (`W1`): cross-call module state (`let n = 0; export const f = () => ++n`, `const state = { n: 0 }; export const f = () => ++state.n`, and `export const f = (() => { let n = 0; return () => ++n })()`) returning `2` on the second call; unsettled microtask surviving a stateless turn; JS object OOM past 16 MiB; `Uint8Array` buffer OOM past 16 MiB (including carrier-supplied buffers); spoofed `throw null` / `throw new Error("out of memory")` misclassified as OOM; retained pass-through buffer read after return; `while (true)` surviving past runaway backstop; `eval("1+1")` succeeding in release; prototype mutation persisting across turns; two sessions sharing a crypto `AgentStream`; unguarded forbidden global passing build; `Intl` compact/currency/timezone/calendar/collator divergence across hosts; and `hello` / `notes` / declared-source `shop` linking any `js/` symbol.
  - Counted cost laws (`W10`): 1 engine crossing per call; 0 `icu4x` formatter rebuilds on repeated calls with identical `(locale, options)` at 50 and 500 calls; 0 retained dead VMs after OOM/timeout retirement.
- **Step 4 (Physical-device SDK matrix, E10 `-O3` vs. `MinSizeRel`, `HERMES_ENABLE_INTL=0`, and D5 finalization):**
  - Run the third-party SDK matrix (`zod`, one schema/effect library, one realtime backend client SDK, release build with `eval`/`Function` disabled, under v1's stateless execution model) on a physical iPhone 12 (A14) and mid-range Android phone comparing Thin Hermes (`MinSizeRel` and `-O3`) against QuickJS-NG `-O3`, plus stripped size rows on iOS, Android, Linux, and Windows MSVC (and measure `HERMES_ENABLE_INTL=0` delta + `toLocaleString`/`localeCompare`/`toLocaleUpperCase` parity).
  - Lock Thin Hermes (and its E10 profile) or trigger D5's reversal criteria to QuickJS-NG `-O3`.
  - Phase 2 (stateful actors, stream deltas, `fetch`/`WebSocket`/timers, `W5` collection pass-through) proceeds once `LLP 1177.023` §5.1 lands.
- **Step 5 (Delete `vendor/ibex/`):**
  - Verify zero remaining references across `Cargo.toml`, `contract/cli/`, `apple/tool/src/build/catalogue_inputs.rs`, `copied/contract.toml`, `copied/runner.toml`, `copied/semantics.toml:41` (updating the semantics oracle's `rust` input set to include `fs/`, `secrets/`, `store/raw-sqlite/`, and `js/`), `loop/tables/units.toml`, `loop/tables/units/ibex-sqlite.toml`, `loop/src/table_tests.rs`, `loop/src/hourly/cargo_admission_tests.rs`, `loop/src/hourly/recorded.jsonl`, `loop/src/hourly/dispatcher-baseline.jsonl`, `pieces.toml`, `owners.toml`, `loop/tables/privacy-exemptions.toml`, and stale ibex2 reference comments (`grants/src/local.rs:22`, `runner/src/grants.rs:1,78`, `runner/src/device.rs:9`, `runner/src/hardened.rs:10`, `host/web/documents-glue.js:263,331`).
  - Delete `vendor/ibex/` (~70,468 lines removed) and pass `scripts/gate`.

## 4. Pay-for-what-you-use cost table (P9)

| Capability | Unused app (`hello`, `notes`, declared-source `shop`) | App reaching capability (measured `aarch64-apple-ios` stripped deltas; `LLP 1198.000` §4–§5) |
|---|---|---|
| `js/hermes/` (Thin Hermes, provisional default) | 0 B, 0 threads, 0 heap | **+1,408.7 KiB** (`MinSizeRel`, `INTL=OFF`) / **+1,523.5 KiB** (`INTL=ON`) / **+1,664.0 KiB** (`-O3`), 1 lazy module thread, **5.36–5.81 MiB** v1 fresh-context peak (`9.09–9.70 MiB` warm) |
| `js/runtime/` (QuickJS-NG `-O3`, W3 interim / reversal candidate) | 0 B, 0 threads, 0 heap | **+952.3 KiB**, 1 lazy module thread, **6.38–7.97 MiB** v1 fresh-context peak on real SDKs (**+2.23 MiB** warm retained) |
| `js/intl/` base (`BufferProvider` + `icu.postcard` incl. `-u-ca-` calendars & tz) | 0 B | **+255.1 KiB** `__text` (+1,426.7 KiB `size` total incl. 1,020.0 KiB `chrono-tz` static tables) + **1,075.0 KiB** all-locales or **63.9 KiB** `en-US`-pruned `icu.postcard` |
| `js/intl-collator/` (`icu-collator.postcard` + opt-in crate) | 0 B | **+64.6 KiB** `size` code delta + **1,072.1 KiB** all-locales or **210.8 KiB** `en-US`-pruned `icu-collator.postcard` (linked only on `Collator` / `localeCompare` reach) |
| `fs/` (`exact-fs`) | 0 B | Linked only when `storage.fs` or chosen documents are granted |
| `process/` (`exact-process`) | 0 B | Desktop only; linked only on process grants |
| `secrets/` (`exact-secrets`) | 0 B | Linked only when `secrets` are declared |
| `store/raw-sqlite/` | 0 B | Opt-in only; linked only when raw `sqlite` grant is declared |

## 5. Not proposed

- **Maintaining a general-purpose JS runtime SDK inside `vendor/`.** `exact3` owns narrow single-purpose crates over `engine/api`, `loader/`, `store/`, `data/`, `fs/`, and `secrets/`.
- **Using private Apple `JavaScriptCore` SPIs** (`JSContextGroupSetMemoryLimit` or private terminate hooks). Forbidden by Exact's Apple public-API-only policy.
- **Running TypeScript on the UI thread or the engine owner thread.** Violates `LLP 1172.005` E4, E7, E8, and `LLP 1177.023` D1.
- **Forking a second call envelope or admitting stateful streams before `LLP 1177.023` §5.1.** v1 binds directly to `engine/api::Call` and `Reply::Called`.
- **Two `icu4x` link configurations (`compiled_data` vs. `BufferProvider`) or a second `secrets` trait.** Violates `LLP 1172.006` E8 and P11.
- **Linking raw `storage.sqlite` into the base JS runtime.** Reactive local data uses `LLP 1172.026` collections; `store/raw-sqlite/` is opt-in only (`D2`).

## 6. Settled and open questions

**Settled:**
1. **External `ArrayBuffer` containment (`D5`):** Enforce inside the native backing allocator (including carrier-supplied / imported buffers), never via JS constructor wrappers.
2. **`HERMES_ENABLE_INTL=0` (`D4`):** Defer and credit 0 KiB until Step 4 measures both linked bytes and parity across `toLocaleString`, `localeCompare`, and `toLocaleUpperCase`.
3. **Raw `storage.sqlite` (`D2`):** Keep outside `js/runtime/` as opt-in `store/raw-sqlite/` over `rusqlite` directly, distinct from `store/sqlite/`'s KV byte store.
4. **Locale pruning (`D4`):** Uniform `BufferProvider` + `icu.postcard` asset; default all world locales with full CLDR calendars reachable via `-u-ca-` extensions and IANA time zones (**1,075.0 KiB** uncompressed), pruned automatically to **63.9 KiB** (`en-US` + `gregory`) when `app.json` declares `locales`.
5. **`for (const x of ...)` closure binding in Hermes (`D5`):** Closed natively via `hermesc -Xes6-block-scoping` + `withES6BlockScoping(true)` with zero bundler lowering pass (`exact-js-hermes` seeded tests).
6. **External `ArrayBuffer` containment patch (`D5`):** Implemented as a 45-line two-file cumulative external-memory cap in `js/hermes-sys/patches/external-memory-cap.patch` covering both JS-allocated and carrier-supplied `ArrayBuffer` backing stores.

**Open (resolved when online mobile hardware runs Step 4):**
1. **D5 final engine & E10 profile lock:** On Apple Silicon macOS under v1 fresh-context isolation, Thin Hermes `MinSizeRel` (`-Os`) leads QuickJS-NG `-O3` by **1.42×–1.99×** across `zod@4.6.7`, `effect@4.0.5`, and `convex@1.49.0` at lower v1 peak RAM (`5.36–5.81 MiB` vs. `6.38–7.97 MiB`), while `-O3` adds +255.3 KiB iOS for 0–4% gain (`LLP 1198.000` §5.2). Confirming those ratios and memory margins on physical iPhone 12 (A14) and mid-range Android devices locks Thin Hermes (`MinSizeRel` E10 exception) or triggers D5's reversal criteria.
