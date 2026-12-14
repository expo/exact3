# Check drag ownership in an AppKit game window

From the repository root on an Apple Silicon Mac with Xcode, run the stock Metal host with a Swift color control over its game view.

```sh
src=game/native/tests/overlay
out=game/target/debug/examples
cargo build --manifest-path game/Cargo.toml -p exact-game-native --no-default-features \
  --example appkit_overlay_tracking --target-dir game/target
swiftc -swift-version 6 -parse-as-library -import-objc-header "$src/Tracking.h" \
  "$src/Check.swift" "$out/libappkit_overlay_tracking.a" \
  -framework MetalPerformanceShaders -framework Metal -framework QuartzCore \
  -framework CoreGraphics -framework CoreVideo -framework IOKit -framework Carbon \
  -framework AppKit -o "$out/check-overlay"
"$out/check-overlay" --seconds 10
```

The check sends mouse events through `NSWindow.sendEvent`. The color control tracks its own drag. The Rust game counts contacts that arrive through winit, the native host and the session. Each side receives the drag that started on it through release over the other side. The window’s resign-key and become-key callbacks exercise focus loss. A later click verifies that both owners released their held input. Removing the control during a drag and closing the host exercise control teardown.

A custom control should implement mouse-down, drag and release together. Clear its tracking when the window resigns key or the control leaves the window. The game receives a cancelled pointer on focus loss. [AppKit event architecture](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/EventOverview/EventArchitecture/EventArchitecture.html)
