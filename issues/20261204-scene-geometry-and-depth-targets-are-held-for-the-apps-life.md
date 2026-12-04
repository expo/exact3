# A scene's static geometry is registered at startup and its depth targets are kept until the view goes, so every scene of an app pays for the heaviest

**Status:** Open
**Systems:** game/render-core (`Registrar::geometry`, named targets in `gpu.rs`), game/fixtures/beechwood, game/fixtures/spectacle
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Severity:** P2
**Related:** LLP 1172 P9 (pay for what you use), LLP 1208, LLP 1208.010 §2

Verification: verified by reading and by running Spectacle's tests.

### Trigger
1. Launch Spectacle (`exact_game_spectacle::producers`) into Scene 1 and never open Scene 6.
2. Or open Scene 6 once and go back to Scene 1.

### Actual vs. Expected
- **Actual:**
  - Geometry can be registered only in `Producer::register` (`Registrar::geometry`: "Its size is fixed"; there is no geometry at sync and no free). The Beechwood `Grove` must therefore grow the wood when the renderer is built and register its bark and ground then: 627,247 bark vertices and 864,600 triangles and a 420 by 520 ground grid of 28-byte vertices, some 39 MB with their indices, uploaded at startup whichever scene is shown, and the growth runs before the first frame of any scene. The sprays' and fronds' payload runs, by contrast, are written only at the wood's first showing.
  - Named depth targets are released only when their view is retired (`Gpu::release_named`, called from `post.rs` when a view goes). After one visit to the wood, its two 4,096-square cascades (128 MB of depth) stay allocated while the user is back in the harbour.
- **Expected:** a scene's resources cost nothing until it is shown, and what is big can be given back when it is withdrawn.

### Suggested Fix and Regression Test
- Let a producer allocate geometry at sync (`Records::geometry`, as `Records::payloads` allocates runs) and free it once no record names it, so the wood is grown and uploaded at its first showing. Growth then moves off the startup path; it could also run on a worker where the host has one.
- Release a producer's named depth targets after a number of frames in which it fitted none, and make them again when it fits.
- Test without a device: a renderer whose producer allocates geometry at its look's first change creates no vertex buffer before it and frees it after the look is withdrawn and the frames pass; a seeded core that keeps the targets is refused by a count of the depth textures alive.

### Siblings checked
The citadel's eight static shapes (LLP 1208.009) are registered at startup the same way, smaller. Payload runs and pose runs can be freed already.
