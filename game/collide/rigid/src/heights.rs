//! A height grid as a rigid step meets it: the heights its game saves, two
//! facets a cell read from the samples a receipt accepted, and the fold
//! across each of their edges.

use crate::part::{Facets, Solid};
use crate::{
    cells, check, exact, round, tally, Accepted, Binding, Budget, Cells, Change, Charge, Fault,
    Faults, Part, PartGeometry, Patch, RigidSource, SourceError, SourceMotion, Window,
};
use exact_game_core::math::Vec3;
use exact_game_core::{Data, Entity, PagedMap};

/// Where a grid's samples stand: the bits of its origin and its spacing, and
/// the cells from `min` to before `max`. The sample `[i, j]` is at the
/// origin's X and `i` spacings and its Z and `j` spacings, each product and
/// sum taken in binary64 and rounded once.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.collide.rigid_height_grid")]
struct Grid {
    origin: [u32; 3],
    spacing: u32,
    min: [i32; 2],
    max: [i32; 2],
}

impl Grid {
    /// The grid line `i` on an axis (0 is X, 1 is Z), rounded once; none
    /// where that is not finite.
    fn line(&self, axis: usize, i: i64, faults: Faults) -> Option<f32> {
        let (origin, spacing) = (
            f32::from_bits(self.origin[axis * 2]),
            f32::from_bits(self.spacing),
        );
        round::nearest(i as f64 * f64::from(spacing) + f64::from(origin), faults)
    }

    /// How many samples it has on an axis: one more than its cells, or none.
    fn along(&self, axis: usize) -> u128 {
        let cells = [0, 1].map(|a| i64::from(self.max[a]) - i64::from(self.min[a]));
        match cells[0] > 0 && cells[1] > 0 {
            true => cells[axis] as u128 + 1,
            false => 0,
        }
    }

    /// Every sample, by Z and then X.
    fn every(&self) -> impl Iterator<Item = [i32; 2]> {
        let (min, max) = (self.min, self.max);
        let rows = (self.along(0) > 0).then_some(min[1]..=max[1]);
        let rows = rows.into_iter().flatten();
        rows.flat_map(move |z| (min[0]..=max[0]).map(move |x| [x, z]))
    }

    /// The cell that holds a sample, for a refusal to name.
    fn cell_of(&self, sample: [i32; 2]) -> Part {
        Part::cell([0, 1].map(|a| sample[a].min(self.max[a] - 1).max(self.min[a])))
    }
}

/// The heights of a grid as its game saves them: where the grid stands,
/// every sample, and the record of the writes to them.
///
/// A height changes by [`Heights::set`] and no other way, and that one call
/// changes the sample, records the write and moves the tally of the samples.
/// So the record holds every change, and the version, the count of its
/// writes, cannot move without one. A rigid step reads no other heights: a
/// game whose heights come from a function reads it once into a store
/// ([`Heights::read`]), and what the function gives afterwards reaches no
/// tick. A receipt holds the version and the tally it accepted, and a
/// revision takes the record only where the samples it follows move that
/// tally to the store's, so the store of another run is refused whatever
/// its version.
#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.collide.rigid_height_store")]
pub struct Heights {
    grid: Grid,
    samples: PagedMap<[i32; 2], f32>,
    tally: u64,
    since: u64,
    #[data(owned)]
    written: Vec<[i32; 2]>,
}

/// A height with one zero.
fn canon(h: f32) -> f32 {
    if h == 0. {
        0.
    } else {
        h
    }
}

impl Heights {
    /// The heights of the cells from `min` to before `max`, each sample from
    /// `min` to `max` read once from `height`. A grid with no cell reads
    /// none. A grid that is not finite, positive and ordered, and a height
    /// that is not finite, are refused when a step first reads the store.
    pub fn read(
        origin: Vec3,
        spacing: f32,
        min: [i32; 2],
        max: [i32; 2],
        mut height: impl FnMut([i32; 2]) -> f32,
    ) -> Heights {
        let grid = Grid {
            origin: [origin.x, origin.y, origin.z].map(f32::to_bits),
            spacing: spacing.to_bits(),
            min,
            max,
        };
        let (mut samples, mut tally) = (PagedMap::new(), 0u64);
        for sample in grid.every() {
            let h = canon(height(sample));
            samples.insert(sample, h);
            tally = tally.wrapping_add(tally::mark(sample, h.to_bits()));
        }
        Heights {
            grid,
            samples,
            tally,
            since: 0,
            written: Vec::new(),
        }
    }

    pub fn origin(&self) -> Vec3 {
        let [x, y, z] = self.grid.origin.map(f32::from_bits);
        Vec3::new(x, y, z)
    }

    pub fn spacing(&self) -> f32 {
        f32::from_bits(self.grid.spacing)
    }

    /// Its cells are those from `min` to before `max`.
    pub fn min(&self) -> [i32; 2] {
        self.grid.min
    }

    pub fn max(&self) -> [i32; 2] {
        self.grid.max
    }

    /// A sample's height; none where the grid has no such sample.
    pub fn height(&self, sample: [i32; 2]) -> Option<f32> {
        self.samples.get(&sample).copied()
    }

    /// Changes a sample's height and records the write. Returns false, and
    /// changes nothing, where the grid has no such sample. A sample set to
    /// the height it has is not written.
    #[must_use]
    pub fn set(&mut self, sample: [i32; 2], height: f32) -> bool {
        self.set_with(sample, height, Faults::NONE)
    }

    #[doc(hidden)]
    #[must_use]
    pub fn set_with(&mut self, sample: [i32; 2], height: f32, faults: Faults) -> bool {
        let Some(was) = self.samples.get(&sample).copied() else {
            return false;
        };
        let now = canon(height);
        if was.to_bits() != now.to_bits() {
            self.samples.insert(sample, now);
            self.tally = self
                .tally
                .wrapping_add(tally::mark(sample, now.to_bits()))
                .wrapping_sub(tally::mark(sample, was.to_bits()));
            if !faults.has(Fault::Unjournaled) {
                self.written.push(sample);
            }
        }
        true
    }

    /// The version of its heights: how many writes it has recorded since it
    /// began.
    pub fn version(&self) -> u64 {
        self.since + self.written.len() as u64
    }

    /// How many writes it still holds.
    pub fn pending(&self) -> usize {
        self.written.len()
    }

    /// Forgets the writes a receipt has accepted: the step that keeps the
    /// receipt calls it once its tick is accepted, and where several steps
    /// read the store, with the oldest of their receipts.
    ///
    /// A write not settled stays in the store and in every save of it, and
    /// each tick's revision is charged its 8 bytes
    /// ([`crate::Charge::Retained`]): a store no step settles grows until a
    /// revision is refused for that charge ([`SourceError::Capacity`]).
    pub fn settle(&mut self, accepted: &HeightReceipt) {
        let done = accepted.version.saturating_sub(self.since);
        let done = done.min(self.written.len() as u64);
        self.written.drain(..done as usize);
        self.since += done;
    }
}

/// A grid as a step accepted it: its owner, where it stands, the version and
/// the tally of the heights accepted, the least and the greatest height it
/// has held since it was taken whole, and every sample, each once. A live
/// receipt shares the store's pages; a save writes its samples. All geometry
/// is read from these.
#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.collide.rigid_heights")]
pub struct HeightReceipt {
    owner: Entity,
    grid: Grid,
    version: u64,
    tally: u64,
    span: [f32; 2],
    samples: PagedMap<[i32; 2], f32>,
}

/// What a saved receipt is in bytes, apart from its samples; what a sample
/// is; and what a pending write is in its store.
const RECEIPT_BYTES: u128 = 68;
const SAMPLE_BYTES: u128 = 12;
const WRITE_BYTES: u128 = 8;

/// The least `i` from `lo` to `hi` at which `before` is false, where it is
/// true and then false as `i` rises.
fn partition(mut lo: i64, mut hi: i64, before: impl Fn(i64) -> bool) -> i64 {
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match before(mid) {
            true => lo = mid + 1,
            false => hi = mid,
        }
    }
    lo
}

impl HeightReceipt {
    /// A sample's height where it has a binary32 form, or the refusal that
    /// names the cell holding it.
    fn fit(&self, sample: [i32; 2], faults: Faults) -> Result<f32, SourceError> {
        let level = faults.has(Fault::NonFiniteLevel);
        let held = self.samples.get(&sample).copied();
        held.filter(|h| h.is_finite() || level)
            .ok_or(SourceError::Unrepresentable {
                owner: self.owner,
                part: self.grid.cell_of(sample),
            })
    }

    /// Checks a first receipt whole: each grid line apart from the one
    /// before it, and each sample, has a binary32 form. Gives the least and
    /// the greatest of its heights.
    fn whole(&self, faults: Faults) -> Result<[f32; 2], SourceError> {
        let (owner, grid) = (self.owner, self.grid);
        for axis in (0..2).filter(|_| grid.along(0) > 0) {
            let (min, max) = (i64::from(grid.min[axis]), i64::from(grid.max[axis]));
            let mut last: Option<f32> = None;
            for i in min..=max {
                let line = grid.line(axis, i, faults);
                let apart = line.is_some_and(|v| last.is_none_or(|l| l < v));
                if !apart && !faults.has(Fault::CollapseAdmitted) {
                    let mut cell = grid.min;
                    cell[axis] = (i - 1).clamp(min, max - 1) as i32;
                    return Err(SourceError::Unrepresentable {
                        owner,
                        part: Part::cell(cell),
                    });
                }
                last = line;
            }
        }
        let none = match grid.along(0) {
            0 => [0.; 2],
            _ => [f32::INFINITY, f32::NEG_INFINITY],
        };
        grid.every().try_fold(none, |[lo, hi], s| {
            let h = self.fit(s, faults)?;
            Ok([lo.min(h), hi.max(h)])
        })
    }

    /// The cell's part, read from the samples around it: its own four and
    /// the ring about them, but the two ring corners off its diagonal's
    /// ends, which no edge or corner of it reaches. None outside the grid.
    ///
    /// Its corners are a, b (along X), c and d (along Z), cut from a to c
    /// into the facets a-d-c and a-c-b. A facet's patch is the plane through
    /// its vertices as they are handed over. An edge keeps a normal on the
    /// grid's rim, and where the surface folds down over it: the vertex of
    /// the facet beyond it lies below the plane of the facet before it, by
    /// the same coordinates. That is decided exactly, once for an edge
    /// whichever of its two cells reads it, and where it does not fit 128
    /// bits the edge keeps its normal. A corner keeps one on the rim, and
    /// where such an edge ends at it.
    fn cell(&self, [i, j]: [i32; 2], faults: Faults) -> Option<PartGeometry> {
        let inside = |a: usize, v: i32| (self.grid.min[a]..self.grid.max[a]).contains(&v);
        if !inside(0, i) || !inside(1, j) {
            return None;
        }
        let (i, j) = (i64::from(i), i64::from(j));
        let h = |x: i64, z: i64| {
            let key = [i32::try_from(x).ok()?, i32::try_from(z).ok()?];
            self.samples.get(&key).copied()
        };
        // A part reads the lines and the samples of its own grid alone: past
        // the rim it has no fold to decide and names nothing beyond.
        let at = |x: i64, z: i64| h(x, z).expect("a receipt holds every sample of its grid");
        let line = |axis: usize, k: i64| {
            let line = self.grid.line(axis, k, faults);
            line.expect("a receipt's grid lines are finite")
        };
        let point = |x: i64, z: i64| [line(0, x), at(x, z), line(1, z)];
        // The lines a plane and a fold are read from: the ones handed over.
        let run = |axis: usize, k: i64| match faults.has(Fault::IndexPlanes) {
            true => [k as f32, (k + 1) as f32],
            false => [line(axis, k), line(axis, k + 1)],
        };
        let plane = |x: i64, z: i64, piece: u8| {
            let part = Part::cell([x as i32, z as i32]);
            let (a, b, c, d) = (at(x, z), at(x + 1, z), at(x + 1, z + 1), at(x, z + 1));
            let (over_x, over_z) = (run(0, x), run(1, z));
            let from = [over_x[0], a, over_z[0]];
            match (faults.has(Fault::PatchPerCell), piece) {
                (true, _) => Patch::alone(part, piece),
                (false, 0) => Patch::facet(part, 0, from, [[d, c], over_x], [[a, d], over_z]),
                (false, _) => Patch::facet(part, 1, from, [[a, b], over_x], [[b, c], over_z]),
            }
        };
        // Whether the surface folds down over an edge of the cell (p, q):
        // its side toward +X, its side toward +Z, and its diagonal. The
        // facet before the edge rises `rise` over the cell; carried on over
        // the next cell it stands above the vertex beyond.
        let folds_down = |drop: [f32; 2], over: [f32; 2], rise: [f32; 2], next: [f32; 2]| {
            exact::less(drop, over, rise, next).unwrap_or(true)
        };
        let east = |p: i64, q: i64| {
            let (drop, rise) = (
                [at(p + 1, q + 1), at(p + 2, q + 1)],
                [at(p, q), at(p + 1, q)],
            );
            folds_down(drop, run(0, p), rise, run(0, p + 1))
        };
        let north = |p: i64, q: i64| {
            let (drop, rise) = (
                [at(p + 1, q + 1), at(p + 1, q + 2)],
                [at(p, q), at(p, q + 1)],
            );
            folds_down(drop, run(1, q), rise, run(1, q + 1))
        };
        let diagonal = |p: i64, q: i64| {
            let (drop, rise) = ([at(p, q), at(p + 1, q)], [at(p, q + 1), at(p + 1, q + 1)]);
            folds_down(drop, [0., 1.], rise, [0., 1.])
        };
        let [min, max] = [self.grid.min, self.grid.max].map(|v| v.map(i64::from));
        let outer = |x: i64, z: i64| x == min[0] || x == max[0] || z == min[1] || z == max[1];
        // The six edges that end at a sample inside the grid.
        let ridge = |x: i64, z: i64| {
            outer(x, z)
                || north(x, z - 1)
                || north(x - 1, z - 1)
                || east(x - 1, z)
                || east(x - 1, z - 1)
                || diagonal(x, z)
                || diagonal(x - 1, z - 1)
        };
        let (a, b, c, d) = ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1));
        let rims = [i == min[0], j == max[1] - 1, i == max[0] - 1, j == min[1]];
        // Over each edge of the perimeter (a-d, d-c, c-b, b-a): the sample
        // facing it there, the cell it is in and the facet of that cell.
        let over = [
            ((i - 1, j), (i - 1, j), 1),
            ((i + 1, j + 2), (i, j + 1), 1),
            ((i + 2, j + 1), (i + 1, j), 0),
            ((i, j - 1), (i, j - 1), 0),
        ];
        let fold = |e: usize| match e {
            0 => east(i - 1, j),
            1 => north(i, j),
            2 => east(i, j),
            _ => north(i, j - 1),
        };
        let (mut rim, mut folds) = (0u8, u8::from(diagonal(i, j)) << 4);
        let (mut ghost, mut beyond) = ([[0.; 3]; 4], [Patch::alone(Part::cell([0, 0]), 0); 4]);
        for e in 0..4 {
            let (facing, cell, piece) = over[e];
            rim |= u8::from(rims[e]) << e;
            folds |= u8::from(rims[e] || fold(e)) << e;
            if !rims[e] {
                ghost[e] = point(facing.0, facing.1);
                beyond[e] = plane(cell.0, cell.1, piece);
            }
        }
        let corners = [a, b, c, d];
        let mut creased = (0..4).fold(0u8, |bits, n| {
            bits | u8::from(ridge(corners[n].0, corners[n].1)) << n
        });
        let mut patch = [plane(i, j, 0), plane(i, j, 1)];
        if faults.has(Fault::DiagonalFlat) {
            (patch[1], folds) = (patch[0], folds & 0b1111);
        }
        if faults.has(Fault::ExposureIgnored) {
            (folds, creased) = (0b1_1111, 0b1111);
        }
        if faults.has(Fault::RimOnly) {
            let on_rim = |n: usize| u8::from(outer(corners[n].0, corners[n].1)) << n;
            (folds, creased) = (rim, (0..4).fold(0, |bits, n| bits | on_rim(n)));
        }
        Some(PartGeometry {
            solid: Solid::Cell(Facets {
                cell: [i as i32, j as i32],
                v: corners.map(|p| point(p.0, p.1)),
                patch,
                rim,
                ghost,
                beyond,
                folds,
                creased,
            }),
            shift: 0,
            faults,
        })
    }
}

impl Accepted for HeightReceipt {
    fn owner(&self) -> Entity {
        self.owner
    }

    fn planar(&self) -> Result<(), SourceError> {
        Err(SourceError::PlanarSection { owner: self.owner })
    }

    /// The columns of cells the box reaches on X and Z, whatever its heights:
    /// a part's own bounds tell whether the box reaches it on Y.
    fn cells(&self, window: Window) -> Result<Cells, SourceError> {
        check(window, self.owner)?;
        let grid = self.grid;
        let span = |axis: usize, lo: f32, hi: f32| {
            let (min, max) = (i64::from(grid.min[axis]), i64::from(grid.max[axis]));
            let line = |i: i64| {
                let line = grid.line(axis, i, Faults::NONE);
                line.expect("a receipt's grid lines are finite")
            };
            let first = partition(min, max, |i| line(i + 1) < lo);
            let end = partition(min, max, |i| line(i) <= hi);
            (grid.along(axis) > 0 && first < end).then_some([first as i32, (end - 1) as i32])
        };
        let spans = (
            span(0, window.min.x, window.max.x),
            span(1, window.min.z, window.max.z),
        );
        Ok(match spans {
            (Some(x), Some(z)) => Cells {
                first: [x[0], z[0]],
                last: [x[1], z[1]],
            },
            _ => Cells::EMPTY,
        })
    }

    fn extent(&self) -> Option<Window> {
        let grid = self.grid;
        let line = |axis: usize, i: i32| {
            let line = grid.line(axis, i64::from(i), Faults::NONE);
            line.expect("a receipt's grid lines are finite")
        };
        (grid.along(0) > 0).then(|| Window {
            min: Vec3::new(line(0, grid.min[0]), self.span[0], line(1, grid.min[1])),
            max: Vec3::new(line(0, grid.max[0]), self.span[1], line(1, grid.max[1])),
        })
    }

    fn list(
        &self,
        ranges: &[Cells],
        budget: &mut Budget,
        each: &mut dyn FnMut(Part, PartGeometry),
    ) -> Result<(), SourceError> {
        let faults = budget.faults();
        let deliver = |each: &mut dyn FnMut(Part, PartGeometry)| {
            cells::merged(ranges, faults, |cell| {
                if let Some(part) = self.cell(cell, faults) {
                    each(Part::cell(cell), part);
                }
            })
        };
        if faults.has(Fault::DeliverThenFail) {
            deliver(each);
            return cells::admit(ranges, self.owner, budget);
        }
        cells::admit(ranges, self.owner, budget)?;
        deliver(each);
        Ok(())
    }

    fn part(&self, part: Part, budget: &mut Budget) -> Result<Option<PartGeometry>, SourceError> {
        budget.charge(self.owner, Charge::Visits, 1)?;
        Ok(self.cell(part.as_cell(), budget.faults()))
    }
}

/// A height grid as a source of a rigid step: its game's saved heights, how
/// the grid stands among the step's colliders, and its saved motion. It has
/// no section in the plane, and refuses one by name.
pub struct RigidHeights<'a> {
    pub heights: &'a Heights,
    pub binding: Binding,
    pub motion: SourceMotion,
}

impl RigidHeights<'_> {
    fn revised(
        &self,
        seen: Option<&HeightReceipt>,
        budget: &mut Budget,
    ) -> Result<(HeightReceipt, Vec<Change>, bool), SourceError> {
        let (owner, faults, store) = (self.binding.collider, budget.faults(), self.heights);
        let unproven = faults.has(Fault::UnprovenAccepted);
        self.motion.admitted(owner, faults)?;
        let grid = store.grid;
        let [x, y, z, spacing] = [0, 1, 2, 3].map(|n| match n {
            3 => f32::from_bits(grid.spacing),
            _ => f32::from_bits(grid.origin[n]),
        });
        let finite = [x, y, z, spacing].iter().all(|v| v.is_finite());
        let ordered = grid.min[0] <= grid.max[0] && grid.min[1] <= grid.max[1];
        if !(finite && ordered && spacing > 0.) {
            return Err(SourceError::Grid { owner });
        }
        // The store as it is: its pages are shared, not copied.
        let mut accepted = HeightReceipt {
            owner,
            grid,
            version: store.version(),
            tally: store.tally,
            span: [0.; 2],
            samples: store.samples.clone(),
        };
        let (samples, pending) = (grid.along(0) * grid.along(1), store.written.len() as u128);
        let retained = match faults.has(Fault::RetainedRows) {
            true => samples + pending,
            false => RECEIPT_BYTES + samples * SAMPLE_BYTES + pending * WRITE_BYTES,
        };
        budget.charge(owner, Charge::Retained, retained)?;
        let foreign = faults.has(Fault::ForeignKept);
        let Some(before) = seen.filter(|r| (r.owner, r.grid) == (owner, grid) || foreign) else {
            budget.charge(owner, Charge::Visits, samples)?;
            accepted.span = accepted.whole(faults)?;
            return Ok((accepted, Vec::new(), false));
        };
        let from = before.version.checked_sub(store.since);
        let follow = match from.filter(|from| *from <= store.written.len() as u64) {
            Some(from) => &store.written[from as usize..],
            None if unproven => &store.written[..],
            None => return Err(SourceError::Provenance { owner }),
        };
        budget.charge(owner, Charge::Visits, follow.len() as u128 * 15)?;
        // The samples followed are all that differ: each has a binary32
        // form, and together they move the tally the receipt accepted to the
        // store's.
        let mut written = follow.to_vec();
        written.sort_unstable();
        written.dedup();
        // The extent grows to hold each height written.
        let (mut moved, stale) = (before.tally, faults.has(Fault::ExtentStale));
        accepted.span = before.span;
        for sample in &written {
            let now = accepted.fit(*sample, faults)?;
            if !stale {
                accepted.span = [accepted.span[0].min(now), accepted.span[1].max(now)];
            }
            let was = before.samples.get(sample).copied();
            let was = was.expect("a receipt holds every sample of its grid");
            moved = moved
                .wrapping_add(tally::mark(*sample, now.to_bits()))
                .wrapping_sub(tally::mark(*sample, was.to_bits()));
        }
        if moved != store.tally && !unproven {
            return Err(SourceError::Provenance { owner });
        }
        // A sample is read by fourteen cells: those with it among the
        // sixteen about them, but the two it is an unread ring corner of.
        let reach = match faults.has(Fault::FourCells) {
            true => -1..=0,
            false => -2..=1,
        };
        let mut dirty: Vec<[i32; 2]> = Vec::with_capacity(written.len() * 14);
        for [x, z] in &written {
            for dx in reach.clone() {
                let read = reach
                    .clone()
                    .filter(|dz| (dx, *dz) != (-2, 1) && (dx, *dz) != (1, -2));
                dirty.extend(read.filter_map(|dz| Some([x.checked_add(dx)?, z.checked_add(dz)?])));
            }
        }
        if faults.has(Fault::RescanOnRevise) {
            budget.charge(owner, Charge::Visits, samples)?;
            dirty.extend(grid.every());
        }
        dirty.sort_unstable();
        dirty.dedup();
        let mut changes = Vec::new();
        for cell in dirty {
            let (old, new) = (before.cell(cell, faults), accepted.cell(cell, faults));
            if old != new {
                changes.push(Change {
                    part: Part::cell(cell),
                    old,
                    new,
                });
            }
        }
        let kept = match faults.has(Fault::ReceiptStale) {
            true => before.clone(),
            false => accepted,
        };
        Ok((kept, changes, true))
    }
}

impl RigidSource for RigidHeights<'_> {
    type Receipt = HeightReceipt;

    fn binding(&self) -> Binding {
        self.binding
    }

    fn motion(&self) -> SourceMotion {
        self.motion
    }

    fn revise(
        &self,
        seen: &mut Option<HeightReceipt>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<bool, SourceError> {
        let entry = *budget;
        match self.revised(seen.as_ref(), budget) {
            Ok((receipt, changes, known)) => {
                *seen = Some(receipt);
                changes.into_iter().for_each(each);
                Ok(known)
            }
            Err(refusal) => {
                if !budget.faults().has(Fault::RefusalMutates) {
                    *budget = entry;
                }
                Err(refusal)
            }
        }
    }
}
