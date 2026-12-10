# Repeated glyphs each retain a private copy of the rasterized pixels

**Open · P2 · GPU painter**

Reviewed at `c8fd61b7eb`. LLP 1184 covers allocation and underused caches.

**Verification** Counted rasterizer calls, distinct pixel allocations and bytes in a prepared run.

Prepare a run of 4,096 occurrences of one 32 × 32 alpha glyph. The rasterizer ran once, but the prepared run held 4,096 distinct pixel buffers totalling 4,194,304 bytes. The cached bitmap itself contains 1,024 bytes. These copies accumulate before rendering the run.

The raster cache stores `Option<GlyphBitmap>`. Preparation clones this value for every occurrence, and cloning `GlyphBitmap` clones its `Vec<u8>`. Keep one immutable bitmap per distinct raster key and let positioned glyphs refer to it. A regression should count live pixel storage as well as rasterizer invocations. [Bitmap ownership](../gpu/painter/src/glyph.rs#L265) · [Per-glyph allocation](../gpu/painter/src/glyph.rs#L697)
