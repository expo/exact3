# LLP 1188: CoW-paged deterministic rigid-body physics

**Type:** RFC
**Status:** Draft, 2026-11-26
**Systems:** Game store, simulation, collision, spatial queries, replay, save migration, web byte ledger
**Governs:** `game/physics/core/`, `game/physics/2d/`, `game/physics/3d/`
**Related:** LLP 1172, LLP 1177.010, LLP 1183, LLP 1183.000, LLP 1183.001, LLP 1183.003, LLP 1183.005, LLP 1183.008.006, LLP 1183.008.010, LLP 1183.008.012, LLP 1183.008.020, LLP 1185.004

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1188/paged-state` | Planar continuation after nine active ticks matches a reload across scratch poisoning and epoch wrap (D1, D7). | `cargo test --manifest-path game/physics/2d/Cargo.toml paged_state_ignores_poisoned_scratch_on_epoch_wrap` | holds |
| `1188/idle-pages` | The settled fixtures hold the saved boundary for 600 steps with zero copied component and physics map pages in development (D1, D3). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test cost_laws idle_steps_preserve_the_saved_boundary` | holds |
| `1188/private-cost` | The continuation fixtures check zero private checkpoint bytes, an empty private save blob and matching saved continuation across checkpoint, fork and reload, with aggregate retained allocation accounting pending (D1, D6). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test continuation checkpoint_fork_and_reload_match_active_seeds` | unmeasured |
| `1188/warm-resume` | In the active spatial stack fixture, checkpoint restore, fork and same-build reload agree over 40 continuation ticks (D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test continuation checkpoint_fork_and_reload_match_active_seeds` | holds |
| `1188/edited-continuation` | Each edit of the edit table, made asleep or awake between steps, takes the same next step on the live, forked and loaded paths, by full digest and by the wake set of each named body; every edit kind of the tier's registered columns, and each field of every settable row, continues alike for 120 ticks from a save before the edit, before the step and after it; every ordered pair of the edits, removals, re-additions and refused edits (57 planar and 61 spatial), with a step and the refusals' repair, continues alike on the loaded, forked and restored worlds captured at each of five positions, for 120 steps, by digest, wake set, owed record and each step's outcome, and a load followed by a save reproduces the saved bytes; a world with a tier resource unset and every value of the owed record's fields load without a panic; a save without the owed record diverges on each row that needs it (D1). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test continuation` | holds |
| `1188/release-layouts` | Every owned saved layout, field default and saved code is pinned at the reader's layout version; a changed one, a replaced released row or an unmigrated version is refused, an unknown version through `Sim::load` by name, and each tier continues saves a build of `main` wrote for 120 ticks, a reader exchanging two dampings diverging (D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test save_layout --test durable_save` | holds |
| `1188/typed-migration` | A preserving migration translates compatible warm state. An admitted cold migration advances a saved cursor to completion and reconciles touching exactly once (D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test topology migration` | holds |
| `1188/atomic-limits` | The manifold-capacity fixture preserves save bytes and tick number after a staged target and solve, with zero development page copies and a separate repaired-capacity retry check (D2). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test continuation refus` | unmeasured |
| `1188/refusal-liveness` | The spatial fixtures cover atomic refusal, retry, accepted CCD clamping and quota-one rebuild progress (D2, D4, D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --lib --test continuation --test sweep --test topology` | holds |
| `1188/soft-solve` | The default four-substep solve passes the penetration, support, sleep, rebound, dry-friction and joint-displacement fixtures (D2, D8). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test constraints --test stacks --test continuation` | holds |
| `1188/sleep-wake-soundness` | The settled-stack fixtures cover gravity and moving-support edits and wake the sleeping stack on the projectile impact tick (D3, D8). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test topology` | unmeasured |
| `1188/bit-parity` | Both tiers pin their fixed and swept physics traces, the query answers sampled from those traces, and a game that continues after fork, restore and load (D3, D8). | `game/physics/scripts/three-architectures` | holds |
| `1188/added-hulls` | A world that seals neither added hull compiles none of their code. Each sealed hull is crossed by no generated sweep of any kind, meets the binary64 query reference by distance, point and supporting normal, and every order of a generated cloud seals the same planar convex faces or is refused by name (D4, D5). | `cargo test --release --manifest-path game/physics/3d/Cargo.toml --lib -- --ignored added_hulls_are_never prism_queries point_hull_queries` | holds |
| `1188/interior-edges` | Bodies of every convex kind sliding, rolling, landing and resting across a mesh's interior edges and vertices keep their position, support and speed against one triangle and the binary64 valley reference, run by run; no generated sweep of any kind crosses or sinks into a mesh, judged by its support; a save of bodies on a mesh from the build before continues within the bounds its fixture states (D4, D5). | `cargo test --release --manifest-path game/physics/3d/Cargo.toml --test interior_edges --test mesh_sweeps -- --include-ignored && cargo test --manifest-path game/physics/3d/Cargo.toml --test mesh_saves` | holds |
| `1188/lane-equality` | On generated worlds at the edges of binary32 and of admission, the spatial step's save digest, report or refusal, events and ordered store writes equal those of the build before batches tick by tick, and that build's saves of the worlds that once differed continue as it continued them; lane groups write the scalar rows' bits but a zero's sign and a NaN's payload on every spatial instrument; the measured pile saves the row walk's bytes each tick; the fixed and swept traces keep their pins on wasm32 with and without `simd128` and in the profiled native build (D3). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test observe && RUSTFLAGS='--cfg physics_lanes_check' cargo test --release --manifest-path game/physics/3d/Cargo.toml --lib -- --include-ignored && game/physics/scripts/three-architectures --variants` | holds |
| `1188/island-order` | Reversing the creation order of two spatial stacks preserves the sampled pose, velocity and manifold impulse for each stack (D2, D3). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test topology reversed_disjoint_islands_have_identical_continuations` | holds |
| `1188/index-rebuild` | The retained index answers queries like a full scan of rebuilt shapes after edits, restore, generation reuse and a pending cold cursor (D4). | `cargo test --manifest-path game/physics/3d/Cargo.toml --lib rebuilt_and_retained_indices_match_every_query -- --ignored` | holds |
| `1188/bounded-geometry` | The planar and spatial corpora judge swept response and geometry in both delivery orders. Horizontal capsules have two support points on the admitted flat supports and hold after sleep (D4, D8). | `cargo test --release --manifest-path game/physics/3d/Cargo.toml --lib geometry_corpus -- --include-ignored` | holds |
| `1188/swept-ccd` | Bilateral swept motion passes the translating and rotating thin-body fixtures and publishes replay-stable ordered impacts (D4, D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test sweep` | holds |
| `1188/contact-owner` | The spatial fixtures check ordered pair publication, sensor reconciliation after a cold rebuild, child collider ownership and ordered swept impacts (D2, D7). | `cargo test --manifest-path game/physics/3d/Cargo.toml --test topology --test sweep` | unmeasured |
| `1188/web-bytes` | The unused stripped wasm32 modules agree byte for byte. All modules instantiate, execute and pass the ordered-map symbol census. Exercised byte targets are awaited (D5). | `bun game/physics/3d/tests/wasm-bytes.mjs` | holds |
| `1188/cost-law` | At 8 and 64 units, piles, one waker and churn satisfy the phase ceilings in both tiers. The ordinary release ticks retain zero net heap bytes after warm-up (D6). | `cargo test --release --manifest-path game/physics/3d/Cargo.toml --lib work_laws -- --ignored` | holds |
| `1188/runtime` | The spatial release benchmark enforces contact-density, checkpoint and idle bounds and measures active p95 against the awaited target (D8). | `cargo test --manifest-path game/physics/3d/Cargo.toml --release --test benchmark benchmark -- --ignored --nocapture` | holds |
| `1188/runtime-planar` | The planar release benchmark meets its active p95, checkpoint, idle and contact-density bounds (D8). | `cargo test --manifest-path game/physics/2d/Cargo.toml --release --test benchmark benchmark -- --ignored --nocapture` | holds |

## Decision and scope

Store the continuation of a rigid-body simulation in the game store. Gather awake islands into flat transient arrays, evaluate constraints there, and commit one sorted delta per accepted tick. Checkpoint, fork, durable save and typed migration then share a representation. A game selects a dimension by constructing its registration.

Adoption as the rigid tier (LLP 1183.000 C6, LLP 1183.003) waits for the web-byte and runtime targets. The crates are available for explicit registration in test fixtures.

The first constraint is a bilateral distance joint. Both dimensions include primitive and sealed convex shapes, sensors, sleeping, speculative contacts and bilateral swept CCD. Both dimensions compose child colliders on a rigid root. Planar terrain includes one-sided chains. Spatial terrain is static triangle meshes. A height field is not offered. A field large enough to need one needs a part walk bounded by the body's window inside the step; it waits for a step that selects that walk by registration, so that a world without a field links none of it, byte for byte, and for the field to meet the sliding instrument, the mesh sweep corpus and the earlier-save fixture as meshes do. Dynamic concave meshes, deformables, articulations, cross-dimensional collisions and a parallel executor are outside the implementation scope.

The core crate defines the shared saved schemas, limits and registration.
Its acceptance command is `cargo test --manifest-path game/physics/core/Cargo.toml`.
The planar and spatial crates define their own `step` and `StepReport` contracts.
Their acceptance commands are `cargo test --manifest-path game/physics/2d/Cargo.toml` and
`cargo test --manifest-path game/physics/3d/Cargo.toml`. Each command runs the seeds kept as tests.
Callers currently compile against a tier to use its step contract. A separately compilable
interface and an interim implementation are pending under LLP 1177.010 W3.

## D1. Saved representation and cost

### Body authoring

A game calls `spawn_body` with a `BodyDef` and one or more `BodyShape` values.
The definition gives the motion kind, root pose, linear and angular velocity,
sleep permission, gravity scale, damping, material, and continuous collision
mode. Each shape gives its primitive or sealed reference, its pose in the
root frame, its collision filter and whether it is a sensor. The body's
ordered collider parts are its direct children. A game changes one part with
`replace_shape`, changes motion with `set_motion`, and removes the root and
its parts with `remove_body`.

`BodyMass::Density` derives mass, centre and central inertia from solid parts
at uniform positive density, its lengths taken at the power-of-two scale that
brings the assembly to unit size and scaled back in binary64, so a moment
that is representable is not lost to an intermediate underflow or overflow,
and every other result keeps its bits. Sensors and terrain surfaces have zero
mass.
`BodyMass::Explicit` supplies the tier's mass properties and permits locked
axes. A dynamic body must have positive mass. Sealed concave terrain is static.
Shape replacement takes the resulting mass policy and validates the whole
edited assembly before writing. Motion changes preserve mass properties, and
validate the mass and every collider the root owns, however deep, as the step
reads them: a planar dynamic root without a mass row takes its solids'
automatic mass, for a motion change and for a typed load alike.
Body authoring validates shape, pose and coefficient inputs before publishing
rows. The step applies the existing world capacity limits.

`apply_force`, `apply_impulse` and `apply_torque` act on a dynamic root.
An optional world-space point supplies the moment arm from the current world
centre. Force and torque accumulate for the next accepted step. Impulse
changes velocity at once. A zero write does not reset quiet ticks or wake a
body. A nonzero write wakes the body and resets its quiet counter. An actual
shape or motion edit invalidates the body's support and wakes affected
bodies through the next-step marks. Disabling sleep keeps the contact
island active. The high bit (`0x80`) of the rigid-body CCD byte records this
permission, zero meaning sleep is allowed; the low bit remains the CCD mode.
An earlier reader refused every CCD byte above one, so no row it admitted
carries the bit, and an earlier planar row whose reserved bytes are not zero
keeps sleeping as it did. The reserved bytes are not read.

### Rows and ownership

`Transform(Pose)` is the accepted root pose. Only propagation writes derived `WorldPose(Pose)`. Physics owns its `engine_saved` columns through its `EngineKey`. Game and movement systems submit typed operations to the tick boundary. Nothing in the inner solve borrows a mutable store row.

New records below are `#[repr(C)]`, `Copy + Data`, with inline fields in declaration order. `f`, `u`, `s` and `b` denote `f32`, `u32`, `u16` and `u8` respectively. Arrays are inline. `EntityKey` is `(index: u32, generation: u32)`, eight bytes, compared numerically in that order and checked on conversion. `Pair` is `(low: EntityKey, high: EntityKey)`, 16 bytes, with `low < high`. Fields called reserved and unused array elements are zero. `Data` encodes tagged fields canonically. Pointers, native padding and implicit enum discriminants have no wire representation.

| Row or resource | Fields in address order | Bytes |
|---|---|---:|
| `Transform(Pose)` | translation `f[3]`, rotation `f[4]`, scale `f[3]` | 40 |
| `Velocity2D` | CoM linear `f[2]`, angular `f`, quiet ticks `s`, flags `s` | 16 |
| `Velocity3D` | CoM linear `f[3]`, world angular `f[3]`, quiet ticks `s`, flags `s` | 28 |
| `Forces2D` / `Forces3D` | net world force `f[2]` / `f[3]`, torque about CoM `f` / `f[3]` | 12 / 24 |
| `RigidBody2D` / `RigidBody3D` | motion kind `b`, CCD mode `b`, reserved `b[2]`, gravity scale `f`, linear damping `f`, angular damping `f` | 16 |
| `MassProps2D` | root-local centre `f[2]`, inverse mass `f`, inverse central inertia `f` | 16 |
| `MassProps3D` | root-local centre `f[3]`, inverse mass `f`, symmetric inverse central inertia `f[6]` in `xx, yy, zz, xy, xz, yz` order | 40 |
| `Material` | dry friction `f`, restitution `f` | 8 |
| `ShapeRef` | sealed table kind `u`, record ordinal `u` | 8 |
| `Gravity2D` / `Gravity3D` | acceleration `f[2]` / `f[3]` | 8 / 12 |
| `PhysicsConfig` | `dt`, `contact_hertz`, `contact_damping_ratio`, `slop`, `max_push_out_speed`, `restitution_threshold`, `linear_sleep_speed`, `angular_sleep_speed`, all `f`, then `substeps`, `velocity_iterations`, `relaxation_iterations`, `quiet_ticks`, all `u` | 48 |
| `KinematicTarget` | target `Pose`, active `u` | 44 |
| `ManifoldKey` | `Pair`, low subshape `u`, high subshape `u` | 24 |
| `ManifoldMeta2D` | old normal `f[2]`, count `u`, ordered low/high feature pairs `u[2][2]` | 28 |
| `ManifoldMeta3D` | old normal `f[3]`, count `u`, ordered low/high feature pairs `u[4][2]` | 48 |
| `ManifoldImpulse2D` | point-major `(normal, tangent)` impulses `f[2][2]` | 16 |
| `ManifoldImpulse3D` | point-major `(normal, tangent1, tangent2)` impulses `f[4][3]` | 48 |
| `Joint2D` / `Joint3D` | authored root endpoints `EntityKey[2]`, two root-local anchors `f[2][2]` / `f[2][3]`, rest length `f`, hertz `f`, damping ratio `f` | 44 / 52 |
| `JointImpulse2D` / `JointImpulse3D` | signed impulse `f` | 4 |
| `RebuildState` | next low `EntityKey`, next high `EntityKey`, inclusive upper `EntityKey`, next low subshape `u`, next high subshape `u`, pending `u` | 36 |
| `SolverDiagnostics` | degraded narrowphase and clamped CCD counts, then optional accepted configuration and gravity and an optional shape-table digest | 96 |
| `Impact` | Substep `u`, absolute fraction bits `u`, low and high `EntityKey`, low and high subshape `u`, low-to-high normal `f[3]`, applied normal impact impulse `f` | 48 |

Manifold metadata stores the count in one byte followed by three zero bytes. Impulse arrays are per coordinate. The 36-byte rebuild row stores the pending byte, three zero bytes, upper key and cursor in that order. The solver diagnostics resource holds two `u64` counts for degraded narrowphase and clamped CCD and optional receipts of the last accepted configuration, gravity and canonical shape-table digest. A save without receipts establishes them on the first accepted step. Both live and rebuilt paths compare pending settings or table replacements with these receipts. A changed table wakes bodies that reference the table and the sleepers they contact. Changing a joint through the tier’s setter removes its saved impulse in the same edit. The 48-byte impact row stores substep, fraction bits, collider endpoints, subshape ordinals, normal and impulse. Its event builder groups by time and manifold in solver delivery order. The solver uses feature keys to order responses before publication. Publishing per-feature responses requires a new layout and migration.

Bit zero of velocity flags means asleep. Other bits are zero. Motion codes are static `0`, kinematic `1`, dynamic `2`. CCD modes are speculative `0` and swept `1`, in the CCD byte's low bit; its high bit keeps the body awake (D1). A target with active code `1` supplies one continuous prescription for the next tick. Code `0` or an absent row holds the accepted pose. `Impact` uses zero Z in 2D. An inactive `RebuildState` is all zero. Diagnostics count accepted fallback occurrences and stay unchanged on ordinary ticks.

The quiet counter and flags share the velocity row and its first-write page copy. `Forces` represents an outstanding load that can already exist at a saved boundary, including a load queued for the next physics tick. Sum current commands in input order in scratch. Apply the accepted load over the full tick and clear the consumed saved value at commit. An absent or zero load needs no clearing write.

A rigid root has unit scale. Planar motion preserves saved Z and rotates about +Z. Child collider poses and shared `Collider::offset` compose into the owning root frame in both tiers. A planar dynamic root with at least one solid child and no `MassProps2D` row uses unit-density area, centroid and central inertia of its solids, in binary32: each solid's area, centroid and central polar inertia are taken in its collider's own frame, its centroid is carried into the root frame by the collider offset and the child's composed pose, and the solids join in ascending entity order, first the area and the area-weighted centroid, then each central inertia plus its area times its squared distance from that centroid. An explicit `MassProps2D` row sets those quantities directly. Saved hierarchy links, child transforms and colliders are the inputs to the automatic mass; only the poses on paths from the root to contributing colliders are composed and checked, so a descendant with no solid below it does not refuse the root. A child edit recomputes its root’s automatic mass and wakes the root through the same edit boundary. Reject nonplanar 2D rigid poses, scaled rigid geometry, independently moving compound children, nested rigid roots, stale handles and dual movement ownership. Keep the existing `Collider { shape, offset, on, touches, sensor }` schema and bilateral layer tests. Exactly one primitive or sealed geometry source supplies a collider. Different children of one root cannot collide with each other.

Dynamic inverse mass is finite and positive. Central inverse inertia is positive definite on enabled angular axes. A zero eigenvalue locks that principal axis, including a complete rotation lock. Project input angular velocity and torque response onto enabled axes. Static and kinematic roots have zero solver inverse mass and inverse inertia. Material friction and damping are finite and nonnegative. Restitution is in `[0, 1]`. Default body damping is zero. Joint endpoints are distinct rigid roots. A root despawn removes incident joint entities and seeds in the accepted transaction. A child collider despawn preserves its root's joints.

### Maps and writes

Each dimension owns `PagedMap<ManifoldKey, ManifoldMeta*>` and `PagedMap<ManifoldKey, ManifoldImpulse*>` with identical live keys. The cold value records the frame and feature order of the hot value. Write it only on insertion, removal or a change of normal, feature identity or count. Stage 3 recomputes local anchors. There is no saved anchor or activity-age field. Match unique ordered feature pairs. D4 resolves duplicate candidates before assigning a slot. The hot value contains the last substep's support and friction impulses in impulse units. It can change on an active tick. Compare its bytes before requesting a mutable row.

`Touching` is `PagedMap<Pair, ()>`. It includes sensors and aggregates all subshape manifolds of the collider pair. The tick-local `Contacts` and `Impacts` lists have canonical saved event bytes available to replay and durable tick capture. Replacing a nonempty previous batch with an empty batch is a change. Repeated empty publication reuses the empty representation.

Component columns and maps have different storage costs. A component page contains a 64-byte presence mask and 512 inline rows, giving `64 + 512R` payload bytes for these four-byte-aligned rows. A `Transform` page therefore costs 20,544 payload bytes and a `Velocity3D` page costs 14,400. Reference counts, side metadata and radix paths are separate allocations.

`PagedMap<K,V>` in `game/core/src/paged.rs` has an `Index<K>` and `rows: Option<PagedVec<Entry<K,V>>>`. The index in `game/core/src/paged_index.rs` is a persistent B-tree with `FANOUT = 32`. Its slot entries carry a key and `Link::Slot(u32)`. For `V = ()`, `rows` is `None`. Otherwise the key also occurs in the row entry. `PagedVec::new()` chooses **512 rows for `size_of::<Entry<K,V>>() <= 128` and 64 rows above 128**. Use the complete entry size, including key and layout, for this decision. The four split manifold maps use the 512-row class. Their key-plus-value widths are respectively 52 and 40 bytes for 2D meta and impulses, 72 and 72 bytes for 3D. The 3D hot page thus carries 36,864 bytes of keys and values before backing-store overhead. The layout fixture checks adjacent-entry stride, page class and counts of copied pages. The component presence-mask formula is not a map allocation formula.

Commit compares and coalesces sorted deletes, replacements and inserts. A value-only replacement retains the index and slot. For structural edits, plan slot reuse, moves and index updates in canonical key order, then bulk-merge the affected runs, obtaining each writable page or shared path once. Count relocation sources and destinations, splits and merges. Rebuilding an entire map for a handful of replacements fails D6.

### Rollback budget

With nothing owed (D1, What an edit owes), `checkpoint_cost()` is `Cost::Bytes(0)`, private checkpoint returns a zero-sized value and private save writes zero bytes. All durable values above belong to the store. LLP 1183.008.006 M7 checks `W × capability.checkpoint_cost()`. The store currently has **no per-session cap on retained CoW pages across the `W + 1` snapshots**. Rollback-enabled adoption requires a capacity envelope at world installation and a retained-allocation witness. Both are pending.

A rollback profile declares `W`, a physics retained-byte budget, `Limits`, and the session's maximum addressable entity slots and map row slots, including holes. Validate the profile at installation and on a limit increase. Compute a portable upper bound `L` for one reachable physics image with checked `u64` arithmetic:

- For each component type charge up to `min(max_live_rows_of_type, ceil(max_entity_slots / 512))` occupied payload pages, plus its maximum address-range radix paths, allocated side storage and roots. Charge the full address-range bound for any backing structure that can retain empty pages.
- For each map charge all reachable index nodes at the declared key capacity and all backing row pages at the declared slot high-water bound and actual page class. Include retained holes, directory paths, allocation headers and alignment. Charge both manifold maps, the touching set, a pending migration's saved touching baseline, and the maximum joint, input and event storage. Bound event capacity for both the old and new touching sets. A slot allocator that retains storage after deletion must have a bounded high-water mark or reclaim it at the boundary.
- Use the largest supported allocation charge for each layout. Measuring store allocation sizes, including internal directory nodes, against this table is pending. Charge a shared `Transform` allocation once. Independent writable forks have separate budgets.

The conservative admission inequality is `(u64(W) + 1) × L <= physics_retained_byte_budget`. A tighter profile may use `L + u64(W) × D` when the same capacity table proves a smaller worst-case per-tick retained delta `D` including structural churn. A benchmark average cannot supply `D`. Reject a profile that cannot establish the bound. Runtime limit decisions use logical counts and the portable table, independent of host pointers, allocator capacity, checkpoint sharing and current resident memory. D6 and D8 also impose smaller measured byte ceilings on specified workloads.

Derived state comprises broadphase leaves, an awake set and bidirectional lookup from each root and collider to its incident manifolds, touching pairs and joints. `Marks`, including restore `floor`, drive updates. On load or fork, rebuild these indices in one ordered traversal of bodies, colliders, live maps and joints. Charge and report that linear work separately from checkpoint capture. Scratch holds reusable flat arrays, row locators and pending deltas. Reset all logical lengths at attempt entry. Spare scratch capacity and stale scratch entries leave admission and continuation unchanged.

### What an edit owes

What an edit owes the next step is state, so it is saved. The step learns of an edit from the store's marks since its last accepted revision, and the wake or quiet-counter reset an edit owes is not a function of the saved rows; store marks describe the current history of writes and replaced pages, and cannot recover the edits owed by a different boundary. So the tier keeps an owed record as its capability's private state. At every boundary a save, a checkpoint or a fork can observe (after setup, after each tick once its tick number has advanced, after each `Sim::edit` and `Sim::rebuild_derived`, and after a load, a restore and a fork), the core calls the tier's boundary hook with the world (`Registration::capability_with_boundary`), with the store read-only: a hook that writes the world panics, and a hook that panics leaves every capability in the world, none dropped by the unwinding. Between accepted steps the record only grows: each boundary adds to it what the marks owe (marked body, collider, material, shape, force, velocity, mass, joint and hierarchy-link rows; the endpoints a marked joint had when the tier last read the joints and has now; in 3D a collider's root and each root's children, those the last refresh composed and those the hierarchy holds now) and, apart, the indices whose only write is a `KinematicTarget`, which wake nothing unless the target prescribes motion; the two lists are disjoint after the expansion. The live step reads that same record, so what a save carries is what the world that kept running consumes, and an edit made after the save cancels nothing on either path. The joints the tier last read, like the record, survive a refused step, and a load reads them from the saved rows; a child pose the step refuses leaves every row collected in the record. Its save, its checkpoint and its fork carry the record; every accepted step empties it, and a refused step leaves it as it was. A same-store restore keeps the index and its read revision. The boundary refreshes it from the store’s row and allocator marks, including the floor of replaced pages, and saved map root differences. A restored bounds setting or shape table refreshes the geometry it governs. These repairs do not wake bodies or become owed edits. After repair the restored owed record supplies the edits for the next step. Load, fork, a missing index revision, or a refused repair use a full rebuild, and so does a restore to a world that has not initialised the tier, which keeps no index of the world it replaced. The next accepted step's report names how its indices were obtained: kept from the previous step, repaired from the marks, or rebuilt. A marked joint repairs that joint's incidence from the endpoints it had and has; every joint is read only by a rebuild or a reduced limit. A rebuild checks child poses before it reads any row, so a refusal names the same row on every path. A tier that has accepted no step owes a full rebuild with no wake, read from the missing receipts; a tier whose derived state was explicitly invalidated owes the same, recorded by a flag in the record. A world with any of the tier's resources unset (a game that initialises the tier after setup) owes nothing, and its step refuses with `Invalid("physics resources not set")` until they are set. A save that owes nothing writes no byte for the record, so its bytes and hash are as before and a save made before the record existed loads; a save that owes something carries the capability's bytes, which a build without the record refuses. The checkpoint of an empty record is zero-sized and costs nothing; a nonempty one costs the bytes it retains, so a fork with a zero byte budget is refused while an edit is owed. Beyond the rebuild, which D7 charges to the load, the first step after a load reads the rows the record names and the joints incident to them, and initialises no stamp or slot entry, which the load sized; a world of sleepers that owes nothing takes the idle step. Any step visits the joints incident to the bodies it stamps, and every joint on a fresh rebuild or a settings change. The hook adds no saved write and no page copy; at a boundary with no row of the tier's columns marked since the last accepted step it reads one revision per column. A game that registers no boundary hook pays one out-of-line call and one test of an empty field at each boundary, and the field's initialisation.

Saving the marks a consumer has not taken in the store, for every consumer, is not the mechanism: a mark names a row and not what the row held, so a removed joint's endpoints would be lost with it, and the other consumers of marks in the game workspace (the spatial index and triggers) are functions of saved state and owe nothing across a load.

## D2. Tick contract and TGS-Soft rows

### Admission and outcomes

| `PhysicsConfig` field | Default |
|---|---:|
| `dt` | `1.0 / 60.0` s |
| `substeps` | `4` |
| `velocity_iterations` | `1` |
| `relaxation_iterations` | `1` |
| `contact_hertz` | `30.0` Hz |
| `contact_damping_ratio` | `1.0` |
| `slop` | `0.005` |
| `max_push_out_speed` | `3.0` |
| `restitution_threshold` | `1.0` |
| `linear_sleep_speed` | `0.05` |
| `angular_sleep_speed` | `0.05` |
| `quiet_ticks` | `30` |

`Limits` is a saved `#[repr(C)]` record of sixteen `u32` fields, 64 bytes, in this order: `max_bodies`, `max_colliders`, `max_active_pairs`, `max_manifolds`, `max_touching_pairs`, `max_joints`, `max_substeps`, `max_velocity_iterations`, `max_relaxation_iterations`, `max_constraint_rows`, `max_ccd_advances`, `max_impacts`, `max_scratch_bytes`, `max_entity_slots`, `max_map_row_slots`, `rebuild_keys_per_tick`. In the Step 1 interface the velocity iteration field is named `max_iterations` and bounds both passes. The relaxation field can tighten that cap independently. The default advancement cap is 16 per swept dynamic trajectory per substep. `rebuild_keys_per_tick >= 1`. Charge all resident bodies, colliders, manifolds, touching pairs and joints, including sleepers. Charge scratch using portable per-element byte strides, active pairs after deduplication, every scheduled sweep before it is appended, and scalar row storage including tangent coordinates. A per-trajectory numerical iteration cap is distinct from a resident row or output capacity.

Require finite inputs, `dt > 0`, `slop >= 0`, `1 <= substeps <= max_substeps`, `1 <= velocity_iterations <= max_velocity_iterations`, `0 <= relaxation_iterations <= max_relaxation_iterations`, and `1 <= quiet_ticks <= 65535`. Let `h = dt / f32(substeps)`. Require finite positive `h`, `0 < contact_hertz <= (0.25 / h)`, and either `joint_hertz == 0` or `0 < joint_hertz <= (0.25 / h)`. Validate all joints on a rate edit, even asleep. Sleep speeds, speed caps, rest lengths and damping ratios are finite and nonnegative. The input-domain check covers finite derived poses, bounds, coefficients and representable integration ranges before publication. A `dt` or substep-count change invalidates impulse seeds.

An attempt has three possible outcomes:

1. **Invalid input or exceeded logical capacity.** Return `StepError` to the tick caller. Derive it solely from saved state and proposed inputs, using checked `u32` or `u64` counts, including portable scratch bytes. Validate in stage order, then canonical island, entity or pair, field and limit order. Parallel discovery selects the minimum error in that order. All game writes, movement prescriptions, resource changes, targets, input consumption, diagnostics, events and time advancement are staged until admission succeeds. A refusal makes **zero saved writes**. The caller can amend the unconsumed command batch, remove an invalid input or submit an admissible capacity change. Identical peers observe identical error payloads.
2. **Numerical nonconvergence on admitted data.** Finish the tick. Use the D4 certified distance or overlap fallback, the guarded D2 row, or the last certified safe sweep time. Increment the corresponding saved diagnostic in the accepted delta. No GJK, penetration search, tangent singularity or CCD iteration cap returns `StepError`.
3. **Actual allocation failure.** Abort the process through the fatal allocation path. A host allocation failure, `usize` overflow or `try_reserve` outcome cannot become a peer-visible soft refusal. Validate portable addressability before any conversion to `usize`. An incompatible arithmetic environment is a host startup or entry failure under D3. Invalidate a partially refreshed derived index on refusal. A retry rebuilds the index and reapplies boundary edits since the last accepted revision. Restore and load also clear retained membership stamps.

### Seven stages

1. **Read the boundary.** Stage game commands and resolve `(accepted_pose, target_pose)` for every prescribed root, including first prescriptions from LLP 1183.008.010. Read previous incident edges for deletes, teleports and edits. Validate configuration, fixed-width capacities and placement. Predict motion after forces into scratch.
2. **Build candidates.** Install canonical motion-expanded leaves for all movers before running queries. Query awake and changed proxies, include prior incident pairs, apply ownership and bilateral filters, then sort and deduplicate. Charge each logical key once.
3. **Build geometry and wake to closure.** Run narrowphase at the accepted tick-start placements with boundary additions and explicit discontinuities overlaid. Continuous kinematics use `pose_prev` here. Save the observation `separation <= 0.0` for `Touching`. Generate point anchors, classify swept pairs and match cached features. Repeat Stages 2 and 3 on newly woken roots and newly discovered keys using D3. A previously observed key keeps its observation. Stage 3 computes no swept TOI.
4. **Form islands and gather.** Join writable dynamic endpoints of candidate mechanical constraints and joints. Read-only static and kinematic endpoints can serve several islands. Gather each active body once using page runs and map root keys to dense slots. Order work under D3.
5. **Solve in scratch.** On each substep apply forces and damping, refresh frames and separations, record approach speeds, warm start, run velocity iterations, integrate poses, relax velocities and apply restitution. D4 inserts swept TOI processing in the drift of this stage. It uses current substep trajectories.
6. **Finalize.** Determine sleep, validate output, canonicalize values, merge island deltas, and stage events and the next migration cursor. Check resident counts after deletions and insertions, including all event storage. Prepare all writes.
7. **Commit.** Install the entire validated game and physics delta, including dynamic and prescribed `Transform`s, consumed inputs and event batches. Call `World::propagate()` immediately after installing poses, before any consumer runs. Propagation is infallible for the validated finite hierarchy. No recoverable failure, limit decision or physics calculation follows the first saved write.

### Frame, velocity and effective mass

Use low-to-high normal `n`. The low and high labels refer to collider keys, including generations. Resolve both endpoints to their rigid roots. `Velocity.linear` is centre-of-mass velocity, and 3D angular velocity is in world coordinates. With root translation `p`, rotation `R`, local centre `c` and root-local anchor `a`, use `p_com = p + (R * c)` and `r = R * (a - c)`. In 3D use `A = (R * I_local_inverse) * transpose(R)`. In 2D `A` is the scalar inverse central inertia.

For a contact with surface anchors, substep separation is `s = dot(n, ((p_com_high - p_com_low) + (r_high - r_low)))`. Refresh from the current scratch poses before each biased solve and after drift. Hold the Stage 3 normal fixed for its tick-local patch. A new swept impact supplies its own time-local frame. Evaluate point velocity and mass as follows:

```text
v_rel = (v_high + cross(omega_high, r_high)) - (v_low + cross(omega_low, r_low))
v_n   = dot(n, v_rel)
K(d,e) = (((im_low + im_high) * dot(d,e))
          + dot(cross(r_low,d), A_low * cross(r_low,e)))
          + dot(cross(r_high,d), A_high * cross(r_high,e))
k_n_3d = ((im_low + im_high) + dot(cross(r_low,n), A_low * cross(r_low,n)))
         + dot(cross(r_high,n), A_high * cross(r_high,n))
k_n_2d = ((im_low + im_high) + ((cross(r_low,n) * A_low) * cross(r_low,n)))
         + ((cross(r_high,n) * A_high) * cross(r_high,n))
```

In 2D, vector cross vector is `x1*y2 - y1*x2` and `cross(omega,r) = (-omega*r.y, omega*r.x)`. Use scalar products for the angular terms of `K`. For a world impulse `P = n * delta_j`, apply the following signs, also used for friction and joints:

```text
v_low      = v_low - (im_low * P)
omega_low  = omega_low - (A_low * cross(r_low,P))
v_high     = v_high + (im_high * P)
omega_high = omega_high + (A_high * cross(r_high,P))
```

An immovable pair has no mechanical row. For a degenerate enabled row with nonpositive mass denominator, remove its seed, skip its impulse and count `degenerate_rows`. Static and kinematic velocities participate in `v_rel`. Their prescribed accelerations and poses receive no solver impulse.

Apply `v = (v + (h * ((gravity_scale * gravity) + (im * force)))) / (1 + (h * linear_damping))` and `omega = (omega + (h * (A * torque))) / (1 + (h * angular_damping))` once per substep for a dynamic body. The baseline excludes the gyroscopic torque term. Drift through duration `d` advances `p_com_new = p_com + (d * v)`. In 3D, with world angular velocity and Hamilton product, use `q_new = canonical(normalize(q + (((0.5 * d) * (0, omega)) * q)))` at every drift endpoint, including an ordinary substep with `d = h`. In 2D compose the planar rotation with the rotation of angle `d * omega`, using the pinned math path, and normalize. Recover `Transform.translation = p_com_new - (R_new * c)`. Recompute world inverse inertia after a rotation change. Kinematic CoM follows the interpolated prescribed root pose and its local centre. Continuous rotation takes the shortest arc, with the D3 quaternion convention at a half-turn. The last sample is the exact target.

### Row evaluation

A positive normal impulse pushes the roots apart. For positive frequency `f`, damping ratio `z`, and the full solver substep `h`, use the binary32 constant `PI` with bits `0x40490fdb` and this operation order:

```text
w             = (2.0 * PI) * f
a             = (2.0 * z) + (h * w)
b             = (h * w) * a
mass_scale    = b / (1.0 + b)
impulse_scale = 1.0 / (1.0 + b)
bias_rate     = w / a
bias          = max(-max_push_out_speed, bias_rate * min(0.0, s + slop))
delta         = ((-mass_scale * ((v_n + bias) - target)) / k_n) - (impulse_scale * j)
j_new         = max(0.0, j + delta)
delta_j       = j_new - j
```

Use `target = 0` in the biased and relaxation passes. Apply only `delta_j` and set `j = j_new`. A positive-gap speculative point instead uses `mass_scale = 1`, `impulse_scale = 0`, `bias = s / h`. Reclassify it from refreshed `s` each substep. A pair containing any swept participant has **no speculative inequality row**.

A distance joint uses the unit direction from its authored first anchor to its second, `C = length(anchor_high - anchor_low) - rest_length`, and the same relative velocity and mass construction in authored endpoint order. At zero length use the deterministic normal in D3. For `f > 0` use the soft scales, `bias = clamp(bias_rate * C, -max_push_out_speed, max_push_out_speed)`, and unrestricted signed `j_new = j + delta`. For `f == 0` use hard scales `(1, 0)` and `bias = clamp(C / h, -max_push_out_speed, max_push_out_speed)`. Positive frequency is mandatory for contacts.

**Warm start.** For each matched point, reconstruct the world impulse with the **old** normal and its D3 basis before overwriting that frame:

```text
P_old = ((normal_old * jn_old) + (t1_old * jt1_old)) + (t2_old * jt2_old)
jn    = max(0.0, dot(P_old, normal_new))
jt    = project_disk((dot(P_old,t1_new), dot(P_old,t2_new)), mu * jn)
P     = ((normal_new * jn) + (t1_new * jt.x)) + (t2_new * jt.y)
```

Omit the second tangent in 2D and clamp the first to the signed interval. Unmatched features start at zero. A first substep uses the saved seed. Each subsequent substep uses the previous substep's final support seed. Apply the projected contact impulse and signed joint seed **once**, before velocity iterations. Softness decay occurs only in `delta`. Within an iteration process the normal before its friction block, using the velocities updated by preceding rows.

**Friction.** Use one dry-friction coefficient `mu = sqrt(mu_low * mu_high)`. The tangent target and bias are zero. For 2D, increment by `-dot(t1,v_rel) / K(t1,t1)` and clamp the accumulated result to `[-mu*j, mu*j]`. In 3D recompute `v_rel` after the normal update. Set `a11 = K(t1,t1)`, `a12 = K(t1,t2)`, `a22 = K(t2,t2)`, `x = dot(t1,v_rel)`, `y = dot(t2,v_rel)`. Use the symmetric coupled solve `K_t * delta_t = -v_t`:

```text
prod = a11 * a22
det  = prod - (a12 * a12)
dx   = ((a12 * y) - (a22 * x)) / det
dy   = ((a12 * x) - (a11 * y)) / det
```

Perform the divisions only if `a11 > 0`, `a22 > 0` and `det > (1e-6 * prod)`. Otherwise choose the larger positive diagonal, first tangent on a tie, solve that coordinate alone, set the other accumulated coordinate to zero and count `degenerate_rows`. With neither diagonal positive set both coordinates to zero. Project the candidate accumulated vector onto the isotropic disk of radius `mu*j`. For squared length above the squared radius, multiply both coordinates by `radius / sqrt(length_squared)`. Apply only the difference from the old vector. Use the same projection whenever relaxation reduces the support impulse. Open speculative gaps transmit no dry friction.

**Relaxation.** After biased drift, refresh `s`; in 2D, and for joints in both dimensions, also refresh lever arms and masses. Run exactly `relaxation_iterations` velocity-only sweeps. A contact qualifies only with updated `s <= slop`, and a speculative gap is skipped for as long as `s > 0`. Use hard scales `(1, 0)`, zero bias and the *existing* biased `j`, clamped nonnegative. A negative increment can remove excess push-out velocity. Reproject or solve the tangent block against the updated `j`. Hard distance joints use zero bias and their existing signed `j`. Soft distance joints receive **no hard relaxation**. Keep the integrated poses.

**Held 3D contact terms.** A 3D contact row computes its lever arms, effective masses `K`, the friction block and the angular responses `A_low(r_low × d)` and `A_high(r_high × d)` for `d` in `normal, t1, t2` once, from the gathered tick-start poses, and holds them through every substep and relaxation sweep. Each refresh measures a point's `s` from its two root-local anchors along the normal turned into each root's frame. An impulse reaches angular velocity as `(w_n * jn + w_t1 * jt1) + w_t2 * jt2` from the held responses, not as `A(r × P)`. The rows' divisions keep the order stated above. Holding the terms is admissible: they are fixed functions of the saved tick-start state, so restore, fork and reload continue bit for bit, and within one tick a turn moves an arm by at most the body's angular travel, which the soft row's compliance absorbs.

**Restitution.** Per point and closing episode, capture `v_approach = dot(n,v_rel)` after forces and before warm start or speculative braking. For a gap whose free motion reaches contact this substep, carry that incoming speed through the gap solve and drift. Retain it in tick scratch while the predicted encounter is pending. Mark an actual closure on overlap or certified TOI. Keep a per-point flag for a positive normal response this tick, excluding mere reapplication of a seed. After relaxation, an actual closure with that flag and `v_approach < -restitution_threshold` uses `e = max(e_low,e_high)`, `v_target = (-e) * v_approach`, and `j_bounce = max(0, (v_target - dot(n,v_rel)) / k_n)`. Apply once for the episode. Consume the episode even when the target is already attained. A later separation followed by a distinct approach can start another episode. A gap alone cannot bounce. **Never add `j_bounce` to the persisted normal impulse or friction radius.** The D4 time-local impact pass uses the same incoming-speed and restitution rule before continuing its drift.

**Equilibrium check.** In the unclamped soft row at steady load, set `v_n = 0`, `delta = 0`, and `j = h * F`, where `F` is that row's normal load. Since `b * bias_rate = h * w²`, the equilibrium compression beyond slop is exactly

```text
-(s + slop) = (k_n * F) / (2πf)²
```

For a centred translational row with `k_n = 2`, `F = 1080` and `f = 30`, this gives `0.0608` beyond slop, or about `0.0658` total penetration. Per-point angular mass and load sharing affect the measured patch. Increasing iteration count cannot remove the specified compliance. D8 sets its loads, contact ordering and per-contact bounds accordingly.

## D3. Arithmetic, order and wake

Use binary32 round-to-nearest, ties-to-even, on wasm32, aarch64 and x86_64. Evaluate laid-out products separately. Dot products sum in component order from X, left associated. Matrix entries use that same dot order. Quaternion products use scalar-first Hamilton multiplication in component order. Normalize by division by the common `sqrt(dot(x,x))`. Fix quaternion sign by making the first nonzero component of `(w,x,y,z)` positive. Render interpolation uses shortest-arc `Quat::lerp`, flipping the second representative when the endpoint dot is negative.

`exact-game-math` already pins bit vectors for `sin`, `cos`, `atan2`, `powf`, `exp` and `sqrt` using its portable math dependency. Phase 2 freezes the exact resolved patch in the lockfile or vendors the qualified functions. Use only the qualified generic paths through `exact-game-math`. Run the vectors and physics continuation on all three targets. The release contract is `fp-contract=off`, `-C target-feature=-fma` on `x86_64` (relying on `fp-contract=off`, Clippy `disallowed-methods`, and non-FMA math paths on `aarch64` where FMA is baseline), `overflow-checks = true`, `codegen-units = 1`, no reassociation and no approximate reciprocal. Verify the effective backend contract with a multiply/add vector that distinguishes contraction. Clippy `disallowed-methods` prohibits direct float `sin`, `cos`, `tan`, `exp`, `ln`, `powf`, `powi`, `hypot`, `atan2`, `mul_add` and target-specific substitutes in solver paths. Route square root through the qualified math operation.

At physics entry the host checks `black_box(f32::MIN_POSITIVE) * 0.5 != 0.0` and `black_box(f32::from_bits(0x00400000)) * 2.0 == f32::MIN_POSITIVE` with runtime operands. These safe probes cover flushed results and flushed input operands, including after another subsystem has run. An incompatible environment stops the host before entering the simulation.

Reject nonfinite input before comparisons. Custom ordered `min`, `max` and `clamp` return `+0.0` for either zero result. Normalize zero at every compared, sorted or stored work boundary. Ban `signum`, `copysign` and `is_sign_negative` on unnormalized floats. A missing geometric direction uses the last valid matched normal, then normalized centre displacement, then `+X`, in that order. For a 2D unit normal take `t1 = (-n.y,n.x)`. In 3D choose the positive coordinate axis of minimum `abs(n_i)`, ties `+X`, `+Y`, `+Z`. Set `t1 = normalize(axis × n)` and `t2 = n × t1`.

Sort candidates by `(low, high, low_subshape, high_subshape)` with `shared_sort_by` or `shared_sort_by_with`. Union dynamic roots by their minimum `EntityKey`. Visit islands by minimum root, bodies by key, and contacts by `(gravity_axis_bucket, manifold_key)` then feature pair. For nonzero gravity choose its largest absolute component, X then Y then Z on ties. Project the midpoint of the root centres on that axis oriented opposite gravity. The bucket is `floor(projected_height / 0.25)` as a range-validated signed integer, fixed at Stage 4. Ascending buckets visit supports bottom-up. Zero gravity uses bucket zero. Visit joints after contacts, by ordered root pair then joint entity. Static and prescribed roots do not connect writable islands.

Each solver pass walks the rows of that order row by row or in batches. A row's batch is one more than the latest batch of an earlier row, in that order, that touches one of its bodies, static and kinematic bodies included, or zero. Two rows that touch a common body therefore keep their order, every body is read and written in the order above, and the batched walk gives the row walk's bits; the batches are a function of the saved state that orders the rows. The batched walk runs when its storage, charged at fixed portable strides per row, per body and per step, fits the scratch the step's admission leaves, and the row walk runs otherwise, so admission and refusal are the row walk's. The rows of one batch share no body and run several at a time in lanes: each lane performs the scalar row's binary32 operations in the scalar row's order, as fixed-size arrays and plain loops, with no intrinsics, no fused multiply-add and no reassociation, and divides by one in the lanes whose row does not divide. A lane with no row, or a row stage its row lacks, writes nothing. Maximum and minimum in rows and lanes are `f32::max` and `f32::min`: a NaN operand yields the other operand. Joint impulses are published in gathered order, whatever order solved them. Colouring a step visits each body once, each row three times and each batch twice.

Inside the solver passes, maximum and minimum may return either zero on a tie, as the targets' operations do, and a zero's sign is never observed: the passes divide only by held positive masses and determinants, the substep and a positive length, compare without ordering zeros, and every saved, compared or published value passes through the zero normalization above. Nor is a NaN's sign or payload observed: a NaN is dropped by maximum or minimum or reaches a finiteness check that refuses the step.

The baseline is single-threaded. An island writes private scratch and produces a keyed delta. Merge wake sets by union. Check the accumulated CCD clamp count for overflow before committing diagnostics. Sleep requires unanimous eligibility for a whole connected island. Any wake wins. Sort successful deltas before commit and reduce errors by the D2 minimum. The reverse-order check compares each stack's sampled pose, velocity and manifold impulse.

### Wake matrix

| Boundary observation | Wake and invalidation |
|---|---|
| `Gravity` or `PhysicsConfig` changes | Wake all dynamic bodies. Revalidate rate-dependent joints and clear incompatible seeds. |
| Force, torque, prescribed dynamic teleport or velocity edit | Wake the owner and its connected island. A teleport invalidates old features and queries its old and new neighbourhoods. |
| Motion kind, damping, gravity scale, mass, inertia, material, shape, child placement, filter or sensor edit | Visit old incident edges and new proxy candidates. Wake affected mechanical islands and recompute affected observations. |
| Joint add, edit, removal or endpoint despawn | Wake both surviving endpoint islands through old and new incidence. Invalidate the affected seed. |
| Added, removed or moved dynamic, kinematic or edited static proxy | Query motion-expanded bounds, including the first prescribed movement. Wake intersecting sleepers and bodies losing support. |
| Awake projectile reaches a sleeping contact or joint network | Wake the struck root and traverse all incident mechanical contacts and joints in the same tick. Include both key orientations. Sensors update observations without joining mechanical islands. |
| Speed exceeds either threshold, a support moves, or an impact remains unresolved | Set member quiet counters to zero. A quiet count cannot accumulate across interrupted quiet intervals. |

Stages 2 and 3 run a monotone fixed point. Drain a sorted frontier of newly awake roots, query their expanded leaves and apply the new candidates and incident edges before Stage 4. A root can enter the awake set once and a candidate can be inserted once. The bounds are the live root count and distinct candidate capacity. When D4 discovers a trajectory outside the original candidate closure, extend that closure and replay the affected scratch solve, preserving tick-start observations. Each replay must add a previously absent key or wake a previously sleeping root. Duplicates cannot restart the solve.

Once per accepted tick, increment quiet counters saturating at `quiet_ticks` only if every dynamic island member is below both speed thresholds and has no wake, moving support or unresolved impact. Equality may hold quiet only if speed is zero, otherwise treat equality as exceeding the threshold. A wake resets every member's counter to zero for that tick. When the island minimum reaches the threshold, sleep all members together, zero velocities, freeze seeds and replace swept proxy bounds with resting bounds. The zero-copy idle case requires an empty mover frontier **and** an empty parameter-edit set, no pending rebuild, no force or outstanding event batch to clear, and no other boundary work.

## D4. Broadphase, geometry and continuous collision

### Canonical candidates

Use the incremental spatial grid of LLP 1183.000 C5 in 2D and for bounded 3D. Multi-scale 3D can install a derived dynamic AABB tree. Reuse shared extent, offset, layers, filters and batched box queries. Each mover's leaf contains at least `union(aabb(pose_0), aabb(pose_pred_after_forces))` expanded by slop and a conservative angular travel allowance. Include extrema of accelerated translation or bound the complete CoM path. For a rotating shape, enclose the path by the CoM segment expanded by its maximum support radius where the endpoint union alone is insufficient. For kinematics, use the full prescribed CoM curve and root rotation. Sleeping leaves stay tight plus slop. Additional fattening is optional.

Install **both** movers' expanded bounds before querying. Filter hits by overlap of the two canonical motion bounds. Fat leaf shape and tree history cannot affect membership. Insert tree leaves by least surface-area growth, tie by minimum descendant key. Resolve equal rotations the same way. Fresh builds insert in key order. `rebuilt_equals` compares sorted candidate keys and public query answers, including after restore `floor`, generation reuse, terrain changes and first kinematic prescription. Large static mesh colliders bypass grid-cell insertion and are queried through their top-level bounds and sealed BVHs.

### Game queries

A game calls `query` with the world borrowed for reading, a request, a layer
and sensor filter, and a result budget. `ray_first` is the one-result ray. Rays carry a direction and a
maximum distance. Sweeps translate a sphere, capsule, box or sealed convex
shape with its orientation fixed. Point, convex shape and axis-aligned region
queries report overlaps. Nearest returns the closest point on or in each
accepted collider within a maximum distance. Planar requests project onto XY.

Each collider answers once, with its owning root and its own saved key.
Answers sort by distance then collider key and stop at the requested budget.
A sweep reports distance, fraction of the segment, point on the collider and
outward normal. Touching and the segment endpoints are included. An initial
intersection has distance and fraction zero. Its normal can be zero where
the position alone supplies no direction. Terrain is a closed surface for
queries, visible from either side.

A query writes nothing: the next step, save, report, event, refusal and
derived index of a world that asked are those of a world that did not. It
reads the index the last accepted step left and, beside it, the rows edited
since that step (read as a refresh reads them, a removed row yielding none)
and each awake mover whose accepted placement an impulse carried outside its
leaf; where no index is current (before the first accepted step, after a
refused step, a load, a fork, or a restore before its boundary) it reads
every row. A query after one edit among any number of bodies reads that
body's rows; the first query on a world with no current index reads them
all. Geometry is placed in binary64 from the accepted pose, turning the local
shape before adding the translation, so a coordinate far from the origin
loses nothing; a request reaches eight binary32 units beyond its exact bound,
and a mesh node's bound is taken in binary64, so no leaf or triangle that
meets the request is passed over. A planar segment has two sides and a path
crossing it meets one, with the normal toward the incident path; a ray or
point that starts inside a shape answers its own origin at distance zero.
Invalid settings, and an invalid row the step would refuse, refuse the query
on every path alike. Prescribed future poses first take effect on an
accepted step. Each candidate part is tested at most once. Narrow work is bounded by the vertex,
edge and face products of the two convex parts, including the perimeter
of each tested face. Result storage is bounded by the caller's budget. A cold contact
cursor neither limits the candidates nor changes a query's result.

### Contact generation

Seal finite, consistently wound geometry, stable feature ordinals and all adjacency in `Content`. Reject degenerate primitives, invalid topology, unbounded local coordinates or invalid content identity before use. Assign deterministic feature ordinals to vertices, edges, faces and clipped feature intersections. For duplicate low/high feature tuples select the deepest witness and then the lexicographically smallest pair of root-local anchors. Collapse the duplicate before reduction. This gives each saved feature tuple one warm slot without a saved position tie-break.

**2D.** Use analytical closest features for circle and capsule pairs. For rectangles and convex polygons, test face normals in sealed order, including closest vertex or segment axes for rounded partners. Select the largest separating gap or least-penetrating axis, ties by feature ordinal. Clip the incident edge against the reference side planes and retain at most two distinct points. Static one-sided chains store directed segments and predecessor and successor ghost vertices in `Content`. Apply their front-face and shared-vertex normal regions before choosing a contact. Collinear shared vertices yield the common face normal.

**3D polytopes.** Sphere and capsule primitive pairs use analytical paths. Box against box tests the six face axes and nine crossed edge axes. Skip a cross of unit edge directions when its squared length is `<= 1e-12`. Hull against hull and hull against box use deterministic SAT over face normals of both shapes and edge pairs whose adjacent-normal arcs on the Gauss map admit a common separating direction. Include arc-boundary ties. Use the same squared-length guard and normalized candidate axes. Select by signed separation, then face before edge, owning collider and stable feature IDs. Orient the winner low to high. For a face winner, choose the most anti-parallel incident face and clip its polygon successively against each reference side plane in sealed edge order, retaining points on the plane. An edge winner uses the closest points on its two witness segments. This path generates a face patch directly.

**Rounded against hull.** Use bounded GJK on the point or segment core against the convex hull and subtract the rounded radius. Equal support projections use the smallest vertex ordinal. Equal simplex reductions use the ordered feature tuple. Let `L = max(1, r_max_low + r_max_high)`, `eps_len = 1e-6 * L`, and `eps_area = eps_len * L`. Terminate with the certified support-plane lower bound and witness upper bound when their gap is at most `eps_len`. A repeated support terminates only with the bounds obtained so far. Cap at **32** iterations.

For an origin-containing simplex with fewer than four vertices, try supports in `+X, -X, +Y, -Y, +Z, -Z` for a point, both perpendicular frame axes and their negatives for a segment, and the face normal then its negative for a triangle. Recompute rank after each distinct insertion, choosing the greatest-volume enclosing tetrahedron, ties by sorted vertex tuple. A tetrahedron must exceed `eps_area * L` in absolute scalar triple product. Treat an origin within `eps_len` of a face as on that face. Cap or rank failure preserves the best certified separating plane if it proves a gap. Otherwise run the finite rounded-polytope feature fallback over hull faces, edge/segment closest pairs and vertices, including the nearest outward face for a contained core. Select the valid deepest support witness with feature-order ties and generate one point with zero seed if the old feature is incompatible. Count `gjk_capped` on cap and `geometry_fallbacks` on fallback. No expanding-polytope search is required.

**Resting capsules.** A capsule nearly parallel to a supporting face clips its core segment to the face footprint. Rounded cores with parallel, overlapping axis projections use the ends of their shared axial span. A coplanar mesh cluster keeps the extremes over its front triangles, including spans split at internal edges. Keep two distinct, ordered feature pairs when that interval has extent. A sphere or an isolated end contact keeps one point.

**Patch reduction.** In the normal's tangent plane select the deepest point, the farthest from it, then the point giving the greatest absolute triangle area. Drop zero-extent or collinear additions. For a fourth point test all three exterior half-planes of the oriented triangle. Among exterior candidates keep the one giving the largest *increase* in projected convex-hull area. If no point increases area, keep three. Break metric ties by feature tuple and then local anchors. Sort final points by feature tuple. Caps are two points in 2D and four in 3D.

**Static mesh.** Seal a triangle BVH, winding, edge neighbours, per-edge Voronoi regions, per-vertex active-region cones and front-side rules. Seal connected coplanar clusters in ascending triangle ordinal. A cluster uses its minimum triangle as representative. Admit a neighbour only if its normal has dot at least `1 - 1e-6` with the representative normal and every vertex is within `eps_len` of that representative plane, using the sealed mesh scale. This prevents transitive drift across a curved surface. The mesh subshape in `ManifoldKey` is the cluster ordinal. Triangle and local feature identity belong in sealed feature ordinals. Filter back-face hits and normals outside edge or vertex regions before reducing all hits for `(low, high, cluster_subshape)` together. A flat tessellated floor yields one patch across triangles. A floor and wall in the same mesh yield separate normals and manifolds. Read sidedness at a point inside the other shape: its centre, or the mean of a hull's vertices. Preserve that point up to one slop behind the cluster plane when the saved manifold for that pair and cluster has a front-facing normal; a sweep of the pair carries the same approach side, and a changed shape table drops it. A fresh query arriving through the back face supplies no support. A vertex or edge whose triangles all belong to one cluster, and a vertex with no open edge around it, is interior. A body meets an interior feature as it meets the faces around it: a round core at the point under it, held by the triangle whose face holds that point (a point outside every triangle of the cluster is met by an exposed feature at its true separation); a clipped box or hull by the corners of its face clipped by the cluster's triangles together, so a point the split between two triangles makes is no witness. A face and an interior feature are both named by the cluster's face, the representative's ordinal times seven plus six, so a body crossing a cluster keeps its features as on one surface; a saved manifold of a cluster whose feature names a face or an interior feature of one of its triangles is matched as that cluster's face, so a save from a build that named them by triangle keeps its warm start. An edge between two clusters keeps its Voronoi region, convex or concave, and an exposed rim its geometric separation.

**Added hulls.** The crate `exact-game-physics-hulls` seals two hulls from a
recipe through `AddedHulls`, implemented for `ConvexHull3D`. Each result is an
ordinary sealed hull: saved, stepped, swept, queried and given mass as any
authored hull is, with no marker, record or rule of its own. A world that
seals neither does not depend on the crate and compiles none of its code;
its step, authoring and query modules are byte for byte those of a build
without it.

`AddedHulls::prism(radius, half_height)` seals a right prism over a regular
24-gon about local +Y, standing in for a cylinder. Its corners are on the
circle of `radius`, so the solid is short of that cylinder by at most
`r * (1 - cos(pi/24))`, about `0.00855514 * r`, at the middle of each side;
the caps are at the requested heights. Its mass comes from the hull path:
the centroid and products of inertia are zero to within rounding, and the
moments agree with the prism's closed form to `2e-5`. Its sides are flat.
Laid on one it rests there; laid unseated it rocks onto a side and stops at
the default friction on slopes up to 3 degrees, and from 4 degrees it rolls
away (`game/physics/3d/tests/prism.rs` keeps both).

`AddedHulls::from_points(points)` accepts at most 64 finite points, with at
least four distinct points spanning a volume. It canonicalizes zeroes, sorts
and deduplicates the cloud, and tests support planes in that order in
binary64. Distances within `10^-12` of the longest cloud extent are coplanar
in the builder. The planar convex boundary of each support plane is wound
outward. Interior and edge-interior points earn no ordinals. Face loops
begin with their least vertex and the loops sort lexicographically, so every
order of a cloud seals the same bytes. Every sealed face lies within `2^-30`
of the cloud's extent of its own plane, and every point of the cloud and of
the hull is behind every face to within the same. More than 64 faces, a
degenerate cloud and a cloud that cannot pass hull sealing are refused
before publication.

For `P` supplied points, the support-plane work is at most
`P * choose(P, 3)` point classifications. Deduplication compares at most
64 masks per plane. Each admitted plane sorts and reduces at most `P`
coplanar points. The final seal tests at most `64P` face/point pairs.

### Bilateral swept CCD

A pair with any `CcdMode::Swept` participant uses overlap rows for existing contact and swept advancement for open space. Never add a speculative inequality to that pair. The rule and the following algorithm apply in both dimensions.

Stage 5 applies the full-`h` force, damping and biased row pass once. During drift, sweep both participants from the same substep clock using their current trajectories. Conservative advancement uses a certified separating support plane with unit normal `n`, gap lower bound `sigma`, CoM relative linear velocity `v_com_rel = v_com_high - v_com_low`, and the maximum distance from the root CoM to each shape's core, including child offsets. Rounding is unchanged by rotation and is left out, so a ball centred on its CoM has no angular term. For the current constant-velocity drift interval the closing-speed bound is

```text
beta = ((-dot(n, v_com_rel)) + (length(omega_a) * r_max_a))
       + (length(omega_b) * r_max_b)
```

Use absolute scalar angular speed in 2D. For a prescribed rotating root with an offset CoM, enclose its full point speed over the interval, equivalently taking velocity at the linearly interpolated root and support radius about that root for its term. Use `eps_vel = 1e-6` length units/s, `eps_time = 1e-7` s and the D4 length tolerance. For a pair with a hull, `sigma` is at most the gap between the two parts' support planes along `n` plus `eps_len`: a clipped hull witness can miss a sharp corner nearer along `n`, and the binary32 support gap itself sits within rounding below the true one, which `eps_len` covers as it does every certified advance. If `beta <= 0.0` or `sigma > beta * remaining + eps_len`, certify the entire remainder clear, including separating or zero-speed pairs. If `sigma <= eps_len`, resolve a closing witness at the current time. A separating zero-time witness consumes no hit. For a turning convex pair, test support planes fixed in space and in each rotating body’s frame. For an interval of length `t`, bound the absolute second derivative of projected core separation by `K` for every pair of core points. In a body's rotating frame every other core turns, one at rest in space included, so each core's reach enters `K`. The support gap throughout the interval is at least its endpoint chord minus `K * s * (t - s) / 2` at elapsed time `s`. The endpoint gaps and curvature must keep that lower bound above the initial contact floor. Halve an uncertified trial within a bounded search and charge an accepted interval as one distance advance. Then reevaluate the contact from the shared clock. For positive gap, advance in **seconds** by `min(remaining, sigma / beta)` when `beta > eps_vel`. A small speed without a clear certificate, an uncertified distance, a positive advance rounding to zero, or a sub-`eps_time` advance without a contact certificate takes the safe-time fallback. Never round an advance up through an uncertified interval.

Schedule a swept surface pair even when its initial geometry has no contact witness. A chain segment is bounded by the largest gap over its front normal, its direction and the directions toward its end vertices. A mesh cluster is certified region by region: each front triangle within reach of the other shape gives its own largest gap over its face normal, its edges' normals, crossed edges and closest features, and the sweep advances by the least certified time over those regions. One triangle's plane never stands for another's. An interior edge or vertex gives a region no axis: the cluster's plane answers for it. Of each region's axes the sweep takes the one granting the longest certified time, then the widest gap. Against a mesh the length tolerance is `1e-6 * max(1, d + 2r)`, `d` the other body's distance from the mesh's origin and `r` its reach: the scale of the coordinates a gap is taken from, never the mesh's extent. Against a mesh region a pair apart by more than that tolerance is clear while it cannot close its gap; a pair touching within the slop, the depth a resting contact holds, is clear while it cannot pass that floor (`sigma + slop > beta * remaining + eps_len`), and otherwise advances to it; a region overlapping deeper than the slop has no plane and certifies nothing. A region's witness is each corner of its triangle clipped by the other shape's faces that its feature admits, a face or interior feature admitting only the face's normal, so the corner closing fastest answers as on one surface. A swept body the solve sends beyond its predicted bound gathers the meshes along its new path before it drifts, as any body does after an impact. Exposed chain endpoints can supply a front-facing vertex witness. When ordinary face clipping misses a near-contact mesh corner, clip that triangle against the other shape's face planes and admit the resulting witness through the sealed region test. A bound without a contact witness can advance safe time, but cannot produce an impact. If a reachable region has no certifying plane, clamp at the last certified safe time. A pair whose subshapes the first bounds culled is gathered again when a changed trajectory rediscovers it.

Choose the earliest certified hit, ties by manifold and feature key. Hits at exactly the substep's end are drained in that order; a clamp there holds nothing. Advance the affected trajectories to that time, execute a local zero-bias normal impact solve, relax its closing velocity, then apply the D2 restitution target from its pre-impact speed. Emit one `Impact` for a positive response. Update motion bounds and query the remainder after **every** velocity change at a TOI. Process secondary hits in the remaining time, charging distance advances and zero-time response attempts against `max_ccd_advances`. Reuse the same absolute substep clock for sorting and continuation.

TOI drift slices do not reapply gravity, warm starts or full-island constraints. The stack solve, softness constants and impulse units use the original `h`. A trajectory change that reaches a new dynamic island triggers the bounded scratch closure in D3. At the end of drift run the ordinary D2 relaxation and restitution passes, consuming any episode already resolved at TOI.

On cap exhaustion clamp the affected dynamic trajectory at its last certified safe time for the unresolved remainder and increment `clamped_ccd`. For a moving prescribed blocker, hold the last safe *relative* placement in that blocker's frame over the remainder: the held body rides the blocker, other trajectories sweep against it along that path, candidates along it are found before its end pose is placed, and a body clamped against it rides the same blocker. Prescribed roots still reach their validated targets. For two dynamic participants clamp both at their common safe time. Break competing unresolved blockers by earliest unsafe interval then key. A clamped body is a zero-inverse-mass blocker for any trajectory still advancing, stationary unless it rides a prescribed blocker. A pair of clamped bodies needs no further sweep. The clamp ends with the substep. Other islands, the input cursor and world time advance. Only a certified positive response produces an impact event. An incompatible set of prescribed trajectories has a deterministic clamp outcome, without a general nonpenetration guarantee.

## D5. Link and shipment budgets

Join `game/physics/core/`, `game/physics/2d/` and `game/physics/3d/` to `game/Cargo.toml` as `exact-game-physics-core`, `exact-game-physics-2d` and `exact-game-physics-3d`. Each uses `#![forbid(unsafe_code)]`. Raw page operations remain in `exact-game-store`. Core contains saved schemas, limits, registration and shared scalar math, with no dependency on either dimension. Keep mutable state session-owned. Use `KeyMap` for lookup, sorted slices for traversal and the store's persistent map for saved order. Shipped paths pass `assertNoOrderedMap`.

`components!` registration is strictly constructor-driven through `Registration::new()`. There are no inventory or static constructors. A tier enters the link graph when an application constructs it. The 2D fixture uses its own bilateral swept path without linking 3D. Construct the 3D hull, mesh and swept paths explicitly in the full 3D fixture.

`game/web/build-ledger.mjs` measures stripped wasm32 with identical toolchain, inputs and Brotli settings against the corresponding fixture without physics. The unused delta must be **0 B**. The exercised targets are **≤35 KiB in 2D** and **≤60 KiB in 3D**. The hourly command asserts byte identity, symbol restrictions and execution before recording the exercised deltas. Record each optional 3D increment as well as the combined result. If a scope cut is needed, amend `1188/web-bytes` and its fixture first. The 3D cut order is swept hook, then static triangle mesh, then hulls. A smaller fixture cannot qualify the original property.

D8 measures a single-threaded native release build with overflow checks. The active p95 targets are **4.0 ms/tick in 2D** and **12.0 ms/tick in 3D**. A future sub-5 ms 3D target may use disjoint-island native parallelism after the ordering witness passes.

## D6. Phase 2 implementation and cost laws

1. Under LLP 1177.010 W1–W3, fix the interface and observe failing checks before solver code. Declare initial `pieces.toml` ceilings of **900** lines for `core`, **1,800** for `2d`, **900** for `3d/broadphase`, **2,200** for `3d/geometry` and **1,800** for `3d/solver`, each with `grow = []`. These are aggregate piece ceilings. Every formatted source file remains within 1,500 lines. Record growth or shrinkage with a signed line delta and a reason. The separately compilable step interface and its interim remain pending. Add governing path patterns when Phase 2 first lands matching tracked files.
2. Under W4, run one planar box on a static support through the actual game tick, contact publication, sleep, checkpoint, restore, fork and same-build reload. Report before/after lines and delete the interim implementation under W5. Establish bulk commit and the cost witnesses before widening geometry.
3. Compare 500 and 4,000 bodies with the same eight active rows on the same number of pages. Then vary 8 to 64 active rows among 4,000 sleepers, both packed and one per page. On a single candidate pass, count one gather per distinct required root, including read-only contact endpoints; repeated passes count their own gathers. The isolated workloads admit exactly 8, 8 and 64 gathers. Count dirty leaves, payload bytes, side allocations, resource row pages, distinct radix paths and B-tree nodes. A first write to a shared page copies it once. A second write to the exclusive page copies zero. Eightfold sleeping growth adds zero active gathers or payload copies. Eightfold scattered changes add at most eightfold body copies for the same columns. Restore copies zero payload before the first subsequent write.
4. Isolate **scattered manifold bytes** with 4,096 occupied, densely allocated slots and frozen metadata. Change one impulse on each of eight distinct hot pages, then 64 impulses spread over the same eight pages. Both cases copy exactly eight hot backing pages, zero cold pages and zero B-tree nodes for value replacement. Including hot page allocation overhead, the ceilings are **192 KiB in 2D** and **320 KiB in 3D** per tick. Measure directory paths separately and charge them to retained totals. Repeat with inserts, deletes, slot relocation and key churn, checking each changed allocation against the planned bulk merge.
5. With `W = 32`, retain 33 checkpoints and count distinct live physics allocations by identity, including payloads, side storage, resource directories, B-tree nodes and the migration baseline when present. Count the current image once and historical versions while reachable. For the scattered fixture, the additional retained hot-page bytes above the live image are at most `32 × 192 KiB = 6 MiB` in 2D and `32 × 320 KiB = 10 MiB` in 3D. The complete packed active D8 runs must also meet their all-allocation high-water ceilings. Reject a limit profile whose D1 worst-case reservation exceeds its declared budget even if these fixtures fit.
6. Fork a settled stack with a live joint and nonzero seeds. Apply impact and despawn, restore each retained boundary and replay its suffix. Diverge one fork and compare the other with uninterrupted execution. Reload on contact transitions, during a pending migration and immediately after an impact batch. Poison every scratch slot and vary retained scratch capacity. Rebuild all derived indices and compare canonical state, event bytes and refusal payloads.
7. Add each remaining shape, joint, terrain and swept path behind a failing behavior check. Use the existing gate for selected fast units and hourly qualification for long fixtures and target builds. After three failed passes reduce the slice under W9 while preserving its check. Bind properties to actual registered checks only after their full declared scopes pass.

The optimized phase check uses fixed primitives in `n` separated, four-body stacks, in a field of `n` sleepers with one waker, and in `n` independently replaced bodies. Each fixture runs with and without one swept probe. Count broadphase refits and candidate visits, part-pair tests, solver body and scalar row visits, and swept list visits, searches, distance evaluations and support-plane probes, including repeated attempts. With `h` the bit width of `2n + 4`, the respective ceilings are:

| Workload | Broadphase | Part pairs | Solver | Sweep |
|---|---:|---:|---:|---:|
| Pile | `256n + 256` | `12n + 16` | `1536n + 256` | 256 |
| One waker | `64 + 40h` | 8 | 384 | 256 |
| Churn | `112n + 192` | `4n + 8` | `384n + 256` | 256 |

Test both 8 and 64 units after 64 warm-up ticks. Count no swept work when the probe is absent. A separate allocator check runs the ordinary optimized build and bounds the total net bytes retained by each of eight measured ticks at zero. Temporary work during a step can allocate and release bytes. Seeds rerun real phase work or keep an allocation at the tick boundary. These counters and their controls have no shipped path. Mesh regions and chain vertices have separate reach laws. Sweeps skip angular-radius walks for nonturning trajectories, and a turning chain charges only the segment under search.

Phase 2 test entry points include `cargo test --manifest-path game/Cargo.toml -p exact-game-physics-core --test layout`, `-p exact-game-physics-2d --test continuation`, `-p exact-game-physics-2d --test cost_laws` and `-p exact-game-physics-3d --test geometry` with the same manifest. Keep seeded faults in tests, boundary doubles or mutated inputs. Each behavior check retains a mutation it has been seen to reject.

| Seeded fault | Required failing witness |
|---|---|
| Mutably gather cold rows, allocate a separate sleep page, or dirty unchanged geometry | Idle, distinct-page or scattered-byte law |
| Misclassify a 129-byte map entry, omit key storage, or count only current payloads across rollback | Layout boundary or retained-allocation negative control |
| Save no tangents, omit a joint seed, retain hidden scratch state, or alias a writable fork page | Poisoned continuation, reload or divergent-fork bytes |
| Stage a kinematic `Transform` directly or publish before the final capacity check | Whole-tick refusal records a saved write or consumes input |
| Convert a simulated numerical cap to `StepError`, or leave a rebuild cursor unchanged | Accepted-time or bounded-progress witness |
| Omit high-endpoint incidence, first-prescription wake, global parameter wake or projectile cascade | Sleeping stack, support-edit or impact-tick witness |
| Query moving bounds against tight mover leaves, ignore restore `floor`, or omit angular travel | Moving-wall, rotating-body or rebuilt-index witness |
| Overwrite the old normal before projection, contract multiply/add, or change a basis tie | Branch-cut impulse or arithmetic vector |
| Hard-relax soft joints, brake a positive gap in relaxation, persist bounce impulses, or clamp friction per axis | Spring displacement, gap rebound, repeated bounce or diagonal slide |
| Use one hull point, merge corner normals, retain an internal vertex normal, or accept a chain back face | Hull stack, mesh corner or seam corpus |
| Emit speculative touching, suppress a separated impact, or double-own a sensor | Canonical `Contacts` or `Impacts` bytes |
| Include sleeping ticks in X9, thin the pile, or omit a shipment constructor | Active timing, minimum row count or exercised-byte fixture |

## D7. Boundary events and migration

A game calls `move_kinematic` on a kinematic root with its next pose or with
linear and angular velocity for one tick. Velocity is converted to a pose
using the tick duration and the accepted `Transform`. A velocity that turns
half a turn or more in one tick is refused because the pose encodes the
shorter turn; the turn is measured in binary64, so a large rate over a short
tick is not refused for overflow. The last accepted
prescription before a step is the one consumed. A hold at the accepted pose
cancels any pending move and wakes nobody. One route prescribes: the typed
call validates the root and the pose and writes the entity-attached
`KinematicTarget { pose, active: 1 }` that a raw write of the same pose
writes, a hold included, and the step validates that row whichever wrote it,
with the same result. The row remains the saved input record so saves and
raw solver fixtures use the same encoding.

The solver derives the motion from the accepted pose and the prescription,
composes child placements in scratch, carries support through contact and
performs swept collision when selected. Stage 7 commits the prescribed root
and dynamic roots together, then propagates. A refused tick keeps the accepted
pose, the pending prescription and the input cursor. The optional
`step_with_pushes` returns sorted unique root pairs for watched movers that
gave dynamic bodies a positive normal impulse in any substep of this accepted
tick, by direct contact, including swept impacts. Replayed ticks produce the same report.

Route a pair with a rigid-tier participant to that tier exactly once. Pairs wholly owned by kinematic movement retain their existing owner. Reject ambiguous 2D/3D registrations. Sensors participate in exact touching without submitting a mechanical constraint.

`Touching` samples the **Stage 3 narrowphase** at the accepted starting placement for this tick, including explicit edits and discontinuities. A collider pair is touching if any admitted subshape has signed separation `<= 0.0`. Unchanged sleeping pairs retain their previous observation. Diff the completed observation against the last published set. Emit shared `Contact { low, high, phase }` records in pair order with `Began` or `Ended`. A despawn ends the old generation. Removing one of two touching subshapes preserves the pair. Motion during Stage 5 becomes observable to ordinary touching at the next Stage 3 sample. There is **no second end-of-tick narrowphase**.

`Impacts` publishes the accepted tick's positive swept responses independently of `Contacts`, including a bounce that separates between two Stage 3 samples. Sort by `(substep, fraction, manifold_key)`, with a canonical finite fraction in `[0,1]`. Coalesce identical time and manifold keys in solver order by adding their impulses. The tick supplies the outer event timestamp. Save, replay and fork witnesses compare the full ordered event records.

**Release saves.** A release may change transient implementation and derived
indices freely. Every change to an existing saved layout, field default,
saved code or meaning requires a new layout version and a migration that
continues an earlier build's fixture under the applicable compatible or cold
rule. The ledger, `game/physics/core/saved-layouts.txt`, digests each saved
column and resource the tiers own and the private owed record: its canonical
shape and the encoding of every field default. One row digests the codes
saved bytes carry (motion kinds, sweep modes, sleep flags, shape table kinds
and the layout mark). Rows are appended; the released rows are an immutable
prefix whose digest the check pins. The ledger's newest version is the
reader's `LAYOUT_VERSION`, and each earlier version has a migration in the
reader's `MIGRATIONS` and a check that loads its fixture through it.

A save of layout 1 carries no version: the tier's blob is empty or one owed
record, whose first field is a `bool`. A save of a later layout opens the
blob with `LAYOUT_MARK` (`0xff`, never an owed record's first byte) and the
version as a `u32`. The loader reads a marked blob only through a migration
from its version; a version it neither is nor migrates from is refused by
name through `Sim::load`, and a reader of layout 1 that predates the mark
refuses the byte as an owed record's `bool`. Meaning is witnessed by
behaviour: each tier continues saves a build of `main` wrote, with distinct
values in same-typed fields, for 120 ticks of save and placement digests,
and a reader that exchanged two such fields diverges.

**Compatible migration.** A pure `migrate::<Old, New>(f)` translates keys, frames, features, impulses, sleep flags, diagnostics and event schemas when their semantics are compatible. Same-build save and restore preserve them bit-for-bit. Load and fork rebuild indices and adjacency; their linear reconstruction cost is measured at 8,000 bodies with a **20 ms p95 native** budget for the D8 packed fixture. Checkpoint capture has the separate D8 microsecond budget.

**Cold migration.** Clear incompatible manifold maps and joint seeds, validate root endpoints and remove migrated stale joints under the declared schema rule. Preserve accepted poses, velocities, quiet flags and the last published touching set. Retain that set's immutable root as the saved reconciliation baseline. Initialize the working touching map empty so non-overlapping skipped ranges stay absent and split multi-cluster pairs accumulate cleanly until reconciliation. Set `RebuildState.pending = 1`, record the greatest collider key at the migrated boundary, and position the saved cursor at the first possible ordered pair and subshape. An empty domain clears immediately.

The cold cursor enumerates the finite lexicographic domain `(low, high, low_subshape, high_subshape)` through the recorded upper key, including sleepers. Use sealed subshape ordinals, including mesh clusters. At migration admission bound their finite ordinal ranges by the installed content and `Limits`. A cursor denotes the **next unexamined** key. Ordered successor search may skip absent entities, disallowed pairs and empty key ranges in one operation. A single collider with many neighbours or clusters can be split across ticks. Retain one derived neighbour list for the cursor's low collider and seek to the saved high key after a partial batch. The list holds only the colliders whose canonical bounds meet the low collider's (a sleeper's resting bound, an awake body's current prediction), never what a retained envelope admits, so a loaded, forked or restored world walks the same keys as the world that kept running; a unit is spent on a listed pair, and enumerating the list is counted cold work. Drop that list when bounds change or a listed proxy is removed; a key whose proxy is gone continues the search within the same low key. The accepted cursor advances independently of the ordinary candidates found by an edit or a wake.

Reserve at least one cold work slot independently of active candidate scratch. Each accepted pending tick consumes up to `rebuild_keys_per_tick` units, advancing past at least one key or clearing pending. A unit can represent a noncandidate range or one subshape key. Admission budgets one unit's scratch and the resident maps for the migrated scene; a permanently undersized resident map is an explicit capacity error, not a retry policy for migration. Build zero-seed geometry for still-valid cold pairs. Active pairs continue to solve on demand. Ordinary additions, edits, deletions and generation reuse update their incident working entries immediately, including keys behind the cursor and new entities beyond its upper bound. They never move the cursor backwards. An active seed already obtained in the new schema wins over a cold visit.

While pending, update working touching and suppress contact transitions. Swept impacts retain their ordinary publication rule. In the commit that exhausts the domain, reconcile the working set against the saved publication baseline, emit the sorted net diff once, drop the baseline and zero `RebuildState`. Reserve reconciliation output for at most twice `max_touching_pairs`. Progress is guaranteed across accepted ticks even with quota one. Capacity refusal still has D2 whole-tick semantics. A save during rebuild records both set roots and the cursor and resumes at the same next key.

## D8. Acceptance fixtures

Use binary32 `dt = 1/60`, four equal substeps, one biased velocity iteration and one relaxation iteration unless a fixture explicitly perturbs a control. Pin canonical scene and input bytes, toolchain, release flags, allocator and benchmark host. Use one native thread and safe Rust physics. Report median and p95 after warm-up over 600 measured ticks, including broadphase, narrowphase, solver, commit, propagation and event publication. All limits below are acceptance targets.

| Fixture | Passing observation |
|---|---|
| X9 stack and rest | Use 500 unit squares on one plane, in 25 separated stacks of 20, and repeat in 50 stacks of 10. Density is one, gravity magnitude 10, friction 0.5 and restitution zero. Settle within 1,200 ticks. For the next 600 ticks all bodies hold exact pose bits and zero velocities, with no transitions or CoW copies. Run a separate timing replay of settling ticks 1–600 with sleep disabled. |
| Mass ratio and support | In both dimensions use ten centred unit boxes, ordinary mass 1, then a top mass of 1, 10 or 100 and the inverted order. Use gravity magnitude 3.5 for 1:1 and 10:1, and 9 for the 100:1 stress case. Use default 30 Hz and 0.005 slop. The top-heavy planar 100:1 case sets `max_push_out_speed = 6` to admit its equilibrium load through the D2 bias cap. Maximum **per-contact** penetration at rest is ≤1% of width for 1:1–10:1 and ≤8% at 100:1. For example, a symmetric planar two-point bottom support between unit boxes has `k_n = 5` per corner. At 100:1 each corner carries about `108 × 9 / 2`, giving total predicted penetration `0.005 + 2430 / (2π × 30)² ≈ 0.0734`. At 10:1 the corresponding prediction is about `0.0094`. Measure the actual deepest contact, zero loss of support and the full 600-tick sleep witness after at most 1,200 settling ticks. |
| Relaxation, restitution and spring | With gravity off, centred approach at 4 units/s and `e = 0.5` separates at `2 ± 0.1` units/s, both from initial contact and from a positive gap closing within the substep. A positive gap that stays open retains its permitted closing speed. An initially overlapping resting pair with `e = 0` gains ≤0.01 units/s separating speed after relaxation. A positive-frequency distance joint under constant load settles within 5% of its analytical spring displacement and exhibits damped motion before settling. A zero-frequency joint passes the hard length fixture. Reload preserves both seeds. |
| Friction, offset CoM and spin | Every tangent vector lies within `mu*j` plus two binary32 units in the last place. Rotating a 3D sliding input 45 degrees changes travel by ≤2% in the rotation-locked cube, the unlocked cube turned with its velocity, and the unlocked sphere measured to rolling contact. An offset-CoM body with zero force and pure spin keeps its CoM fixed. A unit-diameter sphere on a level plane, initially rolling and spinning about its contact normal, with linear and angular damping `2.0 s⁻¹`, sleeps within 600 ticks and holds its pose for 600 more. |
| Wake and hierarchy | Change gravity, material, inertia, filter, joint and contact hertz in separate settled-stack runs. Move a prescribed support on its first target, remove a static support, despawn a collider child with a surviving root joint, and fire an awake projectile at a sleeping stack. Check the complete impact-tick awake set, quiet-counter reset, restored support constraints, both endpoint orientations and absence of sleep on a moving support. |
| Broadphase and sealed geometry | Compare incremental, restored, forked and fresh index answers after insert, motion, refilter, restore and generation reuse. Traverse a frictionless ghost-vertex 2D chain, a coplanar triangle strip and a multi-triangle internal vertex. Seam-induced lateral speed is ≤0.001 units/s. Back-side approaches get no impulse. A box spanning a flat seam has one cluster patch of at most four points. An L corner retains two normals. Hull stacks retain multi-point face support. |
| Geometry corpus | Use sealed golden inputs plus generated finite convex hulls, rounded cores, skinny boxes, coplanar faces, nearly parallel edges and degenerate simplices. Permute face, triangle and pair delivery with sealed ordinals fixed. Pin normals, feature tuples, patch size, certified bounds and fallback diagnostics. Force a GJK cap in a boundary double and verify that subsequent ticks advance. |
| Bilateral CCD | In both dimensions send a radius-0.05 body from `x = 0` at `+120` toward a thickness-0.02 prescribed wall centred at `x = 2.2` moving at `−30`. Require a certified hit and preservation of side at separation. Add a thin bar rotating through an obstacle whose contact lies outside both endpoint AABBs, and a two-wall ricochet with two hits inside one substep. Pin time, features and `Impacts` bytes on all targets. The speculative-only rotating control must miss the pinned swept encounter. Force advance-cap exhaustion and require last-safe-time clamping, a diagnostic increment and continued motion of an unrelated island. |
| Refusal and cold progress | Exceed a resident, scratch or output capacity after staging an earlier island, a game edit and a kinematic target. Observe zero saved writes, identical time, input, old events and poses, and the same `StepError` under reversed island execution. An amended batch agrees with a clean run. With cold quota one, rebuild a sleeping high-degree collider and a multi-cluster mesh across ticks, edit a visited pair, reload mid-cursor and compare the single reconciliation diff. |
| Capture, fork and idle | At 8,000 packed bodies checkpoint p95 is ≤5 µs, with zero payload copies. A settled full physics tick is <0.2 ms p95, visits zero active rows and copies zero pages. Report fork/load index rebuild time separately under D7. |
| Rollback and active copies | Run D6 packed, scattered and structural churn controls with 32 inputs and 33 checkpoints. In the packed 2,000-box workloads below, physics copies ≤1 MiB/tick in 2D and ≤2 MiB/tick in 3D. Total distinct reachable physics allocations across all 33 checkpoints peak at ≤64 MiB and ≤96 MiB respectively. Include cold pages, paths, old events and shared root accounting. Report the separately proven D1 installation reservation. |
| Architecture and shipment | Compare arithmetic vectors and per-tick canonical saved hashes and event bytes on wasm32, aarch64 and x86_64. Identify the first divergent tick and typed record. Meet every D5 byte limit and run the ordered-map negative control on the shipped builds. |

### Active throughput

Use 2,000 unit boxes, gravity magnitude 10, mass one, friction 0.5, restitution zero, sleeping disabled and collision response enabled. Start adjacent layers in face contact above a level prescribed floor. Within-layer horizontal centre pitch is 1.04. Move the floor horizontally between `−1/1024` and `+1/1024` with a 60-tick triangular period. Warm up for 120 ticks and time the next 600. Dimensions, offsets and minimum counts belong to the fixture. Record true active non-sensor manifold, point, row-visit and changed-row counts on every measured tick.

- **2D.** Stack 20 layers of 100 boxes. Offset alternate layers by half the pitch. Require at least 3,500 active support manifolds and 6,500 active points per measured tick. Native p95 is **≤4.0 ms/tick**.
- **3D.** Stack ten layers with a 20-by-10 footprint. In horizontal X/Z coordinates alternate layer offsets `(0,0)` and `(0.52,0.52)` so both axes are staggered at every layer interface. Require at least 4,500 active support manifolds and 16,000 active points per measured tick. Native p95 is **≤12.0 ms/tick**.

The following allocation of the time budgets is a design calculation. A scalar-equivalent visit counts one normal and one or two tangent coordinates per point sweep. A coupled tangent block counts as two coordinates. Four substeps with one biased and one relaxation sweep give eight sweeps. Report actual unit costs and total elapsed time, including work above the illustrative counts.

| Dimension | Row work | Narrowphase work | Sorted commit work | Remaining tick work | Total |
|---|---|---|---|---:|---:|
| 2D | `8,000 points × 2 × 8 × 16 ns = 2.048 ms` | `4,500 pairs × 180 ns = 0.810 ms` | `8,500 rows × 60 ns = 0.510 ms` | 0.632 ms | 4.000 ms |
| 3D | `21,000 points × 3 × 8 × 15 ns = 7.560 ms` | `6,000 pairs × 450 ns = 2.700 ms` | `12,000 rows × 70 ns = 0.840 ms` | 0.900 ms | 12.000 ms |

The remaining time covers candidate generation, gather, force integration, drift, event publication and propagation. Record allocator growth, distinct copied bytes and changed hash pages alongside timings. A run below the minimum contact density fails regardless of elapsed time. Qualify 2D and 3D independently only when their continuation, cost, geometry, active-time and shipped-byte checks pass.

### Qualification readings

The x86-64 release benchmarks measure 600 ticks after 120 warm-up ticks for each active pile. Checkpoint and idle tests hold 8,000 bodies. The density bars count support manifolds and support points: a contact point supports when its final normal impulse is positive, so an open speculative gap does not count. The shipment fixtures execute three ticks with size optimization, fat LTO, stripped custom sections and identical Brotli settings. Core alone and core with unused physics must be byte-identical after stripping, and all four modules must have zero ordered-map symbols.

The readings live in one record: each hourly run's line in `loop/src/hourly/recorded.jsonl`, and, for a bar not yet met, its entry in `game/physics/awaited.toml` with the reading that keeps it open and the condition that closes it. The hourly commands enforce density, checkpoint, idle and shipment correctness. The spatial timing and byte rows fail on their unmet bars and are awaited, so each hourly record keeps their readings.

The 300-tick x86-64 and wasm32 traces match the digests pinned in `game/physics/scripts/digests.txt`. Each trace samples the saved state at ticks 10 through 300, including boxes, spheres, capsules, convex geometry, a joint and a sleeping body woken by impact. On an arm64 Mac, the fixed and swept traces of both tiers equal the pins, read natively. The replay timing is apportioned from the two measured architecture legs.
