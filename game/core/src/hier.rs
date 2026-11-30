//! Parents (LLP 1183 D4): a relation set by operations and kept as intrusive lists
//! in saved rows, the step that recomputes world poses under the roots of change,
//! and breaks as epochs that presentation reads (LLP 1183.000 F4).
//!
//! A world pose is the parent's composed with the [`Transform`]; an entity with no
//! transform passes its parent's on and has no [`WorldPose`]. A product that
//! shears also has a [`WorldMatrix`], and its world pose is the nearest pose.

use crate::data::{DecodeError, Reader};
use crate::engine::marks;
use crate::math::{Pose, Quat, Vec3};
use crate::pose::{Transform, WorldPose};
use crate::read::Read;
use crate::registry::{Cleared, Rebuild};
use crate::world::World;
use crate::{Component, Data};
use exact_game_store::{Count, Entity, Fault, Revision};
#[cfg(debug_assertions)]
use std::cell::Cell;
use std::cell::RefCell;
use std::fmt;
use std::iter::successors;

mod copy;
#[cfg(test)]
#[path = "tests/old_step.rs"]
mod old_step;

pub(crate) use copy::union;
use copy::{collect, place};

/// Where an entity is in the forest: its parent, the siblings before and after
/// it, and its first and last child. Saved and hashed. Only the operations of
/// this module write it, and no code outside this crate can name it, so no guard
/// of it exists there. An entity in no relation has no row, so the column is a
/// function of the forest and its order alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
#[data(name = "exact.links")]
pub(crate) struct Links {
    parent: Option<Entity>,
    prev: Option<Entity>,
    next: Option<Entity>,
    first: Option<Entity>,
    last: Option<Entity>,
}

/// An entity the hierarchy places: one with a transform or a parent. Derived. The
/// step writes it where it comes or goes, and on each root of change whose parent
/// changed, so its marks and the world poses' are what
/// [`crate::engine::Marks::changed_subtrees`] reads, entities with no pose among them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InHierarchy;

/// An entity's world pose as a matrix, for an entity whose product shears: four
/// columns of four, as a GPU reads them. Derived; an entity whose product does not
/// shear has none, and its [`WorldPose`] is exact.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(debug_assertions, derive(Data))]
pub struct WorldMatrix(pub [[f32; 4]; 4]);

/// The breaks of poses as presentation reads them (LLP 1183.000 F4): each
/// entity's latest break serial, kept beside the look store and given to nothing a
/// tick reads ([`Read::pose_epoch`]). It is no function of saved state, so a
/// restore, a load and an open start it over at zero, and say so
/// ([`Read::epochs_start_over`]).
#[derive(Default)]
pub(crate) struct Epochs {
    /// By entity index; zero for no break since the epochs started over.
    pub(crate) at: Vec<u32>,
    serial: u32,
    pending: crate::present::PendingBreaks,
    /// The revision at which the epochs last started over.
    pub(crate) started: Revision,
}

impl Epochs {
    pub fn start_over(&mut self, at: Revision, hier: &Hier) {
        if !hier.fault(HierFault::EpochsSurviveRestore) {
            self.at.clear();
            self.serial = 0;
        }
        self.started = at;
    }

    fn set(&mut self, e: Entity, serial: u32) {
        let i = e.index as usize;
        if self.at.len() <= i {
            self.at.resize(i + 1, 0);
        }
        self.at[i] = serial;
    }
}

/// Why `set_parent` refused. Each names the entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParentRefused {
    /// The entity is not alive.
    Dead(Entity),
    /// An entity was given itself as its parent.
    ItsOwnParent(Entity),
    /// The parent is under the child, so the relation would be a cycle.
    Cycle { child: Entity, parent: Entity },
    /// The parent's world has no inverse, so no transform keeps the child's.
    Singular { parent: Entity },
    /// No finite transform keeps the child's world pose under the parent given.
    NotFinite { child: Entity },
}

impl fmt::Display for ParentRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Dead(e) => write!(f, "entity {e} is not alive; use a handle a spawn gave"),
            Self::ItsOwnParent(e) => write!(f, "entity {e} cannot parent itself; `None` is a root"),
            Self::Cycle { child, parent } => write!(
                f,
                "entity {parent} is under {child}, so it cannot be its parent; move {parent} \
                 out of {child}'s subtree first"
            ),
            Self::Singular { parent } => write!(
                f,
                "the world of {parent} has no inverse, so no transform keeps a child's world \
                 pose under it; give {parent} a non-zero scale on every axis, or use \
                 `set_parent`"
            ),
            Self::NotFinite { child } => write!(
                f,
                "no finite transform keeps the world pose of {child} there; use `set_parent`, \
                 which keeps its transform"
            ),
        }
    }
}

impl std::error::Error for ParentRefused {}

/// Which rule of the parent relation a save breaks, at the entity a
/// [`crate::LoadError::Links`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkRule {
    /// A link names an entity that is not alive.
    Dead(Entity),
    /// Its next sibling does not name it as previous, or its previous as next, or
    /// the two have other parents.
    NotReciprocal,
    /// Its first or its last child is not an end of its list.
    NotAnEnd,
    /// It is not in its parent's list of children, or it is in another's.
    NotInItsParentsList,
    /// It is under itself.
    Cycle,
}

impl fmt::Display for LinkRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dead(e) => write!(f, "it names {e}, which is not alive"),
            Self::NotReciprocal => f.write_str("it and a sibling do not name each other"),
            Self::NotAnEnd => f.write_str("its first or its last child is not an end of its list"),
            Self::NotInItsParentsList => f.write_str("it is not in its parent's list of children"),
            Self::Cycle => f.write_str("it is under itself"),
        }
    }
}

/// A behaviour of the hierarchy broken on purpose, for its check to refuse
/// (LLP 1177.010 W1). It can be injected in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HierFault {
    /// A composition that shears is kept as a pose, with no matrix.
    PoseForShear,
    /// Detaching a parent's last child leaves the parent's last link on it.
    DetachKeepsLast,
    /// `set_parent` does not look for a cycle.
    NoCycleCheck,
    /// Despawning a parent leaves its children, still naming it.
    DespawnLeavesChildren,
    /// A rebuild copies each transform as if no entity had a parent.
    RebuildFlat,
    /// A break is the entity's alone, not its subtree's.
    BreakEntityAlone,
    /// `changed_subtrees` yields every entity the step changed.
    SubtreesYieldDescendants,
    /// A restore keeps the epochs and their serial.
    EpochsSurviveRestore,
    /// A load does not check the relation.
    AcceptAnyLinks,
    /// A load's check looks for a cycle up each row's ancestors.
    ValidateByAncestors,
    /// `set_parent_keep_world` does not look for a parent with no inverse.
    NoSingularCheck,
    /// Whether a product shears is decided by structure, not by the product.
    ShearByStructure,
    /// A product with no inverse is posed with no rotation.
    SingularIdentity,
    /// A transform's rotation is composed at the length it has.
    RotationAsGiven,
    /// `changed_subtrees` is read from the world poses written.
    SubtreesFromPoses,
    /// A root's frame is composed again from the transforms up its chain.
    RecomposeChain,
    /// Each break request walks its own subtree.
    BreaksOverlap,
    /// Finding roots reads each candidate's ancestors with nothing remembered.
    NoAncestorMemo,
    /// `set_parent` does not tell the step the parent changed.
    ReparentUnmarked,
    /// The step marks the roots of change alone, not what came or went under one.
    PlaceRootsOnly,
    /// The step leaves the world pose on an entity whose transform was taken off.
    PoseOutlivesTransform,
    /// The engine's door writes a component for any key.
    DoorIgnoresKey,
    /// Keeping a world pose checks the result is finite only under a parent.
    FiniteUnderParentOnly,
    /// A map is decomposed at the scale it has.
    UnscaledDecomposition,
    /// A product under a scale past 1e10 is posed at the world's origin.
    FarScaleAtOrigin,
    /// A load's check marks what it reached by entity index.
    ReachedByIndex,
    /// A load's check collects the relation's rows through a query of the store,
    /// which walks every page slot below the last row.
    CollectedByQuery,
    /// A walk does not count its passing through an entity with no transform.
    PassThroughUncounted,
    /// Nothing is copied: every change is walked, and placing finds each changed
    /// entity among the roots by a binary search.
    SearchRoots,
    /// Membership is written on every root of change, copied entities among them,
    /// whether or not it changed.
    RewriteMembership,
    /// An engine reader uses the raw transform of a root.
    CopyAsGiven,
    /// Ancestor memo storage is discarded before every search.
    AllocateMemo,
    /// Ancestor memo is sized and cleared densely up to the highest ancestor index.
    DenseMemo,
    /// Hierarchy sorts allocate fresh scratch on every call.
    AllocateSort,
    /// Before its parentless exit, the step scans every marked `Transform` page.
    ScanBeforeExit,
    /// The parentless exit copies marked transforms into world pose rows.
    CopyParentless,
}

/// Work the hierarchy counts, in a development build (LLP 1177.010 W10); zero in
/// a release.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HierWork {
    /// A parent's world pose composed with a transform, or passed on by an entity
    /// with none.
    pub compositions: u64,
    /// Ancestors read to find roots: of change, of breaks and of changed subtrees.
    pub ancestors: u64,
    /// Entities given a new epoch.
    pub broken: u64,
    /// Relation rows a load's check read.
    pub checked: u64,
    /// Changed entities searched for among the roots of change.
    pub searches: u64,
    /// Comparisons in placing's merge of the changed entities with the roots.
    pub merged: u64,
    /// Membership rows ([`InHierarchy`]) written or taken off.
    pub placed: u64,
    /// Ancestor memo slots touched during root finding.
    pub memo: u64,
}

/// What the hierarchy keeps beside the world's pages: what is pending for the
/// next step, which is empty between ticks, and the step's scratch.
#[derive(Default)]
pub(crate) struct Hier {
    /// Entities whose parent changed since the last step.
    reparented: Vec<Entity>,
    /// Entities whose pose broke since the last step.
    pub breaks: RefCell<Vec<Entity>>,
    scratch: Scratch,
    #[cfg(debug_assertions)]
    faults: Cell<u64>,
    #[cfg(debug_assertions)]
    work: Cell<HierWork>,
    /// The step is the one before copies, for the comparison with it.
    #[cfg(test)]
    pub old: bool,
}

impl Hier {
    #[inline]
    pub(crate) fn fault(&self, _fault: HierFault) -> bool {
        #[cfg(debug_assertions)]
        return self.faults.get() & (1u64 << _fault as u32) != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    #[inline]
    fn count(&self, _count: impl FnOnce(&mut HierWork)) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            _count(&mut work);
            self.work.set(work);
        }
    }

    pub fn work(&self) -> HierWork {
        #[cfg(debug_assertions)]
        return self.work.get();
        #[cfg(not(debug_assertions))]
        HierWork::default()
    }

    pub fn reset(&self) {
        #[cfg(debug_assertions)]
        self.work.set(HierWork::default());
    }

    #[cfg(debug_assertions)]
    pub fn inject(&self, fault: HierFault) {
        self.faults.set(self.faults.get() | 1u64 << fault as u32);
    }

    /// After a restore or an open: nothing is pending.
    pub fn resume(&mut self) {
        self.reparented.clear();
        self.breaks.get_mut().clear();
    }
}

fn posed(translation: Vec3, rotation: Quat, scale: Vec3) -> Pose {
    Pose {
        translation,
        rotation,
        scale,
    }
}

fn finite(p: Pose) -> bool {
    let (t, r, s) = (p.translation, p.rotation, p.scale);
    [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z]
        .iter()
        .all(|v| v.is_finite())
}

/// What the step reuses from tick to tick, so its vectors are not allocated again.
#[derive(Default)]
struct Scratch {
    set: Vec<u32>,
    sort: crate::data::SortScratch,
    found: Found,
    written: Vec<Walked>,
    path: Vec<(Entity, Frame)>,
    chain: Vec<Entity>,
    /// The entities whose parent changed, by index, in order.
    moved: Vec<u32>,
    /// Marked transforms in a relation, left to the walk.
    left: Vec<u32>,
}

/// What is known above an entity, once one search has read it.
#[derive(Clone, Copy)]
enum Above {
    /// It is in the set searched, or under an entity that is.
    InSet,
    /// Nothing above it is, and this is the nearest entity at or above it with a
    /// transform.
    Clear(Option<Entity>),
}

/// The roots one search found, and what it remembers while it runs.
#[derive(Default)]
struct Found {
    memo: crate::data::KeyMap<u32, Above>,
    path: Vec<Entity>,
    /// Each root, with the nearest entity above it with a transform.
    roots: Vec<(Entity, Option<Entity>)>,
}

/// Finds the roots of a set of entity indices, sorted: the entities alive there
/// with no ancestor in the set, in index order, each with the nearest entity
/// above it that has a transform when `posed`. Each ancestor is read once a
/// search: what was found above it is remembered, so the reads are each root's
/// depth and at most one for each entity under a root.
fn roots(w: &World, set: &[u32], posed: bool, f: &mut Found) {
    #[cfg(debug_assertions)]
    let dense = w.hier.fault(HierFault::DenseMemo);
    #[cfg(debug_assertions)]
    let mut dense_memo: Vec<Option<Above>> = Vec::new();
    if w.hier.fault(HierFault::AllocateMemo) {
        f.memo.clear();
    } else {
        while let Some((key, _)) = f.memo.first_key_value() {
            f.memo.erase(key);
            w.hier.count(|c| c.memo += 1);
        }
    }
    f.roots.clear();
    let remember = !w.hier.fault(HierFault::NoAncestorMemo);
    for &index in set {
        let Some(e) = w.store.at(index) else {
            continue;
        };
        f.path.clear();
        let mut up = links(w, e).parent;
        let found = loop {
            let Some(a) = up else {
                break Above::Clear(None);
            };
            w.hier.count(|c| c.ancestors += 1);
            if set.binary_search(&a.index).is_ok() {
                break Above::InSet;
            }
            #[cfg(debug_assertions)]
            if dense {
                if let Some(known) = dense_memo.get(a.index as usize).copied().flatten() {
                    w.hier.count(|c| c.memo += 1);
                    break known;
                }
            }
            #[cfg(debug_assertions)]
            let before = f.memo.comparisons();
            if let Some(known) = f.memo.get(a.index).copied() {
                #[cfg(debug_assertions)]
                w.hier
                    .count(|c| c.memo += f.memo.comparisons() - before + 1);
                break known;
            }
            #[cfg(debug_assertions)]
            w.hier
                .count(|c| c.memo += f.memo.comparisons() - before + 1);
            f.path.push(a);
            up = links(w, a).parent;
        };
        let mut above = found;
        for &a in f.path.iter().rev() {
            if let Above::Clear(nearest) = &mut above {
                if posed && w.store.has::<Transform>(a) {
                    *nearest = Some(a);
                }
            }
            if remember {
                #[cfg(debug_assertions)]
                if dense {
                    let needed = a.index as usize + 1;
                    if dense_memo.len() < needed {
                        let added = needed - dense_memo.len();
                        dense_memo.resize(needed, None);
                        w.hier.count(|c| c.memo += added as u64);
                    }
                    dense_memo[a.index as usize] = Some(above);
                    continue;
                }
                #[cfg(debug_assertions)]
                let before = f.memo.comparisons();
                f.memo.set(a.index, above);
                #[cfg(debug_assertions)]
                w.hier
                    .count(|c| c.memo += f.memo.comparisons() - before + 1);
            }
        }
        if let Above::Clear(nearest) = above {
            f.roots.push((e, nearest));
        }
    }
    #[cfg(debug_assertions)]
    if dense {
        w.hier.count(|c| c.memo += dense_memo.len() as u64);
    }
}

/// An affine map: its three columns, then its translation.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine([Vec3; 4]);

/// Steps of the polar iteration at most. Each is the same arithmetic on every
/// architecture, so the step it stops at is too.
const POLAR_STEPS: usize = 24;

/// The cosine of the angle between two columns past which a product shears. A
/// product within it is a pose, and has no matrix.
const SHEAR: f32 = 1e-5;

/// How small a determinant may be beside the product of its columns' lengths and
/// still be inverted.
const SINGULAR: f32 = 1e-6;

impl Affine {
    fn of(p: Pose) -> Affine {
        let (r, s) = (p.rotation, p.scale);
        let axes = [(Vec3::X, s.x), (Vec3::Y, s.y), (Vec3::Z, s.z)];
        let [x, y, z] = axes.map(|(axis, s)| r.rotate(axis) * s);
        Affine([x, y, z, p.translation])
    }

    fn read(m: [[f32; 4]; 4]) -> Affine {
        Affine(m.map(|c| Vec3::new(c[0], c[1], c[2])))
    }

    fn linear(self, v: Vec3) -> Vec3 {
        let [x, y, z, _] = self.0;
        x * v.x + y * v.y + z * v.z
    }

    /// `self` after `o`.
    fn mul(self, o: Affine) -> Affine {
        let [x, y, z, t] = o.0.map(|c| self.linear(c));
        Affine([x, y, z, t + self.0[3]])
    }

    /// The map with its linear part scaled by a power of two, and that power: its
    /// largest entry is then at least one and less than four, so no length, dot
    /// product or determinant of it overflows or loses its value below the
    /// smallest normal, and its directions are this map's exactly.
    fn scaled(self, hier: &Hier) -> (Affine, f32) {
        let [x, y, z, t] = self.0;
        let entries = [x, y, z].into_iter().flat_map(|c| [c.x, c.y, c.z]);
        let most = entries.fold(0.0f32, |most, v| most.max(v.abs()));
        if !most.is_finite() || most == 0.0 || hier.fault(HierFault::UnscaledDecomposition) {
            return (self, 1.0);
        }
        // An exponent field of 254 less the largest entry's: 2 to the power that
        // brings it to [1, 2), or to [2, 4) for one past the largest such power.
        let exponent = (254 - (most.to_bits() >> 23) as i32).clamp(1, 254);
        let k = f32::from_bits((exponent as u32) << 23);
        (Affine([x * k, y * k, z * k, t]), k)
    }

    fn finite(self) -> bool {
        let entries = self.0.iter().flat_map(|c| [c.x, c.y, c.z]);
        entries.into_iter().all(f32::is_finite)
    }

    fn det(self) -> f32 {
        let [x, y, z, _] = self.0;
        x.dot(y.cross(z))
    }

    /// Whether the linear part has an inverse: its determinant is finite and not
    /// small beside the product of its columns' lengths.
    fn invertible(self, hier: &Hier) -> bool {
        let s = self.scaled(hier).0;
        let [x, y, z, _] = s.0;
        let (d, size) = (s.det(), x.length() * y.length() * z.length());
        d.is_finite() && d.abs() > SINGULAR * size
    }

    /// Whether two columns are not at right angles: no pose is this map. A column
    /// within [`SHEAR`] of nothing, beside the longest, is a dead axis, square to
    /// every other.
    fn shears(self, hier: &Hier) -> bool {
        let [x, y, z, _] = self.scaled(hier).0 .0;
        let most = x.length().max(y.length()).max(z.length());
        let square = |a: Vec3, b: Vec3| {
            let (la, lb) = (a.length(), b.length());
            la.min(lb) <= SHEAR * most || a.dot(b).abs() <= SHEAR * la * lb
        };
        !(square(x, y) && square(y, z) && square(z, x))
    }

    /// The columns of the linear part's inverse, transposed.
    fn cofactors(self) -> [Vec3; 3] {
        let ([x, y, z, _], d) = (self.0, self.det());
        [y.cross(z) / d, z.cross(x) / d, x.cross(y) / d]
    }

    fn inverse(self, hier: &Hier) -> Affine {
        let (s, k) = self.scaled(hier);
        let [a, b, c] = s.cofactors();
        let row = |f: fn(Vec3) -> f32| Vec3::new(f(a), f(b), f(c)) * k;
        let mut inverse = Affine([row(|v| v.x), row(|v| v.y), row(|v| v.z), Vec3::ZERO]);
        inverse.0[3] = -inverse.linear(self.0[3]);
        inverse
    }

    /// The nearest pose: a rotation, and the scale along its axes. A product that
    /// shears and has an inverse takes the rotation nearest it (its polar factor);
    /// any other takes its own ([`Affine::squared`]). A reflection is a negative
    /// scale on x.
    fn nearest(self, hier: &Hier) -> Pose {
        let ([x, y, z, mut t], (n, k)) = (self.0, self.scaled(hier));
        if hier.fault(HierFault::FarScaleAtOrigin) && k < 1e-10 {
            t = Vec3::ZERO;
        }
        let flip = if n.det() < 0.0 { -1.0 } else { 1.0 };
        let r = Affine([n.0[0] * flip, n.0[1], n.0[2], t]);
        if hier.fault(HierFault::SingularIdentity) && !r.invertible(hier) {
            let scale = Vec3::new(x.length() * flip, y.length(), z.length());
            return posed(t, Quat::IDENTITY, scale);
        }
        let rotation = match r.shears(hier) && r.invertible(hier) {
            true => r.polar(),
            false => r.squared(),
        };
        let along = |axis, column: Vec3| rotation.rotate(axis).dot(column);
        let scale = Vec3::new(along(Vec3::X, x), along(Vec3::Y, y), along(Vec3::Z, z));
        posed(t, rotation, scale)
    }

    /// The polar factor, by Newton's iteration, of a map with a positive
    /// determinant.
    fn polar(mut self) -> Quat {
        for _ in 0..POLAR_STEPS {
            let ([p, q, s, t], [a, b, c]) = (self.0, self.cofactors());
            let next = Affine([(p + a) * 0.5, (q + b) * 0.5, (s + c) * 0.5, t]);
            if next == self {
                break;
            }
            self = next;
        }
        Quat::from_columns(self.0[0], self.0[1], self.0[2])
    }

    /// The rotation a map keeps, inverse or not: the longest column, the longest
    /// of the others made square to it, and their cross product. A dead axis keeps
    /// its zero; a map of rank one turns about the axis least along its column.
    fn squared(self) -> Quat {
        let longest = |skip: usize, v: &[Vec3; 3]| {
            let rest = (0..3).filter(|i| *i != skip);
            rest.reduce(|a, b| if v[b].length() > v[a].length() { b } else { a })
        };
        let columns = [self.0[0], self.0[1], self.0[2]];
        let a = longest(3, &columns).unwrap_or(0);
        let size = columns[a].length();
        if size.is_nan() || size == 0.0 {
            return Quat::IDENTITY;
        }
        let ua = columns[a] / size;
        let square = |v: Vec3| v - ua * ua.dot(v);
        let rest = columns.map(square);
        let b = longest(a, &rest).unwrap_or(0);
        let mut vb = rest[b];
        let left = vb.length();
        if left.is_nan() || left <= SHEAR * size {
            let axes = [Vec3::X, Vec3::Y, Vec3::Z];
            let along = |i: &usize| ua.dot(axes[*i]).abs();
            let least = (0..3).min_by(|i, j| along(i).total_cmp(&along(j)));
            vb = square(axes[least.unwrap_or(0)]);
        }
        let ub = vb / vb.length();
        let uk = if b == (a + 1) % 3 {
            ua.cross(ub)
        } else {
            ub.cross(ua)
        };
        let mut u = [Vec3::ZERO; 3];
        (u[a], u[b], u[3 - a - b]) = (ua, ub, uk);
        Quat::from_columns(u[0], u[1], u[2])
    }

    fn columns(self) -> [[f32; 4]; 4] {
        let mut m = self.0.map(|c| [c.x, c.y, c.z, 0.0]);
        m[3][3] = 1.0;
        m
    }
}

/// A world pose as a walk carries it: the pose, and the matrix when the product
/// shears.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    pose: Pose,
    matrix: Option<Affine>,
}

const ROOT: Frame = Frame {
    pose: Pose::IDENTITY,
    matrix: None,
};

impl Frame {
    /// The frame of a child of this one whose transform is `local`. A child with
    /// none has this frame, and passing it on is counted as a composition is. The
    /// transform's rotation is admitted at length one ([`Quat::unit`]).
    fn child(self, local: Option<Pose>, hier: &Hier, root: bool) -> Frame {
        if local.is_some() || !hier.fault(HierFault::PassThroughUncounted) {
            hier.count(|c| c.compositions += 1);
        }
        let Some(mut local) = local else {
            return self;
        };
        if root {
            return Self::root(local, hier);
        }
        if !hier.fault(HierFault::RotationAsGiven) {
            local.rotation = local.rotation.unit();
        }
        let s = self.pose.scale;
        let even = s.x == s.y && s.y == s.z;
        let exact = self.matrix.is_none() && (even || local.rotation == Quat::IDENTITY);
        if exact || hier.fault(HierFault::PoseForShear) {
            let pose = self.pose.compose(local);
            return Frame { pose, matrix: None };
        }
        let matrix = self.affine().mul(Affine::of(local));
        let shears = matrix.shears(hier) || hier.fault(HierFault::ShearByStructure);
        Frame {
            pose: matrix.nearest(hier),
            matrix: shears.then_some(matrix),
        }
    }

    fn root(local: Pose, hier: &Hier) -> Frame {
        let pose = if hier.fault(HierFault::RotationAsGiven) {
            Pose::IDENTITY.compose(local)
        } else {
            local.admitted()
        };
        Frame { pose, matrix: None }
    }

    fn affine(self) -> Affine {
        self.matrix.unwrap_or(Affine::of(self.pose))
    }

    /// The frame the step left on an entity, or the world's for none.
    fn stored(w: &World, e: Option<Entity>) -> Frame {
        let Some(e) = e else {
            return ROOT;
        };
        if links(w, e).parent.is_none() {
            return local(w, e).map_or(ROOT, |p| Self::root(p, &w.hier));
        }
        let matrix = w.store.get::<WorldMatrix>(e).map(|m| Affine::read(m.0));
        let pose = w.store.require::<WorldPose>(e).0;
        Frame { pose, matrix }
    }
}

pub(super) fn links(w: &World, e: Entity) -> Links {
    w.store.get::<Links>(e).map_or_else(Links::default, |l| *l)
}

/// Changes an entity's links, writing only a difference, and taking off a row
/// that names nothing.
fn update(w: &mut World, e: Entity, change: impl FnOnce(&mut Links)) {
    let (before, mut after) = (links(w, e), links(w, e));
    change(&mut after);
    if after != before {
        match after == Links::default() {
            true => drop(w.store.remove::<Links>(e)),
            false => w.store.insert(e, after),
        }
    }
}

fn local(w: &World, e: Entity) -> Option<Pose> {
    w.store.get::<Transform>(e).map(|t| t.0)
}

fn ancestors(w: &World, e: Entity) -> impl Iterator<Item = Entity> + '_ {
    successors(links(w, e).parent, move |a| links(w, *a).parent)
}

/// The entity after `x` in a depth-first walk of `top`'s subtree, children in
/// the order they were attached.
fn after(w: &World, x: Entity, top: Entity) -> Option<Entity> {
    walk_after(|e| links(w, e), x, top)
}

/// As [`after`], reading links through `near`.
fn walk_after(near: impl Fn(Entity) -> Links, x: Entity, top: Entity) -> Option<Entity> {
    if let Some(first) = near(x).first {
        return Some(first);
    }
    let mut y = x;
    while y != top {
        let l = near(y);
        match l.next {
            Some(next) => return Some(next),
            None => y = l.parent?,
        }
    }
    None
}

/// Takes a child out of its parent's list.
fn detach(w: &mut World, child: Entity) {
    let c = links(w, child);
    let Some(parent) = c.parent else {
        return;
    };
    match c.prev {
        Some(prev) => update(w, prev, |l| l.next = c.next),
        None => update(w, parent, |l| l.first = c.next),
    }
    match c.next {
        Some(next) => update(w, next, |l| l.prev = c.prev),
        None if w.hier.fault(HierFault::DetachKeepsLast) => {}
        None => update(w, parent, |l| l.last = c.prev),
    }
    update(w, child, |l| {
        (l.parent, l.prev, l.next) = (None, None, None)
    });
}

/// Puts a detached child last in its parent's list.
fn attach(w: &mut World, child: Entity, parent: Entity) {
    let p = links(w, parent);
    match p.last {
        Some(last) => update(w, last, |l| l.next = Some(child)),
        None => update(w, parent, |l| l.first = Some(child)),
    }
    update(w, parent, |l| l.last = Some(child));
    update(w, child, |l| (l.parent, l.prev) = (Some(parent), p.last));
}

/// An entity's world now, from the transforms up its chain, whether or not the
/// step has run since they were written: what an operation in the middle of a
/// tick reads. It is the arithmetic the step does.
fn frame_now(w: &World, e: Entity, chain: &mut Vec<Entity>) -> Frame {
    chain.clear();
    chain.extend(successors(Some(e), |x| links(w, *x).parent));
    chain.iter().rev().enumerate().fold(ROOT, |frame, (i, &x)| {
        frame.child(local(w, x), &w.hier, i == 0)
    })
}

/// An entity a walk reached, its frame, or `None` with no transform, and whether
/// it has a parent, which the walk has read.
type Walked = (Entity, Option<Frame>, bool);

/// Appends each entity of `root`'s subtree depth first, children in attachment
/// order, with its frame, or `None` for one with no transform. `path` is scratch.
fn walk(
    w: &World,
    root: Entity,
    above: Frame,
    path: &mut Vec<(Entity, Frame)>,
    out: &mut Vec<Walked>,
) {
    path.clear();
    let mut at = Some(root);
    while let Some(x) = at {
        let parent = links(w, x).parent;
        while path.last().is_some_and(|(e, _)| Some(*e) != parent) {
            path.pop();
        }
        let pose = local(w, x);
        let parented = parent.is_some();
        let frame = path
            .last()
            .map_or(above, |(_, f)| *f)
            .child(pose, &w.hier, !parented);
        out.push((x, pose.map(|_| frame), parented));
        path.push((x, frame));
        at = after(w, x, root);
    }
}

/// Writes a frame's world pose and matrix for a parented entity, or removes
/// stale derived rows on a root or an entity with no transform.
fn write(w: &mut World, (e, frame, parented): Walked) {
    if !parented {
        if w.store.own_has::<WorldPose>(e) {
            w.store.remove::<WorldPose>(e);
        }
        if w.store.own_has::<WorldMatrix>(e) {
            w.store.remove::<WorldMatrix>(e);
        }
        return;
    }
    let Some(frame) = frame else {
        if w.hier.fault(HierFault::PoseOutlivesTransform) {
            return;
        }
        w.store.remove::<WorldPose>(e);
        w.store.remove::<WorldMatrix>(e);
        return;
    };
    w.store.insert(e, WorldPose(frame.pose));
    match frame.matrix {
        Some(m) => w.store.insert(e, WorldMatrix(m.columns())),
        None => drop(w.store.remove::<WorldMatrix>(e)),
    }
}

/// The step after a tick, and after anything else that may have written a
/// transform or a parent: recomputes, once each, the world poses of the
/// subtrees under the roots of change (LLP 1183.005 P2).
///
/// An entity with no parent keeps no stored `WorldPose` row: readers fall back
/// to its `Transform`. Only entities in a relation (or just reparented) are
/// walked, so a world with no parents finishes immediately.
pub(crate) fn propagate(w: &mut World, since: Revision) {
    #[cfg(test)]
    if w.hier.old {
        return old_step::propagate(w, since);
    }
    let every = w.store.work().fault(Fault::PropagateEveryPose);
    let walk_all =
        w.hier.fault(HierFault::SearchRoots) || w.hier.fault(HierFault::RewriteMembership);
    let since = if every { Revision(0) } else { since };
    // A world of roots has nothing to walk, and nor has a tick that wrote no
    // transform and reparented nothing: its walk would start from no row.
    let still = || {
        !w.store
            .column_any_marked(w.store.slot::<Transform>(), since)
    };
    if !every
        && !walk_all
        && w.hier.reparented.is_empty()
        && (w.store.own_pages::<Links>() == 0 && w.store.own_pages::<WorldPose>() == 0 || still())
    {
        #[cfg(debug_assertions)]
        copy::seeded_exit(w, since);
        return;
    }
    let mut s = std::mem::take(&mut w.hier.scratch);
    #[cfg(debug_assertions)]
    s.sort.set_fault(if w.hier.fault(HierFault::AllocateSort) {
        crate::data::SortFault::Allocate
    } else {
        crate::data::SortFault::None
    });
    s.moved.clear();
    s.moved.extend(w.hier.reparented.drain(..).map(|e| e.index));
    crate::data::shared_sort_by_key_with(&mut s.moved, &mut s.sort, |&i| i as u64);
    s.moved.dedup();
    collect(w, since, every || walk_all, &mut s.left);
    if s.left.is_empty() && s.moved.is_empty() {
        w.hier.scratch = s;
        return;
    }
    union(&s.left, &s.moved, &mut s.set);
    roots(w, &s.set, true, &mut s.found);
    for &(root, above) in &s.found.roots {
        let above = match w.hier.fault(HierFault::RecomposeChain) {
            true => links(w, root)
                .parent
                .map_or(ROOT, |p| frame_now(w, p, &mut s.chain)),
            false => Frame::stored(w, above),
        };
        walk(w, root, above, &mut s.path, &mut s.written);
    }
    let rows = s.written.len() as u64;
    w.store.work().add(Count::RowsPropagated, rows);
    for walked in s.written.drain(..) {
        write(w, walked);
    }
    place(w, &s.set, &s.found.roots, &s.moved);
    w.hier.scratch = s;
}

/// Gives every entity under a break the next serial: the requests are reduced to
/// roots that do not contain one another, as changes are, and each root's subtree
/// is walked once. Each entity broken is reported to the next present.
pub(crate) fn apply_breaks(w: &mut World, epochs: &mut Epochs) {
    let mut s = std::mem::take(&mut w.hier.scratch);
    #[cfg(debug_assertions)]
    s.sort.set_fault(if w.hier.fault(HierFault::AllocateSort) {
        crate::data::SortFault::Allocate
    } else {
        crate::data::SortFault::None
    });
    s.set.clear();
    let alive = w.hier.breaks.get_mut().drain(..);
    s.set
        .extend(alive.filter(|e| w.store.alive(*e)).map(|e| e.index));
    if !s.set.is_empty() {
        crate::data::shared_sort_by_key_with(&mut s.set, &mut s.sort, |&i| i as u64);
        s.set.dedup();
        epochs.serial = epochs.serial.wrapping_add(1).max(1);
        let alone = w.hier.fault(HierFault::BreakEntityAlone);
        match alone || w.hier.fault(HierFault::BreaksOverlap) {
            true => {
                let every = s.set.iter().filter_map(|i| w.store.at(*i));
                s.found.roots = every.map(|e| (e, None)).collect();
            }
            false => roots(w, &s.set, false, &mut s.found),
        }
        for &(root, _) in &s.found.roots {
            let mut at = Some(root);
            while let Some(x) = at {
                w.hier.count(|c| c.broken += 1);
                epochs.set(x, epochs.serial);
                epochs.pending.push(w.breaks.get_mut(), x);
                at = after(w, x, root).filter(|_| !alone);
            }
        }
    }
    w.hier.scratch = s;
}

/// Removes an entity and its subtree, in the reverse of the depth-first order:
/// each entity after its descendants, the last attached first. False when the
/// handle is stale.
#[track_caller]
pub(crate) fn despawn(w: &mut World, e: Entity) -> bool {
    if !w.store.alive(e) {
        return false;
    }
    detach(w, e);
    let mut order: Vec<Entity> = w.descendants(e).collect();
    if w.hier.fault(HierFault::DespawnLeavesChildren) {
        order.clear();
    }
    for x in order.into_iter().rev().chain([e]) {
        w.store.despawn(x);
    }
    true
}

/// A walk of the relation, calling its argument with each entity it reaches.
type Walk<'a> = dyn Fn(&mut dyn FnMut(Entity)) + 'a;

/// The relation's rows as a save holds them, dense and in entity order: the runs
/// of present rows, then each row ([`exact_game_store::Column::encode`]). The
/// store has read the same bytes and refused any run out of order or of an entity
/// that is not alive. Each run and row read, and each entry allocated, is the
/// check's work.
#[rustfmt::skip]
#[inline(never)]
pub(crate) fn relation(w: &World, r: &mut Reader) -> Result<Vec<(u32, Links)>, DecodeError> {
    let (n, mut runs, mut total) = (r.count()?, Vec::new(), 0usize);
    for _ in 0..n { let (s, l) = (r.u32()?, r.u32()?); total += l as usize; runs.push((s, l)); }
    let mut rows = Vec::with_capacity(total);
    for &(s, l) in &runs { for index in s..s + l { rows.push((index, Links::decode(r)?)); } }
    w.hier.count(|c| c.checked += (runs.capacity() + runs.len() + rows.capacity() + rows.len()) as u64);
    Ok(rows)
}

/// Checks every relation row a load read, before anything walks them: every
/// entity a row names is alive; next and prev name each other, under one parent;
/// a parent's first and last children are the ends of its list; each child is in
/// exactly one list, its parent's; and no entity is under itself. A refusal names
/// the entity and the rule.
///
/// The work is the relation's rows, wherever their indexes are. It starts from the
/// rows as [`relation`] decoded them, and counts every row it reads and every page
/// slot it touches: a row's links (one slot), and whether an entity is alive, or
/// which one an index holds (two: the allocator's presence and generations). Each
/// row is read with the rows it names, once in its parent's list, and once from a
/// root. Only when a walk falls short are the rows marked, by their place in the
/// list, to name one that was missed.
#[inline(never)]
pub(crate) fn check(w: &World, saved: &[(u32, Links)]) -> Result<(), (Entity, LinkRule)> {
    use LinkRule::*;
    if w.hier.fault(HierFault::AcceptAnyLinks) {
        return Ok(());
    }
    let read = |n: u64| w.hier.count(|c| c.checked += n);
    let near = |x: Entity| {
        read(1);
        links(w, x)
    };
    let live = |x: Entity| {
        read(2);
        w.store.alive(x)
    };
    let rows: Vec<(Entity, Links)> = match w.hier.fault(HierFault::CollectedByQuery) {
        true => {
            read(w.store.pages::<Links>().len() as u64);
            w.store
                .query::<&Links>()
                .iter()
                .map(|(e, l)| (e, *l))
                .collect()
        }
        false => saved
            .iter()
            .map(|&(index, l)| {
                read(2);
                let e = w.store.at(index);
                (
                    e.expect("a load's store holds rows of live entities alone"),
                    l,
                )
            })
            .collect(),
    };
    read((rows.capacity() + rows.len()) as u64);
    let mut children = 0;
    for &(e, l) in &rows {
        read(1);
        for x in [l.parent, l.prev, l.next, l.first, l.last]
            .into_iter()
            .flatten()
        {
            if !live(x) {
                return Err((e, Dead(x)));
            }
        }
        let sibling = |x: Option<Entity>, back: fn(Links) -> Option<Entity>| {
            x.map(near)
                .is_some_and(|n| back(n) != Some(e) || n.parent != l.parent)
        };
        match l.parent {
            None if l.prev.is_some() || l.next.is_some() => return Err((e, NotInItsParentsList)),
            Some(p) if near(p).first.is_none() => return Err((e, NotInItsParentsList)),
            Some(_) => children += 1,
            None => {}
        }
        if sibling(l.next, |n| n.prev) || sibling(l.prev, |p| p.next) {
            return Err((e, NotReciprocal));
        }
        if l.first.is_some() != l.last.is_some() {
            return Err((e, NotAnEnd));
        }
        for (end, first) in [(l.first, true), (l.last, false)] {
            let Some(c) = end else {
                continue;
            };
            let n = near(c);
            if n.parent != Some(e) {
                return Err((c, NotInItsParentsList));
            }
            if (if first { n.prev } else { n.next }).is_some() {
                return Err((e, NotAnEnd));
            }
        }
    }
    if w.hier.fault(HierFault::ReachedByIndex) {
        let size = rows.last().map_or(0, |(e, _)| e.index as usize + 1);
        read(2 * vec![false; size].len() as u64);
    }
    // Each list from its first child, and each tree from its root down, calling
    // `reach` with each entity they reach.
    let lists = |reach: &mut dyn FnMut(Entity)| {
        let mut listed = 0;
        for &(p, l) in &rows {
            let (mut at, mut end) = (l.first, None);
            while let Some(c) = at.filter(|_| listed <= children) {
                listed += 1;
                reach(c);
                (end, at) = (Some(c), near(c).next);
            }
            if end != l.last || listed > children {
                return Err((p, NotAnEnd));
            }
        }
        Ok(listed)
    };
    let trees = |reach: &mut dyn FnMut(Entity)| {
        let mut seen = 0;
        for &(r, _) in rows.iter().filter(|(_, l)| l.parent.is_none()) {
            let mut at = walk_after(near, r, r);
            while let Some(x) = at.filter(|_| seen < children) {
                seen += 1;
                reach(x);
                at = walk_after(near, x, r);
            }
        }
        seen
    };
    // The first child a walk did not reach, found by marking the rows it reaches.
    let missed = |walk: &Walk| {
        let mut reached = vec![false; rows.len()];
        read(2 * rows.len() as u64);
        walk(&mut |x| {
            if let Ok(i) = rows.binary_search_by_key(&x.index, |(e, _)| e.index) {
                reached[i] = true;
            }
        });
        let unreached = rows
            .iter()
            .zip(reached)
            .find(|((_, l), r)| l.parent.is_some() && !r);
        unreached.map_or(rows[0].0, |((e, _), _)| *e)
    };
    if lists(&mut |_| {})? < children {
        let walk = |reach: &mut dyn FnMut(Entity)| {
            let _ = lists(reach);
        };
        return Err((missed(&walk), NotInItsParentsList));
    }
    if w.hier.fault(HierFault::ValidateByAncestors) {
        for &(e, _) in rows.iter().filter(|(_, l)| l.parent.is_some()) {
            let up = ancestors(w, e).take(rows.len() + 1).inspect(|_| read(1));
            if up.count() > rows.len() {
                return Err((e, Cycle));
            }
        }
        return Ok(());
    }
    if trees(&mut |_| {}) < children {
        let walk = |reach: &mut dyn FnMut(Entity)| {
            trees(reach);
        };
        return Err((missed(&walk), Cycle));
    }
    Ok(())
}

/// Every parented entity's world pose, or matrix, computed again from the roots down.
fn rebuild(w: &mut World, poses: bool) {
    let roots: Vec<Entity> = w
        .store
        .query::<&Links>()
        .iter()
        .filter_map(|(e, l)| (l.parent.is_none() && l.first.is_some()).then_some(e))
        .collect();
    let (mut path, mut rows) = (Vec::new(), Vec::new());
    for root in roots {
        walk(w, root, ROOT, &mut path, &mut rows);
    }
    let flat = w.hier.fault(HierFault::RebuildFlat);
    for (e, frame, parented) in rows {
        if !parented {
            continue;
        }
        let Some(mut frame) = frame else {
            continue;
        };
        if flat {
            frame = ROOT.child(local(w, e), &w.hier, true);
        }
        match (poses, frame.matrix) {
            (true, _) => w.store.insert(e, WorldPose(frame.pose)),
            (false, Some(m)) => w.store.insert(e, WorldMatrix(m.columns())),
            (false, None) => {}
        }
    }
}

impl Rebuild for WorldPose {
    const READS: &'static [u64] = &[Transform::ID, Links::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        rebuild(w, true);
    }
}

impl Rebuild for WorldMatrix {
    const READS: &'static [u64] = &[Transform::ID, Links::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        rebuild(w, false);
    }
}

impl Rebuild for InHierarchy {
    const READS: &'static [u64] = &[Links::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        let placed: Vec<Entity> = w
            .store
            .query::<&Links>()
            .iter()
            .filter_map(|(e, l)| l.parent.map(|_| e))
            .collect();
        placed
            .into_iter()
            .for_each(|e| w.store.insert(e, InHierarchy));
    }
}

/// The roots of the subtrees the step changed after `since`
/// ([`crate::engine::Marks::changed_subtrees`]): of the world poses it wrote or took
/// off, and the membership it wrote. The work is those rows, and their ancestors
/// once.
pub(crate) fn changed_subtrees(w: &World, since: Revision) -> Vec<Entity> {
    let marks = marks(w, &w.key);
    let mut set: Vec<u32> = Vec::new();
    match w.hier.fault(HierFault::SubtreesFromPoses) {
        true => set.extend(marks.changed::<WorldPose>(since).map(|e| e.index)),
        false => {
            let poses: Vec<u32> = marks.marked::<WorldPose>(since).collect();
            let placed: Vec<u32> = marks.marked::<InHierarchy>(since).collect();
            union(&poses, &placed, &mut set);
        }
    }
    if w.hier.fault(HierFault::SubtreesYieldDescendants) {
        return set.iter().filter_map(|i| w.store.at(*i)).collect();
    }
    let mut found = Found::default();
    roots(w, &set, false, &mut found);
    found.roots.into_iter().map(|(e, _)| e).collect()
}

impl World {
    /// Makes `parent` the parent of `child`, last among its children, or makes
    /// `child` a root with `None`. The child keeps its [`Transform`], which is
    /// now relative to its new parent, so its world pose moves: a break of its
    /// subtree. Giving the parent it has changes nothing.
    ///
    /// The relation is changed only by this call: no guard reaches it, because
    /// its row's type is the core's own.
    ///
    /// ```compile_fail,E0603
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.get_mut::<exact_game_core::hier::Links>(e);
    /// }
    /// ```
    ///
    /// ```
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.set_parent(e, None);
    /// }
    /// ```
    ///
    /// # Errors
    /// A dead child or parent, an entity given itself, and a parent under the
    /// child, each naming the entities. A refused call changes nothing.
    pub fn set_parent(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
    ) -> Result<(), ParentRefused> {
        self.reparent(child, parent, false)
    }

    /// As [`World::set_parent`], writing the child's [`Transform`] so that its
    /// world pose stays where it is: the nearest pose, when keeping it exactly
    /// would need a shear. It is a break too.
    ///
    /// # Errors
    /// As [`World::set_parent`]; a parent whose world has no finite inverse (a
    /// zero scale on an axis): [`ParentRefused::Singular`]; and a child whose
    /// world pose no finite transform keeps there, with a parent or with none:
    /// [`ParentRefused::NotFinite`]. A refused call changes nothing.
    pub fn set_parent_keep_world(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
    ) -> Result<(), ParentRefused> {
        self.reparent(child, parent, true)
    }

    fn reparent(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
        keep: bool,
    ) -> Result<(), ParentRefused> {
        let mut named = [Some(child), parent].into_iter().flatten();
        if let Some(dead) = named.find(|e| !self.alive(*e)) {
            return Err(ParentRefused::Dead(dead));
        }
        if parent == Some(child) {
            return Err(ParentRefused::ItsOwnParent(child));
        }
        if let Some(p) = parent.filter(|_| !self.hier.fault(HierFault::NoCycleCheck)) {
            if ancestors(self, p).any(|a| a == child) {
                return Err(ParentRefused::Cycle { child, parent: p });
            }
        }
        if links(self, child).parent == parent {
            return Ok(());
        }
        if keep {
            let chain = &mut Vec::new();
            let above = parent.map_or(ROOT, |p| frame_now(self, p, chain)).affine();
            let world = frame_now(self, child, chain).affine();
            let inverse = above.inverse(&self.hier);
            let local = inverse.mul(world).nearest(&self.hier);
            let unchecked = self.hier.fault(HierFault::FiniteUnderParentOnly) && parent.is_none();
            let refused = match parent {
                Some(p) if !above.invertible(&self.hier) || !inverse.finite() => {
                    Some(ParentRefused::Singular { parent: p })
                }
                _ if finite(local) || unchecked => None,
                _ => Some(ParentRefused::NotFinite { child }),
            };
            if let Some(refused) = refused.filter(|_| !self.hier.fault(HierFault::NoSingularCheck))
            {
                return Err(refused);
            }
            self.store.insert(child, Transform(local));
        }
        detach(self, child);
        if let Some(p) = parent {
            attach(self, child, p);
        }
        if !self.hier.fault(HierFault::ReparentUnmarked) {
            self.hier.reparented.push(child);
        }
        self.hier.breaks.get_mut().push(child);
        Ok(())
    }

    /// An entity's parent; `None` for a root and a stale handle.
    pub fn parent(&self, e: Entity) -> Option<Entity> {
        links(self, e).parent
    }

    /// An entity's children, in the order they were attached.
    pub fn children(&self, e: Entity) -> Children<'_> {
        let l = links(self, e);
        let (front, back) = (l.first, l.last);
        Children {
            world: self,
            front,
            back,
        }
    }

    /// Everything under an entity, depth first, children in the order they were
    /// attached. The entity itself is not yielded.
    pub fn descendants(&self, e: Entity) -> impl Iterator<Item = Entity> + '_ {
        successors(after(self, e, e), move |x| after(self, *x, e))
    }

    /// Writes an entity's relation row as given, for a check that a load refuses
    /// a broken one: its parent, prev, next, first and last.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn forge_links(&mut self, e: Entity, l: [Option<Entity>; 5]) {
        let [parent, prev, next, first, last] = l;
        update(self, e, |row| {
            *row = Links {
                parent,
                prev,
                next,
                first,
                last,
            }
        });
    }
}

/// Hierarchy and pose epochs, recorded by the presentation reader.
impl<'w> Read<'w> {
    pub fn parent(&self, e: Entity) -> Option<Entity> {
        self.row::<Links>(e);
        self.world.parent(e)
    }
    pub fn children(&self, e: Entity) -> Children<'w> {
        self.column::<Links>();
        self.world.children(e)
    }
    pub fn descendants(&self, e: Entity) -> impl Iterator<Item = Entity> + 'w {
        self.column::<Links>();
        self.world.descendants(e)
    }

    /// The serial of the latest break of an entity's pose (LLP 1183.000 F4): a
    /// spawn, a reused index, a teleport of it or of an ancestor, or a change of
    /// its parent. Zero for a stale handle, and for an entity with no break since
    /// the epochs started over. A consumer that sees it differ from the epoch it
    /// drew sets both generations equal; one for which
    /// [`Read::epochs_start_over`] takes every pose as a break.
    ///
    /// It is presentation's: no function of saved state, and given to nothing a
    /// tick reads. A tick's world has no `pose_epoch`, and no way to a `Read`:
    ///
    /// ```compile_fail,E0599
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.pose_epoch(e);
    /// }
    /// ```
    ///
    /// ```compile_fail,E0599
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.read().pose_epoch(e);
    /// }
    /// ```
    ///
    /// ```
    /// fn present(w: &exact_game_core::Read, e: exact_game_core::Entity) {
    ///     let _ = w.pose_epoch(e);
    /// }
    /// ```
    pub fn pose_epoch(&self, e: Entity) -> u32 {
        self.record(crate::read::Dependency::Epoch(e.index));
        self.record(crate::read::Dependency::Life(e.index));
        let epoch = self.epochs.at.get(e.index as usize).copied();
        epoch.filter(|_| self.world.alive(e)).unwrap_or(0)
    }

    /// Whether a consumer that read up to `since` takes every pose as a break:
    /// the epochs started over after it, at a restore, a load or an open.
    pub fn epochs_start_over(&self, since: Revision) -> bool {
        self.record(crate::read::Dependency::Reset);
        since < self.epochs.started
    }
}
/// An entity's children, in the order they were attached; `rev` reads them from
/// the last.
pub struct Children<'w> {
    world: &'w World,
    /// The first and the last not yet read.
    front: Option<Entity>,
    back: Option<Entity>,
}

impl Iterator for Children<'_> {
    type Item = Entity;
    fn next(&mut self) -> Option<Entity> {
        let front = self.front?;
        match Some(front) == self.back {
            true => (self.front, self.back) = (None, None),
            false => self.front = links(self.world, front).next,
        }
        Some(front)
    }
}

impl DoubleEndedIterator for Children<'_> {
    fn next_back(&mut self) -> Option<Entity> {
        let back = self.back?;
        match Some(back) == self.front {
            true => (self.front, self.back) = (None, None),
            false => self.back = links(self.world, back).prev,
        }
        Some(back)
    }
}
