# The GPU encoder shifts all remaining glyphs after each draw instance

**Open · P2 · GPU painter**

Reviewed at `c8fd61b7eb`. LLP 1184 covers quadratic work and allocation.

**Verification** Traced the vector operations and ran a 1,024-glyph run through the encoder.

The painter prepares an entire glyph run as a `Vec<PreparedGlyph>`. Each accepted glyph is removed at index zero. A 1,024-glyph run therefore shifts 523,776 remaining records over the course of the run. A 4,096-glyph run shifts 8,386,560. Splitting the work across submissions retains the same vector and pays for the same shifts.

Keep a cursor into the batch or consume an iterator that can peek and retry the current glyph while the atlas is busy. The blur-tile path uses the same front-removal pattern. A work counter for doubling glyph counts can verify linear consumption independently of rendering speed. [Batch storage](../gpu/painter/src/gpu.rs#L84) · [Glyph consumption](../gpu/painter/src/encode.rs#L177) · [Blur tile consumption](../gpu/painter/src/encode.rs#L225)
