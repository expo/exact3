//! One spatial index a tick asks (LLP 1183.000 C5): what is within a radius,
//! nearest a point, along a ray and inside a box, for every entity with an
//! [`Extent`] and a world pose.
//!
//! A game registers it with a cell size ([`register`]), gives entities an
//! [`Extent`] (and a [`Layers`] mask where a filter needs one), and asks through
//! the view a tick gets from its world ([`of`]):
//!
//! ```
//! use exact_game_core::{math::{Pose, Vec3}, *};
//! use exact_game_spatial::{self as spatial, Extent, Filter, Grid};
//!
//! struct Metres;
//! impl Grid for Metres {
//!     const CELL: f32 = 4.0;
//!     const COARSE: u32 = 64;
//! }
//!
//! struct Field;
//! impl Game for Field {
//!     type Args = ();
//!     fn registration() -> Registration {
//!         spatial::register::<Metres>(Registration::new())
//!     }
//!     fn setup(w: &mut World, _: &()) {
//!         for x in 0..4 {
//!             let at = Pose { translation: Vec3::new(x as f32 * 3.0, 0.0, 0.0), ..Pose::IDENTITY };
//!             w.spawn((Transform(at), Extent { half: Vec3::splat(0.5) }));
//!         }
//!     }
//!     fn tick(w: &mut World, _: &Input, _: &()) {
//!         let near = spatial::of(w).within(Vec3::ZERO, 4.0, Filter::ALL);
//!         assert_eq!(near.len(), 2);
//!     }
//! }
//!
//! let mut sim = Sim::new::<Field>((), 1, Identity::default()).unwrap();
//! sim.step(1);
//! ```
//!
//! # What "derived" means here
//!
//! The index is derived state that is not a column. A derived column (a world
//! pose) is kept in the world's pages: a checkpoint shares its pages, a restore
//! brings them back, and its rows are rebuilt from saved state on a load. The
//! index is kept outside the pages, as the state of this crate's capability: it
//! is never saved, never hashed and never in a checkpoint, and nothing it holds
//! is ever brought back. It is a consumer of marks. Each query first brings it up
//! to the world's current revision by reading again the rows of
//! [`WorldPose`](exact_game_core::WorldPose),
//! [`Extent`], [`Layers`] and, where the grid registers it, [`Offset`] marked
//! since it last looked, written or removed; so a
//! tick that moved k entities and then asks pays for those k, and a tick that
//! asks, writes and asks again sees its write.
//!
//! A restore marks every row of each page it replaced, at a revision newer than
//! any the index has read, and a row on a page it did not replace holds what it
//! held when the index last read it or is marked since; so the refresh after a
//! restore reads the rows the restore changed, and no others, and the index is
//! then what a rebuild from the restored world makes. A fork and a load make a
//! new capability, whose index is empty and is built whole when first asked: a
//! fork's store counts revisions of its own, and nothing of the index is saved.
//!
//! The answers are a function of saved state alone: [`Spatial::rebuilt_equals`]
//! builds the index again from the world and compares it with the one kept.
//!
//! # What it reads
//!
//! [`WorldPose`](exact_game_core::WorldPose), [`WorldMatrix`](exact_game_core::WorldMatrix)
//! (where the pose step keeps one), [`Extent`], [`Layers`] and, where the grid
//! registers it, [`Offset`] (LLP 1183.003 T10). World poses are as of the last pose step: a
//! tick that moved something and asks about it calls
//! [`World::propagate`](exact_game_core::World::propagate) first.
//!
//! # Batches
//!
//! A loop that asks one question for each of many things asks it as one batch
//! ([`View::within_each`], [`View::in_box_each`], [`View::nearest_each`],
//! [`View::ray_each`], [`View::ray_first_each`]): a batch fills one result for
//! each request, in request order, each as the request alone would be answered.
//! The `nearest` requests of a batch whose points are in one cell search
//! together, and each ring of their search looks a cell up once for all of
//! them. Where the grid keeps a dense table of its cells (when the cells from
//! the least held to the greatest are at most four times those held, and
//! 4,096 more), a cell is found by its coordinates in one load, with no probe:
//! there each `within`, `in_box` and `ray` request reads its own row of slots.
//! Elsewhere a batch probes for each cell once however many of its requests
//! reach it: in one round for `within`, `in_box` and `ray`, and in each
//! stretch that its rays reach together for `ray_first`.
//!
//! # Allocation
//!
//! A query works in scratch the index keeps between queries, and answers into
//! a list: one it returns, one the caller keeps and it appends to (`_into`), or,
//! for a batch, one the caller keeps for each request (`_each`, cleared first).
//! With its lists kept from tick to tick, a query allocates nothing once those
//! and the scratch have grown to what its requests need. The scratch is the
//! index's, not the caller's, because what it holds (keys by cell, a search's
//! rings) is the index's own and every caller would otherwise thread it
//! through; it is never saved, hashed or compared.
//!
//! # Order, arithmetic and cost
//!
//! `within` and `in_box` answer in entity order. `nearest` answers by distance and
//! `ray` by distance along the ray, both with ties broken by entity index, so the
//! key is total (LLP 1183.003 T6). What a request may hold, how its distances
//! are compared, and what it costs are stated on [`View`]: in short,
//! finite inputs, `f64` comparisons from the `f32` inputs, and no request
//! reaching more cells than the smaller of its own volume and what the grid
//! holds, twice over.
//!
//! # Candidates
//!
//! A crate with shapes of its own inside the boxes (colliders) asks for
//! candidates ([`View::candidates`]): the entities whose boxes a request touches,
//! in entity order, which it tests against its shapes while reading the world
//! through [`View::reader`]. The box queries are built on them.
//!
//! A [`Filter`] is made by its constructors, so what it can say may grow:
//!
//! ```compile_fail,E0451
//! let _ = exact_game_spatial::Filter { layers: 1, except: None };
//! ```
#![forbid(unsafe_code)]

mod cells;
mod index;
mod overlap;
pub use overlap::OverlapGrid;
mod members;
mod near;
mod query;
mod search;
mod shape;

pub use offset::Offset;
pub use query::{Ask, Hit, InBox, Near, Nearest, RayRequest, View, Within};
pub use shape::Aabb;
#[doc(hidden)]
pub use shape::Round;

use exact_game_core::data::{DecodeError, Reader as DataReader, Writer};
use exact_game_core::engine::EngineKey;
use exact_game_core::math::Vec3;
use exact_game_core::{
    components, Capability, Cost, Data, Entity, GameQuery, Query, Reads, Ref, Registration, Res,
    Resource, Stored, World,
};
use index::Index;
use std::any::Any;

/// The half extents of an entity's box about its origin, before its world pose:
/// an entity with one and a world pose is in the index as the axis-aligned box
/// that contains its oriented box. A zero extent is a point. Each half extent is
/// at least zero; a query refuses one that is not.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.spatial.extent")]
pub struct Extent {
    pub half: Vec3,
}

/// The layers an entity is on, as bits: a filter by mask finds it when they
/// share one. An entity without one is on every layer; one with `Layers(0)` is on
/// none, and only [`Filter::ALL`] finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
#[data(name = "exact.spatial.layers")]
pub struct Layers(pub u32);

impl Layers {
    pub const ALL: Layers = Layers(u32::MAX);
}

components! {
    saved: [Extent, Layers],
}

/// The offset, in a list of its own that a grid registers only when it asks
/// ([`Grid::OFFSETS`]): a world that uses none saves no schema entry for it.
mod offset {
    use exact_game_core::{components, math::Vec3, Data};

    /// The point of an entity's space its [`Extent`](crate::Extent) is about,
    /// where it is not the origin. An entity without one has its box about its
    /// origin. Registered by a grid whose [`OFFSETS`](crate::Grid::OFFSETS) is
    /// true; another refuses it as a component of a list it does not register.
    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    #[data(name = "exact.spatial.offset")]
    pub struct Offset(pub Vec3);

    components! {
        saved: [Offset],
    }
}

/// The grid a game registers the index with.
///
/// # A cell's size
///
/// A query walks, in each cell it reaches, every entry on a layer its filter
/// names, so what it costs is those occupants of those cells, not the entities
/// it finds; what its filter excludes costs a look at a mask. A cell about the size of
/// the boxes most queries ask about (a `within` radius, a character's reach)
/// holds a few entities at the game's density; a cell much larger than that
/// makes every query read a crowd, and one much smaller makes a box reach many
/// cells and a query generate many keys. [`Work`] reads it in a development
/// build: `crowded`, the most entries one cell holds, should be a handful; and
/// `entries` against what the queries found, a small multiple. Where `crowded`
/// is in the hundreds, the cell is too large for where the game gathers its
/// entities (`crowded_cell` names the cell); where `keys` is many times
/// `entries`, it is too small.
pub trait Grid: 'static {
    /// A cell's edge, in world units: about the size of the boxes most queries
    /// ask about. A positive, finite number.
    const CELL: f32;
    /// A box that reaches more cells than this is kept in one coarse list that
    /// every query reads, instead of in each cell it reaches. At least one.
    const COARSE: u32;
    /// Whether an entity's box may be about a point off its origin ([`Offset`]):
    /// registers the offset and has the index read it. False by default, so a
    /// game that uses none saves what it would without it.
    const OFFSETS: bool = false;
}

/// Adds the index, its components and its grid to a registration.
///
/// A cell that is not a positive, finite number does not compile:
///
/// ```compile_fail,E0080
/// use exact_game_spatial::{self as spatial, Grid};
/// struct Flat;
/// impl Grid for Flat {
///     const CELL: f32 = 0.0;
///     const COARSE: u32 = 8;
/// }
/// let _ = spatial::register::<Flat>(exact_game_core::Registration::new());
/// ```
pub fn register<G: Grid>(registration: Registration) -> Registration {
    validate_grid::<G>();
    let registration = match G::OFFSETS {
        true => registration.list(offset::list()),
        false => registration,
    };
    registration.capability(Some(list()), made::<G>)
}

fn validate_grid<G: Grid>() {
    const {
        assert!(
            G::CELL > 0.0 && G::CELL < f32::INFINITY,
            "a grid's cell is a positive, finite number of world units"
        );
        assert!(
            G::COARSE >= 1,
            "a grid's coarse threshold is at least one cell"
        );
    }
}

fn made<G: Grid>(key: EngineKey) -> Box<dyn Capability> {
    Box::new(Spatial {
        key,
        index: Index::new(G::CELL, G::COARSE as u64, G::OFFSETS),
    })
}

/// Whether the game's grid registers [`Offset`]: a crate that owns an entity's
/// box reads and takes off an offset only where it is registered.
pub fn offsets(w: &World) -> bool {
    w.capability::<Spatial>().index.offsets
}

/// The capability: the key it reads marks with, and the index. Its checkpoint is
/// nothing and it saves nothing (see the crate's documentation).
pub struct Spatial {
    key: EngineKey,
    index: Index,
}

/// The view of the index a tick asks, brought up to the world's revision first.
///
/// # Panics
/// When the index is not registered ([`register`]); and, naming the entity, when
/// an entity's extent is not finite or has a half extent below zero, or its box
/// is not finite.
pub fn of(w: &mut World) -> View<'_> {
    let tick = w.tick().0;
    let spatial = w.capability_mut::<Spatial>();
    let once = spatial.index.seeded(Seed::RefreshOncePerTick);
    if !(once && spatial.index.ticked == Some(tick)) {
        let i = &spatial.index;
        let (key, fresh) = (spatial.key, Index::new(i.size, i.coarse_cells, i.offsets));
        let mut index = std::mem::replace(&mut spatial.index, fresh);
        index.refresh(w, &key);
        index.ticked = Some(tick);
        w.capability_mut::<Spatial>().index = index;
    }
    let w: &World = w;
    View::new(w, &w.capability::<Spatial>().index)
}

impl Spatial {
    /// Brings the index up to the world's revision, builds another from the world
    /// alone, and says whether the two hold the same entries, cells and coarse
    /// list, and lay a dense table alike, its slots saying the same of each
    /// cell: the proof that the answers are a function of saved state.
    pub fn rebuilt_equals(w: &mut World) -> bool {
        of(w);
        let kept = &w.capability::<Spatial>().index;
        let mut rebuilt = Index::new(kept.size, kept.coarse_cells, kept.offsets);
        rebuilt.rebuild(w);
        kept.same(&rebuilt)
    }
}

/// Work the index counts in a development build (LLP 1177.010 W10); zero in a
/// release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Rows a refresh or a rebuild read.
    pub rows: u64,
    /// Entries that moved between cells, came or left.
    pub moved: u64,
    /// An index added to or taken from a cell or the coarse list.
    pub cell_edits: u64,
    /// Whole rebuilds.
    pub rebuilds: u64,
    /// Comparisons of an index with a node of a cell's or the coarse list's set,
    /// to add or take it.
    pub compared: u64,
    /// Indexes a cell's or the coarse list's set moved, to add or take another.
    pub shifted: u64,
    /// Initialized bytes possibly relocated by growing set storage.
    pub growth_bytes: u64,
    /// Run storage and per-entry cell locations growing past their retained capacity.
    pub capacity_growths: u64,
    /// Keys of cells a query generated from a range, held or not.
    pub keys: u64,
    /// Most distinct keys retained together in one batch round.
    pub queued_keys: u64,
    /// Cells a query looked up, or walked among those the grid holds.
    pub cells: u64,
    /// Lookups of a cell in the open-addressed table, which the dense table
    /// spares where it covers the cell.
    pub probes: u64,
    /// Slots a refresh or a rebuild wrote laying the dense table again.
    pub laid: u64,
    /// Held cells walked by fallback, once per round.
    pub fallback_cells: u64,
    /// Entries a query walked: each of every run of a cell whose mask its
    /// filter names.
    pub entries: u64,
    /// Runs of one layer mask a query looked at in the cells it walked, walked
    /// or passed over by their mask.
    pub runs: u64,
    /// Most entries a `nearest` request's selection held at once, read as each
    /// entry is put in.
    pub selected: u64,
    /// Cells a `nearest` request reached and did not walk, every box in them
    /// being farther than its `k`th.
    pub pruned: u64,
    /// Exact distances a `nearest` request took, of the entries its `f32` box
    /// did not refuse.
    pub exact: u64,
    /// Most entries one cell holds, as of the last refresh.
    pub crowded: u64,
    /// That cell, the least of those that hold as many; none when no cell
    /// holds an entry.
    pub crowded_cell: Option<[i32; 3]>,
}

/// The index's counted work since the last [`reset_work`], behind the engine's
/// key: history is available to instrumentation and never through a tick's view.
/// `crowded` and `crowded_cell` are read from the cells when asked, so no
/// refresh pays for them.
#[cfg(debug_assertions)]
pub fn work(w: &World, _: &EngineKey) -> Work {
    let index = &w.capability::<Spatial>().index;
    let mut work = index.work.get();
    (work.crowded, work.crowded_cell) = index.crowded();
    work
}
#[cfg(not(debug_assertions))]
pub fn work(_: &World, _: &EngineKey) -> Work {
    Work::default()
}

/// Clears instrumentation counts; requires the engine key a tick is not given.
pub fn reset_work(w: &World, _: &EngineKey) {
    #[cfg(debug_assertions)]
    w.capability::<Spatial>().index.work.set(Work::default());
    #[cfg(not(debug_assertions))]
    let _ = w;
}

/// A behaviour broken on purpose, for a check to refuse (LLP 1177.010 W1). It
/// can be injected in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// Empty runs remain in the active list.
    EmptyRuns,
    /// A mask change leaves the dense cell mask stale.
    StaleMasks,
    /// Every refresh builds the index whole.
    RebuildEveryRefresh,
    /// A query tests every entry, not the cells it reaches.
    QueryScansAll,
    /// A query repeats its cell walk 512 times.
    RepeatQueryWork,
    /// A restore forgets the index, which is then built whole.
    RebuildOnRestore,
    /// The checkpoint holds the index and the revision it read, and a restore and
    /// a fork install them.
    CheckpointIndex,
    /// The save holds how many entries the index has.
    SavesIndex,
    /// A refresh reads the rows written, and not the rows removed.
    ChangedOnly,
    /// An entry whose box and layers did not change keeps the handle it had.
    KeepsOldHandle,
    /// A box is placed without its rotation.
    AxisBox,
    /// A query does not read the coarse list.
    NoCoarse,
    /// A query reaches one cell fewer on each axis.
    CellRangeShort,
    /// `nearest` and `ray` order ties as they found them.
    TiesByArrival,
    /// A layer filter finds every entity.
    FilterIgnored,
    /// A face normal points into the box.
    NormalInward,
    /// A query answers from the index as it was before the tick's writes.
    RefreshOncePerTick,
    /// A batch hands what a cell holds to the first request that reached it, for
    /// every request that did.
    BatchFirstOwner,
    /// A batch looks a cell up once for each request that reaches it.
    BatchPerRequest,
    /// A query generates every key its request reaches, however many there are.
    Unbudgeted,
    /// The least and greatest cells are those that ever held a box.
    BoundsGrow,
    /// Distances are squared and summed in `f32`.
    Narrow32,
    /// A ray's direction is set to length one in `f32`.
    Unit32,
    /// A cell's set is a sorted list, which shifts what follows an edit.
    Shifting,
    /// Nothing a query is asked, and nothing an entity holds, is checked.
    Unchecked,
    /// The candidates for `nearest` are bounded by the `k`th least distance to the
    /// nearest point of a box, not to its farthest.
    NearByNear,
    /// A ring at exactly the bound is pruned.
    ClosedBound,
    /// A zero-k request reads its empty heap bound.
    EmptyBound,
    /// Each fallback request walks every held cell separately.
    FallbackPerRequest,
    /// Every query works in scratch made fresh for it.
    FreshScratch,
    /// A walk visits every entry of a cell and filters each by its mask.
    FilterAfterVisit,
    /// A `within` request's box, outside which nothing is tested, has no
    /// margin and is rounded inward.
    TightBall,
    /// A `nearest` request walks every cell it reaches, however far.
    Unpruned,
    /// Taking an entry out does not keep where the entry moved into its gap is.
    Unmoved,
    /// A `nearest` request collects every box within its bound, and cuts to its
    /// `k` best before the search returns.
    CollectThenCut,
    /// The crowded reading names the last cell, not the fullest.
    CrowdedLast,
    /// `Filter::ALL` finds by its mask, so never an entity on no layer.
    AllByMask,
    /// A box is placed about its entity's origin, its offset ignored.
    OffsetIgnored,
    /// A box's corners are padded by 2^-40 of their magnitudes and then
    /// stepped outward, exact or not.
    PaddedBoxes,
    /// The table that finds the cells loses the slot of the first cell built.
    SlotDropped,
    /// An entry in several cells is kept in each as if it were in one.
    SpreadCleared,
    /// A dense slot's masks leave the first layer out.
    Unmasked,
    /// A `nearest` request takes the exact distance of every entry it walks.
    ExactEach,
    /// A `nearest` request passes over a box in a cell where a neighbouring
    /// cell holds it, walked or not.
    SkipUnread,
    /// No dense table is laid, so every cell a query reaches is probed for.
    ProbeEveryCell,
    /// A dense table laid is kept while it is within twice the rule, whether or
    /// not the cells held now call for one.
    Remembers,
    /// A dense table laid again after it was dropped keeps the slots it held.
    Revived,
}

#[doc(hidden)]
#[cfg(debug_assertions)]
pub fn inject(w: &mut World, seed: Seed) {
    w.capability_mut::<Spatial>().index.seeds |= 1 << seed as u64;
}

impl Capability for Spatial {
    fn name(&self) -> &'static str {
        "spatial"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        match self.index.seeded(Seed::CheckpointIndex) {
            true => Box::new(self.index.clone()),
            false => Box::new(()),
        }
    }
    /// Keeps the index: the refresh after the restore reads the pages it replaced.
    fn restore(&mut self, checkpoint: &dyn Any) {
        // Only an index under its seed is put in a checkpoint; a release has none.
        let held = checkpoint.downcast_ref::<Index>();
        if let Some(index) = held.filter(|i| i.seeded(Seed::CheckpointIndex)) {
            self.index = index.clone();
        } else if self.index.seeded(Seed::RebuildOnRestore) {
            self.index.since = None;
        }
    }
    fn save(&self, w: &mut Writer) {
        if self.index.seeded(Seed::SavesIndex) {
            w.u64(self.index.entries.iter().flatten().count() as u64);
        }
    }
    /// Starts the index over: a load is a new store, and the index is built whole
    /// when first asked.
    fn load(&mut self, _: &mut DataReader) -> Result<(), DecodeError> {
        self.index.since = None;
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

/// Which entities a query finds: every one, or those on a layer the mask
/// names; except one. It is made by its constructors, so what it can say may
/// grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    layers: u32,
    except: Option<Entity>,
    every: bool,
}

impl Filter {
    /// Every entity, whatever its layers: one with no [`Layers`], and one on no
    /// layer (`Layers(0)`), too.
    pub const ALL: Filter = Filter {
        layers: u32::MAX,
        except: None,
        every: true,
    };

    /// The entities that share a layer with the mask: one with no [`Layers`]
    /// (on every layer) when the mask is not zero, and never one on no layer
    /// (`Layers(0)`). A mask of zero finds nothing.
    pub const fn layers(mask: u32) -> Filter {
        Filter {
            layers: mask,
            except: None,
            every: false,
        }
    }

    /// The same filter, not finding `entity`.
    pub const fn except(self, entity: Entity) -> Filter {
        Filter {
            except: Some(entity),
            ..self
        }
    }
}

/// Shared components and resources of the view's world, with no change history.
/// Writes, structural edits, capabilities and marks are not available.
#[derive(Clone, Copy)]
pub struct Reader<'a>(&'a World);
impl<'a> Reader<'a> {
    /// An entity's component; none for a stale entity or an absent component.
    pub fn get<C: Stored>(&self, entity: Entity) -> Option<Ref<'a, C>> {
        self.0.get(entity)
    }
    /// Interprets the world pose row read for this entity.
    #[inline]
    pub fn admit_world_pose(
        &self,
        entity: Entity,
        row: &exact_game_core::WorldPose,
    ) -> exact_game_core::math::Pose {
        self.0.admit_world_pose(entity.index, row)
    }
    /// A registered resource, refusing an unregistered type.
    pub fn resource<R: Resource>(&self) -> Res<'a, R> {
        self.0.resource()
    }
    /// Shared terms only, in entity order; mutable terms do not compile.
    /// ```compile_fail
    /// fn write(v: &exact_game_spatial::View) {
    ///     v.reader().query::<&mut exact_game_core::Transform>();
    /// }
    /// ```
    /// ```
    /// fn read(v: &exact_game_spatial::View) {
    ///     v.reader().query::<&exact_game_core::Transform>();
    /// }
    /// ```
    pub fn query<Q: Reads + GameQuery>(&self) -> Query<'a, Q> {
        self.0.query()
    }
}
