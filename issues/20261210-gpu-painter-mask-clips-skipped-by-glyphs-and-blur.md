# Glyphs and blur rectangles escape nonrectangular painter clips

**Open · P2 · gpu/painter**

Reviewed at `c8fd61b7eb`. LLP 1184 covers incomplete propagation and disagreement between drawing paths.

**Verification** Read back glyph pixels on a software Vulkan adapter and traced the blur path.

In the `glyph_scene` fixture, draw the background, clip to a rounded rectangle at (72, 32) of size 12 × 12 with radius 4, then draw the glyphs. At (7, 15), well outside the clip, the BGRA readback is `[48, 32, 208, 255]` (the glyph). The background at that point should remain `[32, 24, 20, 255]`.

A mask clip becomes a full-canvas scissor for glyph batches and for `BlurRect`. Neither branch passes mask coverage onward. Underlines in the same glyph command do apply it. Honor the active mask for both operations and compare pixels outside, inside and along the partially covered edge. [Scissor selection](../gpu/painter/src/gpu.rs#L212) · [Glyph and decoration paths](../gpu/painter/src/gpu.rs#L318) · [Blur planning](../gpu/painter/src/gpu.rs#L374)
