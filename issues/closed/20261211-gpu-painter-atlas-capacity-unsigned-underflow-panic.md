# `gpu/painter`: `atlas_capacity` underflows `u32` (debug panic / release 2 MiB wrap) when solid spans follow cold glyphs

**Status:** Closed
**Resolution:** Guarded `atlas_capacity` in `gpu/painter/src/gpu.rs` with checked addition/alignment and `saturating_sub`, and added staging-budget flush checks before encoding solid spans, destination-reading groups, and masked blur tiles in `gpu/painter/src/encode.rs`. Verified by `gpu/painter/src/gpu_tests.rs::solid_spans_following_cold_glyphs_flush_before_atlas_capacity_underflows`.
**Systems:** gpu (`gpu/painter/src/gpu.rs`, `gpu/painter/src/encode.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P0
**Related:** LLP 1184 (boundaries, numeric narrowing, unchecked arithmetic)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `gpu/painter/src/encode.rs:118-127,214-221,284-292` and `gpu/painter/src/gpu.rs:108-111`, cold `GlyphRuns` can consume up to `MIB - 32768 = 1_015_808` bytes of `glyph_upload_bytes` (`encode.rs:218`). When solid `Fill` spans (`s.bytes.is_empty()`) follow, each span adds `36` bytes to `instances` while `atlas.len()` remains `0`. `encode.rs:120` checks only `used <= MIB / 2`, and `encode.rs:125` does not break when `capacity == 0` because `!s.bytes.is_empty()` is false. Once `used + glyph_upload_bytes > MIB - 16`, `(used + 16).next_multiple_of(16384)` reaches `1_064_960 > MIB`, causing `MIB - ...` in `atlas_capacity` (`gpu.rs:110`) to underflow. A sibling call exists at `encode.rs:285` for masked `BlurRect`.

### Reachable trigger
Call `Painter::encode_step` or `Painter::replay_with_rasterizer` with a `PaintList` containing 231 distinct cold 16x16 glyphs (`1_005_312` bytes of upload budget) followed immediately by 2,000 solid 2x1 `Fill` rects.

### Actual vs. expected
- **Actual:** Debug builds panic at `gpu/painter/src/gpu.rs:110:6` (`attempt to subtract with overflow`); release builds wrap to `u32::MAX - 16383` (clamped to 2 MiB), breaking `SUBMISSION_STAGING_BYTES`.
- **Expected:** Flush the batch before `used + glyph_upload_bytes` can exceed the staging budget and use `saturating_sub` in `atlas_capacity`.
