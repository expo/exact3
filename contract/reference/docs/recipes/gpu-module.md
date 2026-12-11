# Recipe: a GPU module (a canvas drawn in Rust)

Custom Rust GPU rendering lives on the `gpu/` and `game/` track (`gpu/README.md`):
`exact-gpu-device` defines the typed GPU command records and wire codec, and
`gpu/metal`, `gpu/vulkan`, `gpu/ring`, and `gpu/wgpu` execute them across
Apple, Android, and WebGPU without pulling `gpu/` into UI-only apps (`P9`).

A `canvas surface=name(…)` in Contract binds a host surface to a registered
renderer. For in-tree GPU/game worlds (`game/fixtures/plant-life`,
`game/fixtures/vector-swarm`, `apps/plant-life`, `apps/vector-swarm`), author
the world and shader pipeline in Rust under the app's workspace and register
its surfaces on the app's GPU module.

```sh
# Check the standalone GPU workspace (device codec, lifecycle, and wgpu executor):
cargo test --manifest-path gpu/Cargo.toml
cargo build --manifest-path gpu/Cargo.toml -p exact-gpu-wgpu --target wasm32-unknown-unknown
```

For apps embedding a custom GPU surface crate beside `app.contract`:

1. Keep the app's Contract UI thin (`canvas surface=clear() width=200 height=120 testId="sky"`)
   and check it with `exact check app.contract`.
2. Build and test the Rust GPU crate with `cargo test` (and `wasm32-unknown-unknown`
   for web portability), then build the app target with `exact build web`,
   `exact build macos`, `exact build ios`, or `exact build android`.

Example surface placement in Contract:

```text
canvas surface=clear() width=200 height=120 testId="sky"
```

See `gpu/README.md` for the `exact-gpu-device` wire contract, upload belt,
baked shader keys (`gpu/bake`), and hardware acceptance checks.
