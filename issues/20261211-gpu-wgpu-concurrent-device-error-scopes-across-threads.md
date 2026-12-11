# `gpu/wgpu`: Parallel `CreateRenderPipeline` pushes and pops device-wide `wgpu` error scopes concurrently across worker threads

**Status:** Open
**Systems:** gpu (`gpu/wgpu/src/submit.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity, locks and CPU/GPU races)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`gpu/wgpu/src/submit.rs:211-263` assumes `wgpu::Device` error scopes are thread-local and calls `raw.push_error_scope` / `build_render_pipeline` / `scope.pop()` concurrently from 2-6 scoped worker threads on a shared `wgpu::Device`. In `wgpu-core`, error scopes live on a device-wide `Mutex<Vec<ErrorScope>>` stack shared across all threads, so interleaved pushes and pops cross-wire errors between workers.

### Reachable trigger
On native `WgpuDevice`, submit a frame containing two or more `CreateRenderPipeline` commands where at least one fails validation alongside valid pipelines.

### Actual vs. expected
- **Actual:** Workers steal each other's error scopes or errors, misattributing `Refusal::command_index` (violating `gpu/README.md:42-45`) or letting validation errors escape to `on_uncaptured_error` as an async `Fault` while committing an invalid frame.
- **Expected:** Capture pipeline validation errors without racing device-wide error scopes (for example serializing error-scope push/pop around validation or isolating scope ownership) so `Refusal::command_index` is deterministic and no errors leak to `on_uncaptured_error`.
