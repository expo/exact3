# LLP 1233: Text, 2D graphics, GPU, and game engine architectural audit and grading

**Type:** Research
**Status:** Completed (post-consolidation regrade recorded), 2026-12-09
**Systems:** `text/`, `textflow/`, `scene/`, `painted/`, `svg-parse/`, `svg-filter/`, `vector/`, `canvas/`, `canvas-painter/`, `gpu/`, `game/`, `engine/core-engine/`, `apple/tool/src/build/world_audit.rs`, `android/tool/src/hybrid_verify.rs`, `pieces.toml`
**Related:** LLP 0000, LLP 1043, LLP 1056, LLP 1115, LLP 1172, LLP 1177.010, LLP 1183, LLP 1186, LLP 1187, LLP 1207, LLP 1221, LLP 1221.000, LLP 1224, LLP 1225, LLP 1226, LLP 1228, LLP 1228.001, LLP 1230, LLP 1232, LLP 1233.000

## Summary

An empirical audit of the text, 2D graphics, GPU substrate, and game engine stack at `ec7e462ad` (308 active workspace packages across three Cargo workspaces) concludes that the macro architecture is sound and must not be rewritten. The three-workspace isolation (`root` / `gpu` / `game`), zero-dependency `#![forbid(unsafe_code)]` GPU wire protocol (`exact-gpu-device`), P9 pay-for-what-you-use link separation, and `no_std`-capable `text/` core are strong foundations.

At the same time, deterministic structural grading (§2) exposes five verified fault lines holding the baseline overall score to **82/100 (B-)** — **Macro Architecture 90% (A-)**, **Structural Hygiene 71% (C-)**, with `game/` dragged down to **70/100 (C-)**:

1. **Latent raw-WGSL leaks under `--cfg exact_baked_shaders` across seven game crates, blind verification, and a missing non-producer render-shader bake path (`P18`, `LLP 1187` D3, `LLP 1225.002`):** Inspecting `--release --cfg exact_baked_shaders` library objects and consumer-monomorphized paths reveals live raw-WGSL emission or retention in `exact-game-render-core`, `exact-game-2d`, `exact-game-3d`, `exact-game-sky`, `exact-game-terrain`, `exact-game-foliage`, and `exact-game-id-pass`. `game/render-core/tests/baked_warnings.rs` checks only four crates with `cargo check --lib` and performs no object-code or linked-probe marker scan; both `apple/tool/src/build/world_audit.rs:56-63` and `android/tool/src/hybrid_verify.rs:321-330` scan only six entry-point markers (`@vertex`, `@fragment`, `@compute`, `@workgroup_size`, `fn vs_main`, `fn fs_main`) and miss WGSL helpers lacking entry-point attributes (such as `PRELUDE`, `patch_text`, `CLOUD_SHADOW_WGSL`, `TRANSLUCENCY_WGSL`, `ROAD_PROFILE_WGSL`, `particles::PICTURE`, `shader::shapes`, and `models::patch_mip_bias`); and `game/bake` lacks a canonical `RenderShaderDecl` path for direct-frame render shaders such as `game/id-pass`.
2. **Direct legacy `exact-textflow` dependency in `engine/core-engine` and whitespace-collapse divergence (`P11`, `LLP 1186`):** Under `[target.'cfg(not(exact_core_no_std))'.dependencies]` (`engine/core-engine/Cargo.toml:35`), `exact-core-engine` declares a direct dependency on copied `textflow/` (`exact2 9d95ed765`, 6,333 physical lines) solely for one whitespace-collapsing call in `#[cfg(exact_native)]` chrome titles (`engine/core-engine/src/native.rs:256`). Removing this edge does not yet remove `exact-textflow` from the full transitive `not(exact_core_no_std)` closure (which still reaches it through `exact-kernel` at line 36 until `LLP 1230` deletes `kernel/`), but severing the direct edge ahead of `LLP 1230` eliminates a coupling blocker and settles documented whitespace-collapse divergences between `textflow` and `text/engine`.
3. **Hub-file ceiling crowding and under-scoped `pieces.toml` `game` check coverage (`W2`, 1,500-line file cap):** 33 production source files across text, 2D, GPU, and game sit at `>= 1,250` lines — including **29** files at `>= 1,300` lines inside `gpu/` (`5`) and `game/` (`24`), of which 17 sit at `>= 1,400` (all five core modules of `game/render-core` at `1,416–1,480`, `gpu/vulkan/src/ffi.rs` at `1,483`, `game/core/src/hier.rs` at `1,498`, and `game/physics/core/src/tier_sweep_paths.rs` at `1,500`). Simultaneously, `pieces.toml:729-734` governs **67** game crates under one `174,336`-line `game` bucket whose `check` runs only `exact-game-core` tests, leaving the ten core subsystems (`core`, `store`, `render-core`, `2d`, `3d`, `post`, `session`, `asset`, `asset-bake`, `web`) without dedicated `W1`/`W2` rows.
4. **Procedural 3D geometry overlap and `std`-math rule violations (`P11`, `LLP 1183` §1, `game/AGENTS.md:68`):** `game/3d/src/arch.rs` (`1,309` lines) and `game/mesh-gen/src/lib.rs` (`697` physical lines; `639` governed source lines) overlap on height-grid and gabled-roof geometry without a `MeshBuilder::add_shape` bridge. `game/mesh-gen/src/lib.rs` makes **15** platform `std` trig calls across **11** lines (`f32::{sin, cos, atan2}`, cross-platform determinism bug) plus **2** `f32::round` calls (IEEE 754 exact, but governed by `game/AGENTS.md:68`'s single-math-module rule), and `game/terrain/src/road.rs` makes **5** platform `std` math calls across **4** lines (`f32::{sin, cos, exp}`).
5. **Unenforced resolved-graph boundary allowlists and unverified `LLP 1228` environment shaders:** `vector/tests/convergence_boundaries.rs` inspects only `--no-deps` direct edges and lacks a workspace-wide allowlist keeping deferred `canvas-painter`/`gpu/painter` out of shipping hosts; `game/sky`, `game/terrain`, and `game/foliage` sit outside `game-baked-shaders-check` and `game/tools/gpu-census`.

`LLP 1233.000` specifies a bounded, three-wave consolidation plan (**D1**–**D4**) to raise the stack from **82/100 (B-)** (`game/` **70 C-**) to **97/100 (A+)** (`gpu/` **100 A+**, `game/` **100 A+**, `text/` **96 A**, `2D` **93 A**) without rewriting working substrates or churning post-beta deferred items.

---

## 1. Empirical Baseline Census (`ec7e462ad`)

### 1.1 Workspace Topology

Counts come from `cargo metadata --offline --no-deps --format-version 1` on each manifest (`Cargo.toml`, `gpu/Cargo.toml`, `game/Cargo.toml`):

| Workspace | Manifest | Active packages | Excluded dirs | Coupling contract |
|---|---|---:|---|---|
| Root UI / Contract / Hosts | `Cargo.toml` | 208 | `vendor`, `gpu`, `game`, `canvas-painter/checks`, `js/test262` | Zero normal production Cargo edges into `game/` or `wgpu`/`naga`/`objc2-metal` (`vector/tests/convergence_boundaries.rs`). Reaches `gpu/` along normal production dependencies only via deferred `canvas-painter -> gpu/painter` (plus a `[dev-dependencies]` edge `canvas-painter -> gpu/device`). |
| Leaf GPU Substrate | `gpu/Cargo.toml` | 11 | 0 | Pure leaf workspace; zero dependencies on root or `game/` (`vector/tests/convergence_boundaries.rs`). |
| Game Engine & Worlds | `game/Cargo.toml` | 89 | 0 | Depends only on `gpu/` (`device`, `manifest`, `wgpu`, `metal`, `vulkan`, `bake` via Cargo; `ring` and `web` via JS/ESM imports in `game/web/*.mjs`) and internal `game/` crates; includes `../apple/world` and `../android/shell`. |

Total active packages across all three workspaces: **308**.

### 1.2 Physical and Governed Line Census

Physical lines are counted over `git ls-files` for tracked `.rs`, `.mjs`, `.wgsl`, `.swift`, `.kt`, and `.java` files (`len(path.read_text().splitlines())`, including tests and fixtures). Governed fresh-piece lines (comments and tests excluded per `piece-table`) come from `cargo test -p exact-governs --test pieces every_fresh_piece_is_under_its_ceiling -- --nocapture`.

| Root directory | Status / Origin | Tracked code files | Physical lines | Governed piece lines / ceiling | Dependents and runtime consumers |
|---|---|---:|---:|---|---|
| `text/` | Fresh (`LLP 1186`, 6 crates) | 74 | 35,394 | `21,168 / 21,168` | `layout/block`, `engine/core-layout`, `apple/` (`coretext`), `android/` (`text/android`); transitive into `engine/core-engine` via `exact-core-link` under `cfg(all(not(exact_core_no_std), not(exact_core_product)))` |
| `textflow/` | Copied (`exact2 9d95ed765`, `copied/kernel.toml`) | 22 | 6,333 | Copied (oracle-checked) | `kernel/`, optional `apple/canvas/min_content.rs` (`canvas-draw`), `host/web-js` (`textflow.wasm`), and 1 call in `engine/core-engine/src/native.rs:256` (`cfg(not(exact_core_no_std))`) |
| `scene/` | Fresh (`LLP 1172.001`) | 112 | 30,074 | `11,808 / 11,808` | Every UI host (`apple/`, `android/`, `host/web`, `host/linux`, `host/terminal`) |
| `painted/` | Fresh (`LLP 1172.023.000`) | 9 | 2,763 | `220 / 600` | 0 external Cargo dependents (hostless scene projection test oracle) |
| `svg-parse/` | Fresh (`LLP 1221.000` D2.1) | 7 | 1,385 | `1,193 / 1,250` | `vector/`, `kernel/`, `android/hybrid` |
| `svg-filter/` | Copied (`exact2 9d95ed765`, `copied/kernel.toml`) | 2 | 685 | Copied (oracle-checked) | `kernel/` only |
| `vector/` | Fresh (`LLP 1210.000` D6) | 12 | 3,204 | `1,448 / 1,530` | `apple/tool`, `android/session`, `sdui/host`, `sdui/server` |
| `canvas/` | Copied (`exact2 9d95ed765`, `copied/runner.toml`) | 13 | 6,204 | Copied (oracle-checked) | Optional `apple/canvas`, `apple/tool`, `data/seam`, `engine/core-engine` (`canvas-draw`), `runner/`, `canvas-painter/` |
| `canvas-painter/` | Fresh (`LLP 1187` D5; post-beta `LLP 1221.000` D6) | 41 | 12,796 | `2,727 / 2,800` | 0 shipping host consumers (`canvas-painter/checks` and `canvas-painter/dash` only) |
| `gpu/` | Fresh (`LLP 1183`, `LLP 1187`, `LLP 1232`, 11 crates) | 368 | 110,675 | `43,012 / 47,725` | `game/` (`device`, `manifest`, `bake`, `metal`, `vulkan`, `wgpu` via Cargo; `ring`, `web` via JS/ESM); `gpu/painter` used by `exact-canvas-painter`, `exact-canvas-painter-dash`, `gpu/painter/web`, and `gpu/vulkan` (`[build-dependencies]` under `corpus` and `[dev-dependencies]`) |
| `game/` | Fresh (`LLP 1183`, `LLP 1221`–`1232`, 89 crates) | 2,297 | 615,223 | `game`: `174,336 / 174,336` + 11 fresh sub-pieces (`41,362` lines) | Standalone & embedded `apps/plant-life` on Web, iOS, Android; 15+ in-tree fixtures and starters |

### 1.3 Canonical Pillar Map (Shipping vs. Legacy-Copied vs. Deferred)

`LLP 1221.000` D5–D6 establishes the permanent P9 separations between native UI rendering, GPU runtime, and game simulation. The table below maps every audited crate to its active lifecycle role:

| Pillar | Shipping production path | Legacy / copied (retiring with `LLP 1230` / `LLP 1207` D2) | Deferred / non-shipping (`rules/DEFERRED.md`, `LLP 1221.000` D6) |
|---|---|---|---|
| **Text** | `text/tables` -> `text/engine` (`no_std`) -> `text/typeset`, `text/balance` -> `text/coretext` (iOS) / `text/android` (Android). Games with rich UI use Contract HUD (`apps/plant-life`); standalone minimal games use 5×7 bitmap `game/2d/src/font.rs`. | `textflow/` (copied `exact2`; used by `kernel/`, `host/web-js` `textflow.wasm`, optional `apple/canvas/min_content.rs`, and one direct call in `engine/core-engine`). | Opt-in baked SDF/bitmap game font atlas (consumer-gated). |
| **2D UI Graphics** | `scene/` -> UIKit (iOS), HWUI (Android), light DOM (Web), CPU pixel painter (`host/linux`). Build-time SVG/icons: `svg-parse/` -> `vector/` -> host record replay. Canvas 2D: `canvas/` -> `apple/canvas` (Core Graphics) / browser `<canvas>`. | `svg-filter/` (`kernel/` only); `runner/` links in `scene/`, `vector/`, `canvas/`. | `canvas-painter/` + `gpu/painter/` (sparse analytic GPU 2D painter); `painted/` (220-line hostless scene oracle). |
| **GPU Substrate** | `gpu/device` (wire v5, 0 deps) -> `gpu/manifest` + host-only `gpu/bake` -> `gpu/metal` (Apple), `gpu/vulkan` (Android/Linux), `gpu/ring` + `gpu/web` (WebGPU). | — | Dev/reference `gpu/wgpu` (non-shipping); Direct3D 12 (`9b7ab6c51`); multi-surface `gpu/device` sharing; `@exact/shader` runtime. |
| **Game Engine & 3D** | `game/core` + `game/store` + `game/session` -> `game/render-core` -> opt-in `game/2d`, `game/mesh`, `game/3d`, `game/post`, `game/tiles`, `game/physics/*`, `game/audio` + `game/player`, `game/asset` + host-only `game/asset-bake` + `game/bake`, opt-in `game/mesh-gen`, `game/sky`, `game/terrain`, `game/foliage`, `game/id-pass`. | — | Desktop `game/native` -> `game/mount` migration; frozen deferred crates named in `rules/DEFERRED.md` (`game/upscale`, `game/clusters`, not present in this tree). |

---

## 2. Deterministic Grading Rubric and Baseline Grade Card (`ec7e462ad`)

Every dimension is scored out of **100 points** across four weighted buckets using explicit observable evidence predicates, applied identically before and after consolidation. Letter grades map purely from integer score:
`A+` (`97–100`), `A` (`93–96`), `A-` (`90–92`), `B+` (`87–89`), `B` (`83–86`), `B-` (`80–82`), `C+` (`77–79`), `C` (`73–76`), `C-` (`70–72`), `D` (`60–69`), `F` (`< 60`).

Deductions apply only to the dimension(s) exhibiting the observable predicate and clamp each bucket at `0`:
1. **Macro Architecture & P9 Discipline (`60 pts`):**
   - `-60` if workspace DAG isolation (`vector/tests/convergence_boundaries.rs`) or recorded P9 size ratchets (`1190/hello-bytes`, `game/web/bytes-recorded.json`) fail;
   - `-7` if `engine/core-engine/Cargo.toml` declares a direct normal dependency on copied `exact-textflow`;
   - `-3` if copied `exact-textflow` remains reachable transitively from `engine/core-engine` in `not(exact_core_no_std)` builds pending `LLP 1230`;
   - `-7` if `vector/tests/convergence_boundaries.rs` lacks a resolved-graph allowlist restricting `exact-canvas-painter` and `exact-gpu-painter` to `exact-canvas-painter` and `exact-canvas-painter-dash`;
   - `-2` if the dimension's entry doc lacks a pointer to `LLP 1233` §1.3's canonical shipping/legacy/deferred pillar map (`gpu/` -> `gpu/README.md`, `game/` -> `game/AGENTS.md`, `text/` and `2D` -> the pillar overview in `llp/0000-exact3.explainer.md`).
2. **Shipping Invariants & Determinism (`16 pts`):**
   - `-1` per crate among the nine render/env crates (`render-core`, `2d`, `3d`, `mesh`, `post`, `sky`, `terrain`, `foliage`, `id-pass`) whose compiled `--release --cfg exact_baked_shaders` `.o` or probe binary contains forbidden WGSL markers (cap `-5`);
   - `-3` if `game-baked-shaders-check` lacks a linked no-`wgpu` release probe + `.o` expanded-marker scan covering all nine crates or if `world_audit.rs` / `hybrid_verify.rs` scan only the six entry-point markers;
   - `-2` if `game/bake` lacks `RenderShaderDecl` wired into `BakeSpec`/`AssetBakeSpec`/`add_render_keys`/`capture_render_decls` for `exact-game-id-pass`;
   - `-2` if `game/mesh-gen/src/lib.rs` or `game/terrain/src/road.rs` invokes platform `std` `f32::{sin, cos, atan2, exp, round}` instead of `exact_game_core::math` (`LLP 1183` §1, `game/AGENTS.md:68`);
   - `-3` if `engine/core-engine/src/native.rs` normalizes chrome titles via `exact-textflow::collapse` instead of `exact-text::whitespace::collapse_normal`.
3. **File-Size Headroom vs. 1,500-Line Hard Cap (`12 pts`):**
   - `-1` per production source file `>= 1,300` lines (cap `-6`);
   - `-2` additional per production source file `>= 1,400` lines (cap `-4`);
   - `-1` if any production source file sits at `>= 1,480` lines;
   - `-1` if any active non-deferred/non-copied core file sits in `1,250–1,299` lines (cap `-1`).
   *(In addition, `LLP 1233.000` enforces as a Wave 2 exit check that every file produced by splitting the 29 enumerated `gpu/`/`game/` files in §3 F3 sits strictly `< 1,100` formatted lines.)*
4. **Governance & API Coherence (`12 pts`):**
   - `-3` if any of the ten core game subsystems (`core`, `store`, `render-core`, `2d`, `3d`, `post`, `session`, `asset`, `asset-bake`, `web`) lacks its own `[[piece]]` row in `pieces.toml` (governed instead by the shared `game` row checked only by `exact-game-core`);
   - `-2` if `exact-game-mesh-gen::MeshBuilder` lacks `add_shape(&Shape, ...)` or duplicates `Shape::heightfield` without a shared fallible helper;
   - `-2` if hostless test-oracle crate `painted/` sits at repo root without a shipping consumer.

**Aggregation formulas (rounded half-up to the nearest integer):**
- **Overall Score:** `round((GPU + Text + 2D + Game) / 4)`.
- **Macro Sub-Grade:** `round((Macro_GPU + Macro_Text + Macro_2D + Macro_Game) / 240 * 100)`.
- **Hygiene Sub-Grade:** `round((Hygiene_GPU + Hygiene_Text + Hygiene_2D + Hygiene_Game) / 160 * 100)` where `Hygiene_i = Invariants_i + FileSize_i + Governance_i` (max `40` each).

| Dimension | Macro (`/60`) | Invariants (`/16`) | File Size (`/12`) | Governance (`/12`) | Baseline Score & Grade | Empirical Deductions (`ec7e462ad`) |
|---|---:|---:|---:|---:|---|---|
| **GPU Substrate (`gpu/`)** | `58` | `16` | `4` | `12` | **90 (A-)** | Macro `-2` (no §1.3 map pointer in `gpu/README.md`); File Size `-8` (`-5` five files `>= 1,300`, `-2` `gpu/vulkan/src/ffi.rs` `1,483 >= 1,400`, `-1` `>= 1,480`). |
| **Text (`text/` + `textflow/` + game text)** | `48` | `13` | `11` | `12` | **84 (B)** | Macro `-12` (`-7` direct `engine/core-engine -> exact-textflow`, `-3` transitive `textflow` via `kernel` until `LLP 1230`, `-2` no §1.3 map pointer in `llp/0000-exact3.explainer.md`); Invariants `-3` (`native.rs` uses `exact-textflow::collapse`); File Size `-1` (`text/engine/src/lines/paint.rs` `1,276`). |
| **2D UI Graphics (`scene/`, `painted/`, `vector/`, `svg-*`, `canvas*`, `gpu/painter`)** | `51` | `16` | `7` | `10` | **84 (B)** | Macro `-9` (`-7` missing resolved-graph painter allowlist, `-2` no §1.3 map pointer in `llp/0000-exact3.explainer.md`); File Size `-5` (`-2` `canvas-painter/src/translate.rs` `1,467` & `canvas/src/context.rs` `1,371`, `-2` `translate.rs >= 1,400`, `-1` `scene/src/live_input.rs` `1,285`); Governance `-2` (root-level `painted/`). |
| **Game Engine & Graphics (`game/`)** | `58` | `4` | `1` | `7` | **70 (C-)** | Macro `-2` (no §1.3 map pointer in `game/AGENTS.md`); Invariants `-12` (`-5` cap across 7 `exact_baked_shaders` leaking crates, `-3` blind 4-crate `baked_warnings.rs` & 6-marker admission scanners, `-2` missing `RenderShaderDecl`, `-2` `std` math in `mesh-gen` & `terrain/src/road.rs`); File Size `-11` (`-6` cap across 24 files `>= 1,300`, `-4` cap across 16 files `>= 1,400`, `-1` files `>= 1,480`); Governance `-5` (`-3` ten core subsystems inside shared `game` `pieces.toml` row, `-2` missing `MeshBuilder::add_shape` & duplicated height-grid). |
| **Overall** | **90% (A-)** | — | — | — | **82 (B-)** *(Hygiene **71% C-**)* | Macro `215/240 = 90%` (**A-**); Hygiene `113/160 = 71%` (**C-**); Overall `(90 + 84 + 84 + 70) / 4 = 82` (**B-**). Strong macro foundations with clear incremental consolidation path to **97/100 (A+)** without a rewrite. |

---

## 3. Verified Fault Lines (`F1`–`F5`)

### F1 — Latent raw-WGSL leaks under `--cfg exact_baked_shaders` across seven crates, blind verification, and missing `RenderShaderDecl` (`MATERIAL`)

While `apps/plant-life`'s final linked iOS/Android artifacts pass `apple/tool/src/build/world_audit.rs:56-63` and `android/tool/src/hybrid_verify.rs:321-330` (`@vertex`, `@fragment`, `@compute`, `@workgroup_size`, `fn vs_main`, `fn fs_main`) today because `plant-life` does not link `sky`, `terrain`, `foliage`, `id-pass`, 2D pixel art/particles, or 3D sockets (and `game/fixtures/plant-life/src/window.rs:11` is desktop-only under `cfg(any(macos, linux, windows))`), static audit and an ad-hoc `--release --cfg exact_baked_shaders` `.rlib` `.o` inspection (`ar x`, pending automated verification in `LLP 1233.000` D1) reveal **seven** game crates carrying ungated WGSL into baked builds:

| Crate | Leak surface in source | Reachability & audit blind spot |
|---|---|---|
| `exact-game-render-core` | `game/render-core/src/shader.rs:4-173`: `const PRELUDE` embeds `@group(0) @binding(0) var<uniform> exact_globals` and `@group(0) @binding(1..4)`, referenced unconditionally by exported `pub fn Shader::{assemble, assemble_with_time, line}` (and `time::splice_time` / `Uniform.shader`). | Non-generic public functions emit `@group(`, `@binding(`, and `var<uniform>` directly into `libexact_game_render_core.rlib`'s `.o`; the 6-marker entry-only scanners in `world_audit.rs` and `hybrid_verify.rs` miss them. |
| `exact-game-2d` | `Kind2d::patch_shader` (`lib.rs:456,464`, impls `PixelState` at `pixel.rs:112` -> `shader::patch_pixel` at `shader.rs:152` and `TextState` at `text.rs:634` -> `shader::patch_text`), `Extras::patch_shader` (`lib.rs:502`, impls `KindList` at `lib.rs:520,531` and generic `Particles` at `particles.rs:280` -> `SHADER`, `PICTURE`, `exact_game_fx::LOCAL_WGSL`), **plus** `dyn Kind2d::register` (`NumbersState::register` at `numbers.rs:66` -> `shader::numbers` at `shader.rs:172-186` embedding `@group(1) @binding(3)`, and `ShapesState::register` at `shapes.rs:107` -> `shader::shapes` at `shader.rs:188-388` embedding `fn sdf_box`), **plus** `Sprites::particle_layers` -> `particle_layer_kinds` (`layers.rs:650-679`). | `PixelState` puts `@vertex` directly in `libexact_game_2d` `.o`; `NumbersState`/`ShapesState` emit `@group(`/`@binding(`/`fn sdf_box` via `dyn Kind2d::register`; generic `Particles` monomorphizes `@vertex`/`@fragment`/`fn particle_picture` in consumers; desktop `game/fixtures/plant-life/src/window.rs:11` imports `exact_game_2d::Text`. |
| `exact-game-3d` | Generic `Sockets<true>` -> `dyn Motion::text` (`models.rs:309`, `animate.rs:554`, `model_draw.rs:245,630`, `socket_motion.rs:399-402`, `socket_draw.rs:5-42`, containing `"@vertex\nfn "` at line 13); `Effects::enable_translucency` (`effects.rs:144-187`, storing `Some(apply_translucency)` / `TRANSLUCENCY_WGSL` with `fn fx_translucency`); and non-generic `static HOOKS` / `dyn Glowing` / `Solids::text` / `models::patch_mip_bias` (`cloud_shadow.rs:103-226` with `fn exact_cloud_transmittance`, `glow.rs:109-141`, `cascade.rs:133-256`, `effects.rs:128-260`, `ibl.rs:124-172`, `lamps.rs:97-138`, `local_shadows.rs:197-238`, `producer.rs:581`, `models.rs:1359-1369` with `lit_payloads[`). | Standalone `libexact_game_3d` `.o` misses `socket_draw.rs` because `socket_models<A>` (`animate.rs:34`) is generic and monomorphizes only in consumers; any mobile release game using sockets trips `world_audit.rs`/`hybrid_verify.rs`, while `HOOKS`/translucency/`patch_mip_bias` retain non-entry WGSL helpers missed by entry-only scanners. |
| `exact-game-sky` | `game/sky/src/sky.rs:192,212-232` unconditionally `include_str!("sky.wgsl")`, concatenates `CLOUD_SHADOW_WGSL`, hashes `src.as_bytes()` at runtime for `r.shader_part(1, ...)`, and calls `r.shader(src)`. (`vortex.rs:124` holds `Effect::WGSL` as an associated const hashed at compile time by `game/post/src/lib.rs:418` and read at runtime only under `not(exact_baked_shaders)`.) | Used by `game/fixtures/storm` today; any mobile release build linking `VolumetricSky` leaks `@vertex`/`@fragment` and cannot match baked keys if `src` is cleared. |
| `exact-game-terrain` | `game/terrain/src/lib.rs:151,257-281` unconditionally `include_str!("terrain.wgsl")`, concatenates `CLOUD_SHADOW_WGSL` + `ROAD_PROFILE_WGSL` (`game/terrain/src/road.rs:114` with `fn exact_road_elevation`) + `shadow_receiver_wgsl(cascades)`, hashes `src.as_bytes()` at runtime, and calls `r.shader(src)`. | Used by `game/fixtures/storm` today; leaks `@vertex`/`@fragment` and `ROAD_PROFILE_WGSL` under `exact_baked_shaders`. |
| `exact-game-foliage` | `game/foliage/src/lib.rs:229,273-297` unconditionally `include_str!("foliage.wgsl")`, concatenates `CLOUD_SHADOW_WGSL` + `ROAD_PROFILE_WGSL` + `shadow_receiver_wgsl(cascades)`, hashes `src.as_bytes()` at runtime, and calls `r.shader(src)`. | Used by `game/fixtures/storm` today; leaks `@vertex`/`@fragment` under `exact_baked_shaders`. |
| `exact-game-id-pass` | `game/id-pass/src/geometry.rs:154,162,185,285` builds a raw device `Frame` outside producer registration, unconditionally embeds `ID_GEOMETRY_WGSL`, and emits `Command::CreateShaderModule` with zero `CreateBakedShaderModule` path. | Used by `playtest` and `gpu-census` today. Deeper architectural gap: `game/bake/src/lib.rs:109-134,285-346` derives `EXGSKEY1` rows only from renderer producers and `ComputeShaderDecl`, lacking a canonical `RenderShaderDecl` path for non-producer render shaders. |

Two structural gaps allowed all seven leaks to accumulate:
1. `Registrar::shader(&mut self, wgsl: impl Into<String>)` (`game/render-core/src/producer.rs:554`) accepts WGSL strings unconditionally under `exact_baked_shaders`, turning leaks into silent runtime/audit failures rather than compile errors.
2. `game/render-core/tests/baked_warnings.rs` (selected by hourly `loop/tables/units/game-baked-shaders-check.toml` (`gate = false`, `platform = "linux"`, 4 paths only) and blocking `engine-game-render-core-tests`) checks only four crates (`2d`, `3d`, `render-core`, `post`) with `cargo check --lib` and performs no `.o` or linked no-`wgpu` probe marker scan.

### F2 — Direct legacy `exact-textflow` coupling in `engine/core-engine` and whitespace-collapse divergence (`MODERATE`)

Under `[target.'cfg(not(exact_core_no_std))'.dependencies]` (`engine/core-engine/Cargo.toml:31-36`), `exact-core-engine` depends directly on copied `textflow/` (`copied/kernel.toml:55`) for **one** call site across all of `engine/`:
- `engine/core-engine/src/native.rs:251-258` (inside `#[cfg(exact_native)] mod native`, `lib.rs:88-89`): normalizes native navigation-bar title strings via `exact_textflow::collapse(&[s], exact_textflow::WhiteSpace::Normal)`.

Key verified topology and semantic facts:
- `#![no_std]` `apps/hello` (`exact_core_no_std`) does **not** link `exact-textflow`.
- `engine/core-engine/Cargo.toml` has **no** direct `exact-text` dependency today (`exact-text` arrives via `exact-core-link` under `cfg(all(not(exact_core_no_std), not(exact_core_product)))` at lines 38–39, and via generated links in product builds that use text).
- In `not(exact_core_no_std)` builds, `exact-textflow` also arrives transitively through `exact-kernel` (`engine/core-engine/Cargo.toml:36`) until `LLP 1230` deletes `kernel/`. Removing the direct `exact-textflow` edge prepares `engine/core-engine` for `LLP 1230` rather than eliminating `textflow` from non-`no_std` link graphs immediately.
- `textflow/src/collapse.rs:51-107` and `text/engine/src/whitespace.rs:154-229` differ in five ways: (a) `textflow` marks only `'\n'` as a segment break (`collapse.rs:78-80`), so standalone `'\r'` beside `U+200B` keeps a space, whereas `text/engine` normalizes `'\r'` to `'\n'` (`whitespace.rs:154-160`) and drops the break; (b) `text/engine` preserves `ItemKind::BidiControl` characters (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`) in place while treating them as transparent to space collapsing and `U+200B` adjacency (`whitespace.rs:181-229`), whereas `textflow` treats them as ordinary non-space text; (c) `text/engine/src/items.rs:197` treats `U+000B`, `U+000C`, `U+0085`, `U+2028`, and `U+2029` as forced layout breaks, whereas `textflow` treats them as ordinary characters; (d) `text/engine::whitespace::phase_one` does not perform line-edge trimming (Phase II does); and (e) `native.rs:254`'s `.trim().is_empty()` pre-filter treats `U+00A0` and `U+3000` as empty despite preserving them inside non-empty titles.

### F3 — Hub-file ceiling crowding and under-scoped `pieces.toml` `game` check coverage (`MATERIAL`)

Across the audited roots, **33 production source files** (excluding `/tests/`, `/fixtures/`, `/examples/`) sit at `>= 1,250` lines against the 1,500-line hard gate cap, including **29** production files at `>= 1,300` lines inside `gpu/` (`5`) and `game/` (`24`):

- **All 5 `gpu/` files `>= 1,300` lines (1 at `>= 1,400` / `>= 1,480`):**
  `gpu/vulkan/src/ffi.rs` (`1,483`), `gpu/device/src/validate.rs` (`1,369`), `gpu/vulkan/src/ffi/swapchain.rs` (`1,362`), `gpu/vulkan/src/preflight.rs` (`1,335`), `gpu/metal/src/ffi.rs` (`1,334`).
- **All 24 `game/` files `>= 1,300` lines (16 at `>= 1,400`, 8 at `1,300–1,399`):**
  `game/physics/core/src/tier_sweep_paths.rs` (`1,500`), `game/core/src/hier.rs` (`1,498`), `game/scenario/src/run.rs` (`1,483`), `game/store/src/column.rs` (`1,481`), `game/render-core/src/renderer.rs` (`1,480`), `game/physics/3d/src/ccd.rs` (`1,474`), `game/render-core/src/producer.rs` (`1,467`), `game/physics/3d/src/solver/lanes.rs` (`1,458`), `game/core/src/save/autosave.rs` (`1,444`), `game/post/src/lib.rs` (`1,440`), `game/render-core/src/records.rs` (`1,432`), `game/2d/src/lib.rs` (`1,431`), `game/3d/src/producer.rs` (`1,421`), `game/render-core/src/frame.rs` (`1,418`), `game/render-core/src/gpu.rs` (`1,416`), `game/session/src/lib.rs` (`1,409`), `game/core/src/present.rs` (`1,396`), `game/store/src/lib.rs` (`1,393`), `game/physics/2d/src/ccd.rs` (`1,374`), `game/core/src/sim.rs` (`1,374`), `game/3d/src/models.rs` (`1,369`), `game/playtest/src/session.rs` (`1,333`), `game/playtest/src/json.rs` (`1,321`), `game/3d/src/arch.rs` (`1,309`).
- **Remaining 4 audited root/UI files `>= 1,250` lines:**
  `canvas-painter/src/translate.rs` (`1,467`), `canvas/src/context.rs` (`1,371`), `scene/src/live_input.rs` (`1,285`), `text/engine/src/lines/paint.rs` (`1,276`).

Separately, while a `pieces.toml` row sitting at its ceiling is expected under `W2`, `pieces.toml:729-734` governs **67** game crates (`174,336` governed lines) under a single `check` that runs only `exact-game-core` tests. Because `cli/governs/tests/pieces.rs:393-398` assigns every file to the longest-prefix `[[piece]]` row, extracting dedicated subsystem rows (`game/core`, `game/store`, `game/render-core`, `game/2d`, `game/3d`, `game/post`, `game/session`, `game/asset`, `game/asset-bake`, `game/web`) gives each major graphics/engine crate its own `W1` check, `seeded` refusal, and `W2` ceiling.

### F4 — Procedural 3D geometry overlap and `std`-math rule violations (`MODERATE`)

Inspecting `game/3d/src/arch.rs` (`1,309` physical lines, 11 `Shape::*` constructors) alongside `game/mesh-gen/src/lib.rs` (`697` physical lines / `639` governed source lines, `MeshBuilder` with 8 methods) and `game/terrain/src/road.rs` shows:
- **Two genuine geometric overlaps:** `Shape::heightfield` (`arch.rs:758`) vs. `MeshBuilder::add_height_grid` (`mesh-gen/src/lib.rs:583`, unused outside `mesh-gen`'s own tests, differing in `Fn` vs. `FnMut`, centered vs. `min_xz` anchoring, per-vertex `colour_fn`, and 256-segment panic cap vs. fallible `Result`), and `Shape::gable_roof` (`arch.rs:434`) vs. `MeshBuilder::add_gabled_roof` (`mesh-gen/src/lib.rs:170`, differing in orientation/placement/per-vertex colour).
- **Three genuinely distinct shape families (not duplicates):** `Shape::arch` (pierced archway) vs. `add_arched_roof` (solid Quonset barrel roof); `Shape::canopy` (displaced icosphere volume) vs. `add_foliage_cluster` (crossed leaf-sprig cards); `Shape::ribbon` (rectangular swept strip) vs. `add_sagging_wire` (cylindrical catenary cable).
- **Missing bridge:** `MeshBuilder` has no `add_shape(&Shape, ...)` helper to compose existing `exact-game-3d::Shape` primitives into multi-part vertex-coloured meshes.
- **Platform `std`-math violations (`LLP 1183` §1, `game/AGENTS.md:68`):**
  - `game/mesh-gen/src/lib.rs` makes **15** platform `std` trig calls across **11** lines (`277`, `278`, `354`, `374`, `387`, `459`, `468`, `535`, `537`, `545`, `547`: `f32::sin`, `f32::cos`, `f32::atan2` — cross-platform determinism bug) plus **2** `f32::round` calls (`11`, `517` — exact under IEEE 754, but required to use `exact_game_core::math::round` under `game/AGENTS.md:68`).
  - `game/terrain/src/road.rs` makes **5** platform `std` transcendental calls across **4** lines (`69`: `sin`; `82`: `sin` and `cos`; `83`: `sin`; `90`: `exp`) inside `RoadProfile::center_x` and `RoadProfile::elevation` (used in `ProceduralTerrain::build_mesh` and prop placement).

### F5 — Unenforced resolved-graph boundary allowlists and unverified `LLP 1228` environment shaders (`MODERATE`)

- `vector/tests/convergence_boundaries.rs:13` runs `cargo metadata --no-deps`, inspecting direct manifest edges only. It does not enforce a resolved-graph allowlist preventing shipping root crates from pulling deferred `exact-canvas-painter` or `exact-gpu-painter` (`LLP 1221.000` D6) directly or transitively, nor does it guard `exact-core-engine` against re-introducing a direct `exact-textflow` dependency.
- `game/sky`, `game/terrain`, and `game/foliage` currently sit outside both `loop/tables/units/game-baked-shaders-check.toml` and `game/tools/gpu-census`, leaving the `LLP 1228` environment shader producers without the bake/selection-parity coverage enforced on `game/2d`, `game/3d`, and `game/post`.

---

## 4. Explicitly Out-of-Scope / Deferred Items (Do Not Churn)

Per `rules/DEFERRED.md` and `LLP 1221.000` D5–D6:
1. **No rewrite of `text/`, `scene/`, `vector/`, `gpu/`, or `game/`.**
2. **No premature host wiring or deletion of `canvas-painter/` + `gpu/painter/`.** `LLP 1221.000` D6 keeps GPU Canvas 2D consumer-gated pending a shipping Canvas 2D consumer measured against Core Graphics on iPhone SE.
3. **No gratuitous renaming of copied `exact2` directories (`textflow/`, `canvas/`, `svg-filter/`, `forma/`).** Their paths carry `copied/*.toml` provenance and oracle tables; retiring `textflow/` and `svg-filter/` follows `LLP 1230` once shipping dependencies are cleared.
4. **No speculative standalone game SDF/MSDF font crate.** Per `RULES.md` §Scope, a baked game font atlas waits until a standalone game without a Contract HUD requires proportional or non-ASCII text.

---

## 5. Post-Consolidation Empirical Regrade (`7c1aede94`)

After landing Waves 1–3 of `LLP 1233.000` (`D1`, `D2.2`, `D3.1`, `D3.2`, `D4.1`, `D4.2`) through the merge queue onto `main` (`7c1aede94`), every observable predicate in §2 was re-measured directly on the tree:

- **Baked-shader enforcement & `RenderShaderDecl` (`D1`):** `cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test selection_parity` passes (`2/2`), and `cargo test --manifest-path game/Cargo.toml -p exact-game-render-core --test baked_warnings -- --include-ignored` passes (`4/4`): all nine render/environment crates + `storm` + `plant-life` compile clean under `--cfg exact_baked_shaders -D warnings`; the linked no-`wgpu` release consumer probe instantiating all nine crates + generic/vtable paths emits **0** of the 21 forbidden WGSL markers across all nine `.rlib` `.o` archives and binary bytes and **0** `naga` symbols in its pre-strip link map, matches `game/render-core/tests/golden_selections.txt` bit-for-bit, and refuses a `dyn`-vtable WGSL seed. `RenderShaderDecl` is wired across `game/bake` and `exact-game-id-pass` (`build_geometry_id_frame_with_shader`), and Apple/Android release scanners (`world_audit.rs`, `hybrid_verify.rs`) enforce the widened WGSL marker set.
- **Resolved-graph painter allowlist (`D2.2`):** `cargo test -p exact-vector --test convergence_boundaries` passes (`2/2`), verifying over `cargo metadata --offline --format-version 1` that only `exact-canvas-painter` and `exact-canvas-painter-dash` reach `exact-canvas-painter` or `exact-gpu-painter` along normal (`kind: null`) resolved edges, with W1 seeds refusing indirect transitive edges and admitting disabled optional dependencies.
- **Hub-file de-crowding (`D3.1`):** All **29** enumerated `gpu/` (`5`) and `game/` (`24`, including `game/3d/src/arch.rs`) production `.rs` files `>= 1,300` lines were split below `1,100` formatted lines (max across all 140 split-family production files: `950` lines in `game/3d/src/models.rs`; `game/3d/src/arch/{mod,architectural,organic}.rs` at `402`/`485`/`465` lines). **Zero** production `.rs` files `>= 1,250` lines remain in `gpu/` (max `1,219`, `gpu/metal/src/lib.rs`) or `game/` (max `1,220`, `game/core/src/looks.rs`). All five web brotli baselines pass (`drift` `172,985 B`, `drift --store` `176,406 B`, `starter-3d` `225,215 B <= 225,280`, `greybox` `312,489 B <= 327,680`, `plant-life` `382,320 B`).
- **Subsystem `pieces.toml` governance (`D3.2`):** All ten core game subsystems (`game/core` `18,840`, `game/store` `7,446`, `game/render-core` `15,101`, `game/2d` `6,377`, `game/3d` `11,736`, `game/post` `2,395`, `game/session` `5,164`, `game/asset` `3,373`, `game/asset-bake` `6,663`, `game/web` `5,097`) carry dedicated W1/W2 rows with verified `seeded_` refusals, conserving total allowance via ten signed negative `grow` entries on `game` (`-82,192 -> 92,635`, retargeted to `exact-game-tiles`). `exact-governs --test pieces` (`18/18`) and `--test record` (`4/4`) pass.
- **Procedural 3D contract, `std`-math determinism, and canonical pillar map (`D4.1`, `D4.2`):** `MeshBuilder::add_shape` and bounded fallible `Shape::try_heightfield_bounds` (preserving `Shape::heightfield` output with zero wasm32 float-format overhead via `HeightfieldError` and preserving `add_height_grid`'s per-vertex `colour_fn`) are landed, `game/mesh-gen/src/lib.rs` and `game/terrain/src/road.rs` have **0** platform `std` `f32::{sin, cos, atan2, exp, round}` calls (down from 22), `LLP 1228.001` is amended, and §1.3 map pointers are published in `gpu/README.md`, `game/AGENTS.md`, and `llp/0000-exact3.explainer.md`.
- **Single remaining property (`D2.1` — `1233.000/core-engine-off-textflow`):** `exact-text::whitespace::collapse_normal` (`#![no_std]` verified on `aarch64-apple-ios`), removing direct `exact-textflow` from `engine/core-engine/Cargo.toml`, and migrating `engine/core-engine/src/native.rs` are implemented and verified separately, but landing through the merge queue is currently blocked by an unrelated pre-existing failure in `android-hybrid` (`android/hybrid/tests/apps.rs:306`, `shop_is_refused_by_name_without_the_image_selection`, failing identically on untouched `origin/main`). Once that upstream `android-hybrid` failure is repaired, landing `D2.1` requires no redesign and lifts `Text` from **86 (B)** to **96 (A)** and Overall from **95 (A)** to **97 (A+)**.

### 5.1 Before vs. After Grade Card (Identical §2 Rubric)

| Dimension | Baseline (`ec7e462ad`) | Landed on `main` (`7c1aede94`) | Delta | With `D2.1` Unblocked | Remaining Observable Deductions on `main` |
|---|---|---|---|---|---|
| **GPU Substrate (`gpu/`)** | **90 (A-)** *(58 / 16 / 4 / 12)* | **100 (A+)** *(60 / 16 / 12 / 12)* | **+10** | **100 (A+)** | None. Zero production `.rs` files `>= 1,250` lines (max `1,219`). |
| **Text (`text/` + `textflow/` + game text)** | **84 (B)** *(48 / 13 / 11 / 12)* | **86 (B)** *(50 / 13 / 11 / 12)* | **+2** | **96 (A)** *(57 / 16 / 11 / 12)* | Macro `-7` direct `core-engine -> textflow` & Invariants `-3` `native.rs` (`D2.1`, awaiting upstream `android-hybrid` fix); Macro `-3` transitive `textflow` via `kernel` (`LLP 1230`); File Size `-1` (`text/engine/src/lines/paint.rs` `1,276`). |
| **2D UI Graphics (`scene/`, `painted/`, `vector/`, `svg-*`, `canvas*`, `gpu/painter`)** | **84 (B)** *(51 / 16 / 7 / 10)* | **93 (A)** *(60 / 16 / 7 / 10)* | **+9** | **93 (A)** | File Size `-5` (deferred `canvas-painter/src/translate.rs` `1,467`, copied `canvas/src/context.rs` `1,371`, `scene/src/live_input.rs` `1,285`); Governance `-2` (hostless oracle `painted/`). |
| **Game Engine & Graphics (`game/`)** | **70 (C-)** *(58 / 4 / 1 / 7)* | **100 (A+)** *(60 / 16 / 12 / 12)* | **+30** | **100 (A+)** | None. Zero production `.rs` files `>= 1,250` lines (max `1,220`), 0 baked WGSL leaks, 0 `std`-math calls, 10 dedicated subsystem `pieces.toml` rows. |
| **Overall** | **82 (B-)** *(Macro 90% A-, Hygiene 71% C-)* | **95 (A)** *(Macro 96% A, Hygiene 93% A)* | **+13** *(Hygiene +22%)* | **97 (A+)** *(Macro 99% A+, Hygiene 95% A)* | Only `D2.1` (`+10` on `Text`, blocked on upstream `android-hybrid`) plus deferred/copied/non-urgent items outside scope. |

### 5.2 Round 2 Iteration Decision

A second consolidation round is **not** warranted right now:
1. Both `gpu/` and `game/` already score **100/100 (A+)** with zero production `.rs` files at or above `1,250` lines and every shipping invariant verified automatically.
2. `2D UI Graphics` already sits at its exact **93/100 (A)** policy ceiling (`60/60` Macro, `16/16` Invariants); its remaining deductions are intentionally deferred or copied (`canvas-painter/`, `canvas/`, `painted/` per §4) plus one file (`scene/src/live_input.rs`, `1,285` lines) that sits `215` lines below the cap and is currently blocked behind the same upstream `android-hybrid` failure (`exact-android` depends directly on `exact-scene`).
3. `Text`'s single high-leverage remaining gain (`+10` points from `D2.1`) is already implemented and verified; its remaining deductions are `LLP 1230`'s in-flight `kernel/` retirement (`-3`) and `text/engine/src/lines/paint.rs` (`1,276` lines, `-1`, also behind `exact-android`).

Revisit only after upstream repairs `android/hybrid/tests/apps.rs:306` (to land `D2.1` immediately) and after `LLP 1230` finishes retiring `kernel/` and `textflow/`.
