# Pipelines have no alpha-to-coverage, so cut-out foliage under multisampling writes its own sample mask

**Status:** Open
**Systems:** gpu/device (`PipelineDesc`, the wire), gpu/wgpu, gpu/metal, gpu/vulkan, web device, game/render-core (`Pipeline`)
**Author:** Beechwood showcase
**Date:** 2026-12-04
**Severity:** P3
**Related:** LLP 1183.007 L3 (cut-outs), LLP 1208.010 §1

Verification: verified by reading (`gpu/device/src/types.rs`: `PipelineDesc` has `samples` and no coverage field).

### Trigger
1. Draw cut-out leaves (an alpha-tested outline) into a four-sample scene target, as the Beechwood fixture's sprays, fronds and falling leaves are.

### Actual vs. Expected
- **Actual:** `PipelineDesc` carries `samples` but no alpha-to-coverage switch, and `Pipeline` has no builder for one. A discard gives a hard, crawling edge on half a million small leaves. The fixture works out each fragment's analytic coverage of the leaf's outline, turns it into a dithered mask, and writes `@builtin(sample_mask)` (`coverage_mask` in `shaders/common.wgsl`). Every author of foliage, hair or fences would have to repeat that.
- **Expected:** `Pipeline::alpha_to_coverage()`, carried to WebGPU's `MultisampleState.alphaToCoverageEnabled`, Metal's `alphaToCoverageEnabled` and Vulkan's `alphaToCoverageEnable`, so a cut-out writes its alpha and the device turns it into coverage.

### Suggested Fix and Regression Test
- Add the flag to `PipelineDesc` (a wire version bump) and to each back end; refuse it on a one-sample target, where it means nothing.
- Test on the GPU: a quad whose alpha ramps across it, drawn into four samples and resolved, shows intermediate coverage along the ramp; a seeded back end that drops the flag gives only 0 and 1.

### Siblings checked
Depth-only pipelines with a discarding fragment stage (shadow casters) are unaffected: coverage is a colour pass's concern.
