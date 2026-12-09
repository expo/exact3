//! Parents (LLP 1183 D4): a relation set by operations and kept as intrusive lists
//! in saved rows, the step that recomputes world poses under the roots of change,
//! and breaks as epochs that presentation reads (LLP 1183.000 F4).
//!
//! A world pose is the parent's composed with the [`Transform`]; an entity with no
//! transform passes its parent's on and has no [`WorldPose`]. A product that
//! shears also has a [`WorldMatrix`], and its world pose is the nearest pose.

use crate::engine::marks;
use crate::math::Pose;
use crate::pose::{Transform, WorldPose};
use crate::registry::{Cleared, Rebuild};
use crate::world::World;
use crate::{Component, Data};
use exact_game_store::{Count, Entity, Fault, Revision};
#[cfg(debug_assertions)]
use std::cell::Cell;
use std::cell::RefCell;
use std::fmt;
use std::iter::successors;

mod affine;
mod api;
mod copy;
#[cfg(test)]
#[path = "tests/old_step.rs"]
mod old_step;
mod validate;

use affine::{finite, Frame, ROOT};
pub use api::Children;
pub(crate) use copy::union;
use copy::{collect, place};
pub(crate) use validate::{check, relation};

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
