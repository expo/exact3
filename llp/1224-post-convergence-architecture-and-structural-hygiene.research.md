# LLP 1224: Post-convergence foundational architecture and structural hygiene

**Type:** Research
**Status:** Active, 2026-12-07
**Systems:** `Cargo.toml`, `scene/`, `kernel/`, `svg-parse/`, `vector/`, `painted/`, `engine/`, `apple/`, `android/`, `gpu/`, `game/`, `apps/plant-life/`, `loop/`, `pieces.toml`
**Related:** LLP 0000, LLP 1035.004, LLP 1115, LLP 1172, LLP 1177.010, LLP 1206, LLP 1207, LLP 1208, LLP 1212, LLP 1221, LLP 1221.000, LLP 1222, LLP 1223, LLP 1224.000

## Summary

Following GPU/graphics/game convergence (`LLP 1221.000`), SDUI production hardening (`LLP 1222.000`–`1222.002`), Contract vNext (`LLP 1223.000`–`1223.003`), typed routing (`LLP 1212`), and incremental `CoreEngine` cutover waves (`LLP 1207` D2), Exact 3 has reached a coherent foundational architecture across Web, iOS, and Android.

An empirical audit of the live tree at `515e4ace8` (369 crates across three active workspaces, 831 declared verification units, 114 tracked fresh pieces) confirms that the major architectural seams are sound and should be preserved rather than rewritten. At the same time, the audit surfaces four concrete structural fault lines that weaken release confidence, cross-platform visual fidelity, and test honesty:

1. **Unchecked compile-time `cfg` matrices and release-configuration warnings:** 27 custom `exact_*` `RUSTFLAGS` cfgs span 46 crates, yet **0 declared units** in `loop/tables/units/` directly check the shipping `#![no_std]` iOS `apps/hello` session configuration (`exact-apple-session` with `--target aarch64-apple-ios --cfg exact_core_product --cfg exact_core_no_std` and generated `EXACT_CORE_LINKS`, exercised only indirectly via macOS hourly `apple-tool-ratchets-ignored`) or `--cfg exact_baked_shaders`. On `515e4ace8`:
   - Checking the shipping `exact-apple-session` `apps/hello` `#![no_std]` cell (`--target aarch64-apple-ios --cfg exact_core_product --cfg exact_core_no_std --config 'profile.dev.panic="abort"'`) runs directly on Linux and macOS in ~5 s warm and surfaces **7 live warnings** (6 in `exact-core-engine`, 1 in `apple/src/lib.rs`).
   - `exact-scene` lacks a fail-closed guard on the unreachable `exact_canvas_images` without `exact_typography` cell (`scene/src/lib.rs:156` includes `scene-images-typography.rs` and `scene/build.rs:619` forces typography for Android readers whenever images are enabled, while `scene/src/walk.rs:370` emits an opaque `E0061` mismatch).
   - `game/2d` and `game/3d` emit **11 warnings** under `--cfg exact_baked_shaders`, and `exact-apple-tool` emits **6 dead-code warnings** on Linux hosts when checked without `--tests`.
2. **Android HWUI `symbol:` publication and rendering gap:** `kernel/tables/schema.json` already defines 98 canonical symbol roles with Android Material Symbols vector shapes (`SymbolSet::Material` in `kernel/src/replaced.rs:307-359`), and Contract's implemented icon lowerer (`contract/lower/src/icons.rs:150`, `contract/lower/src/symbols.rs`) already supports authored `app.forma` icon tokens (`symbol:icon|...`) backed by template SVGs under `<app>/assets/`. Four concrete disconnects prevent Android HWUI from drawing symbols today:
   - `engine/core-engine/src/publication.rs:976` unconditionally passes `exact_kernel::apple_symbol_name` to `row.image(...)`, collapsing both canonical roles and `app.forma` `icon|...` tokens to bare SF Symbol names before `ImageSource` reaches `android/hybrid`.
   - `android/hybrid` drops `ImageStyle::{tint, light, dark}` (`android/hybrid/src/lib.rs:1084-1128`), forwards `ImageSource` strings to HTTP-only `ImageStore`, and paints `#E2E8F0` placeholder squares in `ExactCanvasView.kt:457-470` for every symbol icon.
   - `android/hybrid/build.sh:142-152` sets `--cfg exact_canvas_images` unconditionally on `--core` or `--world` builds and compiles all main Kotlin sources unconditionally, while `loop/tables/units/android-hybrid.toml` runs `cargo test -p exact-android` without `--cfg exact_canvas_images` (leaving existing image tests uncompiled in CI).
   - `apps/plant-life/app.contract` uses 5 raw Apple-only `symbol:sf/...` names absent from `schema.json` instead of portable `app.forma` icons.
3. **Unverified Android hybrid and embedded-world APKs (`android/tool` vs. `android/hybrid/build.sh`):** `android/tool` enforces pre-strip driver symbol scans (`llvm-nm --defined-only --demangle`), ZIP32 layout, stored uncompressed `.so`, 16 KiB ELF64 AArch64 `PT_LOAD` alignment, platform-only `NEEDED` libraries, `EXGSKEY1`+`EXVKMNF1` shader bundle framing (`game::shader_bundle`), DEX class definition verification (`game::defines`), `extractNativeLibs=false`, release-not-debuggable, cryptographic APK verification, and atomic destination-local publish for `Hello`, `Reference`, and standalone `Game` APKs. Real hybrid Contract apps and embedded-world apps (`apps/notes`, `apps/shop`, `apps/plant-life`) build through the 314-line `android/hybrid/build.sh` script with zero automated verification, inheriting `strip = true` from root `Cargo.toml` before any symbol check, sharing mutable Cargo output paths across builds, signing directly to `$out_apk`, and hardcoding `android:usesCleartextTraffic="true"` in `AndroidManifest.xml`.
4. **Hourly-only test drift and file-cap pressure:** 554 of 831 units (67%) are `gate = false`. One live hourly regression sits on `main` (`exact-painted --test pass2::long_notes_list_keeps_offscreen_rows_with_their_clip` fails after `apps/notes/app.contract` dropped `navigationKey` under `LLP 1212`, because `.replace(...)` silently no-oped), and 15 source files sit within 11 lines of the 1,500-line file ceiling.

This document records the measured baseline and scopes `LLP 1224.000` cleanly without duplicating active `LLP 1207` Wave 5E (`engine/interim` retirement) or `LLP 1208` (`ibex3`) work.

## 1. Verified Foundational Baseline (`515e4ace8`)

### 1.1 Workspace and Artifact Topology

| Layer | Manifest | Members | Coupling Contract | Verification Status |
|---|---|---:|---|---|
| Root UI / Contract / Hosts | `Cargo.toml` | 271 | Zero Cargo dependency edges to `gpu/` or `game/`; crosses to worlds strictly via compiled artifacts (staticlib / `.so` / `.wasm` / `.shaders`) | Verified permanently (`vector/tests/convergence_boundaries.rs`) |
| Leaf GPU Substrate | `gpu/Cargo.toml` | 12 | Pure leaf; zero root UI, Contract, layout, or engine dependencies | Verified permanently (`vector/tests/convergence_boundaries.rs`) |
| Game Engine & Worlds | `game/Cargo.toml` | 86 | Path dependencies on `gpu/` only; release worlds compile with `overflow-checks = true`, session-contained `panic = "unwind"`, and baked shaders (`--cfg exact_baked_shaders`) | Verified permanently (`LLP 1221.000` Waves 1–2) |
| Excluded / Stopped | `Cargo.toml` `exclude` | 12 dirs | `vendor`, `gpu`, `game`, `canvas-painter/checks`, and 10 stopped `js/*` crates; capped list | Enforced by workspace rules |

Total active crates across the three workspaces: **369**. Declared verification units in `loop/tables/units/`: **831** (**277** blocking `gate = true`; **554** hourly/extended `gate = false`). Tracked fresh pieces in `pieces.toml`: **114**.

### 1.2 Proven Architectural Strengths (Preserve Intact)

- **Compiled-artifact host/world isolation (`LLP 1221.000`):** Linking worlds into iOS (`ld -r` `-exported_symbol _exact_world_*`) and Android (`libexact_surface.so` + `ExactWorldSurface.java` + opt-in `ExactWorldHost.kt`) proved out end to end. `apps/hello` pays **0 B** of world, Metal, Vulkan, or `naga` cost on iOS (`1,012,176 B` stripped binary) and Android (`3,928,410 B` signed `android/hello` APK; 0 B `libexact_surface.so` / `.shaders`), while `apps/plant-life` runs live 3D worlds behind Contract HUDs on Web, iOS Simulator, and Android 16 with zero runtime WGSL compilation.
- **Single-source declarative scene and styling seams (`P15`):** `scene/tables/scene.json` generates Rust, C, Swift, and Kotlin scene codecs; `kernel/tables/schema.json` owns canonical roles, style IDs, and platform symbol glyphs; `exact-svg-parse` isolates zero-layout SVG/path/transform/color parsing below `exact-kernel`.
- **Active `CoreEngine` cutover (`LLP 1207` D2):** `android/hybrid` (`exact-android`), `android/session`, `painted`, `vector`, `engine/wire`, `engine/host`, `scene`, `explore-engine`, `engine/cost`, and `engine/core-cost` are off `exact-engine-interim`.

## 2. Empirically Audited Fault Lines

### 2.1 Fault Line 1: Unchecked Compile-Time `cfg` Matrices (`P14`, `W1`)

A census of `Cargo.toml` `[lints.rust] unexpected_cfgs` declarations shows **27 distinct `exact_*` `RUSTFLAGS` cfgs** across **46 crates**:

| Flag | Crates declaring `check-cfg` | Units in `loop/tables/units/` directly passing flag | Live build status on `515e4ace8` |
|---|---:|---:|---|
| `exact_core_no_std` | 44 | **0** (indirectly exercised only on macOS hourly `apple-tool-ratchets-ignored` via `device-hello-release`) | Checking the shipping `exact-apple-session` `apps/hello` `#![no_std]` cell (`--target aarch64-apple-ios --cfg exact_core_product --cfg exact_core_no_std --config 'profile.dev.panic="abort"'` with generated `EXACT_CORE_LINKS`) runs on Linux and macOS in ~5 s warm, surfacing **7 live warnings** (6 in `exact-core-engine`, 1 in `apple/src/lib.rs:79`) |
| `exact_native` | 21 | 19 (`gate = false` hourly/extended units) | Compiles |
| `exact_core_product` | 14 | Indirect (macOS Apple release tests) | Compiles on iOS target |
| `exact_apple_canvas` / `exact_apple_world` | 10 / 8 | **0** (`exact_apple_world`) | Compiles via macOS `apple/tool` build |
| `exact_canvas_images` | 9 | 3 (all paired with `exact_typography`; **0** for `android/hybrid`) | Standalone `--cfg exact_canvas_images` without `exact_typography` is an **unreachable cell**: `apple/tool/src/build/core_product.rs:385`, `android/hybrid/build.sh`, and `scene/build.rs:619` (`reader_table()`) all couple images to typography; omitting `exact_typography` currently fails with cryptic `E0061` in `scene/src/walk.rs:370` instead of an explicit `compile_error!` |
| `exact_baked_shaders` | 5 | **0** | Compiles with **11 warnings** (`exact-game-2d`: 5 dead-code warnings in `layers.rs` and `shader.rs`; `exact-game-3d`: 6 dead-code / unused-import warnings in `animate_draw.rs`, `panes.rs`, `model_draw.rs`, `text.rs`) |

Additionally, `cargo check --offline --lib -p exact-apple-tool` on Linux x86-64 emits **6 dead-code warnings** (`darwin_platform`, `ld_r_args`, `verify_isolated_exports` in `apple/tool/src/build/world.rs`; `compile_resident` in `build/catalogue.rs`; `plist` and `plist_for_world` in `build/publication.rs`). Note also that `rust-toolchain.toml` lists only `wasm32-unknown-unknown` in `targets`, so any check invoking `--target aarch64-apple-ios` must fail closed if the target is absent rather than silently skipping.

### 2.2 Fault Line 2: Android HWUI `symbol:` Publication and Rendering Gap (`P9`, `P15`, `LLP 1115`)

Exact 3 already contains the complete data and lowering machinery for portable icons:
- `kernel/tables/schema.json` stores **98 canonical symbol roles** with Apple SF Symbol names, neutral Web SVG paths, and Android Material Symbols paths (`SymbolSet::Material` in `kernel/src/replaced.rs:307-359`).
- `contract/lower/src/icons.rs:150` and `contract/lower/src/symbols.rs` resolve app-specific `app.forma` `icons` (`icon.<name> = icon(sf "...", svg "icons/...")` reading `<app>/assets/icons/...`) into `symbol:icon|<sf>|<viewBox>|<path>|<svg>`, as exercised in `apps/duo-lab/app.forma`.

Four concrete defects prevent Android HWUI from rendering symbols today:

1. **Publication seam erases icon geometry (`engine/core-engine/src/publication.rs:976`):** `publication.rs` calls `row.image(exact_kernel::apple_symbol_name)`. `apple_symbol_name` collapses both canonical roles and `app.forma` `icon|...` tokens to bare SF Symbol names before `ImageSource` (`kind = 2`) enters the scene snapshot. Apple needs SF Symbol names in `ImageSource.kind = 2`, whereas Android HWUI needs either the portable role or the intact `icon|...` payload so `symbol_path_in(..., SymbolSet::Material)` can recover its geometry.
2. **Android HWUI drops tint and draws grey placeholders:** `android/hybrid/src/lib.rs:1084-1128` reads `ImageStyle::fit` under `#[cfg(exact_canvas_images)]` but ignores `ImageStyle::{tint, light, dark}`. `Scene.kt:788` rejects non-HTTP URLs, and `ExactCanvasView.kt:457-470` paints solid `#E2E8F0` rectangles for every `symbol:` icon (verified directly in live Android 16 captures of `apps/plant-life`).
3. **Unconditional image/Kotlin inclusion and untested CI flag set:**
   - `android/hybrid/build.sh:142-152` sets `--cfg exact_canvas_images` on every `--core` or `--world` build (even text-only `apps/hello --core`) and compiles all Kotlin sources under `src/main/java/exact/android/` unconditionally (`build.sh:214`).
   - `loop/tables/units/android-hybrid.toml` runs `cargo test -p exact-android` with no `RUSTFLAGS`, leaving `#[cfg(exact_canvas_images)]` tests (`android/hybrid/src/tests.rs:185`) uncompiled in CI.
4. **Raw Apple-only `sf/...` names in `apps/plant-life/app.contract`:** 3 of its 8 HUD icons use portable roles (`bag-fill`, `search`, `sparkles`), while 5 (`sf/dollarsign.circle.fill`, `sf/leaf.fill`, `sf/drop.fill`, `sf/storefront.fill`, `sf/list.bullet.clipboard.fill`) are raw SF names absent from `schema.json`.

**Dependency reality (why no new crate is added in `LLP 1224.000`):** `cargo tree -p exact-android -i exact-kernel` confirms that `android/hybrid` already depends transitively on `exact-kernel` (and `taffy`) via `exact-scene`, `exact-core-engine`, and `exact-core-plan` because `android/hybrid/build.sh` never passes `--cfg exact_core_no_std`. Extracting a new `exact-symbols` crate today would neither make `android/hybrid` kernel-free nor reduce `LLP 1207` D2's dependent set. `LLP 1224.000` therefore consumes `exact_kernel::symbol_path_in(..., SymbolSet::Material)` directly right now and defers a pure `#![no_std]` `exact-symbols` table leaf (independent of `exact-svg-parse`, whose `path.rs` uses `std`) to `LLP 1207` D2 kernel retirement.

### 2.3 Fault Line 3: Unverified Android Hybrid and Embedded-World APKs (`android/tool` vs. `android/hybrid/build.sh`)

Exact 3 maintains two parallel Android APK build paths:

| Path | Consumer | Host Runtime | Automated APK Verification |
|---|---|---|---|
| `android/tool` (3,240 lines Rust) | `Reference`, `Hello` (`android/hello`), standalone `Game` (`android/shell` + `game/android/surface`) | `android/session` or `ExactSurfaceActivity` | **Strict (`build.rs`, `verify.rs`, `game.rs`):** pre-strip driver symbol audit (`llvm-nm --defined-only --demangle`), ZIP32 single-disk structure (`3..=6` entries), stored uncompressed `.so`, ELF64 AArch64 16 KiB `PT_LOAD` alignment, platform-only `NEEDED` libraries, `EXGSKEY1`+`EXVKMNF1` shader bundle framing (`game::shader_bundle`), DEX class definition verification (`game::defines`), `extractNativeLibs=false`, release-not-debuggable, v2/v3 APK signature verification, destination-local atomic publish, `android/ledger.toml` byte ceilings |
| `android/hybrid/build.sh` (314 lines POSIX shell) | Real Contract apps and embedded-world apps (`apps/notes`, `apps/shop`, `apps/plant-life`) | `android/hybrid` (`CoreEngine` + HWUI `ExactCanvasView` + opt-in `ExactWorldHost`) | **None:** defaults to `--profile web` which inherits `strip = true` from root `Cargo.toml` before `llvm-strip`, performs zero symbol/ELF/alignment/`NEEDED`/signature/manifest/shader verification, reuses shared staging and Cargo output paths across runs, signs directly to `$out_apk`, and hardcodes `android:usesCleartextTraffic="true"` in `AndroidManifest.xml` |

Note an important simplification verified directly in the tree: both `game/fixtures/plant-life/examples/bake_shaders.rs` and `game/android/tests/hosted/bake.rs` emit the **exact same `EXGSKEY1` + `EXVKMNF1` binary framing** already validated by `android/tool/src/game.rs:534` (`shader_bundle`) without any Cargo dependency on `gpu/` or `game/`. Keeping `android/hybrid/build.sh` as the builder while adding two-stage, destination-staged, non-circular `exact-android-tool verify-hybrid` closes the verification gap without forcing a premature `android/session` vs. `android/hybrid` runtime merge or pinning a Kotlin/R8 toolchain inside `android/tool`.

### 2.4 Fault Line 4: Retiring Substrate Footprint, Hourly Drift, and File-Cap Pressure

Direct dependency counts across `Cargo.toml` members on `515e4ace8`:
- **`exact-engine-interim`:** 25 dependents — actively being retired by `LLP 1207` Wave 5E (`c02da9f62`, `8ac134b25`).
- **`exact-runner`:** 49 dependents — retires alongside `exact-engine-interim` under `LLP 1207` D2.
- **`taffy`:** **1 dependent** (`exact-kernel` only).
- **`exact-kernel`:** **56 `Cargo.toml` references** across the root workspace (retiring under `LLP 1207` D2).

Hourly drift and file-cap telemetry on `515e4ace8`:
- **Live hourly failure:** `cargo test --offline -p exact-painted --test pass2 -- long_notes_list_keeps_offscreen_rows_with_their_clip` panics at `painted/tests/pass2.rs:313` (`scroll clip`). Line 280 searches `apps/notes/app.contract` for pre-`LLP 1212` `column navigationKey=`${e.id}` position="absolute" inset=0 testId="list"`, silently no-oping when `apps/notes/app.contract:67` omits `navigationKey`.
- **1,500-line ceiling pressure:** 15 source files sit between 1,489 and 1,500 lines (five at exactly 1,500 lines: `web/src/resource.rs`, `trust/tests/explorer.rs`, `game/physics/core/src/tier_sweep_paths.rs`, `engine/interim/src/input.rs`, `apple/tool/tests/navigation_phase.rs`, and `apple/tool/src/build.rs` at 1,499). Split opportunistically only when touched rather than churning unrelated files.

## 3. Coordination Boundaries and Explicit Non-Goals

1. **No collision with `LLP 1207` Wave 5E (`engine/interim` / `runner` cutover) or `LLP 1208` (`ibex3`).**
2. **No workspace merger:** Keep `Cargo.toml`, `gpu/Cargo.toml`, and `game/Cargo.toml` separated across compiled artifacts (`LLP 1221.000`).
3. **No premature `exact-symbols` crate or `android/session` + `android/hybrid` runtime merge:** Preserve `android/hello` and `android/ledger.toml` untouched; add `exact-symbols` as a pure `#![no_std]` table leaf only when `LLP 1207` D2 removes `exact-kernel` from core consumers.
4. **No unrequested apparatus (`AGENTS.md`):** Zero new daemons, wrapper scripts, or services; every check lives in Rust tests, existing `exact-android-tool`, and declared `loop/tables/units/` entries.
5. **Strict `rules/DEFERRED.md` adherence:** No desktop host expansion, no 2D/3D shader unification, no GPU-accelerated DOM.
