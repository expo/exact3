# LLP 1239: Metal Bounded DrawIndexedIndirect, Painter Slice 2 (EXGL Glyph Atlas & GPU Blur), and Vector Swarm Trial Game

**Type:** RFC
**Status:** Implemented, 2026-12-09
**Systems:** `gpu/metal/`, `gpu/painter/`, `gpu/vulkan/src/profile.rs`, `game/hosted/`, `game/android/src/{product,vulkan}.rs`, `android/shell/src/{android,post}.rs`, `apple/world/src/host.rs`, `android/tool/src/{world_table,hybrid_verify,tests}.rs`, `android/hybrid/build.sh`, `game/fixtures/vector-swarm/`, `apps/vector-swarm/`, `rules/DEFERRED.md`, `pieces.toml`, `llp/0000-exact3.explainer.md`
**Governs:** `gpu/metal/shim/clamp_indirect.metal`, `gpu/metal/src/indirect.rs`, `gpu/metal/tests/indexed_indirect.rs`, `gpu/painter/src/encode.rs`, `gpu/painter/src/gpu.rs`, `gpu/painter/src/glyph.rs`, `gpu/painter/src/glyph.wgsl`, `gpu/painter/src/gpu_blur.rs`, `gpu/painter/src/blur.wgsl`, `gpu/painter/tests/glyph_and_blur.rs`, `game/fixtures/vector-swarm/`, `apps/vector-swarm/`
**Related:** LLP 0000, LLP 1177.010, LLP 1187, LLP 1187.002, LLP 1207, LLP 1221.000, LLP 1225.000, LLP 1232.002, LLP 1233.000, LLP 1236.000

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1239/metal-indexed-indirect` | `exact-gpu-metal` executes `Command::DrawIndexedIndirect` safely on sub-sliced index buffers via a lazily loaded pure-MSL compute clamping pass (`exact_clamp_indexed_indirect`), pooled `StorageModePrivate` scratch ring, 0-allocation warm frames, 0-cost fast path for passes with zero indirect draws, and a W1 seeded bypass test (`seed_bypass_indirect_clamp`) (D1). | `cargo test --manifest-path gpu/Cargo.toml -p exact-gpu-metal --test indexed_indirect` | holds |
| `1239/painter-slice2-glyph-and-blur` | `exact-gpu-painter` decodes `EXGL` v1–v3 fail-closed, rasterizes alpha (`R8Unorm`) + color (`Rgba8Unorm`) glyphs into dual shelf-packed atlases with in-flight submission eviction safety, executes seam-free tiled GPU two-pass separable Gaussian blur (`BLUR_WGSL`), supports `Bgra8Unorm` and `Rgba8Unorm`, exports `encode_step`/`observe_embedded_replies`, stays `<= 12 MiB` real `MetalMemory`, and emits zero WGSL markers under `--cfg exact_baked_shaders` (D2). | `cargo test --manifest-path gpu/Cargo.toml -p exact-gpu-painter --test glyph_and_blur` | holds |
| `1239/vector-swarm-trial` | `game/fixtures/vector-swarm` and `apps/vector-swarm` exercise compute-culled `Command::DrawIndexedIndirect` and `exact-gpu-painter` Slice 2 (analytic rings, `EXGL` v3 alpha+color badges, GPU Gaussian blur) in one hosted native frame loop across Metal, Vulkan, and wgpu with zero WGSL/naga in `--cfg exact_baked_shaders` release builds and zero bytes in `apps/hello` (D3). | `cargo test --manifest-path game/Cargo.toml -p exact-game-vector-swarm` | holds |

## Summary

Following the Tier-2 text and layout convergence in `LLP 1236`, two graphics capabilities remained blocked from real hardware exercise:

1. `gpu/metal` rejected `Command::DrawIndexedIndirect` because Metal's `drawIndexedPrimitives` requires GPU-side index-range validation to match WebGPU/`wgpu-core` bounds guarantees on sub-sliced index buffers.
2. `gpu/painter` lacked GPU text rendering (`EXGL` glyph atlas) and GPU-accelerated blur passes, and had no live native game consumer exercising it on physical phones.

Per `rules/DEFERRED.md` (owner waiver recorded 2026-12-09) and `LLP 1207` D9, this RFC specifies three concrete decisions (**D1**–**D3**) driven by a compact in-tree trial game (`apps/vector-swarm` / `game/fixtures/vector-swarm`) that exercises both subsystems end-to-end on real Metal and Android Vulkan GPUs while keeping `gpu/` a pure leaf workspace and adding `0 B` to `apps/hello`.

## Decisions (D1–D3)

### D1. Safe slice-bounded `Command::DrawIndexedIndirect` in `gpu/metal` and honest Vulkan capability gating

- Compile `gpu/metal/shim/clamp_indirect.metal` into `$OUT_DIR/clamp_indirect.metallib` inside `gpu/metal/build.rs` using pure MSL (zero WGSL tokens).
- `exact_clamp_indexed_indirect` checks `ulong(firstIndex) + ulong(indexCount) > ulong(maxIndices)` in 64-bit unsigned arithmetic (preventing `u32` wraparound) and zeroes `(indexCount, instanceCount, firstIndex)` when out of bounds, matching `wgpu-core` indirect validation.
- Lazily load the metallib and allocate a 3-slot `StorageModePrivate` scratch ring (`gpu/metal/src/indirect.rs`) retired in `MetalDevice::reap` and accounted in `MetalMemory::belt_idle` / `in_flight`. Passes with zero `DrawIndexedIndirect` commands skip the compute encoder and allocate zero bytes (`P9`).
- Expose `Capabilities::INDIRECT_FIRST_INSTANCE` on `gpu/vulkan` only when `draw_indirect_first_instance && maintenance5 && robustness2` all hold so `VulkanPreflight` never accepts capability negotiation and later rejects `DrawIndexedIndirect`. Negotiate `INDIRECT_FIRST_INSTANCE` as an optional capability in `apple/world/src/host.rs` and `game/android/src/vulkan.rs` with clean fallback when unsupported.

### D2. `gpu/painter` Slice 2: `EXGL` v1–v3 dual-atlas glyph cache, tiled GPU Gaussian blur, and embedded `Frame` encoding

- Keep `gpu/painter` inside the pure leaf `gpu/` workspace (`vector/tests/convergence_boundaries.rs`).
- Add fail-closed `decode_exgl` / `encode_exgl_v3`, host-pluggable `GlyphRasterizer`, `GlyphAtlasCache` (dual `256×256 R8Unorm` 64 KiB + `256×256 Rgba8Unorm` 256 KiB shelf-packing atlases with 1px gutters and in-flight submission eviction safety), `PainterCommand::GlyphRuns`, and `GLYPH_WGSL` reusing the 36-byte vertex layout (`gpu/painter/src/glyph.rs`).
- Add `PainterCommand::BlurRect` and `BLUR_WGSL` using dedicated `128×128` ping-pong render targets plus compact seam-halo textures (`BLUR_ROW_HALO`, `BLUR_COL_HALO`) for seam-free multi-tile two-pass separable Gaussian blur across arbitrary regions (`gpu/painter/src/gpu_blur.rs`).
- Keep `PAINTER_WGSL` and `DESTINATION_WGSL` byte-for-byte unchanged, gate all `*_WGSL` strings under `#[cfg(not(exact_baked_shaders))]`, support `Painter::with_target_format(Format::Rgba8Unorm | Format::Bgra8Unorm)`, and provide `encode_step` / `observe_embedded_replies` / `reset_for_generation` so `game/` worlds can drive `Painter` without owning `&mut impl Device`.
- `Replay::new_overlay` specializes the same replay planner for source-over fills and strokes, glyph runs and blur rectangles. These lists need no masked glyphs, path shadows or scratch texture for blend operators. Blur tiles still copy from the canvas. The first encode step refuses other commands before writing to the frame. The painter test compares the commands and upload bytes of a mixed overlay with `Replay::new_with_rasterizer`.
- Hold real `MetalMemory <= 12 MiB` (`PAINTER_MEMORY_CAP_BYTES`) with all subsystems and two active flight slots.

### D3. `FrameOverlay` seam and Vector Swarm in-tree trial game (`game/fixtures/vector-swarm`, `apps/vector-swarm`)

- Add an opt-in `FrameOverlay` trait on `exact-game-hosted::HostedWorld` (`with_frame_overlay`, `0 B` when unconfigured) invoked after `session.frame` renders into the mounted picture texture and before presentation, forwarding decoded `EXGSKEY1` keys, host replies, and continuous frame demand (`wants_continuous_frames`).
- Fix `android/shell/src/android.rs` so `activity.posts.close()` runs in the `close(...)` (`nativeDestroy`) adapter rather than in `stamp(...)` (`nativeStart`/`nativeResume`/`nativeWindowFocus`), preserving Contract `postMessage(..., "world")` delivery across Android lifecycle startup and focus transitions (verified by `post::tests::android_stamp_adapter_never_closes_post_inbox`).
- Support `[package.metadata.exact.world] capabilities = true` in `android/tool/src/world_table.rs` so capability-aware Android worlds receive live negotiated `Capabilities` via `hosted_world_with_assets` without requiring an `EXASBND1` asset bundle.
- Build `game/fixtures/vector-swarm` (`exact-game-vector-swarm`) + `apps/vector-swarm` (full-bleed `viewport-fit="cover"` Contract HUD) combining:
  - Deterministic `exact-game-core::Game` neon arena simulation (`pulse`, `spawn`, `toggle_blur`, `reset`, pointer steering).
  - One 64-lane workgroup in `cull_swarm.wgsl` marks rejected inputs in the two zero offset words of the 20-byte `DrawIndexedIndirectArgs`. Storage barriers separate marking, reading and restoring the offsets. Subtracting earlier rejections from each input index preserves snapshot order at opaque overlaps. The host initializes the arguments once per buffer. Lane zero writes the visible count even for an empty draw. Without `INDIRECT_FIRST_INSTANCE`, `DrawIndexed` uses the live count and the shader collapses any unused tail to zero radius.
  - Same-frame `exact-gpu-painter` Slice 2 overlay drawing analytic vector rings + ship, GPU two-pass Gaussian blurred HUD glass banner, and `EXGL` v3 alpha text + RGBA8 color badge glyphs.
  - Use `Replay::new_overlay` on web and native. While the painter awaits GPU completion, keep the drone pass and telemetry live and defer shaping and rasterization until a submission slot is available.
  - Full `exact-game-bake` `examples/bake_shaders.rs` baking all 6 shaders for Vulkan and Metal with zero WGSL/naga in `--cfg exact_baked_shaders` release builds.

## Hardware Qualification Readings (2026-12-09)

- **macOS Metal (`exact-game-vector-swarm` + `exact-gpu-metal` + `exact-gpu-painter`):** `Command::DrawIndexedIndirect` with `exact_clamp_indexed_indirect` compute clamping + `exact-gpu-painter` Slice 2 (dual glyph atlas + multi-tile GPU Gaussian blur) verified end-to-end with pixel readbacks and real `MetalMemory` (`8,921 KiB` tracked, `10,304 KiB` device <= `12 MiB` cap).
- **Physical Pixel 10a (`Mali-G715`, Android 16, Vulkan 1.3):** Installed verified `5.3 MiB` ARM64 APK (`verify-hybrid` pass, 0 WGSL/naga symbols). Confirmed live continuous rendering (`F274+`), `DrawIndexedIndirect` (`IND` mode active), GPU Gaussian blur frosted glass banner, EXGL v3 alpha text + RGBA8 badge glyphs, and interactive `PULSE`/`SPAWN`/`BLUR` Contract `postMessage` toggle (`Blur: GPU Gaussian` <-> `Blur: Flat`).
- **Physical Pixel 5 (`Adreno 620`, Android 14, Vulkan 1.1 legacy profile):** Installed same `5.3 MiB` ARM64 APK. Confirmed honest `INDIRECT_FIRST_INSTANCE` fallback (`DrawIndexed` / `DIR` mode), live continuous rendering (`F176` -> `F319`), GPU Gaussian blur glass banner + EXGL v3 alpha/color glyphs on Vulkan 1.1 legacy render passes/barriers, and interactive `PULSE`/`SPAWN`/`BLUR` toggle (`Wave 2`, `Score 3900`, `Blur: Flat`).
