//! A tile layer as a rigid step meets it: boxes whose covered sides, corners
//! and outline are read from the eight cells around each.

use crate::part::{Solid, Tile, Turn};
use crate::{
    cells, check, round, tally, Accepted, Binding, Budget, Cells, Change, Charge, Fault, Faults,
    Part, PartGeometry, RigidSource, SourceError, SourceMotion, Window,
};
use exact_game_core::data::Shared;
use exact_game_core::math::Vec3;
use exact_game_core::{Data, Entity};
use exact_game_tiles::{Cell, Layer, CHUNK, HALF_DEPTH, ONE_WAY, SOLID};

/// The least and the greatest cell on an axis that binary32 holds: the four
/// grid lines about one, from a cell before it to a cell past its far side,
/// are whole numbers to 2^24 in size, each its own binary32 number. A cell
/// further out has a line that rounds onto the next.
const HELD: [i32; 2] = [-(1 << 24) + 1, (1 << 24) - 2];

/// What a cell is to a body: nothing, a solid or a platform.
fn kind(cell: Cell) -> u8 {
    match cell.flags & ONE_WAY != 0 {
        true => ONE_WAY,
        false => cell.flags & SOLID,
    }
}

/// The four grid lines about a cell on one axis, each rounded once: the line
/// a cell before it, its two sides, and the line a cell past its far side.
fn lines(i: i32, faults: Faults) -> [f32; 4] {
    [-1, 0, 1, 2].map(|step| {
        let line = round::nearest((i64::from(i) + step) as f64, faults);
        line.expect("a whole number below 2^32 is finite in binary32")
    })
}

/// Whether binary32 holds a cell: on each axis its sides and the lines a
/// cell beyond them, which its outline names, are four numbers in order.
fn representable(cell: [i32; 2], faults: Faults) -> bool {
    let apart = |i: &i32| lines(*i, faults).windows(2).all(|l| l[0] < l[1]);
    cell.iter().all(apart)
}

/// The cell's part, read from it and the eight around it; none where it is
/// empty.
///
/// A solid's side is open unless a solid covers it; a platform has its top
/// alone, open unless a solid stands on it. An edge along Z keeps a normal
/// where both its faces are open and nothing goes on past it: no solid
/// diagonally beyond, and at a top corner no solid or platform beside, whose
/// top carries the surface on. The outline follows the same reading: past the
/// end of a side it climbs a solid diagonally ahead, runs on along a cell
/// that continues it, and otherwise rounds the cell's own corner, or for a
/// platform ends free. A solid's side beside a platform stays open, a wall
/// to what is under the platform; at its top end, where the platform's top
/// carries the solid's on, its outline runs straight on and rounds nothing.
pub(crate) fn tile(layer: &Layer, [x, y]: [i32; 2], faults: Faults) -> Option<PartGeometry> {
    let own = kind(layer.get([x, y]));
    if own == 0 {
        return None;
    }
    let at = |dx: i32, dy: i32| match (x.checked_add(dx), y.checked_add(dy)) {
        (Some(x), Some(y)) => kind(layer.get([x, y])),
        _ => 0,
    };
    let block = [-1, 0, 1].map(|dx| [-1, 0, 1].map(|dy| at(dx, dy)));
    let k = |dx: i32, dy: i32| block[(dx + 1) as usize][(dy + 1) as usize];
    let solid = |dx: i32, dy: i32| k(dx, dy) == SOLID;
    let one_way = own == ONE_WAY;
    let sides = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    let mut open = match one_way {
        true => u8::from(!solid(0, 1)) << 3,
        false => (0..4).fold(0b11_0000, |open, f| {
            open | u8::from(!solid(sides[f].0, sides[f].1)) << f
        }),
    };
    let caught = faults.has(Fault::LedgeCatches);
    let ledge = (0..2).fold(0u8, |bits, f| {
        bits | u8::from(!one_way && !caught && k(sides[f].0, 0) == ONE_WAY) << f
    });
    let mut corners = 0u8;
    for c in 0..4u8 {
        let (sx, sy) = (i32::from(c & 1) * 2 - 1, i32::from(c >> 1) * 2 - 1);
        let faces = open >> (c & 1) & open >> (2 + (c >> 1)) & 1 == 1;
        let keeps = match (one_way, sy) {
            (true, 1) => open >> 3 & 1 == 1 && k(sx, 0) == 0 && !solid(sx, 1),
            (true, _) => false,
            (false, 1) => faces && k(sx, 0) == 0 && !solid(sx, 1),
            (false, _) => faces && !solid(sx, -1),
        };
        corners |= u8::from(keeps) << c;
    }
    // A side's direction, with its front on the left, and its front.
    let ways = [
        ([0, 1], [-1, 0]),
        ([0, -1], [1, 0]),
        ([-1, 0], [0, -1]),
        ([1, 0], [0, 1]),
    ];
    let turn = |face: usize, ahead: i32| {
        let (d, n) = ways[face];
        let (ax, ay) = (d[0] * ahead, d[1] * ahead);
        let beside = k(ax, ay);
        // A top runs on over a platform, and so does a side at the top it
        // shares with one.
        let shared = match face {
            3 => beside == ONE_WAY,
            _ => face < 2 && ay == 1 && ledge >> face & 1 == 1,
        };
        if solid(ax + n[0], ay + n[1]) {
            Turn::Concave
        } else if beside == SOLID || shared {
            Turn::Straight
        } else if one_way {
            Turn::Open
        } else {
            Turn::Convex
        }
    };
    // A side that is no surface has no outline to turn.
    let mut turns = [0, 1, 2, 3].map(|f| match open >> f & 1 {
        1 => [turn(f, -1), turn(f, 1)],
        _ => [Turn::Open; 2],
    });
    if faults.has(Fault::ExposureIgnored) {
        (open, corners) = (0b11_1111, 0b1111);
        turns = [[Turn::Convex; 2]; 4];
    }
    if faults.has(Fault::OutlineOpen) {
        turns = [[Turn::Open; 2]; 4];
    }
    let (xs, ys) = (lines(x, faults), lines(y, faults));
    Some(PartGeometry {
        solid: Solid::Tile(Tile {
            cell: [x, y],
            lo: [xs[1], ys[1], -HALF_DEPTH],
            hi: [xs[2], ys[2], HALF_DEPTH],
            around: [xs[0], xs[3], ys[0], ys[3]],
            open,
            corners,
            turns,
            one_way,
            ledge,
        }),
        shift: 0,
        faults,
    })
}

/// What a cell of a kind adds to a layer's tally: nothing where it is empty,
/// so a layer's tally is of its cells and not of the chunks it keeps.
fn mark(cell: [i32; 2], kind: u8) -> u64 {
    match kind {
        0 => 0,
        _ => tally::mark(cell, u32::from(kind)),
    }
}

/// The wrapping sum of the mark of each cell that is not empty, and how many
/// chunks were read for it: a number of a layer's kinds alone, which one
/// write moves by the marks it changes.
fn tallied(layer: &Layer) -> (u64, u64) {
    let (mut sum, mut chunks) = (0u64, 0);
    for (key, cells) in layer.chunk_map().iter() {
        chunks += 1;
        for (i, cell) in cells.iter().enumerate() {
            sum = sum.wrapping_add(mark(within(*key, i), kind(*cell)));
        }
    }
    (sum, chunks)
}

/// The cell at an index of a chunk.
fn within(key: [i32; 2], i: usize) -> [i32; 2] {
    [
        key[0] * CHUNK + i as i32 % CHUNK,
        key[1] * CHUNK + i as i32 / CHUNK,
    ]
}

/// Calls `each` with each cell whose kind differs between two layers, by
/// chunk and then by index, with the kind it had and has; and says how many
/// chunks it compared. Chunks on pages the two share are not read.
fn differing(was: &Layer, now: &Layer, all: bool, mut each: impl FnMut([i32; 2], u8, u8)) -> u64 {
    let (empty, mut compared) = ([Cell::EMPTY; 64], 0);
    let mut chunk = |key: [i32; 2]| {
        compared += 1;
        let before = was.chunk_map().get(&key).unwrap_or(&empty);
        let after = now.chunk_map().get(&key).unwrap_or(&empty);
        for i in 0..64 {
            let (a, b) = (kind(before[i]), kind(after[i]));
            if a != b {
                each(within(key, i), a, b);
            }
        }
    };
    match all {
        true => now.chunk_map().iter().for_each(|(key, _)| chunk(*key)),
        false => now.changes(was, &mut chunk),
    }
    compared
}

/// The saved record of the writes that changed what a layer's cells are to a
/// body: its game keeps one beside the layer, in the same save. Each cell is
/// recorded by an observation ([`TileWatch::observe`]), whatever call wrote
/// it; none can be added another way. It counts its writes from when it
/// began and keeps the tally of the layer it leads to, and a receipt holds
/// the count and the tally it accepted, so the record leads from any receipt
/// it has not been trimmed past to the layer as it is, through a refused
/// tick, a load and a restore. A revision checks that it does: the cells it
/// follows must move the receipt's tally to the record's, so a record begun
/// again, or one of another run, is refused whatever its count.
#[derive(Clone, Debug, Default, PartialEq, Data)]
#[data(name = "exact.tiles.rigid_edits")]
pub struct TileEdits {
    since: u64,
    through: u64,
    #[data(owned)]
    cells: Vec<[i32; 2]>,
}

impl TileEdits {
    /// The record of a layer as it is, with nothing pending. The default is
    /// an empty layer's.
    pub fn of(layer: &Layer) -> Self {
        TileEdits {
            since: 0,
            through: tallied(layer).0,
            cells: Vec::new(),
        }
    }

    /// How many writes it has recorded since it began.
    pub fn revision(&self) -> u64 {
        self.since + self.cells.len() as u64
    }

    /// How many writes it still holds.
    pub fn pending(&self) -> usize {
        self.cells.len()
    }

    /// Forgets the writes a receipt has accepted: the step that keeps the
    /// receipt calls it once its tick is accepted, and where several steps
    /// read the layer, with the oldest of their receipts.
    ///
    /// A write not settled stays in the record and in every save of it, and
    /// each tick's revision is charged its 8 bytes
    /// ([`crate::Charge::Retained`]): a record no step settles grows until a
    /// revision is refused for that charge ([`SourceError::Capacity`]).
    pub fn settle(&mut self, accepted: &TileReceipt) {
        let done = accepted.revision.saturating_sub(self.since);
        let done = done.min(self.cells.len() as u64);
        self.cells.drain(..done as usize);
        self.since += done;
    }
}

/// What a process keeps to see the writes to a layer: the layer as it last
/// observed it, sharing its pages. It is not saved; a new one follows a
/// loaded game.
#[derive(Default)]
pub struct TileWatch {
    last: Option<Layer>,
    at: u64,
    through: u64,
    compared: u64,
    tallied: u64,
}

impl TileWatch {
    /// Records in `edits` each cell whose kind changed since the last
    /// observation, found by comparing the pages written since then: a direct
    /// write is recorded as any other, and the work is that of the pages
    /// written. A game observes at each boundary before its step, and before
    /// it saves.
    ///
    /// Where the record is not the one this watch followed (after a load or a
    /// restore), nothing is added and the watch takes the layer as the
    /// record's, if the record's tally is the layer's: one that is not is
    /// refused ([`SourceError::Provenance`]), and the watch and the record
    /// stay as they were. A watch that has observed nothing has no pages to
    /// compare: its first observation tallies the layer, one read of each
    /// chunk the layer holds, in every build. That is a game's work when it
    /// loads, charged to no tick; no later observation and no revision reads
    /// the layer whole.
    pub fn observe(
        &mut self,
        owner: Entity,
        layer: &Layer,
        edits: &mut TileEdits,
    ) -> Result<(), SourceError> {
        self.observe_with(owner, layer, edits, Faults::NONE)
    }

    #[doc(hidden)]
    pub fn observe_with(
        &mut self,
        owner: Entity,
        layer: &Layer,
        edits: &mut TileEdits,
        faults: Faults,
    ) -> Result<(), SourceError> {
        let unproven = faults.has(Fault::UnprovenAccepted);
        if let Some(last) = &self.last {
            let (mut found, mut moved) = (Vec::new(), 0u64);
            self.compared += differing(last, layer, faults.has(Fault::ObserveAll), |cell, a, b| {
                found.push(cell);
                moved = moved
                    .wrapping_add(mark(cell, b))
                    .wrapping_sub(mark(cell, a));
            });
            let now = self.through.wrapping_add(moved);
            if self.at == edits.revision() && self.through == edits.through {
                edits.cells.extend(found);
                edits.through = now;
            } else if edits.through != now && !unproven {
                return Err(SourceError::Provenance { owner });
            }
        } else {
            let (sum, chunks) = tallied(layer);
            self.tallied += chunks;
            if sum != edits.through && !unproven {
                return Err(SourceError::Provenance { owner });
            }
        }
        self.last = Some(layer.clone());
        (self.at, self.through) = (edits.revision(), edits.through);
        Ok(())
    }

    /// How many chunks its observations have compared.
    #[doc(hidden)]
    pub fn compared(&self) -> u64 {
        self.compared
    }

    /// How many chunks it has read to tally a layer it had not observed.
    #[doc(hidden)]
    pub fn tallied(&self) -> u64 {
        self.tallied
    }

    /// Whether `edits` records every write to `layer`: it is the record last
    /// observed, and no page written since changes a cell's kind.
    fn holds(&self, layer: &Layer, edits: &TileEdits) -> bool {
        let followed = self.at == edits.revision() && self.through == edits.through;
        match &self.last {
            Some(last) if followed => {
                let mut same = true;
                differing(last, layer, false, |_, _, _| same = false);
                same
            }
            _ => false,
        }
    }
}

/// A layer as a step accepted it: its owner, the count of the writes it has
/// accepted and the layer's tally then, the least and the greatest cell that
/// has been a part since it was taken whole, and the layer, whose pages a
/// live receipt shares with the game's. A save writes its cells.
#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.tiles.rigid_receipt")]
pub struct TileReceipt {
    owner: Entity,
    revision: u64,
    through: u64,
    span: [[i32; 2]; 2],
    layer: Shared<Layer>,
}

/// What a saved receipt is in bytes, apart from its layer's chunks; what a
/// chunk is; and what a pending write is in its record.
const RECEIPT_BYTES: u128 = 44;
const CHUNK_BYTES: u128 = 200;
const WRITE_BYTES: u128 = 8;

/// The span of no cell: its least is past its greatest.
const NO_SPAN: [[i32; 2]; 2] = [[i32::MAX; 2], [i32::MIN; 2]];

/// A span grown to hold a cell.
fn grown([lo, hi]: [[i32; 2]; 2], cell: [i32; 2]) -> [[i32; 2]; 2] {
    [
        [lo[0].min(cell[0]), lo[1].min(cell[1])],
        [hi[0].max(cell[0]), hi[1].max(cell[1])],
    ]
}

impl TileReceipt {
    #[doc(hidden)]
    pub fn cells_with(&self, window: Window, faults: Faults) -> Result<Cells, SourceError> {
        check(window, self.owner)?;
        if window.min.z > HALF_DEPTH || window.max.z < -HALF_DEPTH {
            return Ok(Cells::EMPTY);
        }
        let open = faults.has(Fault::OpenFaces);
        // The sides of the cells binary32 holds are whole numbers, exact in it.
        let span = |lo: f32, hi: f32| {
            let (lo, hi) = (f64::from(lo), f64::from(hi));
            let first = match open {
                true => lo.floor(),
                false => lo.ceil() - 1.,
            };
            let last = match open {
                true => hi.ceil() - 1.,
                false => hi.floor(),
            };
            let (first, last) = (first.max(f64::from(HELD[0])), last.min(f64::from(HELD[1])));
            (first <= last).then_some([first as i32, last as i32])
        };
        let spans = (
            span(window.min.x, window.max.x),
            span(window.min.y, window.max.y),
        );
        Ok(match spans {
            (Some(x), Some(y)) => Cells {
                first: [x[0], y[0]],
                last: [x[1], y[1]],
            },
            _ => Cells::EMPTY,
        })
    }
}

impl Accepted for TileReceipt {
    fn owner(&self) -> Entity {
        self.owner
    }

    fn planar(&self) -> Result<(), SourceError> {
        Ok(())
    }

    fn cells(&self, window: Window) -> Result<Cells, SourceError> {
        self.cells_with(window, Faults::NONE)
    }

    fn extent(&self) -> Option<Window> {
        let [lo, hi] = self.span;
        let line = |i: i32, side: usize| lines(i, Faults::NONE)[side];
        (lo[0] <= hi[0]).then(|| Window {
            min: Vec3::new(line(lo[0], 1), line(lo[1], 1), -HALF_DEPTH),
            max: Vec3::new(line(hi[0], 2), line(hi[1], 2), HALF_DEPTH),
        })
    }

    fn list(
        &self,
        ranges: &[Cells],
        budget: &mut Budget,
        each: &mut dyn FnMut(Part, PartGeometry),
    ) -> Result<(), SourceError> {
        let faults = budget.faults();
        let mut listed = 0u32;
        let mut deliver = |each: &mut dyn FnMut(Part, PartGeometry)| {
            cells::merged(ranges, faults, |cell| {
                if let Some(mut part) = tile(&self.layer, cell, faults) {
                    if faults.has(Fault::VisitOrdinals) {
                        part.shift = listed * 16;
                    }
                    listed += 1;
                    each(Part::cell(cell), part);
                }
            })
        };
        if faults.has(Fault::DeliverThenFail) {
            deliver(each);
            return cells::admit(ranges, self.owner, budget);
        }
        if faults.has(Fault::LayerListed) {
            let read = self.layer.chunk_map().iter().map(|c| c.1.len() as u128);
            budget.charge(self.owner, Charge::Visits, read.sum())?;
        }
        cells::admit(ranges, self.owner, budget)?;
        deliver(each);
        Ok(())
    }

    fn part(&self, part: Part, budget: &mut Budget) -> Result<Option<PartGeometry>, SourceError> {
        budget.charge(self.owner, Charge::Visits, 1)?;
        Ok(tile(&self.layer, part.as_cell(), budget.faults()))
    }
}

/// A tile layer as a source of a rigid step: the layer, the saved record of
/// its writes, the watch that has observed it, how it stands among the
/// step's colliders, and its saved motion.
pub struct RigidTiles<'a> {
    pub layer: &'a Layer,
    pub edits: &'a TileEdits,
    pub watch: &'a TileWatch,
    pub binding: Binding,
    pub motion: SourceMotion,
}

impl RigidTiles<'_> {
    /// The receipt of the layer as it is and what differs from `seen`'s, or
    /// the refusal; nothing is written.
    fn revised(
        &self,
        seen: Option<&TileReceipt>,
        budget: &mut Budget,
    ) -> Result<(TileReceipt, Vec<Change>, bool), SourceError> {
        let (owner, faults, layer) = (self.binding.collider, budget.faults(), self.layer);
        let edits = self.edits;
        let unproven = faults.has(Fault::UnprovenAccepted);
        self.motion.admitted(owner, faults)?;
        if !unproven && !self.watch.holds(layer, edits) {
            return Err(SourceError::Provenance { owner });
        }
        let mut accepted = TileReceipt {
            owner,
            revision: edits.revision(),
            through: edits.through,
            span: NO_SPAN,
            layer: Shared::new(layer.clone()),
        };
        let (chunks, pending) = (layer.chunks() as u128, edits.cells.len() as u128);
        let retained = match faults.has(Fault::RetainedRows) {
            true => chunks + pending,
            false => RECEIPT_BYTES + chunks * CHUNK_BYTES + pending * WRITE_BYTES,
        };
        budget.charge(owner, Charge::Retained, retained)?;
        let collapsed = faults.has(Fault::CollapseAdmitted);
        let admitted = |cell: [i32; 2]| match representable(cell, faults) || collapsed {
            true => Ok(()),
            false => Err(SourceError::Unrepresentable {
                owner,
                part: Part::cell(cell),
            }),
        };
        let foreign = faults.has(Fault::ForeignKept);
        let Some(before) = seen.filter(|r| r.owner == owner || foreign) else {
            budget.charge(owner, Charge::Visits, chunks * 64)?;
            for (key, cells) in layer.chunk_map().iter() {
                for (i, _) in cells.iter().enumerate().filter(|c| kind(*c.1) != 0) {
                    admitted(within(*key, i))?;
                    accepted.span = grown(accepted.span, within(*key, i));
                }
            }
            return Ok((accepted, Vec::new(), false));
        };
        let from = before.revision.checked_sub(edits.since);
        let follow = match from.filter(|from| *from <= edits.cells.len() as u64) {
            Some(from) => &edits.cells[from as usize..],
            None if unproven => &edits.cells[..],
            None => return Err(SourceError::Provenance { owner }),
        };
        let reach: &[(i32, i32)] = match faults.has(Fault::FourNeighbours) {
            true => &[(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)],
            false => &[
                (-1, -1),
                (-1, 0),
                (-1, 1),
                (0, -1),
                (0, 0),
                (0, 1),
                (1, -1),
                (1, 0),
                (1, 1),
            ],
        };
        budget.charge(owner, Charge::Visits, follow.len() as u128 * 9)?;
        // The cells followed are all that differ: they move the tally the
        // receipt accepted to the record's.
        let mut written = follow.to_vec();
        written.sort_unstable();
        written.dedup();
        let moved = written.iter().fold(before.through, |sum, cell| {
            sum.wrapping_add(mark(*cell, kind(layer.get(*cell))))
                .wrapping_sub(mark(*cell, kind(before.layer.get(*cell))))
        });
        if moved != edits.through && !unproven {
            return Err(SourceError::Provenance { owner });
        }
        // The extent grows to hold each cell written that is now a part.
        let stale = faults.has(Fault::ExtentStale);
        let parts = written
            .iter()
            .filter(|c| kind(layer.get(**c)) != 0 && !stale);
        accepted.span = parts.fold(before.span, |span, cell| grown(span, *cell));
        let mut dirty: Vec<[i32; 2]> = Vec::with_capacity(follow.len() * reach.len());
        for [x, y] in follow {
            dirty.extend(
                reach
                    .iter()
                    .filter_map(|(dx, dy)| Some([x.checked_add(*dx)?, y.checked_add(*dy)?])),
            );
        }
        let whole_chunks = faults.has(Fault::ChunkForCell);
        if whole_chunks {
            let chunk = |c: &[i32; 2]| [c[0].div_euclid(CHUNK), c[1].div_euclid(CHUNK)];
            dirty = follow
                .iter()
                .flat_map(|c| (0..64).map(move |i| within(chunk(c), i)))
                .collect();
        }
        if faults.has(Fault::RescanOnRevise) {
            budget.charge(owner, Charge::Visits, chunks * 64)?;
            differing(&before.layer, layer, true, |cell, _, _| dirty.push(cell));
        }
        dirty.sort_unstable();
        dirty.dedup();
        let mut changes = Vec::new();
        for cell in dirty {
            let old = tile(&before.layer, cell, faults);
            let new = tile(layer, cell, faults);
            if new.is_some() {
                admitted(cell)?;
            }
            if old != new || (whole_chunks && new.is_some()) {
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

impl RigidSource for RigidTiles<'_> {
    type Receipt = TileReceipt;

    fn binding(&self) -> Binding {
        self.binding
    }

    fn motion(&self) -> SourceMotion {
        self.motion
    }

    fn revise(
        &self,
        seen: &mut Option<TileReceipt>,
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
