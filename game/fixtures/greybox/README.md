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

## Dusk

Dusk is a native example with a different view of the same field. Hold W for
about a second and a half, release it and press E. The traveller stands to one
side of the crystal so its change from blue to gold stays visible. The lamp,
halo, glow and sparks all follow the beacon's lit tick. The game still owns
movement, collisions, sound cues and saves.

Run from the repository root.

```sh
cargo run --locked --manifest-path game/Cargo.toml -p exact-game-greybox --example dusk
```

## Walk to the beacon by observation

The playtest example accepts one JSON command per line. It reports the world
offset to the beacon and horizontal distance in millimetres. Use `can_light`
for the actual reach test. The walk stops as soon as it changes.

```sh
mkdir -p game/target/beacon
cargo build --locked --manifest-path game/Cargo.toml -p exact-game-greybox --example playtest
game/target/debug/examples/playtest > game/target/beacon/branches.jsonl <<'JSON'
{"op":"observe","mask":["facts"]}
{"op":"input","kind":"axis","name":"move","value":[0,1]}
{"op":"run_until","stop":{"fact_changed":"can_light"},"max_ticks":150}
{"op":"input","kind":"axis","name":"move","value":[0,0]}
{"op":"checkpoint","name":"near"}
{"op":"input","kind":"tap","action":"act"}
{"op":"run_until","stop":{"event":"greybox.lit"},"max_ticks":2}
{"op":"observe","mask":["facts","events"]}
{"op":"step","ticks":39}
{"op":"export_save"}
{"op":"restore","name":"near"}
{"op":"step","ticks":40}
{"op":"export_save"}
JSON
bun game/dev/game.mjs --dir game/fixtures/greybox inspect --example dusk \
  --playtest ../../target/beacon/branches.jsonl --size 960x540 \
  --out ../../target/beacon/branches
```

With the default field, the walk stops at tick 85. The next observation at
tick 86 includes `greybox.lit` and `greybox.chime`. The latter means the game
issued the chime cue from that beacon on the tick it lit. A missing or
misattributed cue yields `greybox.missing_chime`. Device playback is separate.

Both branches export the world at tick 125. The first lights the beacon,
the second waits. The inspector loads each save without advancing and
checks the native frame's tick and world hash against the playtest reply.
This works even when a tap has a pending release. `walk_branch_and_replay`
also checks the replay hash.

For the original field omit `--example dusk` and choose a separate output
directory. Compare hashes across views for each input. Within a view,
`report.json` gives the changed pixel count and the rectangle enclosing those
pixels. These include light spill and bloom, so the rectangle can be larger
than the crystal.

## Glass Hall

Walk the boardwalks, ride the slide and swim in the centre pool. Build from
the repository root. The optional HUD shows the next key on the default route.

```sh
cargo build --locked --manifest-path game/Cargo.toml -p exact-game-greybox --example baths --features screen-hud
hall=game/target/debug/examples/baths
scene=game/fixtures/greybox/examples/baths
"$hall"
```

Hold W to cross the bridge, then A along the far deck. Press E near the ladder
to climb and ride. After the splash, swim with WASD and press E to return to
the deck. The arrows also move. IJKL looks around. Space returns to the
gallery. The camera pans toward the ladder on approach. The decks, columns
and slide posts limit movement. Visitors are scenery.

### Inspect a pixel and its source

`--pick X,Y` as the first argument runs the native held clock and prints
one JSON reply. Coordinates start at the upper left of the image. Follow
the pixel with `--target NAME` to measure an object other than `slide`.
Use the following commands in the shell where you set `hall` and `scene`.

```sh
for tick in 160 240; do
  BATHS_SHOT="$scene/crossing.json" "$hall" --pick 480,270 --size 960x540 \
    --ticks "$tick" --screenshot "game/target/crossing-$tick.png"
done
"$hall" --pick 480,270 --size 960x540 --input "$scene/ride.input" --ticks 680
```

The first frame hits the slide. The walker hides it completely at tick 240.
`hit` names the part at the pixel, its source function and any editable
field. `projected_pixels` counts the target alone. `visible_pixels` counts
its surviving pixels after depth testing. `blocked_by` counts the rest by
owner. The moving visitor's limbs share the name `walker`. The standing
visitors share the name `guests`. Other targets include `slide-frame`,
`iron`, `lamps`, `planks` and `stucco`. A missing target is refused.

`material` gives the part name, source and authored surface settings at the
picked pixel. For example, `slide.brass` and `slide` share the owner `slide`.
The picker reports values before pattern sampling and lighting. A miss
returns null for both `hit` and `material`.

This GPU pass covers opaque geometry up to 4096 pixels per side. It excludes
mirrored copies, water, sky, post effects and the HUD. An empty pixel has a
null hit. Ordinary `--report` still reports projected rectangles. The ride
ends in `swim` with world and audio digests in the reply.

### Change a shot

At launch, `BATHS_SHOT` selects a JSON file with any subset of the fields in
`shot.json`. Omitted fields use the compiled defaults. A save restores its own
settings. Use the same tick, inputs and viewport to compare fresh runs.

```sh
printf '%s\n' '{"slide_x":-2}' > game/target/moved.json
BATHS_SHOT=game/target/moved.json "$hall" --pick 480,270 --size 960x540 \
  --input "$scene/ride.input" --ticks 680
```

The same input now misses the relocated ladder and ends in `walk`. The
slide, supports, stream, foam, boarding zone and ride move together.
`slide_x` ranges from −2.5 to 2.5 metres. `walker_x` ranges from 5.16 to
6 metres. The eye, focus and travel are in metres, the lens in radians and
exposure in stops. The sun vector points toward the light. Set `ripples`
to zero to check the window grid or disable `reflections` or `visitors`
to isolate their contribution.

The pool effect assumes a horizontal waterline and a camera above it. It
draws mirrored instances below the waterline and displaces samples using
depth. Each of the four samples in a displaced reflection falls back to
the original pixel if it crosses a dry surface. Reflections stop at the
edge of the image.

### Edit while playing

The native window watches the selected shot. Try a working copy so edits
leave the example intact. Run this in the shell where you set `hall` and
`scene`.

```sh
cp "$scene/shot.json" game/target/live.json
BATHS_SHOT=game/target/live.json "$hall"
```

Change `exposure` to −13 or `walker_x` to 5.25 and save. The window checks
for a complete file every 40 ms. The next game tick accepts the entire shot
or keeps the previous one. The title shows the result and stdout gives the
latest confirmed settings and any error as JSON. Keep the file within
16 KiB. Each save starts from the compiled defaults for omitted fields.

Changing `slide_x` during a ride or moving a support or flume onto the player
rejects the whole change. Save again once clear. Camera fields affect the
gallery. Walking, riding and swimming have their own cameras. Held runs and
`--offscreen` read once at startup.

### Compare edits in one process

`--edit` as the first argument opens a held GPU preview. It prints the starting
state and then one JSON reply per input line. Close stdin to quit. This
example compares the same instant twice and saves the second shot.

```sh
BATHS_SHOT="$scene/crossing.json" "$hall" --edit --ticks 239 --size 960x540 <<'JSON'
{"step":1}
{"pick":[480,270]}
{"png":"game/target/blocked.png"}
{"restore":true}
{"set":{"walker_x":5.25}}
{"pick":[480,270]}
{"png":"game/target/clearer.png"}
{"write":"game/target/clearer.json"}
JSON
```

Both picks are at tick 240. The slide goes from zero visible pixels to
partial visibility. The walker still covers the centre. Try changing
`eye` to `[5.39,1.74,1.67]` from the same checkpoint to hit the slide.

| Request | Effect |
| --- | --- |
| `{"set":{"exposure":-13}}` | Patch the active settings and render the next tick. A refused patch returns `error` and leaves the tick and hash alone. |
| `{"step":60}` | Advance 1 to 3600 ticks and render the last one. |
| `{"mark":true}` | Replace the checkpoint with the current world and displayed frame. |
| `{"measure":[765,439,175,91]}` | Compare a rectangle with the same pixels at the checkpoint. The four integers are left, top, width and height. |
| `{"restore":true}` | Return to the checkpoint, including the trip and settings. |
| `{"pick":[480,270],"target":"slide"}` | Inspect opaque geometry in the current frame. |
| `{"png":"view.png"}` | Save the current colour frame. |
| `{"write":"game/target/live.json"}` | Replace a shot file by rename. A window watching that path checks the shot against its own player. |

For a ride in progress, start with `--edit --input "$scene/ride.input"
--ticks 526`. Try a light change, then a slide move. The editor is silent.
Run `--pick` on a fresh replay for the sound digest.

### Preview and apply a finish

Ask for `{"library":true}` in the held editor. The reply lists the active
surface parameters of each part, preset values, control ranges and named
views. Names are exact. Use `material.part` from a pick to edit that part,
including one limb or just the bridge boards. A material belongs to the
part and its reflection. Visibility counts still belong to the owner.

```sh
"$hall" --edit --ticks 239 --size 960x540 <<'JSON'
{"library":true}
{"compare":{"view":"deck","materials":{"planks.bridge":{"preset":"walnut"}},"rect":[320,230,300,248],"png":"game/target/walnut.png"}}
{"view":"deck"}
{"pick":[480,338],"target":"planks"}
{"set":{"materials":{"planks.bridge":{"preset":"walnut","roughness":0.32}}}}
{"write":"game/target/walnut.json"}
{"set":{"materials":{"planks.bridge":null}}}
JSON
```

`compare` renders the active and proposed materials at the same next tick.
It preserves the current frame, trip and mark. The optional PNG shows the
full frames side by side, original on the left. The optional `rect` limits
the statistics to a region in a single frame. The reply gives `baseline`
statistics, candidate statistics, luma and RGB root mean square differences
and `changed_pixels` counting pixels where any colour byte changed. This
includes changes in reflections and bounced light. Zero change can mean
the edited part is hidden.

Use `deck`, `fittings`, `flume`, `face` or `gallery` with the gallery
camera. The flume view follows the slide. The face view enables visitors.
Each view hides the gallery prompt with `guide: false`. The walking and
swimming prompts stay active. Omit `view` from a comparison to use the
current camera, including during a ride. The separate `view` command
applies a camera to the active shot and advances one tick.

A `set` merges the supplied part fields. A `preset` replaces that part's
previous overrides before applying explicit fields. Use null for a part
to restore its authored surface or `{"set":{"materials":null}}` to clear
all overrides. Shot files accept the same `materials` map. The watcher
reads a complete file on each save. The editor writes expanded values so
a later preset change cannot change the saved look.

| Field | Meaning |
| --- | --- |
| `tint` | Three linear multipliers in 0 to 1 on the mesh colours. |
| `roughness`, `metallic`, `clearcoat`, `translucency` | Each ranges from 0 to 1. |
| `pattern_scale`, `pattern_strength` | Feature size in metres from 0.125 to 15.875 and strength from 0 to 1. Only patterned surfaces respond. |
| `emissive` | Three linear channels in 0 to 65504 candela per square metre. Local lights keep their own intensity. |

Other games can assign a value from `exact_game_3d::FINISHES` to
`solid.over` or call `finish.apply(material)` before registration. Use
`..Default::default()` when constructing a partial `Override`. Enable
effects and translucency on the producer for the corresponding controls.

### Light a shot and check motion

The shot accepts five lighting and edge controls. Earlier shot JSON still
works. Saved worlds use content version 5 because the saved shot has grown.
Replay input to create a new checkpoint from an earlier run.

| Field | Default | Range and effect |
| --- | --- | --- |
| `sun_lux` | 53000 | 0 to 100000 lux. Controls direct sunlight, glare and reflected glints. |
| `sky_fill` | 0.64 | 0 to 2. Scales cool fill and ambient light on surfaces. |
| `bounce` | 1 | 0 to 2. Scales light reflected once from the central pool, decks and crossing. |
| `balcony_cd` | 16000 | 0 to 30000 candela per local balcony light. The visible bulbs remain emissive at zero. |
| `smoothing` | 0.91 | 0 to 1. Controls the edge filter after tone mapping. Four colour samples remain active at zero. |

To isolate indirect light, compare the same face at tick 240. Each `set`
advances one tick. Restore the initial checkpoint between settings.

```sh
"$hall" --edit --ticks 238 --size 960x540 <<'JSON'
{"set":{"eye":[-6.99,2.11,-3.41],"focus":[-7.7,2.12,-4],"lens":0.67,"travel":[0,0,0],"visitors":true}}
{"mark":true}
{"set":{"bounce":0}}
{"measure":[410,230,140,96]}
{"restore":true}
{"set":{"bounce":1}}
{"measure":[410,230,140,96]}
{"pick":[440,260],"target":"guests"}
JSON
```

Compare the two `luma_mean` values. The cheek should brighten, and
`material.part` should read `guests.skin`. The four rectangles approximate
open space. They can spill light across an intervening wall or beam.

The window grid is drawn without a sky behind it. The coast fills the
fraction of each pixel left uncovered. The edge filter acts before the HUD
and uses only the current frame. Try a fixed camera for the water test,
then move the focus 6 mm to check the window bars.

```sh
"$hall" --edit --ticks 240 --size 960x540 <<'JSON'
{"set":{"travel":[0,0,0],"visitors":false}}
{"mark":true}
{"step":1}
{"measure":[765,439,175,91]}
{"restore":true}
{"set":{"focus":[0.086,2.42,-0.78]}}
{"measure":[300,0,650,230]}
JSON
```

The result includes both ticks. Luma uses the final 0–255 RGB bytes with
weights 0.2126, 0.7152 and 0.0722. `luma_mean` and `luma_stddev` describe
brightness and contrast in the current rectangle. `clipped_fraction` counts
the share of pixels with any RGB channel at 255. `rms_delta` is the root
mean square change in luma since the mark. It includes intentional motion,
lighting changes and any HUD inside the rectangle. Check contrast alongside
the change so blurring the entire picture cannot win a comparison.
