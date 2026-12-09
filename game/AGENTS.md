# The game engine (`game/`)

An optional engine, written fresh (LLP 1183), in a workspace of its own: nothing in the root workspace depends on a crate here, and nothing here depends on the root workspace. Read LLP 1177.010 before writing a piece.

Start with [`GUIDE.md`](GUIDE.md) when writing a game. It takes an author from the `Game` interface through state, input, presentation, capabilities, testing and the web page; the `exact-game-guide` crate compiles and runs every Rust example.

## Crates

| Crate | Directory | Owns |
|---|---|---|
| `exact-game-data` | `data` | The `Data` trait (canonical encode, decode, shape), the writer, the reader and the hasher (SipHash-1-3 under a fixed key, checked against its published vectors), field tags, `Str`, `Seq`, `Shared`. No dependencies. |
| `exact-game-derive` | `derive` | `#[derive(Data)]` and `components!`. |
| `exact-game-math` | `math` | Vectors, a quaternion, a pose, and the transcendental functions simulation code may call. `libm` is allowed here and nowhere else. |
| `exact-game-store` | `store` | Entities, pages shared by reference, columns, holds, queries, marks, work counters. All of the engine's `unsafe`, each block with its invariant; the crate's documentation states what makes it sound. |
| `exact-game-core` | `core` | `World` and `Read`, resources, chance, messages and cues, `Present` and looks, views and their cameras, input, `Game`, `Sim`, checkpoints, forks, saves, the first difference, and the core's own list (`Transform`, `WorldPose`). |
| `exact-game-audio` | `audio` | Deterministic audio commands, voice assignment, mixing, resampling and bounded output. |
| `exact-game-camera` | `camera` | View-owned camera rigs (`Rig`, `RigTick`): `Follow` (dead zone, smoothed look-ahead, ortho bounds), `Orbit` (`Clearance`), `Frame`, `Shake` (stateless, respects `reduced_motion`), `Blend` and cuts. |
| `exact-game-input` | `input` | Device input binding, quantization and player hubs. |
| `exact-game-steer` | `steer` | Pure deterministic steering (`Steer`, `Limits`, `Plane`, `seek`, `arrive`, `flee`, `pursue`, `evade`, `wander`, `follow`, `avoid`, `blend_weighted`, `blend_priority`) and batched spatial schooling (`school_each`, `SchoolRule`). |
| `exact-game-render-core` | `render-core` | A `Renderer` that reads a `Sim` and its views after each present and writes frames of device commands: pose slots in two generations turned by the tick, draw records and their order in chunks, each view's overlay under its id, a schedule of passes with their cameras and targets, the look report, and the `Producer` interface a capability draws through (registered geometry and pipelines, batches the core checks, payloads many records share, pose runs of its own). It issues `exact-gpu-device` commands and never calls a GPU library. |
| `exact-game-2d` | `2d` | Sprites: the `Sprite` look, an `Atlas` a game provides as bytes, and the `Sprites` producer that draws them as one batch of one quad. |
| `exact-game-mesh` | `mesh` | Unlit meshes of several parts: a `Model` a game registers as data, the `Mesh` and `PartTint` looks, and the `Meshes` producer, whose parts' materials every owner of a model shares. |
| `exact-game-tiles` | `tiles` | Paged 8 by 8 tile chunks, text legends, collision queries, kinematic obstacles and the atlas producer. |
| `exact-game-replay` | `replay` | Recorded capsules, replay and rollback input delivery. |
| `exact-game-spatial` | `spatial` | Deterministic spatial indexing, refreshes and queries. |
| `exact-game-clips` | `clips` | Clips: channels of keys over ticks and markers, in a `Library` resource; a `Playing` the tick runs (`advance`: markers, root motion), `sample` and a `Cursor` for presentation, `Fading` crossfades, `Blending` blend spaces, `Spring`, and the retarget of a `Track`. |
| `exact-game-collide` | `collide` | Physics' one vocabulary (LLP 1183.000 C6): shapes, `Collider`, filters, the contact list; the exact tests between shapes; queries over the spatial index's candidates; each collider's `Extent` and `Layers`, kept from its collider and pose. |
| `exact-game-physics-kinematic` | `kinematic` | The tier with no solver: triggers (`touching::update`), whose state is one saved list of pairs, and a character (`walk`), whose state is its component and transform. |
| `exact-game-scenario` | `scenario` | Data starts, hostless Rust-value scenario drives and observations, pins, stopping saves and actionable reports. |
| `exact-game-drift` | `fixtures/drift` | The game the acceptance check runs. |
| `exact-game-starter-2d` | `starter/2d` | The game `game new` copies (LLP 1183.009 O1): one marker moved by an action, a message, a scenario from arguments, the proof's drive and a page on the simple tier. It builds and proves as any member does, so a copy starts from a game the gate has run. |
| `exact-game-starter-3d` | `starter/3d` | The lit-3D game `game new --starter 3d` copies: a sunlit courtyard with 3-cascade shadows, local lamp light, GPU atmosphere, ambient occlusion, bloom, four live lighting moods, a scenario from arguments, the proof's drive and a page on the capabilities tier. |
| `exact-game-lantern-field` | `fixtures/lantern-field` | The first whole acceptance game: keeper, lanterns, moths, scenarios and page. |
| `exact-game-bench` | `bench` | The two measurements of LLP 1183 §8. |
| `exact-game-compare` | `trials/compare` | A comparison trial over fixed simulations and cost laws. |
| `exact-game-web` | `web` | The Wasm host boundary, bounded refusal reports and browser fixture. |
| `exact-game-scene-text` | `scene-text` | The checker of scenes, prefabs and tables (LLP 1183.004 K13): it reads the authoring description a build exports (`exact_game_core::authoring`) and a game's `content/*.scene`, and reports every refusal; `scene-check <description> <content dir> [--bake <bundle>]`, which with no refusal writes the bundle (`bake`). A native tool: nothing under `game/` that a game links may depend on it (`scene-text/tests/linked.rs`). |
| `exact-game-scene` | `scene` | Scenes, prefabs and tables as content (LLP 1183.004 K17, K32): the `Bundle` a bake writes, the `Scenes` resource a registration supplies by digest (`supplied::<Scenes>(scene::resolve::<Authored>)`), and its resolve, which converts each row to the build's layout by a load's rule, places each hole by its path, and decodes every row with its holes filled before the value is installed. A game that names no scene links none of it. |
| `exact-game-native` | `native` | The native host: `Host` (one `Sim`, its `Renderer` and views, driven by plain calls), the `Clock`, a world thread that ticks, draws and presents serially, a window whose thread only forwards, and held runs of a script with no window. |

No cargo features, no `build.rs`, no other dependency but the device's commands (`../gpu/device`), and in the render core's tests the executor that draws them (`../gpu/wgpu`). A capability is its own crate.
The native host alone depends on the executor (`../gpu/wgpu`) and a window library (`winit`); no crate a page links depends on it.

## Commands (from the repository's root; at most four build jobs)

- `game/scripts/check`: the format, development and release lint, and development and release test checks every change runs before it is reported; `--miri` adds `game/scripts/miri`.
- `cargo test --manifest-path game/Cargo.toml`: every check. The acceptance check is `game/core/tests/slice.rs`; each `seeded_` test is a failure it must refuse.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-scenario`: world scenarios and their seeded refusals.
- Scenario tests run one `Sim` and hostless look reports; they need no device or host.
- A scenario line is always passed, failed, refused or unverified, and its report keeps a stopping save.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-render-core -p exact-game-2d -p exact-game-mesh`: the renderer's acceptance check. `tests/hostless.rs`, `tests/defects.rs` and `tests/refusals.rs` need no GPU; `tests/gpu.rs`, `tests/passes.rs` and `tests/mesh.rs` draw on this machine's adapter with no window, and report themselves not run where there is none.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-clips`: the clips' acceptance check, hostless; each `seeded_` test is a failure it must refuse, and `tests/cost.rs` prints what `advance` and a sample cost. `game/clips/scripts/three-architectures`: its table of samples' digest on this machine, x86-64 and wasm32 under Bun.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-native`: the native host's acceptance check; `tests/hostless.rs` and `tests/turns.rs` need no GPU or window, `tests/gpu.rs` draws offscreen and reports itself not run with no adapter.
- `cargo run --manifest-path game/Cargo.toml -p exact-game-native --example drift` (or `lantern-field`): the game in a window; `-- --held --ticks 60 --hash` runs it with no window.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-scene`: the bundle's acceptance check; `tests/resolve.rs` holds each conversion and refusal with its seeds, `tests/cost.rs` the resolve's laws, and `tests/lantern.rs` pins Lantern Field's bundle digest, which `--example scene_digest_wasm` gives as wasm. `scene-check <description> <content dir> --bake <bundle>` writes a bundle.
- `cargo fmt --manifest-path game/Cargo.toml --all -- --check` and `cargo clippy --manifest-path game/Cargo.toml --all-targets -- -D warnings`.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-collide -p exact-game-physics-kinematic`: physics' acceptance check; `tests/collide/reference.rs` is the shape tests' independent reference.
- `game/kinematic/scripts/three-architectures`: the kinematic script's digest on this machine, x86-64 and wasm32 under Bun; `cargo run --release -p exact-game-physics-kinematic --example kinematic_bench`: its timings.
- `game/scripts/three-architectures`: the fixture's hash on this machine, x86-64 and wasm32 under Bun.
- `game/camera/scripts/two-architectures`: the camera rigs' 600-tick digest on this machine and wasm32 under Bun.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-steer`: steering's acceptance checks (1 to 9) and seeded failures; `--example steer_digest` and `--example steer_digest_wasm --target wasm32-unknown-unknown` print and export the 600-tick digest.
- `game/scripts/miri`: the store's tests and the core's `miri.rs`, `dense.rs` and `poison.rs` under Miri, with strict provenance; the two `poison.rs` files with the leak check off. Run it after a change to `store`.
- `cargo run --release --manifest-path game/Cargo.toml -p exact-game-bench`, and `game/scripts/bench-wasm`: the measurements.
- `cargo test --manifest-path game/Cargo.toml -p exact-game-scene-text`: the scene checker's acceptance check; `tests/refusals/` keeps each refusal's record. `cargo run --manifest-path game/Cargo.toml -p exact-game-lantern-field --example schema -- --description <path>` writes Lantern Field's description, and `cargo run --manifest-path game/Cargo.toml -p exact-game-scene-text --bin scene-check -- <path> game/fixtures/lantern-field/content` checks its scene.

## Determinism (LLP 1183 §1)

- Simulation code uses `exact_game_core::math`, never host math (`f32::sin`, `powf`), and never fuses a multiply with an add.
- No `HashMap` or `HashSet` iteration, no clocks, no threads. Iteration is in entity order.
- Nothing hashed or saved holds an address, a `TypeId` or padding: only the canonical encoding is hashed. Neither the hash nor a save depends on the page size, and the hash does not cover what was emitted and not yet handed over.
- Arithmetic that may wrap says so (`wrapping_add`); overflow is checked in every profile.
- Chance is `World::roll(key, purpose)`: no generator, and nothing mutable is process-wide.

## Rules of the pieces

- A component is in one crate's `components!` list, in one class: saved, derived or a look. A look is written only in `present`; its cause is saved.
- A saved component the engine writes is listed under `engine_saved:` (the hierarchy's `Links`, collision's `Derived`): saved and hashed as any other, written only through the key of the capability that registers its list, and refused in a scene.
- A field's unit (`#[data(unit = "ticks")]` or `"srgb8"`), its default's bytes, each capacity and whether a record is written by position reach tools through `Data::about`, never a save or a hash. A game declares its prefabs' parameter records and its tables' row types once, as an `authoring::Authored` list beside its `components!`, never in its registration: the native export reads their names and shapes from it, and a delivery build walks none of it.
- `tick` writes through `&mut World`. `present` and `view` are given a `Read`, which cannot write and reaches no capability: a capability publishes what presentation reads as derived components, and a scope reruns when a saved or a derived component of its entity changed. Between ticks a test or a tool writes through `Sim::edit`.
- A presentation closure is a function of its reads through `Read` and of what `present` read before it. Reads made without a running scope belong to every scope; a changed one reruns the whole present. Guards and iterators record where acquired. Values carried between closures through a cell are not followed; development `Settings::prove_present` catches them by comparing a full presentation after each present.
- A loop over a query is `for_each` or `for_each_entity`, or `for_each_run` for one that writes every row it visits (LLP 1183.005 P1); `iter` yields the same rows.
- A renderer reads what changed: `Looks::changes`, `Read::changed_pages` and `Read::pages`, `WorldPose`, `View::camera`. One that interpolates between the last two ticks reads after each present, in `Sim::advance_with`, and runs `Sim::view` there. A host calls `Renderer::advance` with its views and then `Renderer::frame` for each; a view is known by the `ViewId` its host gave it.
- A `Lens` and a `Camera` are made by their constructors and matched with `..`, so each can gain a field.
- A store's columns and its allocator are always from one capture: a restore installs all of them, then the simulation's own state, and only then releases what it replaced; a load is read into a capture apart from the store and installed by a restore.
- A panic in a component's `Clone` or `Drop`, or a call from one back into the world, poisons the store; a panic out of `tick`, `Sim::edit` or a restore poisons the simulation. Each then refuses every call, naming the cause, and a poisoned store is leaked: write no path that recovers one. A host opens its last checkpoint (`Checkpoint::open`). A panic in `present` or `view` poisons nothing.
- A query holds its terms' columns and its filters', so a filter's component is not written on an entity a live query matches.
- A clip a tick reads is in the `Library` resource, so in every save and hash, and its digest is the content's in the game's `Identity`; a clip only presentation samples is art, kept outside it.
- Work that follows change is counted (`Sim::counters`, development builds only), and a check states its bound at sizes eightfold apart.
- A seeded failure is a `Fault` (engine) or a `Seeded` (fixture); add one with each behaviour a check claims.
- Large resources use `PagedVec<T>` or `PagedMap<K, V>` for plain `Data + Copy` values. Implement `PagedResource` for the resource, include every saved field in its digest and retained difference, and register it with `Registration::paged`. Clones share pooled pages and a persistent directory; the first write copies its page. A map key edit copies only its index path. A push into a shared partial tail copies that tail; page-aligned growth copies no existing page. `==` and `changes` compare canonical contents and may be used in a tick. Changes omit write-backs and slot moves; shared subtrees are skipped, while equal cached hashes still require comparison. Dense page guards resolve the directory once per span.
- Tile cells are saved in `Layer`; `TileLayer` is a cheap snapshot look. Add `Tiles::new(atlas)` as its producer, and use `Obstacles` with `kinematic::walk_against` for character movement.
- Game buffers use `World::with_scratch<T: Scratch + Default>`: clear on first use of each tick, edit or rebuild, never save or hash, and never expose through `Read`. Kept fields must be overwritten before use. Development `Sim::prove_scratch` and `Settings::prove_scratch` compare with fresh scratch; scenarios opt in with `.prove_scratch()`.
- A tracked look declares its track fields in `tracks: [Look(track, ...; plain, ...)]`; every field is classified, and the list generates its latest finite deadline. Plain `looks:` expansions stay unchanged.
- Steering is pure (`exact-game-steer`): nothing is saved, stepped or written to the world; callers write each `Steer` into their own state, and `school_each` reads a tick's poses before movers advance.
- Planar steering (`Plane::Xy`, `Plane::Xz`) keeps velocity along the normal and facing tilt out of the plane at exact zero; steering durations are ticks (`u32`, LLP 1183.003 T10).

The design: LLP 1183 (how it is built; §8 is the order), LLP 1183.000 (F1 to F8), LLP 1183.001 (A2, A9, A17, A18), LLP 1183.003 (T1, T2, T4, T10). For the canonical shipping vs. legacy-copied vs. deferred map across text, 2D graphics, GPU, and game crates, see [LLP 1233 §1.3](../llp/1233-text-2d-gpu-and-game-graphics-architecture.research.md#13-canonical-pillar-map-shipping-vs-legacy-copied-vs-deferred).
