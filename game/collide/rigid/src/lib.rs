//! What a rigid step reads of an obstacle source at a tick boundary: the
//! geometry it accepted, in binary32 and in the source's frame, the patch of
//! each face, the source's motion over the tick, and exactly what an edit
//! changed. A world that registers no source links none of it.
//!
//! A tick reads a source once, in [`RigidSource::revise`], which checks the
//! source whole against a budget before it keeps anything and reports each
//! part that differs from the receipt the step holds. Every other read is of
//! the receipt ([`Accepted`]): ordinary saved data, the same throughout the
//! tick and after a load, whatever the source does meanwhile.
//!
//! A source is what its game saves and what leads from a receipt to it: a
//! tile layer with the record of its writes ([`RigidTiles`]), or a store of
//! heights, which is its own record ([`RigidHeights`]).
#![forbid(unsafe_code)]

mod cells;
mod exact;
mod heights;
mod motion;
mod part;
mod patch;
mod round;
mod tally;
mod tiles;

pub use cells::Cells;
pub use exact_game_collide::Part;
use exact_game_core::{Data, Entity};
/// A box in a source's frame, its faces closed.
pub use exact_game_spatial::Aabb as Window;
pub use heights::{HeightReceipt, Heights, RigidHeights};
pub use motion::{Binding, Endpoint, Reach, SourceMotion};
pub use part::{Across, Approach, Feature, PartFeature, PartGeometry, Segment, Sided};
pub use patch::Patch;
pub use tiles::{RigidTiles, TileEdits, TileReceipt, TileWatch};

/// A source of obstacles as a rigid step meets it at the start of a tick.
pub trait RigidSource {
    /// What the step keeps of the source once it has accepted it.
    type Receipt: Accepted;

    /// How the source stands among the step's colliders.
    fn binding(&self) -> Binding;

    /// Where the source's frame was at the start of the tick and where it is
    /// at its end: the saved tag its game supplies.
    fn motion(&self) -> SourceMotion;

    /// Makes `seen` the receipt of the source as it is and calls `each` with
    /// each part whose geometry differs from what `seen` held, in part order,
    /// with its old and new state. Returns false where `seen` held no receipt
    /// of this source and this grid: then every part may differ, none is
    /// reported, and the step lists what it needs.
    ///
    /// A revision reports at most 9 parts for each tile write it follows,
    /// the cell and the eight around it, and at most 14 for each height
    /// sample, the cells that read it; fewer where writes lie close, and
    /// only those that differ. A write is charged 9 or 15 visits whatever it
    /// changed. Each part reported says how far its change reaches
    /// ([`Change::moved`]).
    ///
    /// It is whole or it is nothing. The budget is charged before anything is
    /// read or kept: the bytes the receipt and the pending writes save as,
    /// and a visit for each candidate. Every part is then checked to have a
    /// binary32 form before `each` is called, so no listing of the receipt
    /// can fail but on its own charge. On a refusal `seen` and `budget` are as
    /// they were, `each` was not called, and the same call once the cause is
    /// repaired gives what a first call would have.
    ///
    /// A step that may yet refuse its tick revises a clone, which shares the
    /// receipt's pages, and keeps the clone only when it accepts.
    fn revise(
        &self,
        seen: &mut Option<Self::Receipt>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<bool, SourceError>;
}

/// A source as a step accepted it: the geometry every read of a tick sees.
pub trait Accepted: Data + Clone {
    /// The collider the parts belong to, generation and all.
    fn owner(&self) -> Entity;

    /// Whether the source has a section in the plane ([`PartGeometry::outline`]),
    /// or the refusal that names it.
    fn planar(&self) -> Result<(), SourceError>;

    /// The cells whose parts can reach `window`, a box in the source's frame:
    /// every cell whose rounded extent the closed box meets on the grid's two
    /// axes, so a box on a grid line takes the cells on both sides. One range,
    /// never more cells than the grid has, found without reading a cell.
    fn cells(&self, window: Window) -> Result<Cells, SourceError>;

    /// Calls `each` with each part in the union of `ranges`, in part order,
    /// once however the ranges overlap. The budget is charged first, a visit
    /// for each cell of each range, empty and repeated cells included; where
    /// it does not hold them nothing is delivered. A range too large to
    /// charge is halved ([`Cells::halves`]) and listed over ticks.
    fn list(
        &self,
        ranges: &[Cells],
        budget: &mut Budget,
        each: &mut dyn FnMut(Part, PartGeometry),
    ) -> Result<(), SourceError>;

    /// A closed box in the source's frame that holds every part of the
    /// receipt; none where the receipt has no part and has had none since it
    /// was taken whole. Its faces are grid lines and heights as the parts'
    /// own vertices have them, so no rounding puts a part outside it. It is
    /// saved with the receipt, and reading it reads nothing else.
    ///
    /// It is conservative. An edit that adds a part or moves a height grows
    /// it to hold what it wrote, in the same revision and at no charge but
    /// the edit's own; no edit shrinks it. It is exact when the receipt is
    /// taken whole: a step that wants it exact again drops its receipt and
    /// pays a first receipt's charge.
    fn extent(&self) -> Option<Window>;

    /// One part by name, for a visit: the part an [`Across`] names.
    fn part(&self, part: Part, budget: &mut Budget) -> Result<Option<PartGeometry>, SourceError>;
}

/// One part whose geometry an edit changed: what it was, with the bounds and
/// faces a body resting on it met, and what it is. A part removed has no new
/// state and one added no old.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub part: Part,
    pub old: Option<PartGeometry>,
    pub new: Option<PartGeometry>,
}

/// How far a change reaches into what a body on the part met.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// The part was added or removed, or its vertices or its sidedness
    /// differ: what its old and its new bounds reach met something else.
    Shape,
    /// Its vertices and sidedness are as they were, and a face of its own
    /// opened or closed. Such a face lies on the bounds of a part the same
    /// revision reports as [`Moved::Shape`], the tile written beside it, so
    /// a step that wakes over those bounds has reached it.
    Faces,
    /// Its own vertices, sidedness and open faces are as they were. What
    /// differs is what it says of its neighbours: which of its edges and
    /// corners keep a normal, how its outline goes on, what lies across an
    /// edge. A body on it rests where it did.
    Adjacency,
}

impl Change {
    /// How far the change reaches. A tile write gives one part of
    /// [`Moved::Shape`], the cell written; a height sample gives four, the
    /// cells it is a corner of.
    pub fn moved(&self) -> Moved {
        match (&self.old, &self.new) {
            (Some(old), Some(new)) => old.moved(new),
            _ => Moved::Shape,
        }
    }
}

/// What a [`Budget`] meters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    /// Cells a listing is asked for, samples read and edits followed, each
    /// time one is asked for.
    Visits,
    /// Bytes: what each receipt accepted this tick is when it is saved, and
    /// 8 for each write its source's record still holds. A tile receipt is
    /// 44 bytes and 200 for each chunk its layer keeps; a height receipt is
    /// 68 and 12 for each sample. A live receipt shares its pages with the
    /// game's and holds less; the charge is the saved size.
    Retained,
}

/// What one tick may spend at its sources, all of them together: counts,
/// the same on every machine, charged before the work they admit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    limit: [u64; 2],
    used: [u64; 2],
    faults: Faults,
}

impl Budget {
    /// A tick's budget of visits and of retained bytes.
    pub fn new(visits: u64, retained: u64) -> Self {
        Budget {
            limit: [visits, retained],
            used: [0; 2],
            faults: Faults::NONE,
        }
    }

    /// How much of a charge the tick has spent.
    pub fn used(&self, charge: Charge) -> u64 {
        self.used[charge as usize]
    }

    /// The same budget with behaviours broken on purpose (LLP 1177.010 W1),
    /// honoured in a development build only.
    #[doc(hidden)]
    pub fn seeded(mut self, faults: &[Fault]) -> Self {
        self.faults = Faults::of(faults);
        self
    }

    pub(crate) fn faults(&self) -> Faults {
        self.faults
    }

    /// Spends `needed`, or refuses naming what the tick had left.
    pub(crate) fn charge(
        &mut self,
        owner: Entity,
        charge: Charge,
        needed: u128,
    ) -> Result<(), SourceError> {
        let (limit, used) = (self.limit[charge as usize], self.used[charge as usize]);
        let available = match self.faults.has(Fault::BudgetPerCall) {
            true => limit,
            false => limit - used,
        };
        if needed > u128::from(available) {
            return Err(SourceError::Capacity {
                owner,
                charge,
                limit,
                needed: u64::try_from(needed).unwrap_or(u64::MAX),
                available,
            });
        }
        self.used[charge as usize] = used.saturating_add(needed as u64);
        Ok(())
    }
}

/// A refusal at the boundary, with what repairs it. Nothing was delivered and
/// nothing kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// A window that is not finite, or whose least corner is past its
    /// greatest: ask with one that is.
    Window { owner: Entity },
    /// A grid whose origin or spacing is not finite, whose spacing is not
    /// above zero, or whose extent is reversed: correct the source.
    Grid { owner: Entity },
    /// The tick's budget does not hold the request: it needs `needed` of a
    /// limit of `limit`, of which `available` are left. Ask for less (halve a
    /// range, list it over ticks) or give the tick more.
    Capacity {
        owner: Entity,
        charge: Charge,
        limit: u64,
        needed: u64,
        available: u64,
    },
    /// The part has no binary32 form: a coordinate overflows, two of the
    /// grid lines it reads round together (its own, or for a tile the lines
    /// a cell beyond them), or a height is not finite. No window is small
    /// enough to help; rebase the grid nearer its origin, give it a wider
    /// spacing, or correct the sample.
    Unrepresentable { owner: Entity, part: Part },
    /// The record does not lead from the receipt to the source as it is: a
    /// tile write no observation recorded, a record trimmed past the receipt,
    /// or the record of another history. Observe the write; where the record
    /// is lost, drop the receipt and accept the source whole.
    Provenance { owner: Entity },
    /// The motion is no rigid path: a pose that is not finite, a scale that
    /// is not one, or a rotation that is no unit quaternion. Correct the
    /// saved tag.
    Trajectory { owner: Entity },
    /// The source has no section in the plane: bind it to a spatial tier.
    PlanarSection { owner: Entity },
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Window { owner } => write!(f, "source {owner}: the window is not a finite ordered box"),
            Self::Grid { owner } => write!(f, "source {owner}: the grid is not finite, positive and ordered"),
            Self::Capacity { owner, charge, limit, needed, available } => write!(
                f,
                "source {owner}: {charge:?} needs {needed} of a limit of {limit} with {available} left; halve the range or raise the limit"
            ),
            Self::Unrepresentable { owner, part } => write!(
                f,
                "source {owner}: cell {:?} has no binary32 form; rebase or repartition the grid",
                part.as_cell()
            ),
            Self::Provenance { owner } => write!(f, "source {owner}: the record does not lead from the receipt to the source; observe the write, or drop the receipt"),
            Self::Trajectory { owner } => write!(f, "source {owner}: the motion is no unit-scale rigid path"),
            Self::PlanarSection { owner } => write!(f, "source {owner}: no section in the plane; bind it to a spatial tier"),
        }
    }
}

/// A behaviour broken on purpose, each refused by a test that names it
/// (LLP 1177.010 W1). Honoured in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Every face, edge and vertex keeps a normal.
    ExposureIgnored,
    /// Ordinals count from a listing's first part.
    VisitOrdinals,
    /// An edited cell reports its chunk.
    ChunkForCell,
    /// A revision keeps the receipt it was given.
    ReceiptStale,
    /// A window's faces are open.
    OpenFaces,
    /// Overlapping ranges are listed one after another.
    Unmerged,
    /// A coordinate is cut toward zero.
    Truncated,
    /// A part whose grid lines round together is accepted.
    CollapseAdmitted,
    /// A reach is rounded to nearest.
    WindowInward,
    /// A reach covers where the body ends and nothing between.
    EndpointsOnly,
    /// A reach covers the chord of a turn and not its arc.
    ChordOnly,
    /// An edit reaches the four cells beside it.
    FourNeighbours,
    /// Edits are followed without proof.
    UnprovenAccepted,
    /// A listing delivers before it is charged.
    DeliverThenFail,
    /// A cell's two facets share a patch whatever their planes.
    DiagonalFlat,
    /// A patch is its cell's alone.
    PatchPerCell,
    /// A platform takes a fresh body inside the slop.
    FreshFromBelow,
    /// A revision compares the whole source.
    RescanOnRevise,
    /// A charge is tested against the limit, not what is left of it.
    BudgetPerCall,
    /// A refusal keeps what it charged.
    RefusalMutates,
    /// A height is changed with no write recorded.
    Unjournaled,
    /// An observation compares every chunk.
    ObserveAll,
    /// An approach is measured in the world's frame.
    WorldApproach,
    /// A sample edit reaches the cells that hold it.
    FourCells,
    /// A facet's edge keeps a normal on the grid's rim alone.
    RimOnly,
    /// A receipt of another source or grid is revised as this one's.
    ForeignKept,
    /// A listing reads its whole layer.
    LayerListed,
    /// A side names no side before or after it.
    OutlineOpen,
    /// A jump is reached as one path between its ends.
    JumpSwept,
    /// A revision takes its motion unchecked.
    PathUnchecked,
    /// The halves of a range share its middle.
    HalvesShare,
    /// A height that is not finite is taken as zero.
    NonFiniteLevel,
    /// A plane and a fold are read from the cell indices, as if every cell
    /// were as wide as the spacing.
    IndexPlanes,
    /// An edit leaves the extent as it was.
    ExtentStale,
    /// The side of a solid beside a platform holds as any other and rounds
    /// its top corner.
    LedgeCatches,
    /// A feature is named within its part alone.
    NamesByPart,
    /// An adjoining face is given the edge's index on the near side.
    AcrossNear,
    /// The retained charge counts rows.
    RetainedRows,
    /// A part that stays is marked as changed in adjacency alone.
    MovedNothing,
}

/// A set of [`Fault`]s.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults(u64);

impl Faults {
    pub const NONE: Faults = Faults(0);

    pub fn of(faults: &[Fault]) -> Faults {
        Faults(faults.iter().fold(0, |bits, f| bits | 1 << *f as u64))
    }

    pub(crate) fn has(self, fault: Fault) -> bool {
        cfg!(debug_assertions) && self.0 >> fault as u64 & 1 == 1
    }
}

/// Refuses a window that is not finite and ordered.
pub(crate) fn check(window: Window, owner: Entity) -> Result<(), SourceError> {
    let (lo, hi) = (window.min, window.max);
    let ordered = lo.x <= hi.x && lo.y <= hi.y && lo.z <= hi.z;
    let finite = [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
        .iter()
        .all(|v| v.is_finite());
    match ordered && finite {
        true => Ok(()),
        false => Err(SourceError::Window { owner }),
    }
}
