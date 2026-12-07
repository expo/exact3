# Game shader census

The census records every shader module and pipeline the game engine's renderers can
ask for, bakes each for Vulkan and through the Metal translation, creates every
recorded pipeline on the Vulkan executor, draws each distinct pair of entry points on
it and on the reference, and bakes each repository game's closure with `bake_game`.

The input is a producer registration and the first frame that creates its resources.
The census reads the command byte arena, including entry-point names, and resolves
pipeline and bind-group layout handles within that frame. A module is counted once per
distinct text; a pipeline once per module and canonical descriptor (entries, vertex
layouts, colour, depth, raster and sampling state); session handles have no identity.
Every module a frame creates is named: a producer's by the renderer, the pixel clear by
the fixture that attached a pixel view. An unnamed module is refused.

## Each renderer's option space, from the engine

| Renderer | What defines it in the engine | How the census holds it |
|---|---|---|
| Solids, cascades | `Solids::shadows` accepts one to three cascades | swept from one to the first count the engine refuses |
| Solids, model pools | `exact_game_asset::model_picture::CLASSES` and a border of 0 or 1 | enumerated from `CLASSES`; a side outside it and a border of 2 are asserted refused |
| Solids, lights and panes | `Solids::lamps`, `Solids::panes` | swept |
| Post | `Post::builtins()` | the census's effects are asserted to assemble the text of `builtins()`; every ordering of them, with and without `lit` |
| Sprites | `Sprites::KINDS` (shapes, numbers, text, pixel placement, particles), each with its builder method | every subset of the listed kinds, nine layer and kept-atlas choices, and the cutout registration; a listed kind the sweep does not apply is refused |
| Tiles | `Tiles::new` (cutout when the atlas has a nonopaque texel) and `Tiles::of` | both alphas and a kept picture |
| Mesh | `Meshes::new`, `Meshes::linear` | the drift meshes and their linear selection |
| Pixel clear | `PixelArt::attach` | each sprite selection with pixel placement attaches a view |

Each renderer type's public methods are held to the list in `tests/corpus/axes.rs`, each
classified: swept, probed, data, asset, query or development. A method the engine adds,
or one it removes, fails every census row until it is classified. A method classified as
data is asserted in the sweep to leave the assembled text unchanged where it can be: a
cascade's side, a layer array's count and size, a glyph set, particle options, the particle
layer hook alone, and pixel art's rules. Glyph pictures' dimensions appear in the text and
follow a game's catalogue, so they are captured from each game.

## Games

`fixtures/places.mjs` classifies every bin, example and page target of the game workspace
from `cargo metadata`: each place names the games it builds and the census case that
registers their producers, or builds no game. A package or target the table does not name
is refused. Games' labels in the ledgers come from that table. Engine packages' examples
and binaries are pages of those crates' own checks.

Easel and Plant Life are baked as their windows are: each game's `description` example,
then the scene check, into the temporary directory. Plant Life's art is written by its
generator and held to its pin; on Linux the generator writes another corpus, accepted
only at the digest recorded in `fixtures/places.mjs` (`awaited.toml`, `plant_life_art_linux`).
The Bun the tree pins is required.

## Ledgers

The ledgers hold digests, sizes and references; each structure is written once, and a
module's text is not stored (`EXACT_SHADER_OUTPUT` writes it with the baked outputs).
A reference is the first four bytes of a SHA-256, unique within the census.

- `shaders.tsv`: a module per line: its source SHA-256 and byte length, renderers, census
  cases, games, its source paths' set, its pipelines' set, the requests games make
  (`descriptor~layout@games`), the Vulkan result (validated entry modules) and the Metal
  translation result (translated vertex layouts, and any refusal by layout).
- `pipelines.tsv`: a descriptor's entries and state.
- `layouts.tsv`: each bind group (`0uvf`: binding 0, uniform, vertex and fragment;
  `s` storage, `t` texture, `a` texture array, `d` depth texture, `p` sampler, `c`
  comparison sampler) and each pipeline layout as its groups.
- `sets.tsv`: each set of layouts, each module's pipelines on one mount format (the
  format, the set's reference, then each layout set and the descriptors that use it) and
  each set of source paths.
- `preflight.tsv`: how many recorded pipelines the Vulkan executor accepted and refused,
  then each refusal with its reason.
- `parity.tsv`: a module per line: each drawn entry pair's descriptor and its readback's
  digest, marked `clear:` where both executors left the clear colour.
- `bundles.tsv`: per game, distinct modules, module and layout pairs and the encoded Vulkan
  manifest's bytes. The same bake writes each distinct validated shader record's seal to
  `vulkan-seals.txt`, mirrored in `gpu/vulkan/baked-shaders.txt` for Vulkan builds
  that do not pin one game's manifest.
- `metal-bundles.tsv`, from the Metal compiler named on its first line: per game, module
  and layout pairs, libraries (one an entry each pair holds), library bytes, the encoded
  Metal manifest's bytes, translated Metal source bytes and reflected interface bytes.
- `metal-preflight.tsv` and `metal-parity.tsv`: as `preflight.tsv` and `parity.tsv`, on
  the Metal executor from each pair's baked libraries, on a Mac's GPU.

- `reading.tsv`: the modules the model reading reads
  (`gpu/vulkan/android-reading models`), a line for each: its fixture's name, its
  renderers, one of its cases and the finite, nonnegative milliseconds its pipelines took
  in a sitting on the software driver. It names no digest, so a change to a module's text
  leaves the set as it is. Its first four lines are one sitting's choice by the first rule
  below, kept so that every reading reads the same four: several lit modules cost that
  driver the same to within what a sitting tells, and another sitting names another two
  of them. A line with a fifth field is a module the launch of the game that field names
  creates, by the second rule. The set includes every module the census names for
  `native-plant-life` and for each additional game the record names.

`EXACT_REFRESH_SHADER_CENSUS=1` replaces a ledger with what was observed; review the diff.

## A pipeline set is one mount format's

A world's target has one format, the surface's, stated once at the mount (LLP 1187.000
A13): `Rgba8Unorm` or `Bgra8Unorm`. A launch makes its pipelines once, for that format, so
a module's pipelines are recorded as one set for each mount format: what the module's
launches made on mounts that state it. A `pipelines` row of `sets.tsv` holds the mount
format, the set's reference (the digest of its members) and the members, a mount's rows
together; a module's row in `shaders.tsv` names its sets by reference, joined by `+` where
its mounts made different pipelines. A launch prepares the set of the format its mount
states and no other. A descriptor that draws to a mount's format is in that format's set
alone. One that draws linear light (`Rgba16Float`) or depth alone is made on every mount
and is repeated in each format's set, not kept in a set of its own: a set is then a whole
launch, its length is what that launch compiles, and nothing is joined to it. A reader
checks a row by each member's targets in `pipelines.tsv`: the row's format, the linear
format, or none. Requests and bundles name no format, since a module and its vertex
layouts are the same on every mount.

The capture states the format its mount gave each frame's target (`<case>.mount`), and
the census reads the frame as one launch on that mount (`Census::launch`).
`the_recorded_sets_are_one_mount_s_launches` holds the recorded tables to the rule and to
the pipelines the two preflights create, and names the formats this tree records.

## What preflight and the one-draw comparison show

Preflight creates every recorded module and pipeline pair on the Vulkan executor, without
drawing, through the binding layout with the fewest bindings that the pair was recorded
with; a refusal of a pair a repository game requests fails the row.

For each module, each distinct pair of entry points its recorded pipelines use draws one
triangle into a four-by-four target, with fixed buffer and texture data, on the Vulkan
executor from the baked artifact and on the reference from the WGSL, on the same physical
adapter with validation on. The readbacks must agree byte for byte; their digest is
recorded. A draw that changed a pixel shows that each entry pair's baked code and
the executor's pipeline, binding and attachment handling give the reference's pixels for
that draw. A draw that left the clear colour on both (particles, whose fixed data has no
live particle) shows only that both executors drew nothing; a change either way changes its
digest and fails the ledger. The comparison cannot show more: both sides compile through the same translator (naga),
so a defect in its parser or SPIR-V writer is on both; the data is fixed and mostly zero,
so branches it does not reach are not executed; one descriptor per entry pair is drawn,
so other targets, blends and depth states of the same entries are only preflighted.

Each module preflights on a Vulkan device of its own and each draw has one: the pinned
validation layer does not follow host waits on a timeline semaphore, which the executor's
public devices complete on (`gpu/vulkan/awaited.toml`, `timeline_host_waits`). On fences
a device reused across frames is clean (`second_frame` in `gpu/vulkan`).

The parity row's seeds: an unregistered key is refused at command 0 and a vertex layout
the artifact does not admit at the pipeline's command, both before any driver call, and
the pixel clear with its draw omitted fails the comparison.
The row counts the layer's unused shader output warnings. Other validation diagnostics
fail the row.

## Rows

From the repository root, with the pinned Bun first on the path and, on Linux, the ALSA
development files:

- `cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test census game_shader_ledger -- --ignored --exact`
- `... game_shader_bakes ...`, with SPIRV-Tools 2025.1 as `spirv-val`
- `... game_shader_bundles ...`
- `... game_shader_parity ...`, on Linux with Vulkan and the Khronos validation layer. It
  checks multisampled depth readback and starts up to eight processes to check the
  modules. Each process takes unclaimed modules in order and keeps its validated devices
  on one thread. The test compares their combined results to the ledgers. The software
  driver compiles the entries on the requesting thread for every pipeline.
- `game_model_reading_set`, with `EXACT_MODEL_READING_SET=1`, on Linux with Vulkan: times
  every module's recorded pipelines on the software driver, each made alone as preflight
  makes it, eight modules at a time, and prints the two rules' choice. The first: of the
  modules with a fragment that reaches `model_texel` by its calls, the two dearest, and of
  the others in the order of their time, the two at the middle. The second: for each game
  the record names, every module the census names that game for, in the census's order.
  The census reads a game's launch as the one frame that creates its resources, and
  refuses a capture that leaves a named module uncreated, so a game's modules are those
  its first frame creates; what a game creates in a later frame the census does not read,
  so the reading cannot tell it apart or count it. A game's label is its place's
  (`fixtures/places.mjs`): a game's window and its page are two games, and a phone
  launches the window. `EXACT_MODEL_READING_SET=<game>[,<game>]` adds those games to the
  record's. It then prints how `reading.tsv` stands in the sitting, each recorded module
  with its time and its place among its kind, and refuses a line that names no module,
  several, one of the other kind, or one its game's launch does not create. The sitting's
  choice is not held to the record, since modules of nearly equal time trade places
  between sittings; `EXACT_REFRESH_SHADER_CENSUS=1` replaces the record with it. The row
  is run by hand and belongs to no unit: unset, it times nothing.
- `game_model_reading_fixtures`, with `EXACT_MODEL_READING=<dir>`: bakes each module of
  `reading.tsv` and writes its fixture, which the Vulkan executor's probe replays on a
  phone: the module's bundle, its text, and a frame for each recorded pipeline, in the
  census's order, then for one draw of the entry pair parity's priority ranks first.
  It checks the recorded membership on every run, including the complete Plant Life
  launch in `shaders.tsv`. It bakes only an admitted record and only when an output
  directory is set.
- `a_model_reading_s_rows_are_held_to_the_census`: with `EXACT_MODEL_READING_ROWS=<file>`,
  holds what a model reading printed to `reading.tsv`, `shaders.tsv`, `sets.tsv` and
  `preflight.tsv`: each process created the census's pipelines for its module by count and
  place, every create was accepted, each row parses, and each module of the set was read
  on both executors. A game's lines are held to be every module `shaders.tsv` names the
  game for, each recorded pipeline of them one the game's launch asks for, and their rows
  to end with the game's name, so that a game's `sum` rows add up to its launch. Its seeds
  are each refused, with or without a file.
- `game_shader_metal`, on a Mac with Xcode: compiles every repository game's Metal
  libraries through `bake_game`, decodes each manifest, holds its entries to the game's
  module and layout pairs, prints each bake's time and holds its bytes to `metal-bundles.tsv`:
  `cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test census game_shader_metal -- --ignored --exact --nocapture`
- `game_shader_metal_parity`, on a Mac with Xcode: bakes every pair, preflights every
  recorded pipeline on the Metal executor and draws each entry pair there and on the
  reference, as `game_shader_parity` does on Vulkan, into `metal-preflight.tsv` and
  `metal-parity.tsv`, and prints how many readback digests equal the Vulkan ledger's. Its
  seeds: an unregistered key, a layout no library was baked for and a vertex entry its
  pair's libraries do not hold are refused by name before any driver call, and the pixel
  clear with its draw omitted fails the comparison.
- `game_shader_keys`: runs every census guest from text, then with the table from
  selection to key installed, and its seed (a stale key for one selection)
- `game_shader_keyed_bundles`, on a Mac with Xcode: every classified game's bundle,
  from its recorded selections through `bake_game`, with each bake's time; then each
  game's case run with that game's own table installed, its first frame held to the
  pipelines its mount's sets hold for the game, and that frame's modules and pipelines
  created from the bundle on Metal
- `cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test selections -- --include-ignored`:
  every producer registered through a generated family of its options and development
  seeds, grouped by recorded selection; a group of two texts is refused
- `cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test frames -- --ignored`,
  on a Mac with Xcode and a Metal device: a planar scene (sprites, shapes, tiles, text)
  and a spatial one (solids, the sun's shadows, a vignette) stepped 30 ticks with no
  window and drawn at ticks 1, 15 and 30 on the reference from text and on the Metal
  executor from the scene's bundle, compared byte for byte; each claimed feature (text,
  tiles, the circle, sprites; the shadow, the vignette, the moving solids) shown in each
  picture, since drawing without it changes every picture; and its sprite selection
  removed from the bundle, refused by name
- `game_shader_metal_pairs`, on a Mac with Xcode: bakes every censused module and
  vertex-layout pair for Metal through the manifest's decoder and prints the failures
  grouped by the compiler's first diagnostic, each with one module that shows it

The census crate's own tests (`cargo test -p exact-gpu-census`) are its seeds: a widened
engine method, a widened probe bound, a missing or extra module, the awaited record, a
launch that makes another mount's pipeline, and a descriptor in the other mount's set.

## A game's shader bundle

A native executor compiles no WGSL (LLP 1187 D3). A renderer asked to
(`Renderer::record_selections`) has each producer registration record its selection:
the producer's name and the parts its registration states with `Registrar::shader_part`
(a kind and its values: which kinds a sprite producer draws and how its particles are
framed, its layers and glyph pictures, a solids producer's cascades, panes, lamps,
model pools and animation, each post effect by its snippet's digest, and the seeds a
development build plants), then the displayed time where it asks for it. The pixel
clear's selection is `pixel-clear`.
`game_shader_keys` holds that each selection names exactly one text over every game
and fixture the census registers, and that a session with the table installed creates
each module by the key of exactly the text a session without it sends.

A game's bundle is its table from selection to key (`ShaderKeys`: `EXGSKEY1`, a row
count, and for each row in order the selection, the key and a digest of the text it
was baked from), followed by the executor's manifest that `bake_game` writes for the
module and vertex-layout pairs the game's first frame requests. `game_shader_keyed_bundles`
makes every classified game's bundle for macOS from the census's recorded selections (an
empty one for a game that registers no producer; a missing capture is refused), with the
pixel clear's modules wherever a registration attaches pixel views; each table is built
by one checked insertion (`TableBuilder`), so one selection with two keys is refused
naming both cases. With `EXACT_GAME_BUNDLES=<dir>` it keeps each as `<dir>/<game>.shaders`
after the scratch bundles verify, their launches pass, and on macOS their native installs
pass. Each published file replaces its predecessor through a temporary sibling.
On macOS this also prints `EXACT_WHARF_METAL_MANIFEST_SHA256` for the validated
`native-wharf-metal.shaders`. Set it when building the `wharf-metal` example
and place that bundle beside the executable as `wharf.shaders`.
A game needs no declaration beyond the two lines a census case already takes
(below). A native host gives the file to `Start::shaders`; `World::shaders` asks the
display whether its device compiles source, and where it does not, checks the table
against the session's registrations, registers the manifest with the device, and only
then installs the table, which cannot fail. A device that compiles source is sent text
and never reads a bundle.

A keyed session refuses, by name, before any frame and with nothing changed, a
registration whose selection the table lacks (`sprites [1 1 0 2 0 4 0] is not in the
game's shader bundle`), text a producer registers with no selection (a game's own
producer that calls `Registrar::shader` alone; the refusal says to record its selection
with `shader_part`), a row whose key is not the key of the text this build assembles,
in every build (`… is keyed for another text than this build assembles`), and in a
development build a row whose text digest is another text's (`… the game's shader
bundle is stale`). Each fix is to run the row again.

## Adding a renderer method or a game

What the census refuses, every row at once, until it is classified:

- a public method a renderer type gains or loses: `Sprites::glow is unclassified` or
  `Sprites::glow is no longer public; fix: sweep, probe or classify each in
  game/tools/gpu-census/tests/corpus/axes.rs`;
- a package under `game/` that is neither a game nor an engine package: `classify
  game/<dir> in the shader census's places`;
- a bin, example or cdylib target of a game package the table does not name, or a named one
  that is gone: `update the shader census's places: unnamed <dir> example:<name>; absent none`;
- a module a frame creates that its fixture does not name: `<case>: module <n> has no name;
  fix: name it in the fixture`;
- a ledger that differs from what was observed: `shader ledger differs at line <n> (<a>
  observed, <b> recorded); review and refresh`;
- a frame that makes a pipeline for a format its mount does not state: `<case>: a launch
  on a Rgba8Unorm mount makes a pipeline for Bgra8Unorm`;
- a colour target no mount states that is not the linear format: `<case>: a pipeline
  draws to R8Unorm, neither a mount's format nor the linear one; fix: say in
  game/tools/gpu-census/tests/corpus/mounts.rs whether a mount states it`.

**A method.** Add `("name", "<class>")` under its type in `tests/corpus/axes.rs`, with the
class the comment there defines. A method that selects text is `swept` (add its choices to
the renderer's sweep in `fixtures/options/`) or `probed`. A `data` method is asserted in
that renderer's sweep to assemble the same text as the call it varies, as
`particles_reported_with` is against `particles_with` in `fixtures/options/sprites.rs`;
where the text cannot be compared, say why beside the class.

**A game.** In `fixtures/places.mjs`, name each bin, example and cdylib target of the
package: in `places` as `{ '<label>': '<case>' }`, or in `notGames` if the target builds no
game (a schema, a description, a digest, a drive or a refusal probe). The label is the
page's `name` in its `page.mjs`, or `native-<name>` for a window. The case is the package
name without `exact-game-`, and it is the guest that registers the game's producers: a
target that runs another game's producers names that game's case and needs nothing more.
A new case needs two lines: an entry `<cfg>: '<case>'` in `fixtures` in
`fixtures/record.mjs`, which builds `exact-game-<case>` as a library and links the guest
against it as `game`, and a `#[cfg(<cfg>)]` call of the game's producers in
`fixtures/guest.rs` through its public path (for a page game, `WebGame::producers`). The
labels and cases come from the table and the package from the case; the producers' path
is the part no metadata holds. A game whose producers are not public cannot be driven; it
waits on the engine making them public. A game whose producers read baked assets bakes
them as Easel's and Plant Life's are, in `fixtures/record.mjs`.

**A mount format.** Capture each case once more on a mount that states it: `record` in
`fixtures/frame.rs` writes a launch's frame and its `.mount`, and `read` in
`tests/corpus/games.rs` reads each as a launch of its case, as `launches` in
`tests/corpus/keys.rs` reads each game's keyed one. Each module then has a set for each
format, and `the_recorded_sets_are_one_mount_s_launches` names the formats.

**Refreshing.** From the repository root, with the environment of the rows above, each
command replaces its ledgers with what it observed; review the diff:

| Ledger | Command (`EXACT_REFRESH_SHADER_CENSUS=1 cargo test --manifest-path game/Cargo.toml -p exact-gpu-census --test census <row> -- --ignored --exact`) | Where |
|---|---|---|
| `shaders.tsv`, `pipelines.tsv`, `layouts.tsv`, `sets.tsv` | `game_shader_bakes` (`game_shader_ledger` leaves `shaders.tsv`'s two result columns as recorded) | Linux |
| `bundles.tsv`, `vulkan-seals.txt`, `gpu/vulkan/baked-shaders.txt` | `game_shader_bundles` | Linux |
| `preflight.tsv`, `parity.tsv` | `game_shader_parity` | Linux, Vulkan with the validation layer |
| `metal-bundles.tsv` | `game_shader_metal` | a Mac with Xcode |
| `metal-preflight.tsv`, `metal-parity.tsv` | `game_shader_metal_parity` | a Mac with Xcode |

A game that selects only modules other games select changes `shaders.tsv`'s lines for those
modules (cases, games and requests), adds its lines to `bundles.tsv` and
`metal-bundles.tsv`, and changes nothing else. A new module or pipeline also changes
`pipelines.tsv`, `layouts.tsv`, `sets.tsv` and both platforms' preflight and parity. The
hourly rows `gpu-game-shader-census`, `-bake`, `-bundles` and `-parity` then pass on Linux,
and `gpu-game-shader-metal`, `-metal-parity` and `-metal-pairs` on a Mac once its two
commands have refreshed the Metal ledgers.
