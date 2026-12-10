# LLP 1247: TigerStyle rewrite candidates in Exact 3

**Type:** Research
**Status:** Revised
**Systems:** `android/hybrid/`, `loader/`, `web/`, `toolchain/`, `gpu/ring/`, `engine/core/`, `engine/worker/`, `store/`, `delivery/`
**Related:** LLP 1172, LLP 1172.000, LLP 1172.001, LLP 1172.005, LLP 1172.011, LLP 1172.026.004.002.003, LLP 1177.010, LLP 1186, LLP 1190, LLP 1207, LLP 1208, LLP 1232.000, LLP 1232.002, LLP 1240.001, LLP 1241, LLP 1242, LLP 1243, LLP 1244, LLP 1246.000, LLP 1247.000, LLP 1247.001, LLP 1247.002, LLP 1247.003
**Scope:** Repository-wide source audit and shipping-caller reachability check on 2026-12-10 at `5ad2a8ffdc753455583e67411e9fb18c69fd1641`. Rewrite candidates, sub-RFC selection, and keep-or-withdraw bars.
**Source:** [TigerStyle](https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/TIGER_STYLE.md)

## Summary

Ranking TigerStyle candidates by **shipping-caller reachability** and **verified failure cost** rather than local API shape changes the priority order.

1. **`android/hybrid/` host and presentation seam (`LLP 1247.000`) — #1 candidate.** Rust calls `engine.acknowledge` inside `take_delta` before Kotlin applies the delta on the UI thread, switching off `CoreEngine`'s one-in-flight `HostPublication.flight` coalescing on Android's Beta host (`apps/shop`, `apps/notes`, `apps/plant-life` HUD). Compounding gaps live on the same seam: non-transactional `encode_delta` caches, unguarded `Scene.kt` decode with no single-retry recovery or torn-scene reset, `onDestroy` executor races, and unchecked JNI exceptions in `JniMeasure::measure`. `android/session` already defines the one-in-flight loan and settlement protocol.
2. **`loader/` HTTP request coordination (`LLP 1247.001`) — #2 candidate.** Shared across iOS (`apple/` via `Loaded`) and Android (`android/hybrid/` via `Loader`), pure `#![no_std]` + `#![forbid(unsafe_code)]`, with an existing deterministic `Faults` transport. Source inspection shows an unbounded monotonic `Loaded::refused` vector on Apple sessions never pruned by `forget_turns`, implicit boolean lifecycle state in `WireGroup`, and no multi-seed deterministic fault simulation checking paired invariants across `groups ↔ wire_index ↔ ready`.
3. **`web/` emitted request retirement (`LLP 1247.002`) — #3 candidate.** The earlier web candidate misdiagnosed `snapshot()` and `land()` (which scale with compile-time declarations, not runtime records) and proposed an async drain that violates `P11` turn parity. The real unbounded growth in shipped release web pages is `book` (`new Map()` in `web/src/mutation.js`): completed and cancelled requests remain in `book` forever even in release builds (where no external capability observer exists), and `release()` scans every entry on every subsequent turn. Deleting retired entries from `book` in release builds bounds retained memory and per-turn scan work while keeping `platformEntry` safe and respecting web byte ratchets (`P9`).
4. **`toolchain/src/trust_publish_origin.rs` linear installer extraction & two-axis cut matrix (`LLP 1247.003`) — #4 candidate.** Device-side `delivery/src/{store,boot}.rs` already has explicit `BootStage`, `flock` TOCTOU validation, and concurrency fault tests; `store/file-host/src/native` already has fixed-slot heads, bounded retirement, an independent Format 2 reader, and an exhaustive first-and-second-cut explorer. By contrast, `toolchain/src/trust_publish_origin.rs` is at 1,498 / 1,500 lines and its `install_inner` path has only one `install_with_sync_hook` fault test. Extracting `install_inner` cleanly into `trust_publish_install.rs` and driving a two-axis (crash-image snapshots + error-return injection) every-cut matrix hardens Beta's signed origin publisher without replacing linear POSIX steps with an interpreter.

The other earlier candidates do not warrant rewrite sub-RFCs:

- **`gpu/ring/ring.mjs`** is strictly 1-in-flight on its shipping caller (`game/web/worker.mjs` serializes on one promise chain and awaits `drain()` after every submit; `game/web/assets.mjs` polls each upload to quiescence). Rewriting the ring driver risks the 40 KB gzip bar, 2,000-draw CPU budget, and exact 8-allocation steady-frame law for an unreachable backlog. At most a small local admission cap and caller assertion are warranted if a shipping caller ever queues.
- **`engine/worker/` and `engine/core/`**: `exact-engine-worker` is linked only by `android/session` (the `hello` size-ratchet host, which rejects capability work); `CoreSession::turn_async` has no production caller, and folding sync/stepped drivers threatens `P9` (`1190/hello-bytes`). A differential test between `turn` and `turn_async` checks `P11` without rewriting `engine/core`.
- **`web/` rollback journal and async drain**: `snapshot()` shallow-copies declared slots/resources/mutations ($O(\text{declarations})$), queues are capped at 64, and yielding mid-`land()` breaks `P11` cross-host interleaving.
- **`store/file-host/src/native/` and `delivery/src/{store,boot}.rs`**: already carry strong invariants and fault/cut checks; defer any state rewrite unless a concrete missing cut or illegal transition is demonstrated.

## 1. What the audit measures

TigerStyle puts correctness first, favors explicit state machines and static/bounded resource limits, reserves and reuses hot-path buffers, and pairs assertions across both ends of a boundary. In Exact, this means one owner per transition, explicit backpressure or refusal when capacity is exhausted, zero unbounded per-request or per-turn retention, and deterministic fault/schedule tests that prove every claimed invariant.

Exact already encodes most of this discipline in `P1`, `P2`, `P9`, `P11`, `P12`, `P13`, `P14`, and `LLP 1177.010` (`W1`, `W2`, `W10`). A TigerStyle rewrite earns its place only when four conditions hold together:

1. **Shipping-caller reachability.** A Beta app or shipping host (`apps/shop`, `apps/notes`, `apps/plant-life`, `apps/vector-swarm`, or the Beta release publisher) actually executes the boundary and can trigger the defect or unbounded growth.
2. **Concrete source-verified defect or unbounded growth.** Not merely long functions or stylistic duplication on already-pinned oracles.
3. **Budget compatibility.** The change preserves `P9` byte/launch ratchets, `P11` cross-host semantics, `P12` session-scoped state, and the 1,500-line file cap.
4. **Reversible keep-or-withdraw bar.** Every sub-RFC specifies a hostless deterministic test or measurement bar; if the implementation is slower, larger against ratchets, more complex, or fails its bar, it is withdrawn rather than landed.

## 2. Sub-RFC candidates in priority order

### 2.1 `android/hybrid/` host, presentation acknowledgement, and queue bounds (`LLP 1247.000`)

**Observed.** `Session::take_delta` applies the engine revision to `self.snapshot`, immediately calls `self.engine.acknowledge(ack)` before Kotlin sees the bytes, mutates incremental encoder caches (`sent_nodes`, `sent_children`, `prev_inert`, `prev_quiet`, `tier2_delta`), and hands the delta to `ExactActivity.drainOwner`, which dispatches `runOnUiThread { scene.applyDelta(delta) }`. Meanwhile:

- `CoreEngine`'s `HostPublication.flight` (`engine/core/src/scene_delta_host.rs:41-47`) withholds the next revision and coalesces changes only while a revision is unacknowledged. Eager acknowledgement turns that 1-in-flight bound off.
- `ExactActivity.owner` is an unbounded `Executors.newSingleThreadExecutor` (`ExactActivity.kt:42`), reached from 20+ `owner.execute` sites, and every delta posts a separate `runOnUiThread` task.
- `SceneState.applyDelta` (`Scene.kt:295-774`) decodes raw `ByteBuffer` reads with crashing `check(...)` guards (`:367`, `:493`) and has no refusal path back to Rust.
- `onDestroy()` calls `owner.shutdown()` while pending UI/animation callbacks can still call `owner.execute`, and `JniMeasure::measure` (`android/hybrid/src/jni.rs:260-303`) invokes Java without checking `raw::exception_pending(env)`.
- `android/session/src/session.rs:173-244` already implements the ticketed one-in-flight `Loan`, presentation acknowledgement, and refusal-to-whole recovery protocol.

**Sub-RFC direction (`LLP 1247.000`).** Adopt the `android/session` one-in-flight loan and settlement model on `android/hybrid`: hold one in-flight revision until Kotlin finishes `applyDelta` directly on the UI thread, expose a three-way drain outcome (`DELTA` / `WITHHELD` / `IDLE`) so `ExactFieldHost`, `onScrollReport`, and `reportFullyDrawn` preserve delta-before-completion ordering, reset torn `SceneState` on decode failure with at most one whole-snapshot recovery before failing loudly (`P13`), wrap owner dispatch in a lossless coalescing/teardown-safe `OwnerGate` (never dropping HTTP completions, field edits, or `onSaveInstanceState`), and guard JNI exceptions in `JniMeasure::measure`. Verify with hostless deterministic tests for stalled UI apply, multi-turn coalescing, refusal -> whole-snapshot recovery, `exact_native` in-flight inputs, and fake-`JNIEnv` exception handling.

### 2.2 `loader/` bounded refusal history, paired invariants, and deterministic simulation (`LLP 1247.001`)

**Observed.** `exact-loader` (`loader/src/core.rs`, `loader/src/loaded.rs`) coordinates HTTP requests, RFC 9111 caching, coalescing, cancellation, suspension, and body ceilings for `apple/` (`Loaded`) and `android/hybrid/` (`Loader`). Source audit reveals:

- `Loaded::refused` (`loader/src/loaded.rs:127-141`, `:183-186`) pushes a `Turn` on every refused delivery on Apple sessions, and `forget_turns` delegates to `self.engine.forget_turns(...)` without pruning `self.refused`—a monotonic memory leak.
- `WireGroup` encodes its lifecycle via implicit boolean combinations (`answer: Option<...>`, `remembered: bool`) with no paired invariant checker across `groups ↔ wire_index ↔ ready` and no multi-seed randomized fault simulation over `loader/src/faults.rs`.

*(Note: independent loader capacity caps, silent `pump_ready` truncation, and changing `LLP 1240.001` newest-wins forced-`GET` ownership are out of scope because the engine already bounds outstanding work cross-host under `P11`, silent pump truncation would strand work without a host wake, and newest-wins forced `GET` is an explicit `LLP 1240.001` freshness rule.)*

**Sub-RFC direction (`LLP 1247.001`).** Keep public contracts and `#![no_std]` + `#![forbid(unsafe_code)]`. Fix `Loaded::forget_turns` to prune `self.refused` to $O(1)$ while preserving `Engine::forget_turns`'s keep-newest contract (`refused_history.rs`), replace implicit `WireGroup` phase fields with an explicit `GroupPhase` enum, add zero-release-cost `assert_invariants()` checks across `groups ↔ wire_index ↔ ready`, and add a multi-seed deterministic simulation suite over `loader/src/faults.rs`. Hold all `apple/ledger.toml` `rust:exact_loader` ceilings (`hello <= 1024 B`, `images <= 10240 B`, `notes <= 20480 B`).

### 2.3 `web/` emitted request retirement and bounded live book (`LLP 1247.002`)

**Observed.** In the shipped web runtime (`web/src/mutation.js:20-29`, `web/src/route_requests.rs:444-448`, `web/src/viewport_rows.rs:554`), every issued request capability is inserted into `book` (`new Map()`), marked `Consumed` or `Cancelled` on completion/abort, and **never deleted**. Release builds (`web/src/mutation.rs:579-589`) strip the diagnostic arrays (`capabilities`, `work`, `cancelled`, `deliveries`) and emit no `r.exact` observer, yet still retain every completed/cancelled entry in `book` forever and scan every entry in `release()` on every subsequent turn. (`web/src/resource.js` is test-only.)

**Sub-RFC direction (`LLP 1247.002`).** In release builds (`!development`), delete entries from `book` immediately upon leaving `Pending` (`release()`, `deliver()`, `pagehide`, `platformRetire`, `startupAccepts`) while keeping the `entry.status==='Pending'` guard so `platformEntry` on viewport-row pages is never touched and keeping development builds untouched for `r.exact` and `P14` redelivery tests. Verify `book.size` and `release()` scan work stay strictly $O(\text{live})$ and hold every `web/ratchets/*.toml` ceiling with zero ratchet bumps (`P9`).

### 2.4 `toolchain/src/trust_publish_origin.rs` linear extraction and two-axis cut matrix (`LLP 1247.003`)

**Observed.** `toolchain/src/trust_publish_origin.rs` is at 1,498 / 1,500 lines and `PreparedOriginTrust::install_inner` (`:1172-1405`) has only one `install_with_sync_hook` unit test (`trust_publish_origin_tests.rs:10`).

**Sub-RFC direction (`LLP 1247.003`).** Extract `PreparedOriginTrust::install` and its helpers cleanly into `toolchain/src/trust_publish_install.rs` as direct, linear POSIX functions (no step interpreter) with a zero-release-cost `#[cfg(test)]` durable-op observer/fault hook. Drive a two-axis every-cut matrix across fresh v1, same-root vN update, root rotation, and timestamp removal testing both real crash-image snapshots (no `Drop`, verifying consumer admissibility, monotonic floor refusal once on-disk floor advances, and clean retry convergence) and error-return cuts.

## 3. Deferred and skipped candidates

| Candidate | Reason for skipping / deferring | Minimum direct follow-up (no rewrite sub-RFC) |
|---|---|---|
| `gpu/ring/ring.mjs` (former §2.1) | Shipping caller (`game/web/worker.mjs`, `game/web/assets.mjs`) is strictly 1-in-flight; full rewrite threatens 40 KB gzip bar, 2,000-draw CPU budget, and exact 8-allocation steady-frame law. | If any shipping caller later queues past 1, add a small constant waiting cap + caller assertion. |
| `engine/worker/` (former §2.3a) | Linked only by `android/session` (`android/hello`), which rejects capability work (`session.rs:160-161`). Beta Android traffic uses `android/hybrid`, addressed in `LLP 1247.000`. | Revisit only if a shipping host adopts `exact-engine-worker` with capability traffic. |
| `engine/core/` sync vs. stepped drivers (former §2.3b) | `CoreSession::turn_async` has no production caller; unifying drivers risks `P9` (`1190/hello-bytes`) on `hello`. | Add a hostless differential test comparing `turn` and `turn_async` on identical traces (no refactor). |
| `web/` rollback journal & async `land()` (former §2.4) | `snapshot()` shallow-copies compile-time declarations ($O(\text{declarations})$), not runtime records; async drain breaks `P11` turn interleaving; journal bloats Brotli bytes (`P9`). | Replaced by `LLP 1247.002` (request retirement). |
| `store/file-host/src/native/` (former §2.5) | Already Exact 3's most TigerStyle-hardened crate: fixed-slot heads, bounded retirement (`4` files / `16 MiB`), independent reader, 15+ W1 seeds, exhaustive first-and-second-cut explorer. | Defer unless a concrete missing cut or illegal open transition is demonstrated. |
| `delivery/src/{store,boot}.rs` (former §2.6b) | Already has explicit `BootStage`, `flock` TOCTOU rechecks, 85 seed patches, and concurrency tests (`store_tests.rs`). | Optionally add a check-only activation cut enumeration later without rewriting `store.rs`/`boot.rs`. |
| `store/web-host/{owner,session}.mjs` | Real unbounded `pending`/`waiting` queues and dense async pump flags on Web Notes OPFS path, but already has an owner explorer and lower immediate urgency than `android/hybrid`, `loader/`, and `web/`. | Revisit if Web Notes qualification shows lease or queue pressure. |

## 4. Keep-or-withdraw discipline

Each of `LLP 1247.000`–`LLP 1247.003` is implemented on its own clean branch, verified by `scripts/gate` plus its sub-RFC's W1 negative controls and measurements, and judged strictly on evidence:

- **Land** if every invariant and W1 seeded failure holds, existing ratchets (`P9`, line caps, performance/allocation laws) are held or improved, and the resulting code is clearer and demonstrably safer than before.
- **Withdraw** (revert/abandon the branch and mark the sub-RFC `Withdrawn` with measured reasons) if the rewrite regresses ratchets, complicates the seam, introduces subtle semantic drift, or fails to show a clear net win.
