# GPU runtime

This pure leaf workspace contains the session's GPU interface, build-time shader
baker, 2D GPU painter, and executors (LLP 1221.000 D1). It has zero dependencies
on the root or `game/` workspaces (`root` reaches `gpu/` via `canvas-painter`,
and `game/` depends on `gpu/`).
The design is LLP 1183 D0 to D2 and D14. The lifecycle follows the slice contract;
LLP 1172.018 has no public lifecycle definition in this checkout. For the
canonical shipping vs. dev/reference vs. deferred GPU pillar map (`gpu/device`,
`gpu/manifest`, `gpu/bake`, `gpu/metal`, `gpu/vulkan`, `gpu/ring`, `gpu/web`
versus dev/reference `gpu/wgpu` and deferred `gpu/painter`), see
[LLP 1233 §1.3](../llp/1233-text-2d-gpu-and-game-graphics-architecture.research.md#13-canonical-pillar-map-shipping-vs-legacy-copied-vs-deferred).

`exact-gpu-device` has no dependencies and forbids unsafe code. Its declarations
produce owned records, exhaustive codecs and generated test inputs. Required
fields cannot be removed; optional fields test `None`, and collections test empty
and populated forms. Test inputs vary each field independently of the codec.

`exact-gpu-wgpu` executes the records on wgpu 31. Native builds enable WGSL,
Metal, Vulkan and Direct3D 12. The iOS Simulator uses wgpu 30.0.2 with Metal
and WGSL until a release includes the [simulator fix](https://github.com/gfx-rs/wgpu/commit/041e89aec1b949a283e8568d9f0b9d20d3a7e82e).
The wasm build enables WGSL and WebGPU. Pollster is used only by tests. Both
crates forbid unsafe code and declare no Cargo features.

## Contract

- Handles use client allocated indices and a device generation. Retired indices
  cannot be reused in that generation. Recovery advances the generation.
- A frame owns its commands and byte arena. All commands are recordable, including
  resource creation, writes, draws, readbacks and presentation.
- Wire version 4 starts with `EGPU` and a little-endian u32 version. Enum tags are
  u32, collection lengths u64, and fields follow declaration order. An FNV-1a u64
  checksum follows the payload. It detects accidental corruption; it is not an
  authentication mechanism. Unknown tags, lengths beyond the input and trailing
  data are refused. Floating point values retain their IEEE bits through `Scalar`.
- Every submission carries a caller's `SubmissionId`. Replies carry that ID and the
  generation. `Committed` occurs once, in submission order, when commands have
  been submitted; it does not mean GPU completion. Readbacks keep their originating
  ID even when delivered later. Zero identifies unsolicited device events.
- Shared validation reads retained metadata through a frame-local changes record.
  Only that record is committed. Retired indices have keyed tombstones; neither
  live entries nor tombstones are walked per frame. Old generations are refused
  by comparing the handle generation before looking up its index.
- Creation commands execute in backend validation, internal-error and allocation
  scopes before any writes, passes, destruction or presentation. A refusal drops
  every created object and the metadata changes. A repaired frame can reuse those
  handles. Native scopes resolve within submit; on wasm32, the host must call
  poll on later browser turns. Submissions behind a staged frame wait in order.
- An execution error after shared validation is a `Fault`, with its command index
  when known. It identifies a gap to fix in shared validation, not a transactional
  refusal. Readback mapping errors are faults too.
- A texture with a nonzero `layers` is an array of that many layers: every view of it is an array view, bound
  only where a layout declares `TextureArray`, and a write names its layer. An array
  is sampled, single-sample colour, never an attachment, a readback or a present.
  Both executors refuse more layers than the adapter allows, naming its limit.
- Passes declare sampled textures, including those referenced by bind groups.
  Attachments cannot also be sampled. Depth uses a zero clear and GreaterEqual
  comparison, with larger depths nearer the viewer. The only depth format is
  Depth32Float, so nondefault stencil operations are refused. Indexed strips
  require a matching strip index format. Four-sample color attachments may resolve
  into a single-sample view with matching format and size. A missing fragment
  entry requires a depth-only pipeline with no color targets.
- Indirect draws require IndirectFirstInstance even when their opaque arguments
  happen to contain zero. This avoids accepting uninspectable first-instance data
  without the capability. A future tracked argument representation could relax it.
- Surface presentation names a host-attached `SurfaceId`. Attach, resize and detach
  are host calls driven from Lifecycle actions, outside the Device trait. Browser
  targets are canvases; native targets retain offscreen textures. Detached ids are
  refused by name. Shared-texture and completed image targets are validated records only. Completed images must match the
  configured adapter, generation, format and dimensions, and supply ordered
  producer-completion and consumer-release tokens. Adapter identity currently
  uses backend, vendor and device identifiers, which can alias identical adapters.
- Attachment, resting, hidden, interrupted and lost are independent. Any reason
  prevents submission and capture; size changes while attached survive idle
  periods. Each reason can be set or cleared regardless of attachment. Repeating
  a set or clearing an absent reason is refused. Detach keeps handles and idle
  reasons; only Lose followed by Recover advances the device generation.
- Poll does not wait for GPU completion. It processes ready futures and callbacks;
  copying completed readbacks costs their byte count. Pass times use `None` when
  not measured. PipelineReady is emitted only after backend validation succeeds.
- Simulated loss exercises generation changes on the same physical device.
  Physical loss requires the asynchronous `recover_device` entry point.

## Checks and bounds

Run these with `CARGO_BUILD_JOBS=4`:

```sh
cargo test --manifest-path gpu/Cargo.toml
cargo fmt --manifest-path gpu/Cargo.toml --all -- --check
cargo clippy --manifest-path gpu/Cargo.toml --all-targets -- -D warnings
cargo build --manifest-path gpu/Cargo.toml -p exact-gpu-wgpu --target wasm32-unknown-unknown
```

The acceptance fixture draws 100 instanced quads into 256 by 256 RGBA8 with reversed
depth. Fifty near green quads are submitted before fifty larger far red quads.
The required counts are 52,736 black, 9,600 red and 3,200 green pixels, with zero
pixel tolerance. Every overlap center must be green. A recorded replay and a
rebuild after simulated loss must reproduce exactly the same bytes.

The cost laws are stated before measurement:

- An empty frame reads or copies zero metadata entries; one small buffer write
  reads one, at retained populations 100 and 6,400, both live and retired. Counts
  measure entry payloads accessed, not ordered-map key comparisons. A validator
  that clones retained state fails the same bounds.
- A write of k bytes to a retained 1 MiB buffer uploads exactly k bytes, at k = 64
  and 65,536. A repeated upload for the unchanged request fails both bounds.
- One device-owned upload belt fills mapped chunks in runs of at most 2 MiB.
  After the first completed frame, 100 completed steady frames writing 64 KiB
  each create zero staging buffers. Completion returns chunks for reuse; more
  concurrent in-flight uploads can require more chunks. Replacing the belt
  every frame fails the same zero-allocation bound. Counters sit at actual
  allocation and copy sites and are absent from release builds.

Non-test Rust ceilings are 1,900 lines for device and 1,620 for wgpu, including the surface attachment allowance. The codec,
lifecycle and invalid-frame checks run without a GPU. A missing GPU makes the
headless acceptance fail with a named NOT RUN diagnostic. The wasm32 build is
the portability check; browser execution is checked by `bun gpu/web/check.mjs`.

## Slice limits

Pipelines are created during submission. Portable wire v5 carries WGSL shader
commands. Native recordings also carry baked shader keys and can request
two-sample textures. The browser ring refuses these tags before calling WebGPU.
The explicit native wgpu comparison entry can resolve baked keys to WGSL and
requires adapter format support for two samples. Ordinary wgpu construction
keeps the portable capability mask. The shader command checks its declared
capabilities before creating the module. Metal additionally checks 256-byte
alignment for buffer binding offsets.

The frame still owns its byte arena. Lending client memory without that copy is
reserved for later measurement. No product selects the native Metal executor
or painter.
