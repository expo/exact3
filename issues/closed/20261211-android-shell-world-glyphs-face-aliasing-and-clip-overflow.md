# `android/shell` `ExactWorldGlyphs` aliases 257th+ interned `Font` onto face `0` and silently clips/wraps large glyphs

**Status:** Closed
**Resolution:** Updated `ExactWorldGlyphs.java` so `internKeyIndex` / `internFontLocked` return `-1` (failing closed instead of aliasing onto face `0`) past `MAX_INTERNED_FACES` (256), capped `shapeLine` glyph counts via `clampLineGlyphCount` to `MAX_LINE_GLYPHS` (4096) before allocating `ByteBuffer`, and replaced unchecked `int` narrowing/clamping in `rasterizeGlyph` with double-precision `planGlyphBounds` that fails closed on non-finite, empty, `> MAX_GLYPH_DIM` (254 px), or 16-bit bearing overflow bounds. Verified by `ExactWorldGlyphsTest` and `android/shell/tests/boundary.rs`.
**Systems:** android/shell (`java/dev/exact/shell/ExactWorldGlyphs.java`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (boundaries; under-keyed cache; numeric narrowing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactWorldGlyphs.java` has three boundary and overflow bugs:

1. **Silent face aliasing past `MAX_INTERNED_FACES` (`ExactWorldGlyphs.java:275-289`):** When `faces.size() >= MAX_INTERNED_FACES` (256), `internFontLocked` returns `0` (`L281-283`), pairing glyph IDs shaped for the 257th+ font with unrelated `faces.get(0)` instead of failing closed.
2. **Unbounded allocation in `shapeLine` (`ExactWorldGlyphs.java:75-107`):** `shapeLine` calls `ByteBuffer.allocate(24 + count * 20)` without capping `count <= MAX_LINE_GLYPHS` (4096).
3. **Silent clipping and 32-bit `int` wrap in `rasterizeGlyph` (`ExactWorldGlyphs.java:157-180`):** `rasterizeGlyph` clamps `rawW` and `rawH` to `MAX_GLYPH_DIM` (254) while keeping unclamped `positions = { -x0, -y0 }`, silently clipping glyphs larger than 254 px and wrapping `(int) Math.floor(rect.left) - 1` on huge finite `sizePx`.

### Reachable trigger
1. Shape text across more than 256 distinct system fallback/weight `Font` instances in an embedded world, pass a very long line (> 4096 glyphs), or rasterize a glyph exceeding 254 px / extreme `sizePx`.

### Actual vs. expected
- **Actual:** Glyphs from the 257th+ font render using face `0` (garbled characters), oversized lines allocate unbounded buffers, and large glyphs silently clip or wrap integer bounds.
- **Expected:** Fail closed (or evict/refuse) when `faces.size() >= MAX_INTERNED_FACES`, cap `count` at `MAX_LINE_GLYPHS`, and fail/scale cleanly instead of silently clipping or overflowing `int` bounds past `MAX_GLYPH_DIM`.
