# Draw a game with Canvas 2D

Run this command from the checkout root, then open `game/target/canvas2d/index.html` directly in a browser. The build needs Bun and the Rust target `wasm32-unknown-unknown`. The finished file contains the game, its wire schema and the drawing code.

```sh
bun game/web/examples/canvas2d/build.mjs
```

Select **Play** and tap the arrow keys. Each new coin increments the score. **Close** stops the clock and shows the tick, position, sprite cell, score and simulation hash. **Play** opens a fresh game from the same seed.

[game.rs](game.rs) defines the actions and the typed `sprite` publication. The game owns movement and collection. [page.mjs](page.mjs) owns the clock, keys and drawing. It advances at 60 Hz, caps catch-up at eight ticks and resets the clock baseline on a visibility change. The canvas draws the sprite cell and score from the published record.

[session.mjs](session.mjs) instantiates embedded Wasm with the existing game exports. Each input carries the current tick. Advancing runs the simulation and presentation without a device. The publication packet borrows Wasm output until the next call or memory growth. The page decodes it immediately into JavaScript values. Closing cancels the frame, removes the listeners, frees the session and drops the Wasm instance and its reader.

Run the browser check with `bun test game/web/examples/canvas2d/offline.test.mjs`. It opens the file offline, taps right, advances two ticks, closes and reopens. The native replay uses the same seed and stamped input. Its published sprite and simulation hash must match the browser checkpoint.
