//! Colliders, and the exact tests between them (LLP 1183.000 C6): the one
//! vocabulary every tier of physics shares.
//!
//! A game gives an entity a [`Collider`] and a transform, registers the crate
//! with a grid for the spatial index ([`register`]), and asks through the view a
//! tick gets from its world ([`of`]):
//!
//! ```
//! use exact_game_collide::{self as collide, Collider, Filter, Ray, Shape};
//! use exact_game_core::{math::{Pose, Vec3}, *};
//! use exact_game_spatial::Grid;
//!
//! struct Metres;
//! impl Grid for Metres {
//!     const CELL: f32 = 4.0;
//!     const COARSE: u32 = 64;
//! }
//!
//! struct Range;
//! impl Game for Range {
//!     type Args = ();
//!     fn registration() -> Registration {
//!         collide::register::<Metres>(Registration::new())
//!     }
//!     fn setup(w: &mut World, _: &()) {
//!         let at = Pose { translation: Vec3::new(5.0, 0.0, 0.0), ..Pose::IDENTITY };
//!         w.spawn((Transform(at), Collider::new(Shape::Sphere { radius: 1.0 })));
//!     }
//!     fn tick(w: &mut World, _: &Input, _: &()) {
//!         w.propagate();
//!         let ray = Ray { origin: Vec3::ZERO, direction: Vec3::X, max: 10.0, filter: Filter::ALL };
//!         let hit = collide::of(w).raycast(&ray).expect("the sphere");
//!         // At or just short of the sphere's surface, never past it.
//!         assert!(hit.distance <= 4.0 && hit.distance > 3.99999);
//!     }
//! }
//!
//! let mut sim = Sim::new::<Range>((), 1, Identity::default()).unwrap();
//! sim.step(1);
//! ```
//!
//! A 2D game uses the same shapes in a plane: it keeps its colliders, rays and
//! motions at `z = 0` and turns them about `z`.
//!
//! # A collider's place in the spatial index
//!
//! A game writes a [`Collider`] and nothing else. This crate keeps the entity's
//! [`Extent`](exact_game_spatial::Extent) and [`Layers`](exact_game_spatial::Layers)
//! what the collider and its world pose imply (`placed::extent` states the
//! arithmetic): before each query, from the rows of colliders, world poses,
//! extents and layers marked since the last, so a tick that changed k colliders
//! writes at most k extents, and one that changed none writes none. A tick that
//! asks the spatial index itself, after changing a collider, asks through
//! [`of`] first or calls [`refresh`].
//!
//! The extents are saved state, written from saved state: a collider's shape and
//! layers, and the world pose its transforms give. The crate marks each entity
//! whose extent and layers it wrote with [`Derived`], saved with them, and
//! changes or takes off only rows under that mark. After a refresh an entity with
//! a collider and a world pose has the extent and layers they imply, and the
//! mark: an extent or layers a game takes off it is put back, and one a game gave
//! it before its collider is replaced and from then on the crate's. An entity
//! with the mark and no collider or world pose loses the extent, the layers and
//! the mark, even when the collider went before a save and the refresh comes
//! after its load ([`remove`] takes all four off at once). An extent and layers a
//! game gives an entity with no collider, for steering or picking, are the
//! game's, and stay. A collider owns its entity's box whole: where the grid
//! registers offsets, an [`Offset`](exact_game_spatial::Offset) on an entity
//! with a collider is taken off, whether it was there before the collider or
//! written after (the collider's own `offset` places its shape). So the index answers alike in a run and in a run loaded
//! from its save. A load or a fork starts this crate's capability over, and its
//! first refresh reads every entity with a collider or the mark; a restore keeps
//! it, and the restore marks the rows of every page it replaced.
//!
//! A collider on no layer (`on` of zero) is given `Layers(0)`: a search that
//! applies its own rule ([`Filter::EVERY`], as triggers do) asks the index for
//! every entity and finds it; a query's filter asks by mask and never does, nor
//! does a game asking the index by mask.
//!
//! # Queries
//!
//! Each asks the spatial index for its candidates and tests each exactly
//! ([`Colliders`]). Geometry that is not a collider (tiles, a [`Heightfield`])
//! is a [`Source`]: shown to a tick's queries with [`Colliders::with`], it is
//! answered beside the colliders under its owner's name. A collider's world pose is as of the last pose step: a tick
//! that moved one and asks about it calls
//! [`World::propagate`](exact_game_core::World::propagate) first.
#![forbid(unsafe_code)]

mod contact;
mod near;
mod pair;
mod placed;
mod refusal;
mod source;
mod wide;
mod world;

pub use contact::{Contact, Contacts, Phase};
pub use pair::{overlaps, ray, ray_direction, sweep, Touch};
#[doc(hidden)]
pub use pair::{sweep_traced, STEPS};
#[doc(hidden)]
pub use placed::place_seeded;
pub use placed::{Placed, Shape, Unplaced};
pub use source::{Changes, Heightfield, Part, Source};
pub use world::{Cast, Colliders, Filter, Hit, Overlap, Probe, Ray};

use exact_game_core::data::{shared_sort_by_with, DecodeError, Reader as DataReader, Writer};
use exact_game_core::engine::{self, EngineKey};
use exact_game_core::math::Vec3;
use exact_game_core::{
    components, Capability, Cost, Data, Entity, Registration, Revision, World, WorldMatrix,
    WorldPose,
};
use exact_game_spatial::{self as spatial, Extent, Grid, Layers, Offset};
use std::any::Any;
#[cfg(debug_assertions)]
use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;

/// A shape an entity has, where it is in the entity's space, the layers it is on
/// and the layers it touches, and whether it is a sensor. A sensor reports what
/// overlaps it and blocks nothing: a ray and a sweep pass through it unless their
/// filter asks for sensors, and a character walks through it.
///
/// `on` is what a query's filter and another collider's `touches` are compared
/// with. Two colliders, at least one a sensor, are a trigger pair when either
/// touches a layer the other is on.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.collide.collider")]
pub struct Collider {
    pub shape: Shape,
    /// Where the shape's centre is in the entity's space: scaled and turned with
    /// the entity.
    pub offset: Vec3,
    pub on: u32,
    pub touches: u32,
    pub sensor: bool,
}

impl Collider {
    /// A shape at the entity's origin, on the first layer, touching every layer.
    pub const fn new(shape: Shape) -> Collider {
        Collider {
            shape,
            offset: Vec3::ZERO,
            on: 1,
            touches: u32::MAX,
            sensor: false,
        }
    }

    /// A sensor of a shape, at the entity's origin, on the first layer, touching
    /// every layer.
    pub const fn sensor(shape: Shape) -> Collider {
        Collider {
            sensor: true,
            ..Collider::new(shape)
        }
    }

    /// The same collider at an offset.
    pub const fn at(self, offset: Vec3) -> Collider {
        Collider { offset, ..self }
    }

    /// The same collider on the layers of `mask`.
    pub const fn on(self, mask: u32) -> Collider {
        Collider { on: mask, ..self }
    }

    /// The same collider touching the layers of `mask`.
    pub const fn touches(self, mask: u32) -> Collider {
        Collider {
            touches: mask,
            ..self
        }
    }
}

/// The mark of an entity whose [`Extent`] and [`Layers`] this crate wrote from
/// its collider: saved, so what the crate derived is known after a load. A
/// game neither writes nor takes it off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
#[data(name = "exact.collide.derived")]
pub struct Derived;

components! {
    saved: [Collider],
    engine_saved: [Derived],
}

/// Adds the spatial index with its grid, this crate's components and its
/// capability to a registration. A game that registers this crate does not
/// register the spatial index itself.
pub fn register<G: Grid>(registration: Registration) -> Registration {
    spatial::register::<G>(registration).capability(Some(list()), made)
}

#[derive(Clone, Default)]
pub(crate) struct WorkCell(#[cfg(debug_assertions)] Rc<Cell<Work>>);

impl WorkCell {
    #[inline]
    pub(crate) fn bump(&self, _f: impl FnOnce(&mut Work)) {
        #[cfg(debug_assertions)]
        {
            let mut w = self.0.get();
            _f(&mut w);
            self.0.set(w);
        }
    }
}

fn made(key: EngineKey) -> Box<dyn Capability> {
    Box::new(Collide {
        key,
        since: None,
        owners: Vec::new(),
        read: Vec::new(),
        scratch: Rc::default(),
        #[cfg(debug_assertions)]
        seeds: 0,
        steps: STEPS,
        work: WorkCell::default(),
    })
}

/// The capability: the key it reads marks with, the revision its extents were
/// last brought up to, the entity with a collider or the [`Derived`] mark at
/// each index as of then (so a row taken off at an index is traced to its
/// entity), the scratch of its refresh and its queries, the most steps a sweep's
/// search takes ([`STEPS`]), and its counted work.
/// Its checkpoint is nothing and it saves nothing (see the crate's
/// documentation).
pub struct Collide {
    key: EngineKey,
    since: Option<Revision>,
    owners: Vec<Option<Entity>>,
    read: Vec<Entity>,
    scratch: Rc<RefCell<world::Scratch>>,
    #[cfg(debug_assertions)]
    seeds: u32,
    steps: u32,
    work: WorkCell,
}

impl Collide {
    #[inline]
    fn seeds(&self) -> u32 {
        #[cfg(debug_assertions)]
        return self.seeds;
        #[cfg(not(debug_assertions))]
        0
    }
}

/// Work the crate counts in a development build (LLP 1177.010 W10); zero in a
/// release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Rows a refresh of extents read.
    pub rows: u64,
    /// Extents a refresh wrote.
    pub extents: u64,
    /// Layer masks a refresh wrote.
    pub layers: u64,
    /// Candidates the spatial index gave a query.
    pub candidates: u64,
    /// Exact tests between a query's shape and a collider.
    pub tested: u64,
    /// Sweeps whose search ran out of steps, and answered the distance it knew
    /// clear.
    pub exhausted: u64,
}

/// A behaviour broken on purpose, for a check to refuse (LLP 1177.010 W1). It
/// can be injected in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// A capsule is placed as the ball that holds it.
    CapsuleAsSphere,
    /// An extent is computed from the shape's box as if it were not turned.
    ExtentIgnoresRotation,
    /// A refresh writes the extent and the layers of every collider.
    ExtentEveryAsk,
    /// A query tests every collider, not its candidates.
    QueryScansAll,
    /// A ray and a sweep stop at sensors.
    SensorsBlock,
    /// A query's layers are not compared with a collider's.
    LayersIgnored,
    /// A sweep whose search runs out of steps answers that nothing is hit.
    ExhaustedMisses,
    /// A sweep that starts inside reports a point of the first shape's core.
    WitnessInside,
    /// A sweep that meets the other shape at a graze answers that nothing is hit.
    TangentMisses,
    /// Two segments' nearest points come from a determinant that rounds to zero
    /// as they near parallel.
    LineDeterminant,
    /// A refresh reads the rows written and not those taken off, and leaves the
    /// extent and layers of an entity with no collider.
    RemovalsIgnored,
    /// A query asks the index into lists made fresh for it.
    FreshLists,
    /// How deep two shapes are is sought along their faces' normals alone.
    FaceAxesOnly,
    /// A sweep whose search runs out of steps says its distance is exact.
    ClearAsExact,
    /// A refresh takes off the extent and layers of every entity with no
    /// collider, whoever gave them.
    StraysRemoved,
    /// What the crate derived is known from its capability alone, which a load
    /// starts over, and not from a mark saved on the entity.
    DerivedOutsideSaved,
    /// A search for every collider asks the index by mask, which never finds
    /// one on no layer.
    LayersOfNone,
    /// A collider on no layer is given no `Layers`, which the index takes as
    /// every layer.
    NoLayersRow,
    /// An entity with a collider keeps the spatial offset it was given.
    OffsetKept,
    /// A refresh does not read the offsets written since the last.
    OffsetUnread,
    /// A heightfield cuts each cell along its other diagonal.
    OtherDiagonal,
    /// A heightfield reads the cells a box's open span reaches, so a box on a
    /// cell's far edge reads none of it.
    CellsOpen,
    /// A heightfield narrows a box's span of cells to `i32` before it sees it
    /// empty, so an empty range at the least coordinate reads the cell there.
    SpanNarrowed,
    /// A heightfield's changes keep nothing of its grid, so one shown what
    /// another kept takes it for its own.
    GridUnkept,
    /// A heightfield's changes keep its grid and not its version, so one shown
    /// what another version kept on the same grid takes it for its own.
    VersionUnkept,
    /// A development build reads nothing of a heightfield it knows, so heights
    /// changed under one version pass.
    Unaudited,
    /// A heightfield's audit reads its first window at every update.
    WindowStill,
    /// A heightfield's audit reads every sample at every update.
    Unwindowed,
    /// A heightfield's audit digests each height's bits, not its value.
    BitsDigested,
    /// A heightfield's audit reads the samples of a field with no cells, a row
    /// or a column of them.
    EmptyRead,
    /// A heightfield's audit counts its samples in 64 bits, which the whole
    /// `i32` plane overflows.
    SamplesNarrowed,
}

#[inline]
pub(crate) fn has(_seeds: u32, _seed: Seed) -> bool {
    #[cfg(debug_assertions)]
    return _seeds & (1 << _seed as u32) != 0;
    #[cfg(not(debug_assertions))]
    false
}

/// The crate's counted work since the last [`reset_work`], behind the engine's
/// key: history is for instrumentation, never for a tick.
pub fn work(_w: &World, _: &EngineKey) -> Work {
    #[cfg(debug_assertions)]
    return _w.capability::<Collide>().work.0.get();
    #[cfg(not(debug_assertions))]
    Work::default()
}

/// Clears the counted work; requires the engine key a tick is not given.
pub fn reset_work(_w: &World, _: &EngineKey) {
    #[cfg(debug_assertions)]
    _w.capability::<Collide>().work.0.set(Work::default());
}

/// Gives the search of every sweep and ray of `w` at most `steps` steps, for a
/// check of what a search that runs out answers; [`STEPS`] is the budget.
/// Requires the engine key a tick is not given.
#[doc(hidden)]
pub fn search_steps(w: &mut World, _: &EngineKey, steps: u32) {
    w.capability_mut::<Collide>().steps = steps;
}

/// Takes an entity's collider off, with the extent and layers it gave.
pub fn remove(w: &mut World, e: Entity) -> Option<Collider> {
    let collider = w.remove::<Collider>(e)?;
    let key = w.capability::<Collide>().key;
    if engine::remove::<Derived>(w, &key, e).is_some() {
        w.remove::<Extent>(e);
        w.remove::<Layers>(e);
    }
    Some(collider)
}

/// The colliders of a world with `sources` beside them: each query answers
/// what they hold as it answers a collider's, under the owner's name with its
/// part, in the same order ([`Hit::order`]). A filter takes a source as a
/// collider on its layers that is no sensor; a ray that starts inside a part
/// reports it as it reports a collider it starts inside.
///
/// # Panics
/// With E0317, naming the owner, on a source whose owner is not alive.
pub fn among<'a>(w: &'a mut World, sources: &'a [&'a dyn Source]) -> Colliders<'a> {
    sources.iter().for_each(|s| alive(w, *s));
    of(w).with(sources)
}

/// Refuses a source whose owner is not alive, with E0317 naming the owner: a
/// source is shown only while its owner lives.
#[inline]
#[track_caller]
pub fn alive(w: &World, source: &dyn Source) {
    if !w.alive(source.owner()) {
        refusal::source_gone(source.owner())
    }
}

/// The view of the colliders a tick asks, with their extents brought up to the
/// world's revision first.
///
/// # Panics
/// Naming the entity, when a collider cannot be placed ([`Unplaced`]), or its
/// entity's world pose shears.
pub fn of(w: &mut World) -> Colliders<'_> {
    refresh(w);
    let me = w.capability::<Collide>();
    let (steps, scratch, seeds, work) = (me.steps, me.scratch.clone(), me.seeds(), me.work.clone());
    Colliders::new(spatial::of(w), steps, scratch, seeds, work)
}

/// Starts or stops recording the requests queries ask the spatial index, and
/// forgets those recorded: for a check that tells this crate's allocations from
/// the index's. Requires the engine key a tick is not given.
#[doc(hidden)]
#[cfg(debug_assertions)]
pub fn record(w: &World, _: &EngineKey, on: bool) {
    let mut scratch = w.capability::<Collide>().scratch.borrow_mut();
    scratch.recording = on;
    scratch.asked.clear();
}

/// Asks the spatial index again each request recorded, one at a time, into
/// the queries' own lists, and says how many there were.
#[doc(hidden)]
#[cfg(debug_assertions)]
pub fn ask_again(w: &mut World, _: &EngineKey) -> usize {
    let scratch = w.capability::<Collide>().scratch.clone();
    let mut s = scratch.borrow_mut();
    let asked = std::mem::take(&mut s.asked);
    let view = spatial::of(w);
    let found = std::slice::from_mut(&mut s.found[0]);
    for q in &asked {
        match q {
            world::Asked::Ray(q) => view.candidates_each(std::slice::from_ref(q), found),
            world::Asked::Box(q) => view.candidates_each(std::slice::from_ref(q), found),
        }
    }
    let n = asked.len();
    s.asked = asked;
    n
}

/// Brings every collider's extent and layers up to the world's revision: what
/// [`of`] does before it asks.
pub fn refresh(w: &mut World) {
    let me = w.capability_mut::<Collide>();
    let (key, since, seeds, work) = (me.key, me.since, me.seeds(), me.work.clone());
    let marks = engine::marks(w, &key);
    let now = marks.revision();
    if since == Some(now) {
        return;
    }
    let me = w.capability_mut::<Collide>();
    me.since = None;
    let (mut read, mut owners, scratch) = (
        std::mem::take(&mut me.read),
        std::mem::take(&mut me.owners),
        me.scratch.clone(),
    );
    read.clear();
    let marks = engine::marks(w, &key);
    let (every, kept, strays) = (
        has(seeds, Seed::ExtentEveryAsk),
        has(seeds, Seed::RemovalsIgnored),
        has(seeds, Seed::StraysRemoved),
    );
    match since.filter(|_| !every) {
        None => {
            owners.clear();
            w.query::<&Collider>().for_each_entity(|e, _| read.push(e));
            if !has(seeds, Seed::DerivedOutsideSaved) {
                w.query::<&Derived>().for_each_entity(|e, _| read.push(e));
            }
            if strays {
                w.query::<&Extent>().for_each_entity(|e, _| read.push(e));
                w.query::<&Layers>().for_each_entity(|e, _| read.push(e));
            }
        }
        Some(since) => {
            macro_rules! read_marks {
                ($($c:ty),*) => {
                    $( for e in marks.changed::<$c>(since) { read.push(e); } )*
                    if !kept {
                        $( for i in marks.marked::<$c>(since) {
                            if let Some(e) = owners.get(i as usize).copied().flatten() { read.push(e); }
                        } )*
                    }
                };
            }
            read_marks!(Collider, WorldPose, Extent, Layers, Derived);
            if spatial::offsets(w) && !has(seeds, Seed::OffsetUnread) {
                for e in marks.changed::<Offset>(since) {
                    read.push(e);
                }
            }
        }
    }
    shared_sort_by_with(&mut read, &mut scratch.borrow_mut().sort, Ord::cmp);
    read.dedup();
    for &e in &read {
        work.bump(|c| c.rows += 1);
        derive(w, &key, e, &mut owners, seeds, &work);
    }
    let me = w.capability_mut::<Collide>();
    (me.read, me.owners) = (read, owners);
    let now = engine::marks(w, &key).revision();
    w.capability_mut::<Collide>().since = Some(now);
}

/// Makes an entity's extent and layers what its collider and world pose imply,
/// with the mark that they are the crate's; or, where it has no collider or no
/// world pose, takes off those the mark says are the crate's. And notes it at
/// its index while it has a collider or the mark.
fn derive(
    w: &mut World,
    key: &EngineKey,
    e: Entity,
    owners: &mut Vec<Option<Entity>>,
    seeds: u32,
    work: &WorkCell,
) {
    let index = e.index as usize;
    if owners.len() <= index {
        owners.resize(index + 1, None);
    }
    if !w.alive(e) {
        if owners[index] == Some(e) {
            owners[index] = None;
        }
        return;
    }
    let collider = w.get::<Collider>(e).map(|c| *c);
    let ours = match has(seeds, Seed::DerivedOutsideSaved) {
        true => owners[index] == Some(e),
        false => w.has::<Derived>(e),
    };
    let row = w.get::<WorldPose>(e).map(|p| *p);
    let (Some(collider), Some(row)) = (collider, row) else {
        owners[index] = collider.map(|_| e);
        if has(seeds, Seed::RemovalsIgnored) || !(ours || has(seeds, Seed::StraysRemoved)) {
            return;
        }
        if w.remove::<Extent>(e).is_some() {
            work.bump(|c| c.extents += 1);
        }
        if w.remove::<Layers>(e).is_some() {
            work.bump(|c| c.layers += 1);
        }
        engine::remove::<Derived>(w, key, e);
        return;
    };
    owners[index] = Some(e);
    if w.has::<WorldMatrix>(e) {
        refusal::shear(e, &collider);
    }
    let pose = w.admit_world_pose(e.index, &row);
    let placed = placed::place(&collider.shape, collider.offset, &pose, seeds)
        .unwrap_or_else(|why| refusal::collider_unplaced(e, why, row.0));
    let extent = Extent {
        half: placed::extent(&placed, &pose, seeds),
    };
    let every = has(seeds, Seed::ExtentEveryAsk);
    if every || w.get::<Extent>(e).as_deref() != Some(&extent) {
        w.insert(e, extent);
        work.bump(|c| c.extents += 1);
    }
    let layers =
        (collider.on != 0 || !has(seeds, Seed::NoLayersRow)).then_some(Layers(collider.on));
    if every || w.get::<Layers>(e).as_deref() != layers.as_ref() {
        match layers {
            Some(layers) => w.insert(e, layers),
            None => drop(w.remove::<Layers>(e)),
        }
        work.bump(|c| c.layers += 1);
    }
    if spatial::offsets(w) && !has(seeds, Seed::OffsetKept) && w.has::<Offset>(e) {
        w.remove::<Offset>(e);
        work.bump(|c| c.extents += 1);
    }
    if !ours {
        engine::insert(w, key, e, Derived);
    }
}

impl Capability for Collide {
    fn name(&self) -> &'static str {
        "collide"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        Box::new(())
    }
    /// Keeps the revision: a restore marks every row of each page it replaced,
    /// so the next refresh reads them.
    fn restore(&mut self, _: &dyn Any) {}
    fn save(&self, _: &mut Writer) {}
    /// Starts over: a load is a new store, and the next refresh reads every
    /// collider.
    fn load(&mut self, _: &mut DataReader) -> Result<(), DecodeError> {
        self.since = None;
        Ok(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(0)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

pub(crate) fn bits(_seeds: &[Seed]) -> u32 {
    #[cfg(debug_assertions)]
    return _seeds.iter().fold(0, |b, s| b | 1 << *s as u32);
    #[cfg(not(debug_assertions))]
    0
}

#[doc(hidden)]
#[cfg(debug_assertions)]
pub fn inject(w: &mut World, seed: Seed) {
    w.capability_mut::<Collide>().seeds |= 1 << seed as u32;
}
