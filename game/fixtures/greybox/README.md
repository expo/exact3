# Grey box

A capsule walks a grey field with three crates and a beacon. The camera follows,
Space hops, and E or Enter beside the beacon lights it: its glow rises over half a
second, a chime sounds, footsteps sound with the stride, wind plays, and the
page's HUD counts the beacons lit. It is the predecessor's first game, ported: its
scenario (W held 90 ticks, then E) is this crate's `tests/faithful.rs`.

- `src/lib.rs`: the field, its bindings (`move` on W, A, S, D or the arrows,
  `jump` on Space, `act` on E or Enter), the tick and the press that lights.
- `src/touch.rs`: one contact as the controls: dragged past 12 points it is a
  stick (96 points to its edge, up as ahead), a tap (within 12 points, at most 18
  ticks) acts, and a flick (let go 48 points up within 12 ticks) jumps; keys
  steer over it. The world holds the contact in a capability while it is held,
  which saves and hashes nothing when no contact is held: a keys-only save is
  the bytes the build before touch wrote (`tests/touch/walk.save.hex`), and a
  replay that build recorded plays here (`tests/touch/walk.capsule.hex`).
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
- The footstep and the wind pass through a one-pole low-pass at the
  predecessor's cutoffs, 650 Hz and 380 Hz. This engine's pole is the
  resistor-capacitor circuit's, `w / (1 + w)`, where the predecessor's is
  `1 − e^(−w)`: its corner falls at 624 Hz and 371 Hz, where the predecessor's
  falls at the cutoff.
- The listener is at the player: the camera belongs to the view, not the world.

On the page (`web/index.html`), a mouse's click on the field asks for pointer
capture, and moving the mouse then looks; Escape releases it and pauses, and a
Resume clicked with the mouse asks again. A touch or a pen plays the field
without capture: a tap on the field acts on the contact and does not pause, and
the canvas takes no browser scrolling or zooming gestures. A keyboard's Resume
asks for capture only if the last pointer down on the page was a mouse. One
contact plays at a time: a second finger is not sent until the first lifts.

A session holds a contact's last move before each tick and drops the moves
before it (LLP 1183.008.000 W2). A contact that strays past the dead zone and
comes back between two ticks therefore reads as never having strayed: let go
in that tick, it is a tap. A tick is a sixtieth of a second, so a deliberate
drag spans ticks; a page that stalls coalesces more.
