# LLP 1228: Cinematic procedural 3D rendering, volumetric atmosphere, and visual look-dev

**Type:** RFC
**Status:** Implemented, 2026-12-08
**Governs:** `game/post/`, `game/3d/`, `game/render-core/`, `game/Cargo.toml`
**Systems:** `game/render-core/`, `game/post/`, `game/3d/`, `game/mesh-gen/`, `game/sky/`, `game/foliage/`, `game/terrain/`, `game/native/`, `game/fixtures/storm/`
**Related:** LLP 0000, LLP 1172, LLP 1177.010, LLP 1183, LLP 1183.007, LLP 1187, LLP 1207, LLP 1225.000, LLP 1226.004, LLP 1228.000, LLP 1228.001, LLP 1228.002, LLP 1228.003, LLP 1228.004
**Scope:** Extend `exact3`'s opt-in 3D game rendering stack so outdoor, volumetric, and procedurally authored cinematic 3D worlds (raymarched volumetric skies/clouds and depth-intersecting tornado vortices, single-draw GPU-procedural wind-swayed backlit foliage fields, shadow-receiving procedural PBR terrain and roads, opt-in AgX filmic tone mapping, directional Mie aerial perspective with sun shafts, procedural mesh builders, and fast offscreen look-dev PNG snapshots) run deterministically across WebGPU, Apple Metal, and Android Vulkan while strictly preserving `P9` (`0 B` in UI-only apps such as `apps/hello`, and `0 B` + identical shader digests in existing 3D games such as `apps/plant-life`, `drift`, `greybox`, and `lantern-field`).

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1228/p9-zero-cost-and-zero-digest-churn` | UI-only apps (`apps/hello`) and existing 3D games (`apps/plant-life`, `drift`, `greybox`, `lantern-field`) link zero bytes of `exact-game-mesh-gen`, `exact-game-sky`, `exact-game-foliage`, and `exact-game-terrain`, preserve `ToneMap` and `Bloom` shader digests byte-identically, and incur zero runtime pass cost when `AgX`, `AerialPerspective`, or `VolumetricVortex` are unregistered (`P9`). | `cargo test --manifest-path game/Cargo.toml -p exact-game-post -p exact-game-mesh-gen -p exact-game-sky -p exact-game-terrain -p exact-game-foliage -p exact-game-storm` | holds |
| `1228/single-authoritative-lighting-and-wgsl-parity` | All new opt-in 3D producers receive lighting derived from one authoritative `exact_game_3d::SceneLighting` value per tick (avoiding `render-core` `E0253` duplicate-look registration), share `exact_game_3d`'s shadow cascade receiver and calibrated physical cd/m² radiance budget, share one analytical cloud-shadow attenuation function, and bake one WGSL source through `exact-game-bake` verified fail-closed against Metal MSL and Vulkan SPIR-V (`spirv-val`) with zero process-global mutable state (`P11`, `P12`). | `cargo test --manifest-path game/Cargo.toml -p exact-game-post -p exact-game-mesh-gen -p exact-game-sky -p exact-game-terrain -p exact-game-foliage -p exact-game-storm` | holds |
| `1228/storm-showcase-verified-visual-and-cost-laws` | The `game/fixtures/storm` showcase exercises all five sub-RFCs end-to-end with verified O(1) CPU foliage scaling (W10), deterministic offscreen PNG snapshots via `exact-game-native`, quantitative contrast/occlusion/exposure metrics (sunward-vs-shadowed ground contrast, foreground-over-vortex depth occlusion, non-clipped highlight roll-off), and cross-backend Metal/Vulkan shader validation (`D1`–`D5`). | `cargo test --manifest-path game/Cargo.toml -p exact-game-post -p exact-game-mesh-gen -p exact-game-sky -p exact-game-terrain -p exact-game-foliage -p exact-game-storm` | holds |

## Ground-truth baseline (`a5ed3c722`)

At `a5ed3c722`, `exact3`'s game rendering stack provides:

- **Linear HDR + cascaded shadows (`game/3d`)**: `Solids` renders PBR metallic/roughness geometry into `Rgba16Float` linear light (lux and cd/m²) with up to three texel-snapped sun shadow cascades (`"sun.0"`..`"sun.2"` in `game/3d/src/cascade.rs`), clustered `Lamp`/`Spot` lights, opt-in `EnvironmentMap` HDRI/SH IBL (`game/3d/src/ibl.rs`), built-in `Environment::fog` exponential height fog (`game/3d/src/lit.wgsl`), opt-in GPU wind sway and backlit translucency (`game/3d/src/effects.rs`), and GPU-evaluated `Particles3D` (`game/3d/src/particles.rs`).
- **Composable pass scheduler (`game/render-core`)**: `Producer`, `Registrar::depth_passes`, `PassTarget::Linear`, `Draw::count(n)` with `Pipeline::procedural()`, `Registrar::displayed_tick()` (`exact_globals.time`), and `Registrar::deadline()` already support multi-pass schedules, shared shadow cascade matrices in `exact_globals.reads`, and zero-CPU GPU instancing.
- **HDR post chain (`game/post`)**: `Post::lit` supports single-pass depth-aware effects (`AmbientOcclusion` reconstructing world positions from `exact_globals.view_proj` + `post_depth`) and multi-step fractional HDR pyramids (`Bloom` via `EffectSteps`), plus `Grade`, `ToneMap` (`None`, `Reinhard`, `Filmic`), and `Vignette`.
- **Headless offscreen capture & baking**: `exact-game-native` already supports `--held --ticks N --screenshot PNG --report JSON --size WxH` (`game/native/src/held.rs`), and `exact-game-bake` (`game/bake/`) bakes and verifies unified Metal/Vulkan shader bundles.

## Scope & owner waiver (`RULES.md` §Scope, `DEFERRED.md`)

This program is an owner-requested opt-in 3D capability and reference showcase expansion (`LLP 1228`, 2026-12-08) built strictly behind `P9` crate and effect boundaries so beta UI apps (`apps/hello`) and existing shipping games (`drift`, `wharf`, `greybox`, `plant-life`) incur zero bytes and zero shader churn. Every fresh crate carries its own `pieces.toml` row, W1 check with seeded behavioural refusals, W2 ceiling, W3 public interface, and W10 counted cost law where applicable, landed sequentially one verified slice at a time.

## Shared physical radiance & post-chain contract

Every 3D producer (`Solids`, `VolumetricSky`, `VolumetricVortex`, `ProceduralTerrain`, `FoliageField`, `Particles3D`) outputs linear HDR radiance in **cd/m²** (`Sun::illuminance / PI`): sunlit prairie surfaces `~8,000–22,000 cd/m²`, backlit golden cloud silver-lining `~18,000–35,000 cd/m²`, shadowed supercell core `~150–600 cd/m²`.

When combining the cinematic post effects on a lit view, the canonical active view order is:
1. **`AmbientOcclusion`** (opaque geometry depth from `Solids` + `ProceduralTerrain` in `post.depth`).
2. **`AerialPerspective`** (exponential height fog + Henyey-Greenstein Mie sun-aligned scattering + azimuthally matched horizon fade + guarded crepuscular sun shafts over opaque scene depth; scenes using `AerialPerspective` set `Environment.fog.density = 0.0` so `Solids` are never double-fogged).
3. **`VolumetricVortex`** (half-res depth-aware raymarch + `filtered: false` depth-aware composite over the already-fogged scene, applying its own exact in-volume extinction at march distance `t` so the funnel is never double-fogged or pierced by sky sun shafts).
4. **`Grade` (exposure)** (scales physical cd/m² radiance into display-referred HDR before `Bloom` thresholding!).
5. **`Bloom`** (thresholds post-exposure highlights: golden sky break, backlit cloud edges, glowing windows).
6. **`AgX`** (opt-in highlight-desaturating filmic tone curve rolling bright highlights smoothly toward creamy white).
7. **`Vignette`** (subtle edge framing).

## Sequencing & W2 budgets

| Slice | Sub-RFC | Scope | Crates touched / added | W2 ceiling |
|---|---|---|---|---|
| 1 | `LLP 1228.000` | Multi-step depth-reading `EffectSteps` (max 4 total reads, `filtered: false` Vulkan depth rule, `d.single` depth fallback), `Parameters::vec4`, `Effect::TIME` (`validate_shader_with_time` + `deadline`), opt-in `AgX` effect, opt-in `AerialPerspective` effect | `game/render-core` (+10 lines), `game/post` | `game/post` within `game` (+520 lines) |
| 2 | `LLP 1228.001` | `exact-game-mesh-gen` (`ProceduralMesh` -> `exact_game_3d::Shape`: boxes, gables, arches, tapered cylinders, perspective-safe catenary tubes, wind-sculpted foliage clusters, height grids) + `exact-game-3d` shared `SHADOW_PASSES`, `shadow_receiver_wgsl`, `Solids::no_sky()`, and opt-in `Solids::cloud_shadow()` hook | `game/mesh-gen` (new), `game/3d` (+80 lines) | `game/mesh-gen`: 800 lines |
| 3 | `LLP 1228.002` | `exact-game-sky`: direct `VolumetricSky` far-plane producer reading authoritative `Sun`/`Environment` + shared analytical `cloud_shadow_wgsl()` + `VolumetricVortex` depth-aware half-res `Post::Effect` (`filtered: false`, UV from target size, full sRGB transfer handling) | `game/sky` (new) | `game/sky`: 1,100 lines |
| 4 | `LLP 1228.003` | `exact-game-terrain` (direct `ProceduralTerrain` receiving `Solids`'s `"sun.0..2"` cascades + shared cloud shadows + rutted dirt road PBR + shared verified `elevation(x, z)`) and `exact-game-foliage` (single-record `Draw::count` multi-tier GPU-procedural wheat/grass reading `Sun`/`Atmosphere`/`Environment`, receiving `"sun.0..2"` + cloud shadows, zero `BASE_INSTANCE` requirement, no `post.depth` aliasing) | `game/terrain` (new), `game/foliage` (new) | `game/terrain`: 700 lines; `game/foliage`: 750 lines |
| 5 | `LLP 1228.004` | Enrich `exact-game-native --held --screenshot --report` with frame luminance/clipping diagnostics (no duplicate snapshot crate) + `game/fixtures/storm` "Approaching Storm" showcase + iterative visual look-dev qualification + Metal/Vulkan bake & P9 verification | `game/native` (+45 lines), `game/fixtures/storm` (new) | `game/fixtures/storm`: 1,200 lines |
