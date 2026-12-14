# Edit a sprite sheet on Metal

On an Apple Silicon Mac with Xcode’s Metal toolchain, run these commands from the repository root. The first bakes the game’s shaders beside the example executable.

```sh
cargo test --manifest-path game/Cargo.toml -p exact-game-native --test live_atlas bake_live_atlas -- --ignored
cargo run --manifest-path game/Cargo.toml -p exact-game-native --no-default-features --example live-atlas
```

Click the window or press Space. The character switches between red and purple while its feet and the light keep moving. Resize the window to see the nearest-neighbor grid letterboxed at a new integer scale.

[The scene](scene.rs) reserves two 8 × 4 layers. It fills the background once. The editor writes new RGBA pixels into the sprite layer through `exact_game_2d::write`. The character keeps its two 4 × 4 source rectangles and off-center pivot. Its transparent texels reveal the background or the separate shadow underneath. A partial edit can pass a smaller rectangle and just those rows. The 256-byte upload budget covers both initial pages. A later full-sheet edit uses 128 bytes.

[The preview](preview.rs) owns one simulation and renderer. An edit schedules a texture write on that renderer. Earlier submissions see the old pixels, and the next draw sees the replacement. The caller can release its input bytes when `write` returns. Metal stages the copy and orders it against draws on the device queue. Resizing retires the old render target after its outstanding GPU work completes. Both sprite-array layers survive the resize. [Metal command submission](https://developer.apple.com/library/archive/documentation/Miscellaneous/Conceptual/MetalProgrammingGuide/Cmd-Submiss/Cmd-Submiss.html).

The window check reads the presented drawable before and after two edits and a resize. The offscreen check queues twelve frames before collecting their pixels. It checks the animation cell, pivot, transparent edges, shadow and letterboxing at 1× and 2× backing scale, the layers written on each frame, live Metal texture bytes and retirement of the resized target.

```sh
cargo run --manifest-path game/Cargo.toml -p exact-game-native --no-default-features --example live-atlas -- --check-window
cargo test --manifest-path game/Cargo.toml -p exact-game-native --test live_atlas live_edits -- --ignored
```
