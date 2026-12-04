# LLP 1208: Expressive visuals and physical spectacle in the exact3 game engine, linked strictly by use

**Type:** RFC
**Status:** Implemented (2026-12-04). Implementer: `game/` visual and physics lane. Shipping consumer: `exact-game-spectacle` (6-scene Web + iOS interactive showcase) and adopting in-tree games (`plant-life`, `wharf`, `lantern-isle`, `arena-shooter`).
**Governs:** `game/atmosphere/`, `game/water/`, `game/destruction/`, `game/soft/`, `game/fixtures/spectacle/`, `apps/spectacle/`, `apple/world/`, `apple/tool/src/build/world.rs`
**Systems:** `game/render-core`, `game/post`, `game/3d`, `game/fx`, `game/physics`, `game/atmosphere`, `game/water`, `game/water/physics`, `game/destruction`, `game/soft`, `game/fixtures/spectacle`, `apple/world`, `apple/tool`, `apps/spectacle`
**Related:** LLP 1172 (P1, P9, P11, P12, P13, P15, P16), LLP 1177.010 (W1–W9), LLP 1183 (game engine), LLP 1183.000 (capabilities), LLP 1183.007 (lit 3D), LLP 1183.008.020 (soft bodies), LLP 1183.010 (particles and trails), LLP 1187 (direct native GPU backends), LLP 1187.000 (Apple Metal mount), LLP 1187.001 (Vulkan Android surface), LLP 1188 (deterministic rigid-body physics), LLP 1206 (values), LLP 1207 (D9), LLP 1208.000–LLP 1208.010

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1208/zero-unused-cost` | A game that does not link an LLP 1208 capability crate incurs zero binary bytes, zero Wasm bytes, zero GPU pipelines, and zero frame work from it (P9, §2). | `cargo test -p exact-apple-tool wrapper_links_only_declared_world_crates` | holds |
| `1208/tier-a-determinism` | Every Tier A simulation capability (buoyancy, fracture/blast impulses, XPBD soft bodies and cloth) produces bit-identical world digests across `arm64`, `x86-64`, and `wasm32` and across save/load/rollback (§1). | `cargo test --manifest-path game/fixtures/spectacle/Cargo.toml` | holds |
| `1208/compute-free-portability` | Every Showstopper capability executes exclusively over `gpu/device` render passes (vertex/fragment pipelines, storage/uniform buffers, linear HDR targets, and depth reads) so WebGPU, Metal, and Vulkan run one shader path without compute-pass divergence (§3). | `cargo test --manifest-path game/fixtures/spectacle/Cargo.toml` | holds |
| `1208/forbid-unsafe` | Every new crate introduced under this family enforces `#![forbid(unsafe_code)]` and passes `bun game/scripts/unsafe.mjs` (§2). | `bun game/scripts/unsafe.mjs` | holds |
| `1208/four-scene-showcase` | `exact-game-spectacle` exercises all four Showstoppers, a fifth scene drawing on them together (LLP 1208.009), and a sixth whose producer brings its own sun cascades (LLP 1208.010), with instant scene switching and builds cleanly for both Web (Wasm + WebGPU) and native iOS (Metal via `apple/world`) (§6). | `cargo test --manifest-path game/fixtures/spectacle/Cargo.toml` | holds |

## Summary

The exact3 game engine already ships lit 3D solids, cascaded sun shadows, clustered dynamic lamps, skeletal animation with sockets, SSAO, bloom, deterministic rollback-safe FX timelines, and fast bit-exact 2D/3D rigid-body physics across Web, iOS Metal, and Android Vulkan. To elevate games from clean 3D prototypes to visually unforgettable worlds without compromising exact3's determinism, cross-architecture digests, or tiny delivery sizes, this RFC family defines five expressive visual and physical capability areas (LLP 1208.000–1208.004) and four concrete Showstopper deliverables built first (LLP 1208.005–1208.008):

1. **Showstopper I (LLP 1208.005):** AgX tone mapping, procedural atmospheric sky, depth-coupled volumetric fog & sun shafts, and render-pass Radiance Cascades global illumination.
2. **Showstopper II (LLP 1208.006):** Stylized physical water with shared CPU/GPU Gerstner waves, depth absorption, shoreline foam, caustics, Fresnel reflections, and deterministic rigid-body buoyancy.
3. **Showstopper III (LLP 1208.007):** Explosions, deterministic pre-fractured rigid-body destruction, 6-way directional-lit billowing smoke & fireballs, expanding shockwave refraction, and projected scorch decals.
4. **Showstopper IV (LLP 1208.008):** Deterministic paged XPBD cloth, ropes, and volume-preserving soft bodies with smooth dynamic mesh presentation and wind/collider coupling.

Every capability is **strictly pay-for-what-you-use (P9)**: delivered as an independent crate (or explicit `Effect` / `Producer` opt-in) with zero cost to `hello`, `drift`, `wharf`, `plant-life`, or any game that does not register it.

## 1. The Two-Tier Determinism Boundary

Visual spectacle fails in deterministic engines when presentation state leaks into simulation state or when GPU readbacks diverge across vendors. LLP 1208 enforces a hard structural split:

- **Tier A — Deterministic Simulation Capabilities:** Capabilities that affect gameplay positions, contacts, trajectories, or hitboxes (Gerstner wave height evaluation for buoyancy, blast impulse & fracture spawning, XPBD cloth/rope/soft-body particle steps, wind-field queries).
  - Written in pure `#![forbid(unsafe_code)]` Rust using strict `f32` operations (`+`, `-`, `*`, `/`, comparisons, `exact_game_math::sqrt`; no `mul_add`, no platform-divergent libm transcendentals without pinned polynomials).
  - State lives exclusively in saved ECS components/resources or CoW-paged buffers owned by the `World` (P12: zero globals).
  - Bit-identical across `arm64`, `x86-64`, `wasm32 -simd128`, and `wasm32 +simd128`, and invariant under save, load, fork, and rollback.
  - Visual presentation reads Tier A state strictly through `present` looks (`Look` values) and interpolated pose/mesh buffers, never mutating the `World`.

- **Tier B — Presentation-Only GPU Capabilities:** Capabilities that affect pixels only (AgX tone mapping, procedural atmospheric sky, volumetric fog/god rays, Radiance Cascades bounce light, water refraction/foam/caustics shading, 6-way lit smoke shaders, shockwave screen distortion, projected decals, GPU fluid advection, weather droplets).
  - Driven solely by immutable `Look` records and the renderer's displayed tick/phase.
  - Zero reads from GPU back to CPU simulation; zero entries in saves or world hashes.
  - Because `Sim` never observes Tier B outputs, GPU vendor rounding differences across Apple Metal, Android Vulkan, and browser WebGPU never break replay or rollback determinism.

## 2. Strictly Pay-For-What-You-Use (P9) Architecture

No feature in LLP 1208 may enter `exact-game-core`, `exact-game-store`, or any default registration list unconditionally:

1. **Crate-per-capability isolation:** Each Showstopper ships in its own crate under `game/` (`exact-game-atmosphere`, `exact-game-water`, `exact-game-water-physics`, `exact-game-destruction`, `exact-game-soft`), depending only on the minimum engine seams (visual-only `exact-game-water` does not pull `exact-game-physics-3d`; `exact-game-soft` pulls neither `exact-game-3d` nor `exact-game-physics-*`). No Cargo features and no `build.rs`.
2. **Explicit registration, opt-in hooks, and per-app iOS world linking:**
   - Post-processing effects implement `exact_game_post::Effect` and activate only when a game calls `.effect::<E>()` on `Post::lit()`.
   - Custom 3D passes implement `exact_game_render_core::Producer` and activate only when registered on the `Renderer`. Producers never duplicate `Solids` looks (`E0253`); each declares its own small lighting/environment look.
   - Simulation steps run only when the game registers the capability's component list and calls its step function in `Game::tick`.
   - On Apple iOS (`apple/world` + `apple/tool`), apps link strictly the world crate(s) listed in their `app.json` `"worlds"` map rather than linking every fixture statically into one shared archive, keeping `hello`, `plant-life`, `wharf`, and `spectacle` isolated.
3. **Zero-cost ratchets and Wasm hygiene:** Existing games (`hello`, `drift`, `wharf`, `plant-life`, `lantern-field`, `easel`) MUST show zero byte growth in `apple/ratchets.toml` and `game/web/bytes-ledger-recorded.json`, zero new shaders compiled, and zero new GPU passes scheduled. New crates ban `BTreeMap`/`BTreeSet` (`assertNoOrderedMap`), `f32::clamp`/`format!` (`floatLimit = 0`, using branchless `.max(lo).min(hi)`), and raw `.sort()` (using `exact_game_core::data::shared_sort_by`), and use explicit `.wrapping_*` arithmetic in hashes (`overflow-checks = true` in release).
4. **Minimal render-core / post seam extensions (dead when unused):**
   - `game/post`: allow multi-pass `EffectSteps` to declare `"post.depth"` reads (`Sampled::Depth` at `@binding(1)`) and pass `entry.depth` to the single-pass fallback.
   - `game/render-core`: fix `frame.rs` `depth_from(PassTarget::Depth(..))` to keep `Store::Store`; add `ScheduledPass::named_only()`, `Pipeline::single_sample()`, `ScheduledPass::copy_before(src, dst)` (`Command::CopyTexture` on non-MSAA named targets), and optional ordered post-opaque overlay slots (`Decals` -> `Water` -> `Plumes`) before `Post` effects. Games without overlay producers schedule zero extra passes and zero copies.
   - Dynamic frame-rate-interpolated meshes (`SoftRenderer`, sorted `BlastPlumeRenderer`) use existing `Registrar::frame_buffer` + `Producer::frame()` vertex pulling (no new vertex-upload seam).

## 3. Compute-Free Cross-Backend Portability

`gpu/device` (LLP 1183.007, LLP 1187) intentionally provides render passes without compute passes so one validated WGSL path compiles identically across WebGPU (including Safari/mobile WebGPU), Apple Metal, and Android Vulkan. Every LLP 1208 Showstopper honors this constraint:

- Fullscreen passes (volumetric fog, Radiance Cascades levels, shockwave distortion, AgX tone mapping) run as `Effect` or `EffectSteps` full-screen triangles over `Rgba16Float` targets with optional `post_depth` reads.
- Dynamic world surfaces (Gerstner water grids, XPBD cloth & soft-body meshes, 6-way lit smoke quads, projected decal boxes) run as `Producer` vertex/fragment draws over `Linear` HDR targets reading `exact_globals` and, where needed, copied opaque scene color/depth (`post.opaque_color`, `post.opaque_depth`).
- **Vulkan preflight depth-sampler rule (`gpu/vulkan/src/preflight.rs`):** Any pipeline binding a `Depth32Float` texture (`post.depth`, `post.opaque_depth`) MUST NOT bind a `Filter::Linear` sampler in the same draw (`filtered: false`); bilinear color fetches alongside depth use a 4-tap manual `textureLoad` helper in WGSL.
- Future compute-accelerated fluid/voxel tiers (LLP 1208.001, LLP 1208.004) remain explicitly gated behind an optional `gpu/device` compute extension RFC so they never block WebGPU/Metal/Vulkan shipping parity.

## 4. Capability Map (Five Areas + Four Showstoppers)

### Five Capability-Area Sub-RFCs
- **LLP 1208.000** — *Surfaces, atmosphere, interactive foliage, and destructible environments* (water, sky/volumetrics, wind/displacement foliage, fracture orchestration).
- **LLP 1208.001** — *Fluids, lit smoke, fire, and dynamic weather* (GPU stable fluids, 6-way directional lit smoke/fire, rain/snow/wetness/lightning).
- **LLP 1208.002** — *Soft bodies, cloth, ropes, and physics-driven secondary motion* (deterministic XPBD cloth/ropes/soft bodies, spring bones, ragdolls).
- **LLP 1208.003** — *Global illumination, projected decals, and cinematic post-processing* (Radiance Cascades GI, projected decals/trails, AgX/LUTs, SSR, DoF, motion blur, distortion, stylized shading).
- **LLP 1208.004** — *Procedural splines, render-to-texture portals, and deformable terrain* (ribbons/lightning/beams, portals/mirrors, heightfield/SDF/voxel carving).

### Four Showstopper Sub-RFCs (Built First)
- **LLP 1208.005** — *Showstopper I: AgX tone mapping, atmospheric sky, volumetric fog, and Radiance Cascades GI.*
- **LLP 1208.006** — *Showstopper II: Stylized physical water with Gerstner waves, depth foam, caustics, and deterministic buoyancy.*
- **LLP 1208.007** — *Showstopper III: Explosions, pre-fractured rigid-body destruction, 6-way lit smoke, shockwaves, and scorch decals.*
- **LLP 1208.008** — *Showstopper IV: Deterministic XPBD cloth, ropes, and squishy soft bodies.*
- **LLP 1208.009** — *Showcase Scene 5: Cliff Citadel, a gothic town on a cliff built from the engine's lit solids, particles and post chain.*
- **LLP 1208.010** — *Showcase Scene 6: Beechwood, a walk through a procedural autumn beech wood whose own sun cascades light the mist.*

## 5. Budgets and Performance Bars

| Capability Crate | Wasm Delta Bar (Brotli) | Target Frame Budget (1080p M-series / iPhone 15 / WebGPU) | Determinism Class |
|---|---|---|---|
| `exact-game-atmosphere` (Showstopper I) | ≤ 14 KiB | ≤ 1.5 ms GPU (sky + volumetric fog + 4-level Radiance Cascades + AgX) | Tier B |
| `exact-game-water` (Showstopper II) | ≤ 12 KiB | ≤ 0.6 ms GPU + ≤ 0.15 ms CPU (64 buoyant bodies) | Tier A + B |
| `exact-game-destruction` (Showstopper III) | ≤ 16 KiB | ≤ 1.0 ms GPU + ≤ 0.8 ms CPU (64 active fractured debris bodies) | Tier A + B |
| `exact-game-soft` (Showstopper IV) | ≤ 14 KiB | ≤ 0.4 ms GPU + ≤ 0.6 ms CPU (4 awake cloth/soft bodies, 0 ms sleeping) | Tier A + B |

All new crates obey W1–W9 (LLP 1177.010): every claimed behaviour has a test and a seeded failure that the test refuses; every source file stays at or under 1,500 formatted lines.

## 6. The Six-Scene Showcase Game (`exact-game-spectacle`)

To force real integration and give immediate visual proof on Web and iOS (LLP 1207 D9), `game/fixtures/spectacle` (and its app wrapper `apps/spectacle`) links all four Showstopper crates into one art-directed interactive showcase sharing cascaded shadows, SSAO, `AtmosphericFog`, `Bloom`, and `AgxToneMap` across every scene:
- **Instant scene switching & unified controls:** Keys `1`–`6`, Prev/Next, and a non-occluding glass HUD (`>92%` viewport canvas, compact iPhone-portrait-safe `[ 1 Dusk ] [ 2 Harbor ] [ 3 Blast ] [ 4 Soft ] [ 5 Citadel ] [ 6 Wood ]` tabs, each glass (`backgroundMaterial="glass"`, merged by the row's `glassGroup`, the current scene's colour painted under its glass), which the web draws as a blur and the UIKit host does not present yet, contextual toy buttons, `[ Reset ]`, `[ Hide HUD ]`) switch cleanly in one tick. Drag-to-orbit + tap-to-raycast-interact works identically across Desktop Web and iPhone touch, and every scene opens with an automatic first-2-seconds hero micro-event.
- **Scene 1 — Lantern Dusk Valley (Showstopper I):** Pierced sandstone colonnade, fluted octagonal columns, concave pale travertine alcoves, shallow wet reflecting basin, ribbed paper lanterns, and drifting sky lanterns under a golden-hour 10° sun with volumetric god rays, height fog, Radiance Cascades colored bounce light, and AgX tone mapping (tap to launch lanterns, scrub time of day, toggle GI/rays).
- **Scene 2 — Storm Harbor (Showstopper II):** Curved timber pier, breakwater jetty, sweeping headland lighthouse, and terraced golden-sand shoal dropping into a cobalt trench under a radial infinite-horizon Gerstner ocean with depth absorption, shoreline foam, caustics, Fresnel reflections, and buoyant crates, banded barrels, bell buoys, and a lantern raft (tap water to drop splashing cargo, switch Calm/Swell/Storm).
- **Scene 3 — Demolition Yard (Showstopper III):** 3-story fortified stone watchtower, twin flying arch bridge, and hazard-red explosive drums ready to blast apart on tap/click or trigger, unleashing pre-fractured rigid-body rubble, chain-reaction barrel fuses, clustered blast flashes, 6-way lit billowing fireballs & smoke plumes, ember sparks, an expanding shockwave ring, camera trauma shake, and persistent ground scorch decals (tap anywhere to detonate, hero collapse, instant rebuild).
- **Scene 4 — Wind Pavilion (Showstopper IV):** Tiered stone/timber pagoda pavilion with swallowtail gold-trimmed silk pennants rippling with backlit translucency, swinging XPBD lantern ropes carrying dynamic `Lamp`s, and rounded glossy translucent cyan/amber/coral jelly cushions bouncing and squashing down stepped stone pedestals (tap to pluck cloth or drop jellies, trigger wind gusts).
- **Scene 5 — Cliff Citadel (LLP 1208.009):** A gothic cathedral town on a cliff plateau at golden hour: a walled town with lit windows, a spur town over an arched bridge, four waterfalls into a misty chasm, forest, snowy far peaks and a cumulus deck, and a burning quarter under rising smoke. The camera flies through the gate toward the cathedral until a pointer takes over (tap roofs to kindle, Kindle, Fly / Free Look).
- **Scene 6 — Beechwood (LLP 1208.010):** A walk down a lane through an old beech wood in autumn at sunrise, the low sun breaking through the crowns in shafts the morning mist makes visible: some three hundred procedural beeches, saplings, ferns and fallen logs, and about 674,000 sprays of leaves, under the wood's own two sun cascades. A drag looks about while the walk goes on (tap or Gust to send a gust through the crowns that tears a flurry of leaves loose, Stop and Walk).

## 7. Delivery Sequence

1. **Wave 1 (Engine Seams + Showstopper I):** Land the minimal zero-cost `game/post` depth-step & `game/render-core` overlay/`CopyTexture`/`Store::Store` seams, and ship `exact-game-atmosphere` (AgX + atmospheric sky + volumetric fog/shafts + sub-atlas Radiance Cascades GI).
2. **Wave 2 (Showstopper II):** Ship `exact-game-water` (matching CPU/GPU 4-wave Gerstner math in `wave.rs` and `water.wgsl` + radial depth-aware `WaterRenderer` writing water depth to `post.depth`) and `exact-game-water-physics` (deterministic buoyancy via `apply_force`/`apply_torque`).
3. **Wave 3 (Showstopper III):** Ship `exact-game-destruction` (deterministic fracture with `remove_body`-before-`spawn_body` & debris ring cap + radial blast impulse, sorted 6-way lit `BlastPlumeRenderer`, manual-bilinear `ShockwaveDistort` `Effect`, `Cull::Front` `ScorchDecal` `Producer`).
4. **Wave 4 (Showstopper IV):** Ship `exact-game-soft` (deterministic paged XPBD cloth/ropes/cross-braced tetrahedral soft bodies with sleep/wake laws and `frame_buffer` 120 Hz vertex-pulled `SoftRenderer` + `Role::DepthOnly` shadow/depth pass).
5. **Wave 5 (Showcase + Per-App iOS World Link + Distribution):** Ship `exact-game-spectacle` + `apps/spectacle`, isolate per-app iOS world linking in `apple/world` + `apple/tool`, verify cross-arch digests, Wasm byte budgets, `scripts/gate`, land on `main`, and publish Web + iOS AppDrop links.
