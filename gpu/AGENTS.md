# GPU runtime

`gpu/` is a standalone workspace. It knows nothing of games, except `census`: a
test-only crate, depended on by nothing, that reads `game/` sources and runs the game
workspace's fixtures under that workspace's lock (into `game/target` and a temporary
directory). It takes no game crate as a dependency and writes nothing else under `game/`.
`device` holds plain commands, the codec, validation, the surface lifecycle and the interface a frame thread drives an executor's clock through (`FrameExecutor`, `gpu/device/src/pacing.rs`), which `metal` implements.
`wgpu` executes those commands on wgpu; presentation uses attached browser canvases or native offscreen textures.
The design is LLP 1183 D0 to D2. LLP 1177.010 governs fresh code.

Use at most four build jobs (`CARGO_BUILD_JOBS=4`).
Build: `cargo build --manifest-path gpu/Cargo.toml`.
Test: `cargo test --manifest-path gpu/Cargo.toml`.
Format: `cargo fmt --manifest-path gpu/Cargo.toml --all -- --check`.
Lint: `cargo clippy --manifest-path gpu/Cargo.toml --all-targets -- -D warnings`.
Check before reporting a change: `gpu/scripts/check` (format, then lints and tests in the development and the release profile with every target, and the executor's web lint). A test that reads a development-only counter carries `#[cfg(debug_assertions)]`.
Web: `cargo build --manifest-path gpu/Cargo.toml -p exact-gpu-wgpu --target wasm32-unknown-unknown`.

Non-test source ceilings: device 1,900 lines; wgpu 1,620 lines (120 lines allowed for surface attachment).
Each source file is at most 1,500 lines.
Upload work: writing k bytes writes exactly k bytes, regardless of buffer size.
Keep mutations as seeded tests through the same acceptance checks.
Validation reads zero entries for an empty frame and one for one buffer write.
A run of draws in a pass reads its bound state's entries once; `validate_whole` and `validate_native_whole` check every draw, and tests hold each frame to them. That comparison cannot see two checks of one command exchanged: `device/tests/order.rs` holds each order by the refusal's whole text.
The upload belt allocates no chunk after warmup for completed steady 64 KiB frames.
What the Metal frame source decides is `metal/src/frames/machine.rs`, a pure machine: change a rule there with its walk and model (`metal/src/frames/machine/tests/`, `cargo test --manifest-path gpu/Cargo.toml -p exact-gpu-metal --lib frames::machine`), and keep `metal/src/frames.rs` to telling events and carrying out decisions. The frame thread is its pacing thread (LLP 1187 D7): the link is in that thread's own run loop, so add no thread and no lock there.
