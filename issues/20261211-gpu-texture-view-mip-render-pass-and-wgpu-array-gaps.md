# `gpu/device`, `vulkan`, `wgpu`, `metal`: `CreateTextureViewMip` render-pass validation/barrier gaps and missing `wgpu` `D2Array` dimension

**Status:** Open
**Systems:** gpu (`gpu/device/src/validate/commands.rs`, `gpu/vulkan/src/render.rs`, `gpu/vulkan/src/resources.rs`, `gpu/wgpu/src/execute.rs`, `gpu/metal/src/validate.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (missing barriers and layout transitions, dropped plumbing, cross-host drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two defects affect `CreateTextureViewMip` across validation and GPU backends:

1. **Render-pass mip-view validation & barriers (`gpu/device/src/validate/commands.rs:252-271`, `gpu/vulkan/src/render.rs:21-61,228-247`, `gpu/vulkan/src/resources.rs:241-283`, `gpu/metal/src/validate.rs:174-175,223-229`):** `exact_gpu_device::validate` drops `base_mip`/`mip_count` from `table.view()` (verified by running: accepts `CreateTextureViewMip { base_mip: 1, mip_count: 2 }` with `SetScissor(64x64)` on a 64x64 3-mip texture). Vulkan then sets `render_area`/viewport/scissor to full `64x64` (exceeding 32x32 mip 1), hardcodes `image.range(0, 1, 0, 1)` (leaving mip 1 untransitioned and marking mip 0 undefined), and passes a multi-mip `VkImageView`. Metal likewise validates `SetScissor` against `64x64` while rendering into `32x32`.
2. **`wgpu` missing `D2Array` on array mip views (`gpu/wgpu/src/execute.rs:210-223`, verified by reading):** Unlike `CreateTextureView` (`execute.rs:201`) and sibling backends (`ring.mjs:729`, `vulkan/src/resources.rs:252`, `metal/src/ffi/compute.rs:22`), `CreateTextureViewMip` omits `dimension: (d.layers > 0).then_some(D2Array)` (`gpu/README.md:50`), causing `wgpu` to infer `D2` and fail `BindingKind::TextureArray` bind-group validation.

### Reachable trigger
1. Create a 64x64 3-mip `RENDER_ATTACHMENT` texture, call `CreateTextureViewMip { base_mip: 1, mip_count: 2 }` (or `mip_count: 1`), and attach it in `BeginRenderPass` with `SetScissor(64x64)`.
2. On `wgpu`, create a `layers: 1`, 2-mip texture, create a `CreateTextureViewMip`, and bind it as `BindingKind::TextureArray`.

### Actual vs. expected
- **Actual:** `gpu/device::validate` accepts multi-mip and oversized-scissor render passes; Vulkan transitions mip 0 with wrong `render_area` and binds multi-mip views; Metal checks scissor against mip-0 size; `wgpu` fails bind-group validation for array mip views.
- **Expected:** Enforce `mip_count == 1` and mip-level attachment extents in `gpu/device::validate` and Metal; transition/clear the view's actual `base_mip` with mip-sized `render_area` in Vulkan; set `dimension: D2Array` when `layers > 0` in `wgpu` `CreateTextureViewMip`.
