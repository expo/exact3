# iOS `CORE_IMAGE_SHIMS` stubs `exact_images_sizes` as `{ true }`, dropping intrinsic image dimensions on Core, Tier-2, and World products

**Status:** Closed
**Resolution:** Removed the no-op `exact_images_sizes` closure from `CORE_IMAGE_SHIMS` and added `Selected::emit_image_sizes` in `apple/tool/src/build/core_product.rs` to bind `exact_images_sizes` to `exact_session_image_sizes` or `exact_clock_shown_image_sizes` (with `exact_session_image_sizes` also running the engine turn on acceptance and `dynamic_recipe` enabling `exact_canvas_images` for `-images` catalogues).
**Systems:** apple/tool (`src/build/core_product.rs`), apple (`src/lib.rs`, `inputs/captured.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (asymmetric pairs; stubbed shims), LLP 1224.000 D2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `apple/tool/src/build/core_product.rs:338, 379-386`, `CORE_IMAGE_SHIMS` emits `exact_images_sizes` as a no-op closure `{ true }` instead of calling `exact_session_image_sizes` (`apple/src/lib.rs:785`) or `exact_clock_shown_image_sizes` (`apple/inputs/captured.rs:566`), unlike macOS (`host/macos/src/links.rs:797-809`).

### Reachable trigger
1. Build any iOS `--core`, auto-promoted Tier-2 (for example `apps/shop`), or World app containing an `<image>` whose layout depends on its intrinsic/natural pixel dimensions.

### Actual vs. expected
- **Actual:** Decoded natural image sizes are silently discarded by the stub and never reported to `CoreEngine`, causing intrinsically sized images to remain at fallback/zero size.
- **Expected:** Wire `exact_images_sizes` in `CORE_IMAGE_SHIMS` to `exact_session_image_sizes` / `exact_clock_shown_image_sizes` (matching macOS `host/macos/src/links.rs:797-809`).
