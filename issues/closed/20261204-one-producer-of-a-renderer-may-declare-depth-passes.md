# One producer of a renderer may declare depth passes, so a scene that needs its own sun cascades cannot join an app whose solids cast shadows

**Status:** Closed
**Systems:** game/render-core (depth passes, `admit_depth`, the merged schedule), game/3d (cascades), game/fixtures/spectacle
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Resolution:** Several producers may declare depth passes. At a frame the core asks each, in the order they were added, to fit its passes; the scene pass reads the passes of the one that fitted, and two fitting at one frame is refused (`game/3d/tests/depth_declarers.rs`, seeded `RenderFault::DepthFirstDeclarerOnly`; LLP 1183.007 L3).
**Severity:** P2
**Related:** LLP 1183.007 L3, LLP 1208.010

Verification: verified by running.

### Trigger
1. Build a renderer with Spectacle's producers (`exact_game_spectacle::producers`): its `Solids` declares the cascades `sun.0` and `sun.1` (`Shadows::new().cascades(2).size(1024).distance(56.0)`).
2. Add a second producer that declares depth passes of its own, such as the Beechwood fixture's `Grove`, which needs two cascades of 4,096 texels reaching 120 m and more.

### Actual vs. Expected
- **Actual:** `Renderer::add` panics with `one producer of a renderer declares depth passes` (`render-core/src/phases.rs`, `admit_depth`). An app of several scenes keeps one renderer, so a scene whose producer needs cascades the shared solids do not give cannot be added at all. The only way round is to bend the scene to the solids' cascades (1,024 texels, 56 m), which cannot shade a wood whose mist is lit out to 120 m.
- **Expected:** each producer declares its own passes, and the passes drawn at a frame are those of the producer with something to shade.

### Suggested Fix and Regression Test
- Keep a list of declaring producers. At each frame of a lit view, ask each to fit its passes; merge the passes of the one that fitted ahead of the scene pass. A shader reads a pass's matrix by its place among the passes read, so concatenating two producers' passes would move one's matrices under the other's shaders: refuse two that fit at one frame.
- Test with the 3D example's shadowed solids and a second declarer whose fit the test controls, observing the depth targets a frame makes: the second declarer's pass is drawn when it alone fits, the solids' are drawn when they alone fit, and two fitting is refused. A seeded core that asks only the first declarer is refused.

### Siblings checked
`MAX_READS` (4) still bounds one producer's passes. Overlay passes and post effects read no depth pass either way (filed separately: `issues/20261204-post-effects-cannot-read-depth-passes.md`).
