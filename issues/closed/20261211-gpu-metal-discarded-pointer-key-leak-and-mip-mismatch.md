# `gpu/metal`: `MetalDevice::discarded` keys by raw `MTLTexture` pointer, leaks unboundedly per frame, and fails to zero discarded mip views

**Status:** Closed
**Resolution:** Replaced raw `MTLTexture` pointer keys in `MetalDevice::discarded` (`gpu/metal/src/{lib,resources,transfer}.rs`) with `(texture_handle_index, mip_level)` keys (also keying `last_writes` by texture handle index), pruned entries on `Command::Destroy(Kind::Texture, _)`, cleared `discarded` in `lose_device`, and updated `define`/`clear_texture_mip` to zero discarded mip levels created via `CreateTextureViewMip`. Added regression coverage in `gpu/metal/src/tests.rs::discarded_tracking_prunes_on_destroy_clears_on_loss_and_handles_mip_views`.
**Systems:** gpu (`gpu/metal/src/lib.rs`, `gpu/metal/src/transfer.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (cross-boundary lifetime, pointer-address map keys, incomplete reset, unbounded growth)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `gpu/metal/src/lib.rs:190,525-550,939-947` and `gpu/metal/src/transfer.rs:220-224,328,336-345,825-828`, `MetalDevice::discarded` stores raw `Retained::as_ptr` addresses (`BTreeSet<usize>`):

1. Entries are never pruned on `Command::Destroy` or `lose_device`, so `discarded` grows monotonically across texture allocations (with pointer reuse hazards) and is cloned in full on every submitted frame (`transfer.rs:223`).
2. When rendering into a `CreateTextureViewMip` view with `Store::Discard`, `transfer.rs:328` inserts the view's `vd.raw` pointer, whereas `define()` (`transfer.rs:825`) looks up the parent texture's `t.raw` pointer. Because the pointers differ, the discarded texture is never zeroed before read and the view pointer remains leaked forever.

### Reachable trigger
1. Repeatedly create textures, render with `Store::Discard`, and destroy them without reading them.
2. Render into a `CreateTextureViewMip` view with `Store::Discard`, then read or copy from the texture.

### Actual vs. expected
- **Actual:** `device.discarded` grows without bound and clones every frame; discarded mip-view renders skip zeroing on subsequent reads.
- **Expected:** Key `discarded` by texture handle index (and subresource/mip if needed, matching Vulkan `hazards.rs`), remove entries on `Command::Destroy`, and clear the set on `lose_device`.
