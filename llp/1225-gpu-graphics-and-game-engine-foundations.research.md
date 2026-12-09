# LLP 1225: GPU, graphics, and game engine foundations — current state and structural issues

**Type:** Research
**Status:** Active, 2026-12-07
**Systems:** `gpu/`, `game/`, `apple/world/`, `apple/tool/`, `android/shell/`, `android/hybrid/`, `android/tool/`, `apps/plant-life/`, `apps/chronobounce/`, `loop/tables/units/`, `pieces.toml`
**Related:** LLP 0000, LLP 1172, LLP 1177.010, LLP 1183, LLP 1183.011, LLP 1183.012, LLP 1183.014, LLP 1187, LLP 1188, LLP 1189, LLP 1190, LLP 1207, LLP 1209.004, LLP 1221, LLP 1221.000, LLP 1224, LLP 1224.000
**Scope:** Empirical post-convergence audit of Exact 3's graphics (`gpu/`), game engine (`game/`), shader baking/verification, and cross-platform embedded-world hosting (`apple/world`, `apple/tool`, `android/shell`, `android/hybrid`, `game/web`, `game/native`, `apps/plant-life`, `apps/chronobounce`) at `85e758be2`, framing the sub-RFC series `LLP 1225.000`–`LLP 1225.004`.

## Summary

Following `LLP 1221.000` and `LLP 1224.000`, Exact 3's core GPU and game foundation is proven across Web, iOS, and Android:

- **Thin, `wgpu`-free device ABI (`gpu/device`):** `7,854` total `.rs` lines (including `2,147` under `tests/`) defining handles, render/compute passes, `DrawIndirect`/`DrawIndexedIndirect`, compressed format vocabulary (ASTC 4×4/8×8 and BC7 enums, though native Metal/Vulkan admission currently refuses compression grants and browser games open devices without optional features), MSAA 2×/4×, `ShaderF16`, `TimestampQueries`, `FramebufferFetch`, `TransientAttachments`, `DeviceLost { generation }`, surface lifecycle, and pacing.
- **Native shipping executors free of runtime `wgpu`/`naga`:** `gpu/metal` (`19,780` `.rs` lines), `gpu/vulkan` (`43,492` `.rs` lines), and `gpu/d3d12` (`11,191` `.rs` lines) talk directly to OS APIs; `exact-gpu-wgpu` (`9,382` `.rs` lines) is strictly a dev-dependency oracle on native backends. Browser games ship over `gpu/ring` (`34,604 B` gzip total, `14.54 µs` steady median in the latest recorded benchmark) rather than `gpu/web` (`192,656 B` gzip, `24.81 µs` steady median).
- **Zero-warning shipping crates:** `RUSTFLAGS="-D warnings"` passes cleanly across the `gpu/` library workspace, `exact-gpu-metal` and `exact-apple-world` on macOS and iOS (including `--cfg exact_baked_shaders`), 21 core `game/` crates on Linux, and `exact-game-native --no-default-features`.
- **Proven embedded Contract + 3D world convergence:** `apps/plant-life` runs on Web, iOS, and Android (with `3,036,704 B` stripped `libexact_surface.so`, `590,419 B` Vulkan shader bundle, `81 ms` Activity display / `87 ms` UI `reportFullyDrawn` — distinct from world `FirstPicture` — while UI-only `apps/hello` links `0 B` of `gpu/` or `game/`).

A deeper source and verification audit at `85e758be2` exposed **ten concrete structural defects and live bugs (F1–F10)** at the seams above `gpu/device` — including broken verification suites, shader-bundle integrity and coverage holes, a live P9 leak in Android `libexact_surface.so`, live Web HUD clock/projection bugs and an async mount leak, missing Apple release artifact admission, a non-compilable `apps/chronobounce` world declaration, and mobile host backpressure/input/FFI bugs.

## 1. Empirical Baseline (`85e758be2`)

| Subsystem | Scope | Measured Footprint |
|---|---|---|
| `gpu/` workspace (`12` members) | `device`, `manifest`, `bake`, `metal`, `vulkan`, `d3d12`, `wgpu`, `painter`, `web`, `ring/fixture`, etc. | `106,368` physical `.rs` lines across all tracked paths (`43,912 / 43,924` counted source lines in `pieces.toml`); `133` lockfile entries |
| `game/` workspace (`86` members incl. `apple/world`, `android/shell`) | `core`, `render-core`, `2d`, `3d`, `post`, `scene`, `physics/*`, `audio`, `asset*`, `host*`, `session`, `native`, `web`, `android*`, `13` fixtures | `235,771` `src/` lines + `307,056` `tests/` lines (`158,785 / 159,697` counted source lines in umbrella `game` piece, `912` headroom; `13` fixtures hold `38,139` physical / `20,229` counted lines); `359` lockfile entries |
| Root vs. `gpu/` vs. `game/` lockfiles | `Cargo.lock` (`668`), `game/Cargo.lock` (`359`), `gpu/Cargo.lock` (`133`) | `53` shared crate names differ across the complete version sets of the three lockfiles |
| `gpu/ring/` checked-in benchmark traces | `10` raw trace JSON files cited by `gpu/ring/measurement-blocks.md` | `24,142,941 B` out of `27,869,456 B` under `gpu/ring/` |
| Android `plant-life` `libexact_surface.so` | Stripped `3,036,704 B` (`2,021,582 B` pre-strip sized symbols) | Live constructor roots pull `exact_game_greybox` (`16,756 B` pre-strip symbols) and `exact_game_drift` (`11,580 B` pre-strip symbols) into `apps/plant-life` |

## 2. Structural Findings (F1–F10)

### F1. Broken GPU/Game hourly verification boundary and `gpu/painter` handle-range overflow

1. **Stale census paths break `engine-gpu-format` and `engine-game-check-hourly`:**
   `gpu/vulkan/tests/support/corpus.rs:8` (`../../../census/fixtures/drift-vulkan.rs`) and `gpu/vulkan/tests/support/probe_models.rs:41-44` (`../../../census/fixtures/vulkan-validation.rs`, `../../../census/tests/native/depth_probe.wgsl`) still point to the pre-move `census/` directory instead of `../../../game/tools/gpu-census/...`. Both `loop/tables/units/engine-gpu-format.toml` and `loop/tables/units/engine-game-check-hourly.toml` (via `game/scripts/check:26`) exit nonzero on `cargo fmt --all -- --check` (which also reports **16 drifted files** in `game/` and `android/shell/`), preventing `game/scripts/check` from ever reaching clippy or workspace tests.
2. **Painter handle-range overflow (`gpu/painter/src/gpu.rs:383-395,490-495`, `resources.rs:51-55,74-82`):**
   `Painter` accepts an arbitrary starting handle index, adds resource offsets without bounds checking, and saturates the base on retirement — risking overflow or handle reuse near `u32::MAX`.

### F2. Shader-bundle integrity, coverage, and cross-host baking defects

1. **Two Android worlds fail their own verifier & Darwin cannot bake `plant-life` Vulkan:**
   In `android/hybrid/build.sh:51-53,199-212`, selecting `drift` or `greybox` runs `game/android/examples/bake_shaders.rs:25-35`, which writes **both** `drift.shaders` and `greybox.shaders` into `$stage/assets/`; `android/tool/src/hybrid_verify.rs:483-496` then rejects the sibling `.shaders` entry. Separately, `game/fixtures/plant-life/examples/bake_shaders.rs:24-55` accepts `vulkan` only on Linux (failing on macOS build hosts), and `android/hybrid/build.sh:201-203` pipes `bake_shaders` through `sed` under POSIX `/bin/sh`, masking non-zero bake exit codes.
2. **Incomplete 8-frame probe & mismatched renderer capabilities:**
   Both bakers (`game/fixtures/plant-life/examples/bake_shaders.rs:58-148`, `game/android/tests/hosted/bake.rs:92-128`) harvest shaders by running 8 scripted frames, discarding scripted admission errors, ignoring `CreateComputePipeline`, and building the selection table on a target-capability `Renderer` while probing modules on a default-capability `Renderer` (`contract_hud.rs:850-863`). Neither baker calls `Renderer::materialize_pipelines` (`game/render-core/src/keyed.rs:11-17`), and no verifier checks that every `ShaderKeys` entry is covered by the manifest.
3. **Manifest pin excludes the `EXGSKEY1` selection table & split verifiers leave blind spots:**
   - `EXACT_VULKAN_MANIFEST_SHA256` (`gpu/vulkan/src/host.rs:4-45`, `bake_shaders.rs:160-174`) hashes only the manifest suffix, excluding `EXGSKEY1`. Because baked runtime lookup (`game/render-core/src/keys.rs:179-201`) uses the table's key without re-hashing source, swapping two keys preserves a pinned manifest while selecting the wrong shader.
   - `game/android/examples/bake_shaders.rs:41-55` compares `ShaderKeys` against the game's table and decodes the Vulkan manifest **without running `spirv-val`**. Conversely, `game/fixtures/plant-life/examples/bake_shaders.rs:185-240` runs an unpinned `spirv-val` on modules but skips `ShaderKeys` decoding by raw byte lengths (missing UTF-8, ordering, uniqueness, and game-table validation).
   - Three copies of `EXGSKEY1` parsing exist (`game/render-core/src/keys.rs:133-164`, `game/fixtures/plant-life/examples/bake_shaders.rs:185-208`, `android/tool/src/game.rs:546-559`).
   - `gpu/vulkan/src/host.rs:4-45` supports only one compile-time `EXACT_VULKAN_MANIFEST_SHA256` pin per `libexact_surface.so` (falling back to `gpu/vulkan/baked-shaders.txt` when unset), constraining multi-world packaging.

### F3. Android per-app P9 leak, Apple-typed world entries, and silent non-default `worlds` drops

1. **Live P9 leak in `libexact_surface.so` (`game/android/surface/Cargo.toml:15-25`, `src/lib.rs:16-36`):**
   `exact-game-drift` and `exact-game-greybox` are unconditional dependencies whose constructors are live roots in `InTree::GAMES` even on `--features plant-life`, so the linker cannot strip them from `apps/plant-life`'s `libexact_surface.so`. In addition, `android/hybrid/build.sh:185-188,213-225` builds into shared Cargo target outputs before copying to private staging.
2. **Apple-typed world entry (`game/fixtures/plant-life/Cargo.toml:26-27`, `contract_hud.rs:894-908`):**
   `exact-game-plant-life` depends on `exact-apple-world` on every non-wasm target (including Android), and Android bypasses it via a closure in `game/android/surface/src/lib.rs`.
3. **Hardcoded world lists & silent drops (`P13`):**
   Six sites hardcode world crate names (`game/android/surface/Cargo.toml`, `game/android/surface/src/lib.rs`, `android/hybrid/build.sh:51-53,200-209`, `android/tool/src/hybrid_verify.rs:114-168`, `android/tool/src/game.rs:291,344-361`, `game/android/examples/bake_shaders.rs:30,44`). Meanwhile, `android/hybrid/build.sh:42` and `android/tool/src/hybrid_verify.rs:192-197` read only `worlds.world`, silently treating any other `worlds` key as a non-world app.
4. **False-green `apps/chronobounce` declaration (`apps/chronobounce/app.json:6-8`, `apple/tool/src/build/world.rs:665-690`):**
   `apps/chronobounce/app.json` declares `"worlds": {"world": "chronobounce"}`, and `apple/tool/src/build/world.rs` asserts only that generated Rust text contains `"world" => chronobounce::apple_world` without compiling it. `game/fixtures/chronobounce` exports neither `apple_world` nor an Android hosted entry, so `apps/chronobounce` cannot compile on iOS and is refused on Android.

### F4. Apple world build hardcoding, flag-clobber hazard, and missing release admission parity

1. **`RUSTFLAGS` clobber & raw control-char literal (`apple/tool/src/build/world.rs:473-489`):**
   `build_archive` correctly separates `CARGO_ENCODED_RUSTFLAGS` with ASCII `0x1F` (written as a raw control byte rather than `'\u{1f}'`), **not** a space — however, unconditionally setting `CARGO_ENCODED_RUSTFLAGS` causes Cargo to ignore any parent `RUSTFLAGS` (such as path remapping or link args) unless merged.
2. **Hardcoded `exact-game-plant-life` Metal bake (`apple/tool/src/build/world.rs:172-199`) & unsafe filename derivation (`171-176`):**
   `bake_world_shaders` skips every package other than `exact-game-plant-life`, while still passing `--cfg=exact_baked_shaders`. A future rendered world would mount with `shaders: None` and fail on missing baked modules, whereas a shaderless world should succeed cleanly. Surface labels are also used directly as output filenames after checking only non-emptiness.
3. **Missing release artifact admission (`apple/tool/src/build/world.rs:382-450`):**
   `apple/tool/tests/plant_life_world.rs` (an ignored simulator test) scans the final binary, but the normal release build in `build_archive`/`isolate_symbols` performs:
   - No pre-embed verification of `EXGSKEY1` + `EXMTLMNF` (outer file version 3, inner manifest ABI version 5) including explicit target equality (`ios` vs. `ios-sim` vs. `macos`) and key-to-manifest coverage.
   - No pre-`ld -r` local+global `nm` audit on the Cargo-reported unstripped `.a` archive for `naga::`/`4naga`/`libnaga` or `#[development_only]` commands (with the five `LLP 1183.012 V12` refusal-guard exceptions), and no pre-embed WGSL marker scan.
   - `verify_isolated_exports` checks only a `_exact_world_*` prefix, accepting an empty export table or unexpected/missing `_exact_world_*` ABI symbols.
4. **Unwired non-default surface name (`apple/world/swift/WorldView.swift:58,124-139`, `apple/swift/ApplierApply.swift:743`):**
   `WorldView.surfaceName` defaults to `"world"` with no production assignment from the declared surface name.

### F5. Live Web Contract HUD bugs, `--development` default, and async startup leak

1. **Live gameplay & HUD divergences between Web and mobile (`apps/plant-life/web/build.mjs:59-84`, `world-bridge.mjs:7-119`, `contract_hud.rs:52-522`):**
   - **2× clock bug:** `apps/plant-life/app.contract:272` ("Away +1h") sends `away 3600`. Rust runs at `30 Hz` (`108,000` ticks, clamped); JS `parseContractCommand` multiplies by `60` (`216,000` ticks = 2 hours, uncapped).
   - **Divergent HUD projection:** JS `world-bridge.mjs:7` lists rarity index 3 as `Epic` (Rust `Legendary`, missing `Divine`), emits `HH:00` instead of minutes, uses `s.carried` instead of current order crop count, clamps bag pagination differently, accepts trailing tokens (`buy 0 extra`), and drops `jump`.
   - **Mobile toast & per-frame work:** Mobile adapters always pass an empty note (`""`) into `hud_json_from_sim` despite `app.contract` declaring a toast, and `apple/world/src/rendered.rs:166-169` re-sorts/formats the entire bag every rendered frame before comparing JSON.
2. **Release-hostile Web build (`apps/plant-life/web/build.mjs:32-44`):**
   Always passes `--development` (bypassing `--release` and `game/web/build.mjs`'s delivery scans) and recursively copies `dist` into `<out>/world` without cleaning stale dev artifacts first.
3. **Async mount-close leak (`apps/plant-life/web/build.mjs:87-152`, `world-bridge.mjs:158-205`):**
   Closing a Web world while dynamic `import()` or async `open()` is in flight leaks the resolved handle (zero `close()` calls on the underlying worker/audio/listeners), and reusing a view ID allows a stale open to mark a replacement mount ready.

### F6. Android command backpressure overflow and silent message loss

In `android/shell/src/post.rs:7-8,31-55` and `game/android/src/pump.rs:599-617`, `PostInbox` bounds ordinary pushes at `128`, but draining the queue, allowing concurrent refills, and reinserting unsent items via unchecked `push_front` can exceed `128`. At the UI boundary (`ExactWorldSurface.java:110-112`, `ExactWorldHost.kt:54-57`, `ExactActivity.kt:635`), Kotlin discards the `Boolean` refusal after the Contract message was already consumed, silently losing user commands.

### F7. Apple host input, anchor, safe-area, pressure, refusal, and FFI safety defects

1. **Keyboard character vs. key-code mismatch (`WorldView.swift:395-408`, `apple/world/src/rendered.rs:145-159`):** Swift forwards keyboard *characters*, while `rendered.rs` passes them as physical `DeviceEvent::Key` codes (`KeyE`).
2. **Multi-touch without pointer IDs (`WorldView.swift:95,383-392`, `apple/world/src/ffi.rs:230-247`):** Multi-touch is enabled without forwarding touch IDs, interleaving multiple fingers into one stream (Android forwards pointer IDs).
3. **Hardcoded zero safe area & unexported pressure (`apple/world/src/lib.rs:253,696`):** Safe area is always `[0.0; 4]`, and `set_pressure` exists internally without a C ABI export.
4. **Anchor wake & clear ambiguity (`WorldView.swift:231-246`, `apple/world/src/ffi.rs:254-268`):** Anchor-only updates do not wake the view, and an empty anchor update is indistinguishable from no update in Swift, leaving stale anchors onscreen.
5. **Unsafe borrow-lifetime helper (`apple/world/src/ffi.rs:48-54`):** `fn decode_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str>` has a safe signature while fabricating an arbitrary caller-chosen borrow lifetime from a raw pointer.
6. **Silent oversized HUD drop & opaque mount failure (`apple/world/src/rendered.rs:166-175`, `ffi.rs:144-176`):** Oversized HUD records are dropped silently instead of returning refusal, and `exact_world_mount` collapses five distinct failure causes into null.
7. **Unwired production fault capture on both mobile hosts (`apple/world/src/lib.rs:407`, `apple/tool/src/build/world.rs:82`, `ExactWorldHost.kt:38-40`):** Android catches frame-thread panics (`android/shell/src/android/thermal.rs:71-86`) and Apple supports `Sides::with_fault_sink` in tests, but in production both mobile hosts only log world refusals/failures rather than routing through the optional `LLP 1209.004 D1` fault-capture lane (0 B when unconfigured).
8. **Duplicated hosted-world adapters (`apple/world/src/hosted.rs:27-36` vs. `game/hosted/src/lib.rs:644-650`):** Two adapters maintain different save envelopes and pressure rates (60/30/20 Hz vs. 120/30/15 Hz).

### F8–F10. Explicit Beta Deferrals (`rules/DEFERRED.md`)

The following real observations are **explicitly deferred past Beta** (no Beta RFC) to honor `rules/DEFERRED.md` and `P9`:

- **F8 — Mobile embedded-world audio output:** `apple/world` and `game/android` do not connect platform audio output yet (`game/fixtures/plant-life/Cargo.toml:30-32` links native sound on desktop only; `LLP 1183.014` explicitly records Android game sound as later work). Deferred until a named Beta consumer requires mobile world audio.
- **F9 — Multi-workspace lockfile convergence, `gpu/ring` trace pruning, and broad `game` piece re-bucketing:** Merging `Cargo.lock` / `gpu/Cargo.lock` / `game/Cargo.lock` (`53` drifted crates) risks `apps/hello` P9/gate build isolation; `gpu/ring/measurement-*-trace-*.json` remains provenance cited by `measurement-blocks.md`; `pieces.toml` re-bucketing is pure accounting handled via normal `grow` rows or targeted child pieces when needed.
- **F10 — Desktop `game/native` `default = ["wgpu"]` and multi-`SurfaceView` simultaneous mounts:** `game/native/src/chosen.rs:126-143` logs fallback causes explicitly and desktop product hosts are deferred in `rules/DEFERRED.md`; no Beta app mounts two simultaneous worlds, so single named-surface support suffices until a consumer needs two.

## 3. Sub-RFC Decomposition (`LLP 1225.000`–`LLP 1225.004`)

| Sub-RFC | Title & Core Scope | Primary Findings Closed |
|---|---|---|
| **`LLP 1225.000`** | Unified shader bundle contract, complete coverage baking, and GPU verification repair | F1, F2 |
| **`LLP 1225.001`** | Platform-neutral world entry, Android per-app world table, and ChronoBounce honesty | F3 |
| **`LLP 1225.002`** | Apple release world admission parity and generalized baking | F4 |
| **`LLP 1225.003`** | Web single-source Contract HUD, release-by-default delivery, and lifecycle-safe mount | F5 |
| **`LLP 1225.004`** | Embedded world host backpressure, input, safe-area/anchor/FFI safety, and optional fault capture | F6, F7 |

## Program resolution (2026-12-07)

All five sub-RFCs (`LLP 1225.000`–`LLP 1225.004`, 18/18 properties) have been implemented and verified:

- **`LLP 1225.000`** (`Implemented`): repaired `gpu/vulkan` census paths and `gpu/painter` handle-range checks, added full-bundle SHA-256 verification before `ShaderKeys::decode`, and unified host shader baking/verification in `game/bake` (`exact-game-bake`).
- **`LLP 1225.001`** (`Implemented`): removed `exact-apple-world` from Android targets, added per-app Android world-table generation (`exact-android-tool gen-world-table`) cutting stripped `plant-life` `libexact_surface.so` by ~362 KB with zero `drift`/`greybox`/`exact_apple_world` symbols, and implemented `chronobounce::apple_world`.
- **`LLP 1225.003`** (`Implemented`): added single-source Rust `HudJson` (`Shape::Str(Cap(65_000))`) + `HudProjector` + sibling `plant-life-contract-web` WASM crate (0 B cost to standalone `plant-life`), flipped `apps/plant-life/web/build.mjs` to atomic release-by-default staging, and isolated per-mount generation tokens and queues.
- **`LLP 1225.004`** (`Implemented`): added typed `UnsentKind` in `game/mount`, transactional `MAX_POSTS = 128` `PostInbox` + `handleLock` JNI serialization + non-lossy Kotlin retry dispatch, pure-Rust Apple HID key mapping, independent `(memory, thermal)` pressure, persistent safe-area insets, call-scoped `with_utf8`, non-null ended handles on synchronous mount refusal, oversized HUD refusals, non-destructive short-buffer record reads, and exactly-once terminal fault surfacing.
- **`LLP 1225.002`** (`Implemented`): removed `exact-game-plant-life` baking hardcoding via explicit world renderer policies, added two-phase host bake + `--verify`, unit-separator `RUSTFLAGS` merging, pre-`ld -r` demangled archive auditing, WGSL/dev byte scanning, and mechanical `exact_world.h` export verification in `apple/tool/src/build/world_audit.rs`.
