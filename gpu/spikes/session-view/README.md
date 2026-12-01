# A world's view in a session's view tree: a spike

A spike for LLP 1187.000. It is not a product, belongs to no workspace, and changes no shipping path.

It proves one shape: a view whose layer is a `CAMetalLayer`, presented through the Metal executor (`gpu/metal`) from a thread that is not the main thread, paced by the executor's display link, with a platform label above it and input handed over as plain values that carry the event's own timestamp.

- `src/lib.rs`: the mount. `Mount::start` starts the frame thread, which makes the device, attaches and paces the layer, and for each display update drains the input queue, places a quad for the update's target presentation time, and submits one frame (a clear, a texture copy, a present). A record leaves through one slot, at most one a frame, with a wake.
- `src/report.rs`: what a run measured, from each frame's times and each drawable's presented time.
- `src/c.rs`: the same mount as plain calls, for a host in Swift.
- `src/main.rs`: the Mac half. The tree has no session host on AppKit, so a plain layer-backed view stands where a session's view would.
- `ios/`: the Simulator half. `ios/run` loads the spike into the hello app the Apple tool built, so the world's view sits inside that app's real `SessionView`, under the session's own views, on a Simulator the script creates and deletes.

## Run

```sh
cd gpu/spikes/session-view
cargo build --offline --release -j 4
./target/release/session-view-mac --frames 600

cargo run -p exact-apple-tool -- prebuild simulator
cargo run -p exact-apple-tool -- build simulator development
gpu/spikes/session-view/ios/run <hello.app> <bundle identifier> 600
```

The Mac half needs the console session unlocked and its display awake. It says so when AppKit reports its window not visible (`NSWindow.occlusionState`), and then its presentation rows are empty: a frame that is not shown has no presented time.

## What it reads, and what it cannot

It reads presentation intervals and an input's stamp to its frame's presented time from `MTLDrawable.presentedTime`; the frame thread's wall and CPU time a frame; and the main thread's CPU time with the world mounted and without.

A Simulator's drawable has no presented handler, so the Simulator half reads no presented time, and its numbers say nothing about a phone's. No touch can be made inside an app by public API, so in both halves a press is made on the main thread: on the Mac as a posted `NSEvent` that AppKit delivers, in the Simulator as a stamp taken on the clock a touch's timestamp is on.
