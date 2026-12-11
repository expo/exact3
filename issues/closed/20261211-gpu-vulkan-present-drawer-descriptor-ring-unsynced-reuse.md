# `gpu/vulkan`: `PresentDrawer` mutates fixed 16-slot `VkDescriptorSet` ring via `vkUpdateDescriptorSets` without GPU completion sync

**Status:** Closed
**Resolution:** Replaced the unsynchronized 16-slot modulo ring in `gpu/vulkan/src/ffi/present_draw.rs` with RAII `SetLease` checkout from `PresentDrawer::free_sets` (growing descriptor pool chunks on demand when all existing sets are held in flight) owned by `PresentTransient` in `Flight` so sets return for reuse only after GPU completion, and added duplicate per-frame surface present refusal in `gpu/vulkan/src/preflight.rs`. Verified by `gpu/vulkan/src/ffi/present_draw.rs::tests::present_drawer_descriptor_sets_are_never_reused_while_held_in_flight`.
**Systems:** gpu (`gpu/vulkan/src/ffi/present_draw.rs`, `gpu/vulkan/src/encode.rs`, `gpu/vulkan/src/preflight.rs`, `gpu/device/src/validate/commands.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (CPU/GPU races, staging and descriptor overwrite while GPU reads)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`PresentDrawer::draw` (`gpu/vulkan/src/ffi/present_draw.rs:111,346-365`, called from `gpu/vulkan/src/encode.rs:273-325`) advances `next_set = (next_set + 1) % 16` across a fixed 16-slot descriptor set ring and calls `vkUpdateDescriptorSets` without tracking GPU completion of prior command buffers that bound that set — or even whether the currently recording command buffer already bound that set. Neither `gpu/device/src/validate/commands.rs:403-446` nor `gpu/vulkan/src/preflight.rs:241-263` forbids duplicate surface presents in a single frame (unlike Metal at `gpu/metal/src/lib.rs:760`).

### Reachable trigger
On any rotated (`ROTATE_90`/`180`/`270`) or scaled (`src.size != picture.extent`) Vulkan surface: submit one frame with 17 `PresentTarget::Surface` commands, or attach 6 rotated/scaled surfaces with 3 frames in flight (`3 * 6 = 18 > 16`).

### Actual vs. expected
- **Actual:** `vkUpdateDescriptorSets` mutates a descriptor set still bound in a recording or in-flight command buffer, violating Vulkan `VUID-vkUpdateDescriptorSets-None-03047` (undefined behavior / corrupted presentation).
- **Expected:** Gate `VkDescriptorSet` reuse on timeline/fence GPU completion (or allocate per-submission descriptor sets / enforce a strict per-frame surface bound matched to ring capacity).
