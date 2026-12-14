//! The search for what is nearest a point: each request walks out from its
//! point's cell ring by ring, together with the others of its batch, until no
//! box past the ring can be nearer than what it holds.

use crate::index::Key;
use crate::members::{Item, Members};
use crate::query::{Nearest, Scratch, View};
use crate::search::{apart, cube, within, Fallback, Held, SLACK};
use crate::shape::{axes, gap, reach, wide, Wide};
use crate::{Filter, Seed};
use std::collections::BinaryHeap;

/// What [`View::walked`] reads of a request: its cell, the ring it reads,
/// whether it walks a fallback, its point and its limit.
type Now = (Key, i64, bool, Wide, f64);

/// A box a `nearest` request keeps: the bits of the square of its distance,
/// which order as the distances do, what breaks a tie, and its index, from
/// the highest bits down, so one comparison orders two.
type Pick = u128;

/// One nearest request's search: its point and the cell it is in, the last
/// ring read, and what it keeps. For `nearest` that is the `k` best boxes so
/// far, by the square of their distance and then by index, in order, the worst
/// last. For candidates it is every box within the greatest distance, with the
/// square of its distance, and the `k` least distances to the farthest point of
/// a box.
#[derive(Clone, Default)]
pub(crate) struct Front {
    p: Wide,
    c: Key,
    read: i64,
    max: f64,
    /// What a box must be within to be offered to the selection: the greatest
    /// distance, and once there are `k` kept, the `k`th's; squared.
    limit: f64,
    /// The point in `f32`, and the limit in `f32` past which no box's `f32`
    /// distance is within the limit ([`roomy`]).
    q: [f32; 3],
    near: f32,
    k: usize,
    best: Vec<Pick>,
    arrived: u32,
    far: BinaryHeap<u64>,
    found: Vec<(u32, f64)>,
    open: bool,
    last: bool,
}

/// How a search keeps what it finds: the `k` best alone (`select`), or every
/// candidate; under seeds, every box before it cuts to `k`, ties by arrival,
/// the candidates bounded by the nearest points of boxes, and an exact
/// distance for every box walked.
#[derive(Clone, Copy)]
struct Keep {
    select: bool,
    cut: bool,
    ties: bool,
    by_near: bool,
    exact: bool,
}

impl Front {
    /// What a box must be within to be kept: the greatest distance, and the
    /// `k`th least distance to the nearest point of a box kept (for `nearest`)
    /// or to the farthest point of a box within it (for candidates); squared.
    fn bound(&self, select: bool, cut: bool) -> f64 {
        let kth = match select {
            true if !cut => None,
            true => self.worst().map(|w| (w >> 64) as u64),
            false => (self.far.len() == self.k).then(|| *self.far.peek().expect("k of them")),
        };
        self.max.min(kth.map_or(f64::INFINITY, f64::from_bits))
    }

    /// The `k`th best kept, once there are `k`.
    fn worst(&self) -> Option<Pick> {
        (self.best.len() == self.k).then(|| *self.best.last().expect("k of them"))
    }

    /// Offers each box of a run to the selection or the candidates, and says
    /// how many exact distances it took. The selection passes over a box it
    /// walked in a neighbouring cell (`gone`, the sides walked), refuses one
    /// whose `f32` distance is past the `k`th kept, and then one whose exact
    /// distance is, before anything else is asked of it or anything moves.
    #[inline]
    fn scan(
        &mut self,
        items: &[Item],
        narrow: bool,
        keep: Keep,
        (admit, gone): (impl Fn(&Self, &Item) -> bool, impl Fn() -> u8),
    ) -> u64 {
        let p = self.p;
        let mut exact = 0;
        if keep.select {
            let (q, mut walked) = (self.q, None);
            for item in items {
                if item.sides != 0 && item.sides & *walked.get_or_insert_with(&gone) != 0 {
                    continue;
                }
                let g = |i: usize| (item.min[i] - q[i]).max(q[i] - item.max[i]).max(0.0);
                let (x, y, z) = (g(0), g(1), g(2));
                if x * x + y * y + z * z > self.near && !keep.exact {
                    continue;
                }
                exact += 1;
                let near = gap(&item.min, &item.max, p, narrow);
                if near <= self.limit && admit(self, item) {
                    self.choose(item, near, keep);
                }
            }
            return exact;
        }
        for item in items {
            let (near, far) = reach(&item.min, &item.max, p, narrow);
            if near <= self.max && admit(self, item) {
                self.collect(item.index, (near, far), keep);
            }
        }
        exact
    }

    /// Only a box in several cells can arrive twice. Reject repeats before
    /// shifting worse picks down as we find the insertion point.
    fn choose(&mut self, item: &Item, near: f64, keep: Keep) {
        let i = item.index;
        let tie = if keep.ties { self.arrived } else { i };
        self.arrived += 1;
        let pick = u128::from(near.to_bits()) << 64 | u128::from(tie) << 32 | u128::from(i);
        // An earlier copy has the same pick, so only the suffix we would
        // shift can precede it in a backward scan. The seeds can change
        // the tie key or leave the selection unsorted.
        if item.spread()
            && self
                .best
                .iter()
                .rev()
                .take_while(|&&b| !keep.cut || keep.ties || b >= pick)
                .any(|&b| b as u32 == i)
        {
            return;
        }
        if !keep.cut {
            return self.best.push(pick);
        }
        let mut at = self.best.len();
        if at == self.k {
            at -= 1;
            if pick >= self.best[at] {
                return;
            }
        } else {
            self.best.push(pick);
        }
        while at > 0 && self.best[at - 1] > pick {
            self.best[at] = self.best[at - 1];
            at -= 1;
        }
        self.best[at] = pick;
        if let Some(worst) = self.worst() {
            self.limit = self.max.min(f64::from_bits((worst >> 64) as u64));
            self.near = roomy(self.limit);
        }
    }

    /// Keeps a box within the greatest distance as a candidate, and its
    /// farthest point's distance among the `k` least.
    fn collect(&mut self, i: u32, (near, far): (f64, f64), keep: Keep) {
        self.found.push((i, near));
        self.far
            .push(if keep.by_near { near } else { far }.to_bits());
        if self.far.len() > self.k {
            self.far.pop();
        }
    }

    /// Hands `each` the `k` best, nearest first, with the squares of their
    /// distances, and empties the selection, keeping its storage.
    pub fn chosen(&mut self, mut each: impl FnMut(f64, u32)) {
        let best = self.best.iter().take(self.k);
        best.for_each(|&pick| each(f64::from_bits((pick >> 64) as u64), pick as u32));
        self.best.clear();
    }

    /// Hands `each` the index of every candidate within the bound.
    pub fn candidates(&self, mut each: impl FnMut(u32)) {
        let bound = self.bound(false, true);
        for &(i, d) in &self.found {
            if d <= bound {
                each(i);
            }
        }
    }
}

/// The `f32` bound for a square of a distance `limit`: no box whose exact
/// square is within `limit` has an `f32` square past it.
///
/// The `f32` square is three differences of `f32` values, each rounded once,
/// squared and summed, so five roundings of 2^-24 each, and below 2^-126 a
/// rounding of at most 2^-150 more; or it overflows to infinity, which only a
/// gap past 2^64 does, past any finite `f32` bound. The exact one is within
/// 2^-50 of the real square. So a bound 2^-18 above `limit` and 2^-140 more,
/// rounded up, holds every such box; and one past what an `f32` holds is
/// infinite, and refuses nothing.
fn roomy(limit: f64) -> f32 {
    let wide = limit * (1.0 + 1.0 / (1u64 << 18) as f64) + 2f64.powi(-140);
    (wide as f32).next_up()
}

impl View<'_> {
    /// Whether a request takes an entry it found in the cell of `key`: one not
    /// left out by its filter; and, for a candidate in several cells, found in
    /// the one it is taken at, the least of those the ring that reaches it
    /// reaches (or, in a fallback, its least cell), so that it is taken once.
    /// The selection takes such a box wherever it is first found, and refuses
    /// it again ([`Front::choose`]).
    fn admits(&self, item: &Item, key: &Key, front: &Front, filter: &Filter, select: bool) -> bool {
        if !self.kept(item, filter) {
            return false;
        }
        if !item.spread() || select {
            return true;
        }
        let entry = self.index.entry(item.index).expect("an entry");
        let (lo, hi) = entry.span.expect("a spread box is in cells");
        let reached = cube(front.c, front.read).0;
        let least = match front.last {
            true => lo,
            false => axes(|a| lo[a].max(reached[a])),
        };
        apart(front.c, (lo, hi)) >= front.read && *key == least
    }

    /// Whether every box held in the cell of `key` is farther from the
    /// request's point than its limit where it is in that cell, so the cell
    /// need not be walked: a box in other cells too is walked in the one
    /// nearest the point, or is past the limit there as well.
    ///
    /// The part of a box in a cell has its corners within the cell's faces,
    /// `floor(x / size)` in `f64`, widened by 2^-52 of their magnitude, and the
    /// faces widened by 2^-40 of the magnitudes hold it many times over. Its
    /// distance is at least theirs, and the gap test computes either within
    /// 2^-50 of the real one where the squares are past 10^-270, where no
    /// rounding is but relative; so a bound 2^-40 below the faces' distance
    /// that is past the limit, and past 10^-270, is past every such box's.
    fn beyond(&self, key: &Key, p: Wide, limit: f64) -> bool {
        if self.index.seeded(Seed::Unpruned) || self.index.seeded(Seed::QueryScansAll) {
            return false;
        }
        let size = f64::from(self.index.size);
        let gap = |i: usize| {
            let lo = f64::from(key[i]) * size;
            let margin = (lo.abs() + size + p[i].abs()) * SLACK;
            let (lo, hi) = (lo - margin, lo + size + margin);
            (lo - p[i]).max(p[i] - hi).max(0.0)
        };
        let (x, y, z) = (gap(0), gap(1), gap(2));
        let bound = (x * x + y * y + z * z) * (1.0 - SLACK);
        bound > limit && bound > 1e-270
    }

    /// Which of the six neighbours of the cell of `key` a request walked
    /// before it, as [`sides`] numbers them: each in a ring before the one it
    /// reads, or below it in the same ring, which [`View::ring`] hands out
    /// first (not in a fallback, which walks in any order); and within its
    /// limit now, so within it then. A box there too was offered there, and is
    /// kept or refused for good.
    ///
    /// [`sides`]: crate::members::sides
    fn walked(&self, key: &Key, (c, read, last, p, limit): Now) -> u8 {
        let unread = self.index.seeded(Seed::SkipUnread);
        let mut walked = 0;
        for bit in 0..6 {
            let mut n = *key;
            n[bit / 2] += if bit % 2 == 0 { -1 } else { 1 };
            let ring = apart(c, (n, n));
            let before = ring < read || ring == read && bit % 2 == 0 && !last;
            if unread || before && !self.beyond(&n, p, limit) {
                walked |= 1 << bit;
            }
        }
        walked
    }

    /// Walks a cell for a request: passed over when the slot's masks name
    /// none of its filter's, or, for the selection, when it is past its limit.
    fn visit(&self, key: &Key, front: &mut Front, q: &Nearest, (cell, layers): Held, keep: Keep) {
        if !self.names(layers, &q.filter) {
            return;
        }
        if keep.select && self.beyond(key, front.p, front.limit) {
            return self.index.count(|w| w.pruned += 1);
        }
        self.scan(key, front, q, cell, keep);
    }

    /// Offers every entry of a cell, or of the coarse list, on a layer the
    /// request's filter names to its front.
    fn scan(&self, key: &Key, front: &mut Front, q: &Nearest, cell: &Members, keep: Keep) {
        let (narrow, filter, mut exact) = (self.narrow(), &q.filter, 0);
        let now = (front.c, front.read, front.last, front.p, front.limit);
        let gone = || self.walked(key, now);
        self.walk(cell, filter, |items| {
            let admit =
                |front: &Front, item: &Item| self.admits(item, key, front, filter, keep.select);
            exact += front.scan(items, narrow, keep, (admit, &gone));
        });
        self.index.count(|w| {
            w.selected = w.selected.max(front.best.len() as u64);
            w.exact += exact;
        });
    }

    /// Searches outward from each request's point, keeping each request's `k`
    /// best (`select`) or its candidates, in the scratch's fronts. Requests
    /// whose points are in one cell search together, ring by ring, and each
    /// ring looks a cell up once for all of them.
    pub(crate) fn search(&self, requests: &[Nearest], s: &mut Scratch, select: bool) {
        let keep = Keep {
            select,
            cut: !self.index.seeded(Seed::CollectThenCut),
            ties: self.index.seeded(Seed::TiesByArrival),
            by_near: self.index.seeded(Seed::NearByNear),
            exact: self.index.seeded(Seed::ExactEach),
        };
        let (fallback, fronts, homes) = (&mut s.fallback, &mut s.fronts, &mut s.homes);
        if fronts.len() < requests.len() {
            fronts.resize_with(requests.len(), Front::default);
        }
        let fronts = &mut fronts[..requests.len()];
        homes.clear();
        for (q, (front, r)) in fronts.iter_mut().zip(requests).enumerate() {
            self.point("the point a nearest query asks about", r.point);
            let max = self.greatest("a nearest query's greatest distance", r.max);
            let p = wide(r.point);
            let c = axes(|i| self.index.cell(p[i]));
            front.best.clear();
            front.far.clear();
            front.found.clear();
            (front.p, front.c, front.max, front.k) = (p, c, max * max, r.k);
            let at = [r.point.x, r.point.y, r.point.z];
            (front.limit, front.near, front.q) = (front.max, roomy(front.max), at);
            (front.read, front.arrived) = (0, 0);
            (front.open, front.last) = (r.k > 0 && self.occupied.is_some(), false);
            if front.open {
                homes.push((c, q as u32));
            }
        }
        if let Some(coarse) = self.coarse() {
            let fronts = fronts.iter_mut().zip(requests).filter(|(_, q)| q.k > 0);
            for (front, q) in fronts {
                self.scan(&[0; 3], front, q, coarse, keep);
            }
        }
        if homes.iter().any(|h| h.0 != homes[0].0) {
            homes.sort_unstable();
        }
        for group in homes.chunk_by(|a, b| a.0 == b.0) {
            self.rings(group[0].0, group, fronts, requests, keep, fallback);
        }
        let mut visit = |key: &Key, q: u32, held: Held| {
            let q = q as usize;
            self.visit(key, &mut fronts[q], &requests[q], held, keep);
        };
        self.fallback(fallback, &mut visit);
        fallback.clear();
        for front in fronts.iter_mut() {
            if front.k == 0 && self.index.seeded(Seed::EmptyBound) {
                front.bound(keep.select, keep.cut);
            }
            if !keep.cut {
                front.best.sort_unstable();
                front.best.truncate(front.k);
            }
        }
    }

    /// The rings of one cell's requests, from the first that reaches a cell
    /// held, until each request's bound is nearer than the ring; or, past the
    /// cells the grid holds, a fallback of each request still open.
    fn rings(
        &self,
        c: Key,
        group: &[(Key, u32)],
        fronts: &mut [Front],
        qs: &[Nearest],
        keep: Keep,
        fallback: &mut Vec<Fallback>,
    ) {
        let size = f64::from(self.index.size);
        let b = self.occupied.expect("a grid that holds boxes");
        let (mut r, mut budget) = (apart(c, b), self.occupied());
        loop {
            // Every box not read has all its cells `r` or more cells from `c`,
            // so is more than `r - 1` cells, less rounding, from the point.
            let gone = ((r - 1) as f64 - 1.0 / 16_777_216.0).max(0.0) * size;
            let all = within(b, cube(c, r - 1)) == Some(b) && r > 0;
            let mut open = false;
            for &(_, q) in group {
                let front = &mut fronts[q as usize];
                let bound = front.bound(keep.select, keep.cut);
                let closed = self.index.seeded(Seed::ClosedBound) && gone * gone == bound;
                front.open &= !(all || gone * gone > bound || closed);
                front.read = r;
                open |= front.open;
            }
            if !open {
                return;
            }
            let n = self.ring_size(c, r);
            if self.index.seeded(Seed::QueryScansAll)
                || n > budget && !self.index.seeded(Seed::Unbudgeted)
            {
                for &(_, q) in group {
                    let front = &mut fronts[q as usize];
                    if front.open {
                        fallback.push((q, None, (r > 0).then(|| cube(c, r - 1))));
                        (front.last, front.open) = (true, false);
                    }
                }
                return;
            }
            budget = budget.saturating_sub(n);
            self.index.count(|w| w.keys += n);
            self.ring(c, r, |key| {
                let Some(held) = self.held(&key) else { return };
                for &(_, q) in group {
                    let (front, q) = (&mut fronts[q as usize], &qs[q as usize]);
                    if front.open {
                        self.visit(&key, front, q, held, keep);
                    }
                }
            });
            r += 1;
        }
    }
}
