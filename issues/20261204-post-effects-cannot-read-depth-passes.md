# Post effects and overlay passes cannot read a producer's depth passes, so lit fog must be drawn as many full-screen slices

**Status:** Open
**Systems:** game/render-core (merged schedule, pass reads), game/post (`Effect`, `GLOBALS`), game/atmosphere
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Severity:** P3
**Related:** LLP 1183.007 L3, LLP 1208.005 (volumetric shafts), LLP 1208.010 §1

Verification: verified by reading and by building the Beechwood fixture.

### Trigger
1. A producer declares sun cascades (`Registrar::depth_passes`) and fits them.
2. Write a post `Effect` (or an overlay slot's producer) that marches the view ray and asks the cascades how much sun reaches each step, as lit fog does.

### Actual vs. Expected
- **Actual:** only the scene pass reads the depth passes: `phases.rs` merges them ahead of it with `passes[scene].reads(names)`, and asserts that a scene pass with depth passes reads no other. A post effect sees `post_colour` and `post_depth` (`GLOBALS = true`) and nothing else; the overlay passes read `post.depth` and the opaque copies. `AtmosphericFog`'s shafts are therefore screen-space, and the Beechwood fixture draws its mist as 128 additive camera-facing slices in the scene pass, each of which samples the cascades for every pixel it covers: up to 128 cascade lookups for a pixel of open air. The shafts are right, and the wood is the heaviest scene (about 0.3 s a frame offline at 3,840 by 2,160 on an Apple M5 Max).
- **Expected:** a post effect can declare that it reads the frame's fitted depth passes, with their matrices in `exact_globals.reads`, and march the ray in one full-screen pass at a fraction of the resolution, as a volumetric fog commonly is.

### Suggested Fix and Regression Test
- Let a post producer's effect declare reads of the fitted depth passes (by the declaring producer's names). Schedule the depth passes before the post chain's first reading pass and keep their targets alive until it has run; bind them and the comparison sampler in the effect's group.
- Test: an effect that outputs the sun's visibility at the scene's depth matches what the scene pass computes for the same pixel; a seeded schedule that drops the reads is refused.

### Siblings checked
The overlay slots (`OverlaySlot::Decals`, `Water`, `Plumes`) have the same limit. Multi-pass effects sample colour only (LLP 1183.007 L2), so a half-resolution march needs this and a filtered upsample.
