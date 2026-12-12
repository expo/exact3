//! What a tick asks the index, one request at a time or in batches.
#![allow(unexpected_cfgs)]

/// Refuses with the first message in a page's delivery and the second anywhere else. A
/// delivery's leaves out the float values: formatting them would link float formatting
/// into every page that holds a spatial index.
macro_rules! refuse {
    ($short:literal; $($long:tt)+) => {{
        #[cfg(any(
            exact_delivery_refusals,
            all(target_arch = "wasm32", not(debug_assertions))
        ))]
        panic!($short);
        #[cfg(not(any(
            exact_delivery_refusals,
            all(target_arch = "wasm32", not(debug_assertions))
        )))]
        panic!($($long)+);
    }};
}

use crate::index::{Entry, Index, Key};
use crate::members::{Item, Members};
use crate::near::Front;
use crate::search::{Fallback, Held, Jobs, Walk, SLACK};
use crate::shape::{
    axes, axis, ball, clip, finite, gap, magnitude, meet, root, unit, wide, widen, Aabb, Wide,
};
use crate::{Filter, Seed};
use exact_game_core::math::Vec3;
use exact_game_core::{Entity, World};
use std::cell::RefMut;

/// The index, brought up to the world's revision, for one tick's questions; and
/// the world, which a caller reads while it asks ([`View::reader`]).
///
/// # What a request may hold
///
/// Points, centres, origins and box corners are finite; radii are finite and at
/// least zero; a box's least corner is not past its greatest; a ray's direction is
/// finite and not zero, of any length. A greatest distance is a finite distance
/// of at least zero, or `None` for none. Anything else is refused by a panic that
/// names it and what to ask instead.
///
/// # What an answer holds
///
/// Every distance is compared in `f64` from the `f32` inputs: there the square
/// of any finite `f32` neither overflows nor underflows, the product of two is
/// exact, and addition, multiplication, division, comparison and the square
/// root give the same bits on arm64, x86-64 and wasm32. So distances that differ
/// by less than `f64` rounding compare equal, and are ordered by entity index;
/// every other comparison is the exact one. A `within` request first refuses a
/// box outside the `f32` box that holds its ball with a margin, a test that never
/// refuses one the `f64` test would keep. A distance or a point is returned
/// as `f32` only where it is one: a nearest entity or a hit farther than an
/// `f32` holds, which only a request with no greatest distance can find, is
/// refused by name.
///
/// # What a request costs
///
/// A request reads the coarse list whole, and the cells its request reaches
/// within the cells that hold boxes. It generates the keys of those cells only
/// while they number no more than the cells the grid holds; past that it walks
/// the cells the grid holds instead. So no request generates more keys than the
/// smaller of its own volume in cells and the cells the grid holds, or reaches
/// more than twice that many cells. Where the dense table is laid it finds a
/// cell by its coordinates, and passes one over by its slot alone when the
/// slot's masks name none of its filter's. In each cell it walks only the
/// entries on a layer its filter names, kept together by mask. A `nearest`
/// request does not walk a cell every box of which is farther than its `k`th
/// so far, passes over a box it walked in a neighbouring cell, and refuses a
/// box by its `f32` distance past its `k`th before taking its exact one.
///
/// What a view lends cannot write a component:
/// ```compile_fail
/// use exact_game_core::*;
/// fn write(v: &exact_game_spatial::View, e: Entity) {
///     v.reader().require_mut::<Transform>(e).0 = math::Pose::IDENTITY;
/// }
/// ```
/// ```
/// use exact_game_core::*;
/// fn read(v: &exact_game_spatial::View, e: Entity) {
///     let _ = v.reader().get::<Transform>(e);
/// }
/// ```
/// It cannot spawn:
/// ```compile_fail
/// fn spawn(v: &exact_game_spatial::View) { v.reader().spawn(()); }
/// ```
/// ```
/// fn spawn(w: &mut exact_game_core::World) { w.spawn(()); }
/// ```
/// It cannot read work history:
/// ```compile_fail
/// fn history(v: &exact_game_spatial::View) { exact_game_spatial::work(v.reader()); }
/// ```
/// ```
/// use exact_game_core::{World, engine::EngineKey};
/// fn history(w: &World, key: &EngineKey) { exact_game_spatial::work(w, key); }
/// ```
pub struct View<'a> {
    world: &'a World,
    pub(crate) index: &'a Index,
    /// The least and greatest cells that hold a box.
    pub(crate) occupied: Option<(Key, Key)>,
    /// Whether the dense table covers them, so a request reads its slots.
    pub(crate) dense: bool,
}

/// Entities whose box meets a ball.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Within {
    pub center: Vec3,
    pub radius: f32,
    pub filter: Filter,
}

/// Entities whose box meets a box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InBox {
    pub min: Vec3,
    pub max: Vec3,
    pub filter: Filter,
}

/// Up to `k` entities within `max` of a point; `None` for no greatest distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nearest {
    pub point: Vec3,
    pub max: Option<f32>,
    pub k: usize,
    pub filter: Filter,
}

/// The boxes a ray enters within `max` of its origin; `None` for no greatest
/// distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayRequest {
    pub origin: Vec3,
    pub direction: Vec3,
    pub max: Option<f32>,
    pub filter: Filter,
}

/// An entity, and the distance from the point asked about to its box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near {
    pub entity: Entity,
    pub distance: f32,
}

/// Where a ray enters an entity's box: the distance along the ray, the point, and
/// the normal of the face it enters through (zero for a ray that starts inside).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub entity: Entity,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Within {}
    impl Sealed for super::InBox {}
    impl Sealed for super::Nearest {}
    impl Sealed for super::RayRequest {}
}

/// A request whose candidates a view finds ([`View::candidates`]): the entities
/// whose boxes it touches.
pub trait Ask: sealed::Sealed + Sized {
    /// Which entities the request finds.
    #[doc(hidden)]
    fn filter(&self) -> Filter;
    /// Each request's candidates into the scratch's `found`, as its place and
    /// an entity's index, sorted, each once.
    #[doc(hidden)]
    fn touched(view: &View<'_>, requests: &[Self], s: &mut Scratch);
}

/// What a query works in, kept by the index between queries, so that a query
/// allocates nothing once these have grown to what its requests need. It is
/// never saved, hashed or compared.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct Scratch {
    pub(crate) jobs: Jobs,
    pub(crate) fallback: Vec<Fallback>,
    /// Each request's place and the index of an entry it found ([`pair`]).
    pub(crate) found: Vec<u64>,
    order: Order,
    pub(crate) fronts: Vec<Front>,
    /// Each open `nearest` request's cell and place, by cell.
    pub(crate) homes: Vec<(Key, u32)>,
    /// Each `within` or `in_box` request's box, outside which nothing meets it.
    reach: Vec<([f32; 3], [f32; 3])>,
    rays: Vec<First>,
    /// A batch's places, in the order its requests are walked ([`View::turns`]).
    turns: Vec<u64>,
    casts: Vec<(Wide, Wide, f64)>,
    hits: Vec<(f64, u32, Option<usize>)>,
}

/// What puts the entries a batch found in order: each request's together, by
/// counting, and then each request's alone by index; which costs a pass over
/// them and a sort of each request's few, not a sort of the batch's many.
#[derive(Clone, Default)]
struct Order {
    spare: Vec<u64>,
    ends: Vec<usize>,
}

/// Turns each request's count of pairs into where its pairs start, summing
/// them by `add`.
fn starts(ends: &mut [usize], add: impl Fn(usize, usize) -> usize) {
    let mut start = 0;
    for end in ends {
        (start, *end) = (add(start, *end), start);
    }
}

/// A request's place and an entry's index as one number, which orders as the
/// pair does.
pub(crate) fn pair(r: u32, i: u32) -> u64 {
    u64::from(r) << 32 | u64::from(i)
}

/// The request's place and the entry's index of a [`pair`].
pub(crate) fn split(pair: u64) -> (u32, u32) {
    ((pair >> 32) as u32, pair as u32)
}

impl Order {
    /// Sorts the pairs of request and index, and drops repeats.
    fn sort(&mut self, found: &mut Vec<u64>, requests: usize) {
        if requests == 1 {
            found.sort_unstable();
            return found.dedup();
        }
        let ends = &mut self.ends;
        ends.clear();
        ends.resize(requests, 0);
        found.iter().for_each(|&p| ends[split(p).0 as usize] += 1);
        starts(ends, |a, b| a + b);
        self.spare.clear();
        self.spare.resize(found.len(), 0);
        for &pair in found.iter() {
            let at = &mut ends[split(pair).0 as usize];
            self.spare[*at] = pair;
            *at += 1;
        }
        std::mem::swap(found, &mut self.spare);
        let mut start = 0;
        for &end in ends.iter() {
            found[start..end].sort_unstable();
            start = end;
        }
        found.dedup();
    }
}

/// Refuses a batch with a result for other than each request.
#[track_caller]
fn batch(requests: usize, results: usize) {
    assert_eq!(requests, results, "a batch has one result for each request");
}

/// The forms that return a list allocate it; each has a form that appends to
/// a list the caller keeps (`_into`), and a batch that fills one list the
/// caller keeps for each request (`_each`, which clears each first). With those
/// lists kept from query to query, a query allocates nothing once they and the
/// index's own scratch have grown.
impl<'a> View<'a> {
    pub(crate) fn new(world: &'a World, index: &'a Index) -> View<'a> {
        let occupied = index.bounds();
        let slot = |k: &Key| index.cells.slot(k).is_some();
        View {
            world,
            index,
            occupied,
            dense: occupied.is_some_and(|(lo, hi)| slot(&lo) && slot(&hi)),
        }
    }

    /// The world the view is of, to read while asking: a caller's own test of
    /// its candidates reads its components here.
    pub fn reader(&self) -> crate::Reader<'a> {
        crate::Reader(self.world)
    }

    /// A read-only snapshot of counted index work. Development builds only;
    /// delivery builds carry neither this accessor nor active counters.
    #[cfg(debug_assertions)]
    pub fn work(&self) -> crate::Work {
        let mut work = self.index.work.get();
        (work.crowded, work.crowded_cell) = self.index.crowded();
        work
    }

    /// The box the index holds for an entity, if it holds one.
    pub fn bounds(&self, entity: Entity) -> Option<Aabb> {
        let entry = self.index.entry(entity.index)?;
        (entry.entity == entity).then_some(entry.aabb)
    }

    /// The index's scratch, empty of any request a refused query left in it.
    fn scratch(&self) -> RefMut<'a, Scratch> {
        let mut s = self.index.scratch.borrow_mut();
        if self.index.seeded(Seed::FreshScratch) {
            *s = Scratch::default();
        }
        s.jobs.clear();
        s.fallback.clear();
        s
    }

    /// The entities whose boxes the request touches, in entity order, with no
    /// test of any shape within them: a box that meets the ball or the box, a
    /// box the ray enters within its greatest distance, or a box that can hold
    /// one of the `k` nearest shapes within it. That last is each box within
    /// `max` no farther from the point than the `k`th least distance from it to
    /// the farthest point of a box within `max`, so the `k` nearest of any shapes
    /// held within their boxes are among them.
    pub fn candidates<Q: Ask>(&self, request: &Q) -> Vec<Entity> {
        let mut out = Vec::new();
        self.candidates_into(request, &mut out);
        out
    }

    /// [`View::candidates`], appended to `out`.
    pub fn candidates_into<Q: Ask>(&self, request: &Q, out: &mut Vec<Entity>) {
        self.found(std::slice::from_ref(request), |_, e| out.push(e));
    }

    /// [`View::candidates`] for each request, into the result of the same place.
    /// Where the dense table is not laid, each cell is probed for once for the
    /// batch however many requests reach it; `nearest` requests in one cell
    /// look each cell of a ring up once for all of them.
    ///
    /// # Panics
    /// When there are not as many results as requests.
    pub fn candidates_each<Q: Ask>(&self, requests: &[Q], out: &mut [Vec<Entity>]) {
        batch(requests.len(), out.len());
        out.iter_mut().for_each(Vec::clear);
        self.found(requests, |r, e| out[r].push(e));
    }

    pub(crate) fn found<Q: Ask>(&self, requests: &[Q], mut each: impl FnMut(usize, Entity)) {
        let mut s = self.scratch();
        Q::touched(self, requests, &mut s);
        for &found in &s.found {
            let (r, i) = split(found);
            each(r as usize, self.entity(i));
        }
    }

    /// Entities whose box meets the ball, in entity order.
    pub fn within(&self, center: Vec3, radius: f32, filter: Filter) -> Vec<Entity> {
        let mut out = Vec::new();
        self.within_into(center, radius, filter, &mut out);
        out
    }

    /// [`View::within`], appended to `out`.
    pub fn within_into(&self, center: Vec3, radius: f32, filter: Filter, out: &mut Vec<Entity>) {
        let request = Within {
            center,
            radius,
            filter,
        };
        self.candidates_into(&request, out);
    }

    /// [`View::within`] for each request, into the result of the same place.
    pub fn within_each(&self, requests: &[Within], out: &mut [Vec<Entity>]) {
        self.boxes_each(requests, out, |q| q.center);
    }

    /// A batch of `within` or `in_box`. Where the dense table is laid, each
    /// request reads its own slots, so each is answered in turn and none waits
    /// in one list for the batch's order.
    fn boxes_each<Q: Ask>(&self, requests: &[Q], out: &mut [Vec<Entity>], at: fn(&Q) -> Vec3) {
        if !self.dense {
            return self.candidates_each(requests, out);
        }
        batch(requests.len(), out.len());
        let mut turns = std::mem::take(&mut self.scratch().turns);
        self.turns(requests.len(), &|r| wide(at(&requests[r])), &mut turns);
        for r in turns.iter().map(|&r| r as u32 as usize) {
            out[r].clear();
            self.candidates_into(&requests[r], &mut out[r]);
        }
        self.scratch().turns = turns;
    }

    /// Each request's place in a batch, in the order of the cell it starts in
    /// ([`Cells::order`]), so that a request reads the cells those just
    /// before it read; in place order where no dense table is laid, whose
    /// rounds put a batch's cells in order themselves.
    ///
    /// [`Cells::order`]: crate::cells::Cells::order
    pub(crate) fn turns(&self, n: usize, start: &dyn Fn(usize) -> Wide, turns: &mut Vec<u64>) {
        turns.clear();
        for r in 0..n {
            let p = start(r);
            let at = self.index.cells.order(&self.index.cells_of(p, p).0);
            turns.push((at.unwrap_or(0) as u64) << 32 | r as u64);
        }
        turns.sort_unstable();
    }

    /// Entities whose box meets the box from `min` to `max`, in entity order.
    pub fn in_box(&self, min: Vec3, max: Vec3, filter: Filter) -> Vec<Entity> {
        let mut out = Vec::new();
        self.in_box_into(min, max, filter, &mut out);
        out
    }

    /// [`View::in_box`], appended to `out`.
    pub fn in_box_into(&self, min: Vec3, max: Vec3, filter: Filter, out: &mut Vec<Entity>) {
        self.candidates_into(&InBox { min, max, filter }, out);
    }

    /// [`View::in_box`] for each request, into the result of the same place.
    pub fn in_box_each(&self, requests: &[InBox], out: &mut [Vec<Entity>]) {
        self.boxes_each(requests, out, |q| q.min);
    }

    /// Up to `k` entities whose box is within `max` of the point, nearest first:
    /// by the distance from the point to the box, then by entity index. A
    /// request keeps only its `k` best as it searches.
    pub fn nearest(&self, point: Vec3, max: Option<f32>, k: usize, filter: Filter) -> Vec<Near> {
        let mut out = Vec::new();
        self.nearest_into(point, max, k, filter, &mut out);
        out
    }

    /// [`View::nearest`], appended to `out`.
    pub fn nearest_into(
        &self,
        point: Vec3,
        max: Option<f32>,
        k: usize,
        filter: Filter,
        out: &mut Vec<Near>,
    ) {
        let request = Nearest {
            point,
            max,
            k,
            filter,
        };
        self.near(std::slice::from_ref(&request), |_, n| out.push(n));
    }

    /// [`View::nearest`] for each request, into the result of the same place.
    /// The requests whose points are in one cell search outward together, ring
    /// by ring, and each ring looks a cell up once for all of them.
    pub fn nearest_each(&self, requests: &[Nearest], out: &mut [Vec<Near>]) {
        batch(requests.len(), out.len());
        out.iter_mut().for_each(Vec::clear);
        self.near(requests, |r, n| out[r].push(n));
    }

    fn near(&self, requests: &[Nearest], mut each: impl FnMut(usize, Near)) {
        let mut s = self.scratch();
        self.search(requests, &mut s, true);
        for (r, (front, _request)) in s.fronts.iter_mut().zip(requests).enumerate() {
            front.chosen(|d, i| {
                let (entity, away) = (self.entity(i), root(d));
                let distance = away as f32;
                if !distance.is_finite() && self.checked() {
                    refuse!("{entity} is farther than an f32 holds; ask from a nearer point, or with a greatest distance";
                        "{entity} is {away} from the point {:?} a nearest query asks about, farther \
                         than an f32 holds; ask from a nearer point, or with a greatest distance",
                        _request.point);
                }
                each(r, Near { entity, distance });
            });
        }
    }

    /// Every box the ray enters within `max` of its origin, by distance along the
    /// ray, then by entity index. The direction need not be of length one.
    pub fn ray(&self, origin: Vec3, direction: Vec3, max: Option<f32>, filter: Filter) -> Vec<Hit> {
        let mut out = Vec::new();
        self.ray_into(origin, direction, max, filter, &mut out);
        out
    }

    /// [`View::ray`], appended to `out`.
    pub fn ray_into(
        &self,
        origin: Vec3,
        direction: Vec3,
        max: Option<f32>,
        filter: Filter,
        out: &mut Vec<Hit>,
    ) {
        let request = RayRequest {
            origin,
            direction,
            max,
            filter,
        };
        self.hits(std::slice::from_ref(&request), |_, h| out.push(h));
    }

    /// [`View::ray`] for each request, into the result of the same place. Where
    /// the dense table is not laid, each cell is probed for once for the batch,
    /// however many rays reach it.
    pub fn ray_each(&self, requests: &[RayRequest], out: &mut [Vec<Hit>]) {
        batch(requests.len(), out.len());
        out.iter_mut().for_each(Vec::clear);
        self.hits(requests, |r, h| out[r].push(h));
    }

    fn hits(&self, requests: &[RayRequest], mut each: impl FnMut(usize, Hit)) {
        let mut s = self.scratch();
        RayRequest::touched(self, requests, &mut s);
        let Scratch {
            found, casts, hits, ..
        } = &mut *s;
        for group in found.chunk_by(|a, b| split(*a).0 == split(*b).0) {
            let r = split(group[0]).0 as usize;
            let (o, d, max) = casts[r];
            hits.clear();
            hits.extend(group.iter().filter_map(|&found| {
                let i = split(found).1;
                let (lo, hi) = self.index.entry(i).expect("an entry").aabb.wide();
                clip(lo, hi, o, d, max).map(|(t, _, face)| (t, i, face))
            }));
            hits.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            hits.iter()
                .for_each(|&(t, i, face)| each(r, self.hit(i, o, d, t, face)));
        }
    }

    /// The first box the ray enters within `max` of its origin, as [`View::ray`]
    /// orders them. It stops at the first stretch of the ray past that box.
    pub fn ray_first(
        &self,
        origin: Vec3,
        direction: Vec3,
        max: Option<f32>,
        filter: Filter,
    ) -> Option<Hit> {
        let mut out = [None];
        let request = RayRequest {
            origin,
            direction,
            max,
            filter,
        };
        self.ray_first_each(&[request], &mut out);
        out[0]
    }

    /// [`View::ray_first`] for each request, into the result of the same place.
    /// The rays walk together, stretch by stretch, each stopping past its first
    /// box; where the dense table is not laid, each stretch probes for a cell
    /// once however many rays reach it.
    pub fn ray_first_each(&self, requests: &[RayRequest], out: &mut [Option<Hit>]) {
        batch(requests.len(), out.len());
        let ties = self.index.seeded(Seed::TiesByArrival);
        let mut s = self.scratch();
        let Scratch {
            jobs,
            fallback,
            rays,
            ..
        } = &mut *s;
        rays.clear();
        rays.extend(requests.iter().map(|q| {
            let (o, d, max) = self.cast(q);
            let walk = Walk::new(self, o, d, max);
            First {
                o,
                d,
                max,
                walk,
                best: None,
                budget: self.occupied(),
            }
        }));
        let consider = |ray: &mut First, item: &Item| {
            let (lo, hi, i) = (widen(item.min), widen(item.max), item.index);
            if let Some((t, _, face)) = clip(lo, hi, ray.o, ray.d, ray.max) {
                let better = ray
                    .best
                    .is_none_or(|(bt, bi, _)| t < bt || t == bt && i < bi && !ties);
                if better {
                    ray.best = Some((t, i, face));
                }
            }
        };
        let each = |ray: &mut First, cell: &Members, filter: &Filter| {
            self.walk(cell, filter, |items| {
                let kept = items.iter().filter(|item| self.kept(item, filter));
                kept.for_each(|item| consider(ray, item));
            });
        };
        if let Some(coarse) = self.coarse() {
            for (ray, q) in rays.iter_mut().zip(requests) {
                each(ray, coarse, &q.filter);
            }
        }
        while rays.iter().any(|ray| ray.walk.is_some()) {
            for (r, ray) in rays.iter_mut().enumerate() {
                let Some(walk) = &mut ray.walk else { continue };
                let past = ray.best.is_some_and(|(t, ..)| t < walk.start());
                if past || !walk.step(self, r as u32, &mut ray.budget, jobs, fallback) {
                    ray.walk = None;
                }
            }
            let mut visit = |_: &Key, r: u32, (cell, layers): Held| {
                let filter = &requests[r as usize].filter;
                if self.names(layers, filter) {
                    each(&mut rays[r as usize], cell, filter);
                }
            };
            self.fallback(fallback, &mut visit);
            fallback.clear();
            self.round(jobs, &mut visit);
        }
        for (ray, out) in rays.iter().zip(out) {
            *out = ray
                .best
                .map(|(t, i, face)| self.hit(i, ray.o, ray.d, t, face));
        }
    }

    pub(crate) fn entity(&self, i: u32) -> Entity {
        self.index.entry(i).expect("an index the grid holds").entity
    }

    /// Hands `each` the entries of each run of a cell whose mask the filter
    /// names (any, for a filter of every entity): so what the filter excludes
    /// costs a look at its run's mask and nothing for each of its entries. The
    /// caller tests each entry it is handed, and asks [`View::kept`] of those
    /// that pass. Under its seed, every run is handed, and `kept` refuses by
    /// layer what the filter does not name.
    #[inline]
    pub(crate) fn walk<'c>(
        &self,
        cell: &'c Members,
        filter: &Filter,
        mut each: impl FnMut(&'c [Item]),
    ) {
        for run in &cell.runs {
            self.index.count(|c| c.runs += 1);
            if self.names(run.mask, filter) {
                self.index.count(|c| c.entries += run.items.len() as u64);
                each(&run.items);
            }
        }
    }

    /// Whether a cell whose runs' masks are `layers` may hold an entry the
    /// filter finds, as [`View::walk`] reads its runs.
    #[inline]
    pub(crate) fn names(&self, layers: u32, filter: &Filter) -> bool {
        let every = filter.every && !self.index.seeded(Seed::AllByMask);
        every
            || layers & filter.layers != 0
            || self.index.seeded(Seed::FilterIgnored)
            || self.index.seeded(Seed::FilterAfterVisit)
    }

    /// Whether an entry of a run the filter names is not the one it leaves out;
    /// and, under its seed, is on a layer the filter names.
    #[inline]
    pub(crate) fn kept(&self, item: &Item, filter: &Filter) -> bool {
        let named = |e: &Entry| filter.every || e.layers & filter.layers != 0;
        (!self.index.seeded(Seed::FilterAfterVisit)
            || self.index.entry(item.index).is_some_and(named))
            && filter
                .except
                .is_none_or(|e| e.index != item.index || self.entity(e.index) != e)
    }

    /// Whether distances are squared in `f32`, under its seed.
    pub(crate) fn narrow(&self) -> bool {
        self.index.seeded(Seed::Narrow32)
    }

    /// A ray's origin, unit direction and greatest distance, after checking it.
    #[track_caller]
    fn cast(&self, q: &RayRequest) -> (Wide, Wide, f64) {
        self.point("a ray's origin", q.origin);
        self.point("a ray's direction", q.direction);
        let max = self.greatest("a ray's greatest distance", q.max);
        let d = match self.index.seeded(Seed::Unit32) {
            true => Some(wide(q.direction.normalize_or_zero())).filter(|d| magnitude(*d) > 0.0),
            false => unit(q.direction),
        };
        let d = d.unwrap_or_else(|| panic!("a ray's direction is zero; give it a direction"));
        (wide(q.origin), d, max)
    }

    fn hit(&self, i: u32, o: Wide, d: Wide, t: f64, face: Option<usize>) -> Hit {
        let entity = self.entity(i);
        let at = axes(|a| (o[a] + d[a] * t) as f32);
        let (distance, point) = (t as f32, Vec3::new(at[0], at[1], at[2]));
        assert!(
            distance.is_finite() && finite(point) || !self.checked(),
            "a ray hits {entity} {t} along it, farther than an f32 holds; cast it from a \
             nearer origin, or with a greatest distance"
        );
        let flipped = self.index.seeded(Seed::NormalInward);
        let normal = face.map_or(Vec3::ZERO, |i| {
            let sign = if (d[i] > 0.0) != flipped { -1.0 } else { 1.0 };
            [Vec3::X, Vec3::Y, Vec3::Z][i] * sign
        });
        Hit {
            entity,
            distance,
            point,
            normal,
        }
    }

    fn checked(&self) -> bool {
        !self.index.seeded(Seed::Unchecked)
    }

    #[track_caller]
    pub(crate) fn point(&self, what: &str, v: Vec3) {
        if self.checked() && !finite(v) {
            refuse!("{what} is not finite; ask with every coordinate finite";
                "{what} is {v:?}; ask with every coordinate finite");
        }
    }

    #[track_caller]
    pub(crate) fn distance(&self, what: &str, x: f32) {
        if self.checked() && !(x.is_finite() && x >= 0.0) {
            refuse!("{what} is below zero or not finite; ask with a finite distance of at least zero";
                "{what} is {x}; ask with a finite distance of at least zero");
        }
    }

    /// A greatest distance in `f64`, infinite for none, after checking it.
    #[track_caller]
    pub(crate) fn greatest(&self, what: &str, max: Option<f32>) -> f64 {
        let Some(max) = max else {
            return f64::INFINITY;
        };
        if self.checked() && !(max.is_finite() && max >= 0.0) {
            refuse!("{what} is below zero or not finite; give a finite distance of at least zero, or `None` for none";
                "{what} is {max}; give a finite distance of at least zero, or `None` for none");
        }
        f64::from(max)
    }

    /// The entries of the fallback's cells, of the coarse list and of the cells
    /// the jobs reach that are on a layer each request's filter names and that
    /// `test` takes for it, into `found`, sorted, each once.
    fn gather<Q: Ask>(
        &self,
        (jobs, fallback, found, order): Parts,
        requests: &[Q],
        test: impl Fn(usize, &Item) -> bool,
    ) {
        found.clear();
        let mut keep = |_: &Key, r: u32, (cell, layers): Held| {
            let filter = requests[r as usize].filter();
            if !self.names(layers, &filter) {
                return;
            }
            self.walk(cell, &filter, |items| {
                for item in items {
                    if test(r as usize, item) && self.kept(item, &filter) {
                        found.push(pair(r, item.index));
                    }
                }
            });
        };
        self.fallback(fallback, &mut keep);
        fallback.clear();
        if let Some(coarse) = self.coarse() {
            for r in 0..requests.len() as u32 {
                keep(&[0; 3], r, (coarse, u32::MAX));
            }
        }
        self.round(jobs, &mut keep);
        order.sort(found, requests.len());
    }
}

/// The scratch a gather works in.
type Parts<'s> = (
    &'s mut Jobs,
    &'s mut Vec<Fallback>,
    &'s mut Vec<u64>,
    &'s mut Order,
);

impl Ask for Within {
    fn filter(&self) -> Filter {
        self.filter
    }
    fn touched(view: &View<'_>, requests: &[Within], s: &mut Scratch) {
        s.reach.clear();
        for (r, q) in requests.iter().enumerate() {
            view.point("a within query's center", q.center);
            view.distance("a within query's radius", q.radius);
            let (c, radius) = (wide(q.center), f64::from(q.radius));
            let slack = (magnitude(c) + radius) * SLACK;
            let lo = axes(|i| c[i] - radius - slack);
            let hi = axes(|i| c[i] + radius + slack);
            let cells = view.index.cells_of(lo, hi);
            view.range(r as u32, cells, &mut s.jobs, &mut s.fallback);
            s.reach
                .push(ball(c, radius, view.index.seeded(Seed::TightBall)));
        }
        let narrow = view.narrow();
        let reach = &s.reach;
        let parts = (&mut s.jobs, &mut s.fallback, &mut s.found, &mut s.order);
        view.gather(parts, requests, |r, item| {
            let (q, (lo, hi)) = (&requests[r], &reach[r]);
            let bound = match narrow {
                true => f64::from(q.radius * q.radius),
                false => f64::from(q.radius) * f64::from(q.radius),
            };
            meet(&item.min, &item.max, (lo, hi))
                && gap(&item.min, &item.max, wide(q.center), narrow) <= bound
        });
    }
}

impl Ask for InBox {
    fn filter(&self) -> Filter {
        self.filter
    }
    fn touched(view: &View<'_>, requests: &[InBox], s: &mut Scratch) {
        s.reach.clear();
        for (r, q) in requests.iter().enumerate() {
            view.point("an in_box query's min", q.min);
            view.point("an in_box query's max", q.max);
            let ordered = (0..3).all(|i| axis(q.min, i) <= axis(q.max, i));
            if view.checked() && !ordered {
                refuse!("an in_box query's min is past its max on an axis; give the least corner first";
                    "an in_box query's min {:?} is past its max {:?} on an axis; give the least corner first",
                    q.min,
                    q.max);
            }
            let cells = view.index.cells_of(wide(q.min), wide(q.max));
            view.range(r as u32, cells, &mut s.jobs, &mut s.fallback);
            let corner = |v: Vec3| [v.x, v.y, v.z];
            s.reach.push((corner(q.min), corner(q.max)));
        }
        let reach = &s.reach;
        let parts = (&mut s.jobs, &mut s.fallback, &mut s.found, &mut s.order);
        view.gather(parts, requests, |r, item| {
            meet(&item.min, &item.max, (&reach[r].0, &reach[r].1))
        });
    }
}

impl Ask for RayRequest {
    fn filter(&self) -> Filter {
        self.filter
    }
    fn touched(view: &View<'_>, requests: &[RayRequest], s: &mut Scratch) {
        s.casts.clear();
        s.casts.extend(requests.iter().map(|q| view.cast(q)));
        let casts = &s.casts;
        view.turns(casts.len(), &|r| casts[r].0, &mut s.turns);
        for &r in &s.turns {
            let (r, (o, d, max)) = (r as u32 as usize, s.casts[r as u32 as usize]);
            let mut budget = view.occupied();
            if view.index.seeded(Seed::QueryScansAll) {
                s.fallback.push((r as u32, None, None));
            } else if let Some(mut walk) = Walk::new(view, o, d, max) {
                while walk.step(view, r as u32, &mut budget, &mut s.jobs, &mut s.fallback) {}
            }
        }
        let casts = &s.casts;
        let parts = (&mut s.jobs, &mut s.fallback, &mut s.found, &mut s.order);
        view.gather(parts, requests, |r, item| {
            let (o, d, max) = casts[r];
            clip(widen(item.min), widen(item.max), o, d, max).is_some()
        });
    }
}

impl Ask for Nearest {
    fn filter(&self) -> Filter {
        self.filter
    }
    fn touched(view: &View<'_>, requests: &[Nearest], s: &mut Scratch) {
        view.search(requests, s, false);
        s.found.clear();
        for (q, (front, request)) in s.fronts.iter().zip(requests).enumerate() {
            if request.k == 0 && !view.index.seeded(Seed::EmptyBound) {
                continue;
            }
            front.candidates(|i| s.found.push(pair(q as u32, i)));
        }
        s.order.sort(&mut s.found, requests.len());
    }
}

/// One `ray_first` request's walk: the ray, the walk left, the first box found,
/// and the keys it may still generate.
#[derive(Clone)]
struct First {
    o: Wide,
    d: Wide,
    max: f64,
    walk: Option<Walk>,
    best: Option<(f64, u32, Option<usize>)>,
    budget: u64,
}

#[cfg(test)]
mod tests {
    /// Where each request's pairs start, for counts that sum past `u32::MAX`
    /// and that each fit: 2^32 pairs in all, none of them made.
    fn starts(add: fn(usize, usize) -> usize) -> Result<(), String> {
        let mut ends = [u64::from(u32::MAX), 1, 0, 2].map(|n| n as usize);
        let done = std::panic::catch_unwind(move || {
            super::starts(&mut ends, add);
            ends
        });
        let found = done.map_err(|_| "the sum of the counts overflowed".to_string())?;
        let want = [0, u32::MAX as usize, 1 << 32, 1 << 32];
        match found == want {
            true => Ok(()),
            false => Err(format!("the starts are {found:?}, not {want:?}")),
        }
    }

    #[test]
    fn a_batch_orders_past_u32_pairs() {
        starts(|a, b| a + b).unwrap();
    }

    #[test]
    fn seeded_a_u32_sum_is_refused() {
        let refused = starts(|a, b| (a as u32 + b as u32) as usize);
        assert_eq!(refused.unwrap_err(), "the sum of the counts overflowed");
    }
}
