//! The grid: each entity's box by its index, the cells its box reaches, and the
//! coarse list; brought up to the world's revision from its marks.

use crate::cells::Cells;
use crate::members::{sides, Cost, Item, Members};
use crate::query::Scratch;
use crate::shape::{axes, axis, finite, Aabb, Round, Wide};
use crate::{Extent, Layers, Offset, Seed, Work};
use exact_game_core::data::KeyMap;
use exact_game_core::engine::{self, EngineKey};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::{Entity, Revision, World, WorldMatrix, WorldPose};
#[cfg(debug_assertions)]
use std::cell::Cell;
use std::cell::RefCell;

/// A cell's coordinates: a point `p` is in the cell `floor(p / size)` on each axis.
pub(crate) type Key = [i32; 3];

/// How far from the origin, in cells on any axis, a box is kept in the grid. A box
/// that reaches farther is kept in the coarse list, so every cell coordinate the
/// grid holds is small enough that a cell is many times the spacing of the `f64`
/// values near it, and every count of cells fits in 64 bits.
pub(crate) const LIMIT: i32 = 1 << 18;

#[derive(Default)]
struct Axis(KeyMap<i32, u32>);

impl Clone for Axis {
    fn clone(&self) -> Self {
        let mut result = Self::default();
        for (key, count) in self.0.iter() {
            result.0.set(key, *count);
        }
        result
    }
}

impl PartialEq for Axis {
    fn eq(&self, other: &Self) -> bool {
        self.0.iter().eq(other.0.iter())
    }
}

/// One entity as the index holds it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub entity: Entity,
    pub aabb: Aabb,
    pub layers: u32,
    /// The cells its box reaches, least and greatest; `None` in the coarse list.
    pub span: Option<(Key, Key)>,
    /// Where it is in its run, when it is in one cell or the coarse list.
    pub at: u32,
}

impl Entry {
    /// The same entry, bit for bit.
    fn same(&self, other: &Entry) -> bool {
        self.entity == other.entity
            && self.aabb.bits() == other.aabb.bits()
            && self.layers == other.layers
            && self.span == other.span
    }
}

/// The index: never saved, never hashed, and never in a checkpoint.
#[derive(Clone)]
pub(crate) struct Index {
    /// A cell's edge, in world units.
    pub size: f32,
    /// A box that reaches more cells than this is kept in the coarse list.
    pub coarse_cells: u64,
    /// The world's revision the index was last brought up to, in this store;
    /// `None` until its first refresh, and after a load.
    pub since: Option<Revision>,
    /// Each cell that holds an entity, and its entries.
    pub cells: Cells,
    /// The indexes of the boxes kept out of the grid, ascending.
    pub coarse: Members,
    /// Each entity's entry, by its index.
    pub entries: Vec<Option<Entry>>,
    /// Where an entry in several cells is in its run of each, in the order of
    /// [`ordinal`], by its index.
    spots: Vec<Vec<u32>>,
    /// For each axis, how many cells that hold an entity lie at each coordinate:
    /// so the least and greatest are those of the cells held now.
    axes: [Axis; 3],
    /// Scratch of the refresh.
    changed: Vec<Entity>,
    marked: Vec<u32>,
    /// What queries work in, kept between them.
    pub scratch: RefCell<Scratch>,
    /// Whether the grid registers [`Offset`], which is read only then.
    pub offsets: bool,
    #[cfg(debug_assertions)]
    pub work: Cell<Work>,
    #[cfg(debug_assertions)]
    pub seeds: u64,
    /// The tick of the last refresh, which only a seed reads.
    pub ticked: Option<u64>,
}

impl Index {
    pub fn new(size: f32, coarse_cells: u64, offsets: bool) -> Index {
        Index {
            size,
            coarse_cells,
            since: None,
            cells: Cells::default(),
            coarse: Members::default(),
            entries: Vec::new(),
            spots: Vec::new(),
            axes: Default::default(),
            changed: Vec::new(),
            marked: Vec::new(),
            scratch: RefCell::default(),
            offsets,
            #[cfg(debug_assertions)]
            work: Cell::default(),
            #[cfg(debug_assertions)]
            seeds: 0,
            ticked: None,
        }
    }

    #[inline]
    pub fn seeded(&self, _seed: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.seeds & (1 << _seed as u64) != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    #[inline]
    pub fn count(&self, _count: impl FnOnce(&mut Work)) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            _count(&mut work);
            self.work.set(work);
        }
    }

    pub fn entry(&self, index: u32) -> Option<&Entry> {
        self.entries.get(index as usize)?.as_ref()
    }

    /// The cell a coordinate is in, `floor(x / size)` in `f64`, held to one cell
    /// past the grid's limit: a function that never decreases as `x` grows, so
    /// boxes that meet are in cells that meet.
    pub fn cell(&self, x: f64) -> i32 {
        let (q, limit) = (x / f64::from(self.size), f64::from(LIMIT + 1));
        if q >= limit {
            LIMIT + 1
        } else if q <= -limit {
            -LIMIT - 1
        } else {
            let t = q as i32;
            t - i32::from(f64::from(t) > q)
        }
    }

    /// The cells from the one `lo` is in to the one `hi` is in.
    pub fn cells_of(&self, lo: Wide, hi: Wide) -> (Key, Key) {
        let short = i32::from(self.seeded(Seed::CellRangeShort));
        let key = |v: Wide, less: i32| axes(|i| self.cell(v[i]) - less);
        (key(lo, 0), key(hi, short))
    }

    /// The least and greatest cells that hold an entity now; under its seed, that
    /// ever held one.
    pub fn bounds(&self) -> Option<(Key, Key)> {
        bounds(&self.axes)
    }

    /// Brings the index up to the world's revision: every row of a world pose, an
    /// extent or a layer mask marked since it last looked, written or removed, is
    /// read again; before its first look, every entity is.
    pub fn refresh(&mut self, w: &World, key: &EngineKey) {
        let marks = engine::marks(w, key);
        let now = marks.revision();
        let since = match self.since {
            Some(since) if !self.seeded(Seed::RebuildEveryRefresh) => since,
            _ => {
                self.rebuild(w);
                self.since = Some(now);
                return;
            }
        };
        if since == now {
            return;
        }
        let (mut changed, mut marked) = (
            std::mem::take(&mut self.changed),
            std::mem::take(&mut self.marked),
        );
        // Each list comes in entity order; one column's alone needs no sort.
        changed.clear();
        changed.extend(marks.changed::<WorldPose>(since));
        changed.extend(marks.changed::<Extent>(since));
        changed.extend(marks.changed::<Layers>(since));
        if self.offsets {
            changed.extend(marks.changed::<Offset>(since));
        }
        if !changed.is_sorted_by_key(|e| e.index) {
            changed.sort_unstable_by_key(|e| e.index);
        }
        changed.dedup();
        marked.clear();
        match self.seeded(Seed::ChangedOnly) {
            true => marked.extend(changed.iter().map(|e| e.index)),
            // A changed entity's row is among the marked.
            false => {
                marked.extend(marks.marked::<WorldPose>(since));
                marked.extend(marks.marked::<Extent>(since));
                marked.extend(marks.marked::<Layers>(since));
                if self.offsets {
                    marked.extend(marks.marked::<Offset>(since));
                }
            }
        }
        if !marked.is_sorted() {
            marked.sort_unstable();
        }
        marked.dedup();
        // Both lists ascend, so the changed entity of a row is found by a
        // cursor that only moves forward.
        let mut next = changed.iter().peekable();
        for &index in &marked {
            self.count(|c| c.rows += 1);
            while next.next_if(|e| e.index < index).is_some() {}
            let entity = match next.next_if(|e| e.index == index) {
                Some(e) => Some(*e),
                None => self.entry(index).map(|e| e.entity),
            };
            let entry = entity.and_then(|e| self.read(w, e));
            self.set(index, entry);
        }
        (self.changed, self.marked) = (changed, marked);
        self.since = Some(now);
        self.settle();
    }

    /// Lays the dense table again where the cells held call for it.
    fn settle(&mut self) {
        let mut cells = std::mem::take(&mut self.cells);
        let laid = cells.settle(bounds(&self.axes), |seed| self.seeded(seed));
        self.cells = cells;
        self.count(|c| c.laid += laid);
    }

    /// The most entries one cell holds, and the least cell that holds as many;
    /// under its seed, the last cell. Read by walking every cell, for
    /// instrumentation alone.
    #[cfg(debug_assertions)]
    pub fn crowded(&self) -> (u64, Option<Key>) {
        let last = self.seeded(Seed::CrowdedLast);
        let held = self.cells.iter().map(|(k, c)| (c.len() as u64, *k));
        let fullest = held.reduce(|a, b| match last {
            true => a.max(b),
            false if b.0 > a.0 || b.0 == a.0 && b.1 < a.1 => b,
            false => a,
        });
        fullest.map_or((0, None), |(n, k)| (n, Some(k)))
    }

    /// Every entity with a world pose and an extent, read in entity order into an
    /// empty index.
    pub fn rebuild(&mut self, w: &World) {
        self.count(|c| c.rebuilds += 1);
        self.cells = Cells::default();
        self.coarse = Members::new(self.seeded(Seed::Shifting));
        self.entries.clear();
        self.spots.clear();
        self.axes = Default::default();
        type Row<'a> = (
            &'a WorldPose,
            &'a Extent,
            Option<&'a Layers>,
            Option<&'a WorldMatrix>,
        );
        w.query::<Row>()
            .for_each_entity(|e, (pose, extent, layers, matrix)| {
                self.count(|c| c.rows += 1);
                let matrix = matrix.map(|m| &m.0);
                let offset = self.offset(w, e);
                let entry = self.made(
                    e,
                    &w.admit_world_pose(e.index, pose),
                    matrix,
                    (offset, extent.half),
                    layers,
                );
                self.set(e.index, Some(entry));
            });
        self.settle();
        if self.seeded(Seed::SlotDropped) {
            self.cells.forget();
        }
    }

    /// An entity's offset, where the grid registers offsets and it has one.
    fn offset(&self, w: &World, e: Entity) -> Vec3 {
        let offset = self.offsets.then(|| w.get::<Offset>(e).map(|o| o.0));
        offset.flatten().unwrap_or(Vec3::ZERO)
    }

    /// An entity's entry from what it holds now, or `None` when it is not alive or
    /// lacks a world pose or an extent.
    fn read(&self, w: &World, e: Entity) -> Option<Entry> {
        let (pose, extent) = (w.get::<WorldPose>(e)?, w.get::<Extent>(e)?);
        let (matrix, layers) = (w.get::<WorldMatrix>(e), w.get::<Layers>(e));
        let (matrix, offset) = (matrix.as_ref().map(|m| &m.0), self.offset(w, e));
        Some(self.made(
            e,
            &w.admit_world_pose(e.index, &pose),
            matrix,
            (offset, extent.half),
            layers.as_deref(),
        ))
    }

    #[track_caller]
    fn made(
        &self,
        e: Entity,
        pose: &Pose,
        matrix: Option<&[[f32; 4]; 4]>,
        (offset, half): (Vec3, Vec3),
        layers: Option<&Layers>,
    ) -> Entry {
        let offset = match self.seeded(Seed::OffsetIgnored) {
            true => Vec3::ZERO,
            false => offset,
        };
        let checked = !self.seeded(Seed::Unchecked);
        if checked && !(finite(half) && (0..3).all(|i| axis(half, i) >= 0.0)) {
            extent_refused(e, half);
        }
        let round = match self.seeded(Seed::PaddedBoxes) {
            true => Round::Padded,
            false => Round::Outward,
        };
        let unturned = Pose {
            rotation: Quat::IDENTITY,
            ..*pose
        };
        let (placed, matrix) = match self.seeded(Seed::AxisBox) {
            true => (&unturned, None),
            false => (pose, matrix),
        };
        let aabb = Aabb::placed(placed, matrix, offset, half, round);
        if checked && !aabb.finite() {
            box_refused(e, pose, half);
        }
        self.box_entry(e, aabb, layers.map_or(Layers::ALL.0, |l| l.0))
    }

    pub(crate) fn box_entry(&self, e: Entity, aabb: Aabb, layers: u32) -> Entry {
        let (lo, hi) = aabb.wide();
        let (lo, hi) = self.cells_of(lo, hi);
        let reached = (0..3).map(|i| (hi[i] as i64 - lo[i] as i64 + 1) as u64);
        let reached = reached.fold(1u64, |n, d| n.saturating_mul(d));
        let far = (0..3).any(|i| lo[i] < -LIMIT || hi[i] > LIMIT);
        let span = (!far && reached <= self.coarse_cells).then_some((lo, hi));
        Entry {
            entity: e,
            aabb,
            layers,
            span,
            at: 0,
        }
    }

    /// Makes an index's entry what is given: moving it between cells when the
    /// cells its box reaches or its layers changed, and otherwise writing its new
    /// box over the one each of its cells keeps.
    pub(crate) fn set(&mut self, index: u32, entry: Option<Entry>) {
        let i = index as usize;
        let old = self.entries.get(i).copied().flatten();
        let unchanged = match (&old, &entry) {
            (None, None) => true,
            (Some(a), Some(b)) if self.seeded(Seed::KeepsOldHandle) => {
                a.aabb.bits() == b.aabb.bits() && a.layers == b.layers
            }
            (Some(a), Some(b)) => a.same(b),
            _ => false,
        };
        if unchanged {
            return;
        }
        if self.entries.len() <= i {
            self.entries.resize(i + 1, None);
            self.spots.resize(i + 1, Vec::new());
        }
        let mut entry = entry;
        match (old, &mut entry) {
            (Some(old), Some(new)) if (old.span, old.layers) == (new.span, new.layers) => {
                new.at = old.at;
                self.place(index, new, Edit::Reshape);
            }
            (old, new) => {
                self.count(|c| c.moved += 1);
                if let Some(mut old) = old {
                    self.place(index, &mut old, Edit::Take);
                }
                if let Some(new) = new {
                    self.place(index, new, Edit::Add);
                }
            }
        }
        self.entries[i] = entry;
    }

    /// Adds an entry to, takes it from, or writes its box over, every cell of
    /// its span, or the coarse list; and keeps where it is in each.
    fn place(&mut self, index: u32, entry: &mut Entry, edit: Edit) {
        let cost = |me: &Index, cost: Cost| {
            me.count(|c| {
                c.cell_edits += 1;
                c.compared += cost.compared;
                c.shifted += cost.moved;
                c.growth_bytes += cost.growth;
                c.capacity_growths += cost.allocations;
            })
        };
        let corner = |v: Vec3| [v.x, v.y, v.z];
        let (min, max) = (corner(entry.aabb.min), corner(entry.aabb.max));
        let spread = entry.span.is_some_and(|(lo, hi)| lo != hi);
        let cleared = self.seeded(Seed::SpreadCleared);
        let keep_empty = self.seeded(Seed::EmptyRuns);
        let mut item = Item {
            min,
            max,
            index,
            sides: 0,
        };
        if edit == Edit::Reshape && !spread {
            // A box that moved within its one cell, or the coarse list.
            let set = match entry.span {
                Some((key, _)) => self.cells.find_mut(&key).expect("an entry's cell is held"),
                None => &mut self.coarse,
            };
            let edited = set.reshape(entry.at, entry.layers, min, max);
            return cost(self, edited);
        }
        let Some((lo, hi)) = entry.span else {
            let forgets = self.seeded(Seed::Unmoved);
            let kept = (&mut self.entries, &mut self.spots, None, forgets);
            self.coarse.keep_empty = keep_empty;
            let (at, edited) = alter(&mut self.coarse, edit, entry.at, item, entry.layers, kept);
            entry.at = at;
            return cost(self, edited);
        };
        let (shifting, grows) = (self.seeded(Seed::Shifting), self.seeded(Seed::BoundsGrow));
        let (i, forgets) = (index as usize, self.seeded(Seed::Unmoved));
        if spread && edit == Edit::Add {
            self.spots[i].clear();
        }
        let mut ord = 0;
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    let key = [x, y, z];
                    if spread && !cleared {
                        item.sides = sides(&key, (lo, hi));
                    }
                    let cell = match edit {
                        Edit::Add => {
                            let (cell, made) = self.cells.get_mut(key, || Members::new(shifting));
                            if made {
                                occupy(&mut self.axes, key, true);
                            }
                            cell
                        }
                        _ => self
                            .cells
                            .find_mut(&key)
                            .expect("an entry's cells are held"),
                    };
                    cell.keep_empty = keep_empty;
                    let at = match spread {
                        true => self.spots[i].get(ord).copied().unwrap_or(0),
                        false => entry.at,
                    };
                    let kept = (&mut self.entries, &mut self.spots, Some(&key), forgets);
                    let (at, mut edited) = alter(cell, edit, at, item, entry.layers, kept);
                    match (spread, edit) {
                        (true, Edit::Add) => {
                            if self.spots[i].len() == self.spots[i].capacity() {
                                edited.allocations += 1;
                            }
                            self.spots[i].push(at);
                        }
                        (false, _) => entry.at = at,
                        _ => {}
                    }
                    if cell.len() == 0 {
                        self.cells.remove(&key);
                        if !grows {
                            occupy(&mut self.axes, key, false);
                        }
                    } else if edited.masks && !self.seeded(Seed::StaleMasks) {
                        self.cells.touch(&key);
                    }
                    cost(self, edited);
                    ord += 1;
                }
            }
        }
    }

    /// Whether each entry of a set is where the index keeps that it is, and is
    /// its entry's box, layers and sides; and the set counts its entries.
    fn finds(&self, set: &Members, key: Option<&Key>) -> bool {
        let listed = set.listed();
        listed.len() == set.len()
            && listed.into_iter().all(|(i, mask, bits, reached, at)| {
                let Some(e) = self.entry(i) else { return false };
                let kept = match (reached != 0, key, e.span) {
                    (true, Some(key), Some(span)) => self.spots[i as usize].get(ordinal(key, span)),
                    _ => Some(&e.at),
                };
                let span = e.span.filter(|(lo, hi)| lo != hi);
                let want = key.zip(span).map_or(0, |(key, span)| sides(key, span));
                kept == Some(&at) && e.layers == mask && e.aabb.bits() == bits && reached == want
            })
    }

    /// Whether two indexes hold the same entries, cells and coarse list, and
    /// this one finds each cell by its key as a query does.
    pub fn same(&self, other: &Index) -> bool {
        let live = |x: &Index| {
            x.entries
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1)
        };
        let (a, b) = (&self.entries[..live(self)], &other.entries[..live(other)]);
        let entries = a.len() == b.len()
            && a.iter().zip(b).all(|pair| match pair {
                (Some(a), Some(b)) => a.same(b),
                (None, None) => true,
                _ => false,
            });
        // Each kept entry is its entry's box and layers (`finds`), and the
        // entries are the same, so cells alike hold the same indexes.
        let alike = |a: &Members, b: &Members| {
            a.listed()
                .iter()
                .map(|e| e.0)
                .eq(b.listed().iter().map(|e| e.0))
        };
        let cells = self.cells.len() == other.cells.len()
            && (self.cells.sorted().into_iter())
                .zip(other.cells.sorted())
                .all(|((k, a), (l, b))| k == l && alike(a, b));
        let found = self.cells.found(&other.cells)
            && self.cells.iter().all(|(k, m)| self.finds(m, Some(k)))
            && self.finds(&self.coarse, None);
        entries && cells && found && alike(&self.coarse, &other.coarse) && self.axes == other.axes
    }
}

#[cfg(all(test, not(debug_assertions), target_pointer_width = "64"))]
#[test]
fn release_index_has_no_work_counter_storage() {
    assert_eq!(std::mem::size_of::<Axis>(), 112);
    assert_eq!(
        std::mem::size_of::<Index>() - std::mem::size_of::<[Axis; 3]>(),
        672
    );
}

/// What [`Index::place`] does to each set an entry is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Add,
    Take,
    Reshape,
}

/// The place of a cell's key in the cells of a span, from the least, the last
/// axis fastest.
fn ordinal(key: &Key, (lo, hi): (Key, Key)) -> usize {
    let along = |i: usize| (key[i] - lo[i]) as usize;
    let wide = |i: usize| (hi[i] - lo[i] + 1) as usize;
    (along(0) * wide(1) + along(1)) * wide(2) + along(2)
}

/// Where each entry is kept: an entry in one set by its entry, one in several
/// by its spots; and the key of the cell being edited.
type Kept<'a> = (
    &'a mut Vec<Option<Entry>>,
    &'a mut Vec<Vec<u32>>,
    Option<&'a Key>,
    bool,
);

/// Edits one set for an entry at `at` (where it is added, for an addition),
/// keeping where any entry the edit moved now is; and says where the entry is.
fn alter(set: &mut Members, edit: Edit, at: u32, item: Item, mask: u32, kept: Kept) -> (u32, Cost) {
    let (entries, spots, key, forgets) = kept;
    let moved = |item: &Item, place: u32| {
        let i = item.index as usize;
        match item.spread() {
            _ if forgets => {}
            true => {
                let span = entries[i]
                    .and_then(|e| e.span)
                    .expect("a spread entry has a span");
                let key = key.expect("a spread entry is in cells");
                spots[i][ordinal(key, span)] = place;
            }
            false => entries[i].as_mut().expect("a kept entry").at = place,
        }
    };
    match edit {
        Edit::Add => set.add(item, mask),
        Edit::Take => (at, set.take(at, mask, moved)),
        Edit::Reshape => (at, set.reshape(at, mask, item.min, item.max)),
    }
}

/// The least and greatest cells the counts of each axis hold.
fn bounds(axes: &[Axis; 3]) -> Option<(Key, Key)> {
    let ends = |i: usize| {
        Some((
            axes[i].0.first_key_value()?.0,
            axes[i].0.predecessor(i32::MAX)?.0,
        ))
    };
    let (x, y, z) = (ends(0)?, ends(1)?, ends(2)?);
    Some(([x.0, y.0, z.0], [x.1, y.1, z.1]))
}

/// Counts a cell that comes to hold an entity, or holds none any more, at its
/// coordinate on each axis.
fn occupy(axes: &mut [Axis; 3], key: Key, add: bool) {
    for (axis, at) in axes.iter_mut().zip(key) {
        let n = axis.0.get(at).copied().unwrap_or(0);
        let n = if add { n + 1 } else { n - 1 };
        if n == 0 {
            axis.0.erase(at);
        } else {
            axis.0.set(at, n);
        }
    }
}

// A page's delivery names the entity and the fix and leaves out the values: they are
// floats, and formatting them would link float formatting into every page that holds a
// spatial index. A native build of either profile prints them.
#[cold]
#[track_caller]
#[allow(unexpected_cfgs)]
fn extent_refused(e: Entity, half: Vec3) -> ! {
    #[cfg(not(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    panic!(
        "the extent of entity {e} is {half:?}: each half extent is finite and at least \
         zero; give a point a zero extent"
    );
    #[cfg(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    {
        let _ = half;
        panic!(
            "the extent of entity {e} is below zero or not finite: each half extent is \
             finite and at least zero; give a point a zero extent"
        )
    }
}

#[cold]
#[track_caller]
#[allow(unexpected_cfgs)]
fn box_refused(e: Entity, pose: &Pose, half: Vec3) -> ! {
    #[cfg(not(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    panic!(
        "the box of entity {e} is not finite: its world pose is {pose:?} and its extent \
         {half:?}; give it a finite pose, and an extent its pose keeps within what an f32 \
         holds"
    );
    #[cfg(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    {
        let _ = (pose, half);
        panic!(
            "the box of entity {e} is not finite; give it a finite pose, and an extent its \
             pose keeps within what an f32 holds"
        )
    }
}
