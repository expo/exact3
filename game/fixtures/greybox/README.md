# Grey box

A capsule walks a grey field with three crates and a beacon. The camera follows,
Space hops, and E or Enter beside the beacon lights it: its glow rises over half a
second, a chime sounds, footsteps sound with the stride, wind plays, and the
page's HUD counts the beacons lit. It is the predecessor's first game, ported: its
scenario (W held 90 ticks, then E) is this crate's `tests/faithful.rs`.

- `src/lib.rs`: the field, its bindings (`move` on W, A, S, D or the arrows,
  `jump` on Space, `act` on E or Enter), the tick and the press that lights.
- `src/walk.rs`: flat-ground acceleration, a brake and a ballistic hop, given to
  the kinematic tier's walk as each tick's motion.
- `src/look.rs`: the lit solids, the glow (a `Glow` track the lit shader draws,
  declared once at the press), the wind, the listener, the count the HUD reads
  (`beacons`) and the camera's follow rig.
- `src/host.rs`: the producers, the field's grid (vertex-coloured geometry of the
  game's own) and the sound bank; the page's exports.
- `src/drive.rs`: the walk as a portable drive, pinned on every architecture.

```sh
cargo test --manifest-path game/Cargo.toml -p exact-game-greybox
game/scripts/architectures exact-game-greybox architecture_hash
cargo run --manifest-path game/Cargo.toml -p exact-game-greybox
```

Where it differs from the predecessor, and why:

- The player stands a skin (8 mm) above the ground: the kinematic walk keeps its
  skin from what it touches. Its path across the ground follows the
  predecessor's law to within 1e-4 m at every tick.
- The crates, the beacon and the field's edges are solid: the walk slides along
  them. The predecessor's beacon has no collider, so its player brakes into the
  beacon's sphere after the press; here it stops at its surface.
- The crates stand elsewhere: chance here is addressed by key, not drawn from a
  stream.
- The chime sounds at the tick of the press; the predecessor delivers it a tick
  later, through an event queue this engine does not have.
- The footstep and the wind are white noise: this engine's synthesizer has no
  filter, and the predecessor's low-pass is not reproduced.
- The listener is at the player: the camera belongs to the view, not the world.
