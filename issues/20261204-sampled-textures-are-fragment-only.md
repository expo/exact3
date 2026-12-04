# Sampled textures and samplers are bound to the fragment stage only, so a vertex shader cannot read the shadow cascades

**Status:** Open
**Systems:** game/render-core (bind group layouts: group 1 samplers, group 2 inputs), game/fixtures/beechwood
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Severity:** P4
**Related:** LLP 1183.007 L3, L4 (each buffer visible only to the stage that reads it), LLP 1208.010

Verification: verified by reading (`game/render-core/src/gpu.rs`: every texture, depth texture and sampler binding a producer gets is laid out with `Stages::Fragment`).

### Trigger
1. In a producer that samples its depth passes (`Pipeline::samples`), call `textureSampleCompareLevel` on a cascade from a vertex shader, for example to light a particle once per mote instead of once per pixel.

### Actual vs. Expected
- **Actual:** the input group's textures and the producer's samplers are visible to the fragment stage only. The Beechwood fixture's 24,000 dust motes each cover up to a few hundred pixels as bokeh, and each pixel repeats the same shadow lookup for its mote, where one lookup in the vertex stage would do (and would let a mote in shadow be culled before it is rasterised).
- **Expected:** a pipeline that reads an input in its vertex stage can say so, and the layout gives that binding vertex visibility too. WebGPU allows `textureSampleLevel`, `textureSampleCompareLevel` and `textureLoad` in a vertex shader.

### Suggested Fix and Regression Test
- Add a stage choice to `Pipeline::samples` (fragment by default), and build the input group's layout with the union of the stages its pipelines name, counting toward the per-stage limits the core already budgets (LLP 1183.007 L4).
- Test: a vertex shader that reads a depth pass compiles and draws the value it reads; a seeded layout with fragment visibility only is refused by the device's validation.

### Siblings checked
Group 0's records and poses are vertex-only, so a fragment shader cannot read its record's words; the fixture passes what it needs through flat varyings, which is the usual pattern and not filed.
