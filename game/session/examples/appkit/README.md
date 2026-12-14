# Run two sessions in one AppKit window

On macOS 14 or later, build the Rust example and its Swift 6.2+ window from the repository root.

```sh
cargo build --manifest-path game/Cargo.toml -p exact-game-session --example appkit_sessions --target-dir game/target
src=game/session/examples/appkit
out=game/target/debug/examples
swiftc -swift-version 6 -parse-as-library -import-objc-header "$src/Scenes.h" \
  "$src/GameWindow.swift" "$src/Run.swift" "$out/libappkit_sessions.a" -o "$out/scene-window"
"$out/scene-window"
```

Hold Right Arrow to walk and press Space to collect a coin. Tab switches between Play and Sandbox. Each scene shows its own actor, score and level time. Switch back or refocus the window to resume. Close the window and press Command-N to start a fresh pair.

## Ownership and timing

The view owns two Rust `Session` handles. All calls and both drops run on AppKit’s main actor. A window that already has an event loop can construct a session directly with `Session::new` and `Session::make`. The view’s display link samples only the active session, passing a monotonic time in nanoseconds to `Session::live`. The session’s 60 Hz tick count supplies level time. [AppKit view display link](https://developer.apple.com/documentation/appkit/nsview/displaylink%28target%3Aselector%3A%29)

Before switching scenes or losing focus, the view delivers `DeviceEvent::Focus(false)`, which releases held input, and stops the outgoing session’s clock. Its first reading after resume establishes a new baseline. The fraction of a tick earned before suspension still counts.

The Rust presentation reads the actor’s published bytes while it borrows the simulation. It decodes and copies the position, score and tick into a `ScenePicture` owned by the view. AppKit can draw that copy after another game call. On close, the view invalidates the display link, releases focus and drops both sessions. [Display link invalidation](https://developer.apple.com/documentation/quartzcore/cadisplaylink/invalidate%28%29)

## Check switching, focus and reopening

```sh
swiftc -swift-version 6 -parse-as-library -import-objc-header "$src/Scenes.h" \
  "$src/GameWindow.swift" "$src/tests/Check.swift" "$out/libappkit_sessions.a" -o "$out/check-sessions"
"$out/check-sessions"
```

The check sends key events through an AppKit window and supplies display timestamps so it can compare Play against an uninterrupted control. It switches between ticks, leaves a movement key held across focus loss and sends a new press after closing and reopening. Run `"$out/check-sessions" --live-display` on a visible, unlocked display to require a tick from the reopened view’s own display link.
