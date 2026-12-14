# Link a game to UIKit with Xcode

Open `DriftPreview.xcodeproj` on an Apple Silicon Mac. Run the DriftPreview scheme on an iPhone simulator. The app opens a seeded Drift map with 256 sprites. Tap Play to run it and hold Right to steer. Maps opens a native sheet with three independent previews. Its first frame reads the looks that `Sim::present` publishes at tick zero. The C callback copies each sprite’s position and cell into Swift before the preview simulation is dropped.

From the repository root, install the standard libraries for the pinned Rust toolchain:

```sh
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
```

A sparse checkout needs `game`, `gpu`, `apple/world` and `android/shell`. Cargo resolves the game workspace and its local dependencies before building Drift.

## Add the build to a Swift app

1. Add a Run Script phase before Compile Sources. The phase in this project runs `build-archive.py`. The script selects the Rust target using Xcode’s platform and architecture.

   | Xcode platform | Architecture | Rust target |
   | --- | --- | --- |
   | `iphonesimulator` | arm64 | `aarch64-apple-ios-sim` |
   | `iphoneos` | arm64 | `aarch64-apple-ios` |

   Each platform has its own Cargo output and Xcode derived-files directory. The script reads the static library path from Cargo’s compiler-artifact message. Debug builds use the development profile and Release builds use the release profile.

2. Declare `$(DERIVED_FILE_DIR)/libdrift_preview.a` as the phase output and add the same path to Other Linker Flags. The phase runs Cargo’s incremental check on every build so edits to transitive crates and workspace manifests take effect. Xcode tracks the bridging header through Objective-C Bridging Header and the palette through Copy Bundle Resources.

3. Include the game’s C declarations in the bridging header. This project uses `Drift.h`. Each call to `drift_preview` constructs an independent map and returns after its last sprite. `MapView` retains the copied Swift values across resizes. It sizes the grid in view points and rounds each cell to whole backing pixels using `contentScaleFactor`.

The stock Apple game host has a different entry point. A Contract world canvas uses the UIKit `WorldView` to mount a world registered under its surface name. Use `WorldSession::start_registered` for an existing registration or `start_rendered` when a custom constructor supplies the rendered world and its baked shader bundle. [UIKit world view](../../../../../apple/world/swift/WorldView.swift) · [World session entry points](../../../../../apple/world/src/lib.rs)

## Pause and resume a window scene

Each `SceneDelegate` owns one game controller. Play creates the live Rust simulation. Every display callback passes its target timestamp in nanoseconds to the game session clock. Swift copies the published sprites only after the tick changes, then draws them inside the current safe area.

Opening Maps or deactivating the scene stops its display link, releases any held steering action and resets the clock’s time origin. Both the scene and the game must be active before callbacks resume. The first callback establishes a new time origin and keeps any partial tick earned before the pause. Selecting and rotating a preview leaves the live world at the same tick. **Close maps** returns to that world. **Play selected map** starts a new one.

Look references belong to the simulation and can change on the next presentation. The synchronous draw callback copies only positions and sprite cells. Swift can retain that array after the callback, including after a preview world is dropped.

## Check both products

With this directory as the working directory, use an installed simulator’s identifier from `xcrun simctl list devices available`:

```sh
xcodebuild -project DriftPreview.xcodeproj -scheme DriftPreview \
  -destination "id=$SIMULATOR_ID" -parallel-testing-enabled NO test
xcodebuild -project DriftPreview.xcodeproj -scheme DriftPreview -configuration Release \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

The UI test plays, visits all three maps, reads their sprites, rotates the device and returns to the same game after backgrounding. The fixed-clock Rust test compares the resumed simulation with one that received a steering release and advanced one tick. The second command links an unsigned device application. To install on a phone, select a signing team, set a unique bundle identifier and run the scheme on the connected device. [Rust iOS targets](https://doc.rust-lang.org/rustc/platform-support/apple-ios.html) · [Xcode build scripts](https://developer.apple.com/documentation/xcode/running-custom-scripts-during-a-build)
