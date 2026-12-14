# Inspect Approaching Storm from several cameras

Compare the farmhouse, barn and windmill at tick 60 in wide and square
frames. Run these commands from the repository root.

```sh
cd game/fixtures/storm
./game inspect --shot road:60 --size 640x360 --report --out target/inspect/road

for size in 640x360 480x480; do
  for camera in farmhouse barn windmill; do
    STORM_CAMERA="$camera" ./game inspect --example review \
      --shot "$camera:60" --size "$size" --report \
      --out "target/inspect/$size/$camera"
  done
done
```

Open `target/inspect/road/road.png` and compare it with
`target/inspect/640x360/barn/barn.png`. The barn fills more of the frame.
All seven captures should print the same world hash. Each directory keeps
its own `report.json` and a native report beside the PNG.

The [review example](examples/review.rs) reads `STORM_CAMERA` once at
launch. Each invocation starts the same world and advances it to tick 60
on the held clock. Cargo reuses the compiled example across cameras and
sizes. The shot name labels the file, so multiple `--shot` options in one
invocation all use the selected camera.

## Adapt the example to your game

Keep the game's identity, seed, arguments, bindings and producers. Delegate
registration, setup, ticks and presentation to the game. Storm's view sets
the camera and post effects, so the example calls it and then replaces
the camera. The three `Review<X, Y, Z>` types place the eye in metres
looking along negative Z. Add a type and a launch choice for each region.

If your game selects scenery in `Game::view`, choose the camera first.
Pass it to a shared helper that sets `view.camera` and uses the same pose,
lens and `view.size_pixels()` to decide which objects to draw. Replacing
the camera after that step can leave the new view missing scenery.

Keep the camera selection out of `Game::Args` and the input script's
`args` command. Both set gameplay inputs that can change the world hash.
To repeat a route, pass the same script in each `--shot NAME:TICKS:INPUT`.
For a game with a playtest recording, replace `--shot` with
`--playtest replies.jsonl` to load each exported save without stepping it.
