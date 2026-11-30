//! Queries over the world's colliders: each asks the spatial index for the
//! colliders whose boxes its volume touches, and tests each exactly.

use crate::pair::{cast, check_ray, overlaps, swept, Found};
use crate::placed::{place, Placed, Shape};
use crate::refusal;
use crate::source::{Answer, Asking, Source};
use crate::wide::{outward, W};
use crate::{has, Collider, Seed, WorkCell};
use exact_game_core::data::{shared_sort_by_with, SortScratch};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{Entity, WorldPose};
use exact_game_spatial::{self as spatial, InBox, RayRequest, Reader, View};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

/// Which colliders a query finds: those on a layer the mask names, except one,
/// and sensors only where it asks for them. It is made by its constructors, so
/// what it can say may grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    layers: u32,
    except: Option<Entity>,
    sensors: bool,
    unlayered: bool,
}

impl Filter {
    /// Every collider on a layer but sensors (which [`Colliders::overlap`] finds
    /// anyway).
    pub const ALL: Filter = Filter {
        layers: u32::MAX,
        except: None,
        sensors: false,
        unlayered: false,
    };

    /// Every collider, sensors among them, whatever its layers, a collider on no
    /// layer too: for a search that applies a rule of its own to what it finds
    /// (a trigger pairs by `on` and `touches`).
    pub const EVERY: Filter = Filter {
        sensors: true,
        unlayered: true,
        ..Filter::ALL
    };

    /// The colliders on a layer the mask names.
    pub const fn layers(mask: u32) -> Filter {
        Filter {
            layers: mask,
            ..Filter::ALL
        }
    }

    /// The same filter, not finding `entity`.
    pub const fn except(self, entity: Entity) -> Filter {
        Filter {
            except: Some(entity),
            ..self
        }
    }

    /// The same filter, finding sensors too.
    pub const fn sensors(self) -> Filter {
        Filter {
            sensors: true,
            ..self
        }
    }

    /// Applies this query's identity, layer and sensor rules to additional geometry.
    pub fn allows(&self, entity: Entity, layers: u32, sensor: bool) -> bool {
        self.except != Some(entity)
            && (self.unlayered || layers & self.layers != 0)
            && (!sensor || self.sensors)
    }

    fn spatial(&self, seeds: u32) -> spatial::Filter {
        let layers = match has(seeds, Seed::LayersIgnored) {
            true => u32::MAX,
            false => self.layers,
        };
        let f = match self.unlayered && !has(seeds, Seed::LayersOfNone) {
            true => spatial::Filter::ALL,
            false => spatial::Filter::layers(layers),
        };
        self.except.map_or(f, |e| f.except(e))
    }
}

/// A ray: from an origin along a direction of any length but zero, to `max` from
/// the origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
    pub max: f32,
    pub filter: Filter,
}

/// A shape at a pose, for an overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probe {
    pub shape: Shape,
    pub pose: Pose,
    pub filter: Filter,
}

/// A shape at a pose moved along `motion`, for a sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cast {
    pub shape: Shape,
    pub pose: Pose,
    pub motion: Vec3,
    pub filter: Filter,
}

/// Where a ray or a sweep touches a collider ([`crate::Touch`]), and which. It
/// can gain fields (a part of a collider made of parts): read it by name, and
/// make one with [`Hit::new`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Hit {
    /// The part of a source it touched (a tile, a heightfield's cell, a
    /// triangle), or none for a collider.
    pub part: Option<crate::Part>,
    pub entity: Entity,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub depth: f32,
    /// Whether the distance is where the shapes touch, or only known clear
    /// ([`crate::Touch::exact`]).
    pub exact: bool,
}

impl Hit {
    /// A hit whose distance is exact.
    pub fn new(entity: Entity, distance: f32, point: Vec3, normal: Vec3, depth: f32) -> Hit {
        Hit {
            part: None,
            entity,
            distance,
            point,
            normal,
            depth,
            exact: true,
        }
    }

    /// Where a pure test found `entity`'s collider touched.
    pub fn of(entity: Entity, t: &crate::Touch) -> Hit {
        Hit {
            exact: t.exact,
            ..Hit::new(entity, t.distance, t.point, t.normal, t.depth)
        }
    }

    /// Orders by distance, entity, then part; a collider precedes the parts of
    /// a source of the same entity.
    pub fn order(&self, other: &Hit) -> Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then(self.entity.cmp(&other.entity))
            .then(self.part.cmp(&other.part))
    }
}

/// A collider an overlap found. It can gain fields, as [`Hit`] can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Overlap {
    pub entity: Entity,
}

impl Overlap {
    pub fn new(entity: Entity) -> Overlap {
        Overlap { entity }
    }
}

/// What the queries of a world keep between calls, in its capability, so that a
/// tick's queries allocate nothing of their own once these have grown: each
/// request's placed shape, motion and direction, the requests the index is
/// asked, and the candidates it gives back.
#[derive(Default)]
pub(crate) struct Scratch {
    dirs: Vec<W>,
    shapes: Vec<Placed>,
    motions: Vec<W>,
    slots: Vec<usize>,
    rays: Vec<RayRequest>,
    boxes: Vec<InBox>,
    pub(crate) found: Vec<Vec<Entity>>,
    pub(crate) sort: SortScratch,
    /// Each request the index was asked while a check records them, for one
    /// that tells this crate's allocations from the index's.
    #[cfg(debug_assertions)]
    pub(crate) asked: Vec<Asked>,
    #[cfg(debug_assertions)]
    pub(crate) recording: bool,
}

/// A request the index was asked.
#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
pub(crate) enum Asked {
    Ray(RayRequest),
    Box(InBox),
}

impl Scratch {
    /// Notes the requests about to be asked, while a check records them.
    fn note(&mut self, _rays: bool) {
        #[cfg(debug_assertions)]
        if self.recording {
            match _rays {
                true => self.asked.extend(self.rays.iter().map(|q| Asked::Ray(*q))),
                false => self.asked.extend(self.boxes.iter().map(|q| Asked::Box(*q))),
            }
        }
    }
}

/// The colliders of a world, with their extents current, for one tick's
/// questions.
///
/// Every answer is in a total order: a ray's and a sweep's hits by distance,
/// then by entity; an overlap's colliders by entity. A first hit is the first
/// of all of them. A batch answers each request as the request alone would be,
/// into the result of the same place, and asks the index for all its requests'
/// candidates at once, so each cell is looked up once however many reach it.
///
/// The forms that answer into a caller's lists (`_each`) clear each list and
/// fill it, so a list kept from tick to tick stops allocating once it has grown;
/// a single ray or sweep's first hit allocates nothing. The forms that return a
/// list allocate it.
///
/// # Panics
/// On a request that is not one (a ray's direction that is zero, a shape that
/// cannot be placed), naming it; and naming the entity, on a collider whose
/// shape cannot be placed at its world pose.
pub struct Colliders<'a> {
    view: View<'a>,
    sources: &'a [&'a dyn Source],
    /// How the sources answer: set by [`Colliders::with`] alone, so a page that
    /// shows no source links none of it.
    answer: Option<Answer>,
    steps: u32,
    scratch: Rc<RefCell<Scratch>>,
    #[cfg(debug_assertions)]
    seeds: u32,
    work: WorkCell,
}

impl<'a> Colliders<'a> {
    #[rustfmt::skip]
    pub(crate) fn new(view: View<'a>, steps: u32, scratch: Rc<RefCell<Scratch>>, _seeds: u32, work: WorkCell) -> Colliders<'a> {
        Colliders { view, sources: &[], answer: None, steps, scratch, #[cfg(debug_assertions)] seeds: _seeds, work }
    }

    /// The same colliders with `sources` beside them ([`crate::among`]).
    pub(crate) fn with(self, sources: &'a [&'a dyn Source]) -> Colliders<'a> {
        let answer = Some(crate::source::answer as Answer);
        Colliders {
            sources,
            answer,
            ..self
        }
    }

    /// Appends to `out` each entity whose box in the spatial index the box from
    /// `min` to `max` touches, by the filter's layers and exception, in entity
    /// order: the candidates a query of that box tests.
    pub fn candidates(&self, min: Vec3, max: Vec3, filter: Filter, out: &mut Vec<Entity>) {
        let filter = filter.spatial(self.seeds());
        self.view.candidates_into(&InBox { min, max, filter }, out);
    }

    #[inline]
    fn seeds(&self) -> u32 {
        #[cfg(debug_assertions)]
        return self.seeds;
        #[cfg(not(debug_assertions))]
        0
    }

    /// The world, to read while asking.
    pub fn reader(&self) -> Reader<'a> {
        self.view.reader()
    }

    /// An entity's collider, placed at its world pose; none without one or a
    /// world pose.
    pub fn placed(&self, entity: Entity) -> Option<Placed> {
        let reader = self.view.reader();
        let collider = *reader.get::<Collider>(entity)?;
        let pose = reader.get::<WorldPose>(entity)?;
        Some(self.place(entity, &collider, &pose))
    }

    fn place(&self, entity: Entity, collider: &Collider, row: &WorldPose) -> Placed {
        let pose = self.reader().admit_world_pose(entity, row);
        place(&collider.shape, collider.offset, &pose, self.seeds())
            .unwrap_or_else(|why| refusal::collider_unplaced(entity, why, row.0))
    }

    /// A candidate's collider, placed, unless the filter passes it by: sensors
    /// are taken only where it asks for them, or `always`.
    fn candidate(&self, e: Entity, filter: &Filter, always: bool) -> Option<Placed> {
        if filter.except == Some(e) {
            return None;
        }
        let reader = self.view.reader();
        let collider = *reader.get::<Collider>(e)?;
        let pose = reader.get::<WorldPose>(e)?;
        let sensors = always || filter.sensors || has(self.seeds(), Seed::SensorsBlock);
        let mask = match has(self.seeds(), Seed::LayersIgnored) {
            true => u32::MAX,
            false => filter.layers,
        };
        let layered = filter.unlayered || collider.on & mask != 0;
        let seen = layered && (sensors || !collider.sensor);
        self.work.bump(|c| c.tested += u64::from(seen));
        seen.then(|| self.place(e, &collider, &pose))
    }

    fn prepare_found(&self, n: usize, found: &mut Vec<Vec<Entity>>) -> bool {
        if has(self.seeds(), Seed::FreshLists) {
            *found = Vec::new();
        }
        if found.len() < n {
            found.resize_with(n, Vec::new);
        }
        if has(self.seeds(), Seed::QueryScansAll) {
            let reader = self.view.reader();
            for f in &mut found[..n] {
                f.clear();
                reader
                    .query::<&Collider>()
                    .for_each_entity(|e, _| f.push(e));
            }
            return true;
        }
        false
    }

    /// Each request's candidates into the first lists of `found`, which grows to
    /// hold them; under its seed, every collider.
    fn found<Q: spatial::Ask>(&self, requests: &[Q], found: &mut Vec<Vec<Entity>>) {
        let n = requests.len();
        if !self.prepare_found(n, found) {
            self.view.candidates_each(requests, &mut found[..n]);
        }
        self.work.bump(|c| {
            c.candidates += found[..n].iter().map(|f| f.len() as u64).sum::<u64>();
        });
    }

    fn found_hit(&self, e: Entity, f: Found) -> Hit {
        self.work.bump(|c| c.exhausted += u64::from(f.exhausted));
        Hit::of(e, &f.touch())
    }

    /// Calls `hit` with each hit of each ray, by the ray's place.
    fn ray_hits(&self, rays: &[Ray], hit: &mut dyn FnMut(usize, Hit)) {
        let mut scratch = self.scratch.borrow_mut();
        let s = &mut *scratch;
        s.dirs.clear();
        s.rays.clear();
        for q in rays {
            s.dirs.push(check_ray(q.origin, q.direction, q.max));
            s.rays.push(RayRequest {
                origin: q.origin,
                direction: q.direction,
                max: Some(q.max),
                filter: q.filter.spatial(self.seeds()),
            });
        }
        s.note(true);
        self.found(&s.rays, &mut s.found);
        for (r, q) in rays.iter().enumerate() {
            for &e in &s.found[r] {
                let Some(b) = self.candidate(e, &q.filter, false) else {
                    continue;
                };
                if let Some(f) = cast(q.origin, s.dirs[r], q.max, &b, self.steps) {
                    hit(r, self.found_hit(e, f));
                }
            }
            if let Some(answer) = self.answer {
                let ray = Asking::Ray(q.origin, (s.dirs[r] * f64::from(q.max)).narrow());
                answer(self.sources, &q.filter, ray, self.seeds(), &mut |h| {
                    hit(r, h)
                });
            }
        }
    }

    /// The first collider the ray enters.
    pub fn raycast(&self, ray: &Ray) -> Option<Hit> {
        let mut out = [None];
        self.raycast_each(std::slice::from_ref(ray), &mut out);
        out[0]
    }

    /// [`Colliders::raycast`] for each ray, into the result of the same place.
    pub fn raycast_each(&self, rays: &[Ray], out: &mut [Option<Hit>]) {
        batch(rays.len(), out.len());
        out.fill(None);
        self.ray_hits(rays, &mut |r, h| first(&mut out[r], h));
    }

    /// Every collider the ray enters within its greatest distance.
    pub fn raycast_all(&self, ray: &Ray) -> Vec<Hit> {
        let mut out = [Vec::new()];
        self.raycast_all_each(std::slice::from_ref(ray), &mut out);
        let [out] = out;
        out
    }

    fn sort_hits(&self, out: &mut [Vec<Hit>]) {
        let order: fn(&Hit, &Hit) -> Ordering = Hit::order;
        let mut scratch = self.scratch.borrow_mut();
        for o in out {
            shared_sort_by_with(o, &mut scratch.sort, order);
        }
    }

    /// [`Colliders::raycast_all`] for each ray, into the list of the same place.
    pub fn raycast_all_each(&self, rays: &[Ray], out: &mut [Vec<Hit>]) {
        batch(rays.len(), out.len());
        out.iter_mut().for_each(Vec::clear);
        self.ray_hits(rays, &mut |r, h| out[r].push(h));
        self.sort_hits(out);
    }

    /// The box a placed shape's candidates are asked for: its bounds, rounded
    /// outward, and widened by 2^-22 of how far it is from the origin for the
    /// index's rounding of its own boxes' corners.
    fn boxed(&self, (lo, hi): (W, W), filter: &Filter) -> InBox {
        let far = lo.most().max(hi.most()) * (1.0 / 4_194_304.0);
        let pad = W::new(far, far, far);
        let (min, max) = outward(lo - pad, hi + pad);
        InBox {
            min,
            max,
            filter: filter.spatial(self.seeds()),
        }
    }

    /// Every collider that overlaps the shape at its pose, sensors among them,
    /// in entity order.
    pub fn overlap(&self, probe: &Probe) -> Vec<Overlap> {
        let mut out = [Vec::new()];
        self.overlap_each(std::slice::from_ref(probe), &mut out);
        let [out] = out;
        out
    }

    /// [`Colliders::overlap`] for each probe, into the list of the same place.
    pub fn overlap_each(&self, probes: &[Probe], out: &mut [Vec<Overlap>]) {
        batch(probes.len(), out.len());
        let mut scratch = self.scratch.borrow_mut();
        let s = &mut *scratch;
        s.shapes.clear();
        s.boxes.clear();
        s.slots.clear();
        for (i, p) in probes.iter().enumerate() {
            let shape = request(&p.shape, &p.pose);
            s.boxes.push(self.boxed(shape.bounds(), &p.filter));
            s.shapes.push(shape);
            s.slots.push(i);
        }
        let filters = |i: usize| probes[i].filter;
        self.overlaps_into(s, &filters, None, out);
    }

    /// Every collider that overlaps an entity's own, sensors among them, in
    /// entity order: none for an entity without a collider or a world pose, and
    /// never the entity itself.
    pub fn overlapping(&self, entity: Entity, filter: Filter) -> Vec<Overlap> {
        let mut out = [Vec::new()];
        self.overlapping_each(std::slice::from_ref(&entity), filter, &mut out);
        let [out] = out;
        out
    }

    /// [`Colliders::overlapping`] for each entity, by one filter, into the list
    /// of the same place; the index is asked for every entity's candidates at
    /// once.
    pub fn overlapping_each(&self, entities: &[Entity], filter: Filter, out: &mut [Vec<Overlap>]) {
        batch(entities.len(), out.len());
        let mut scratch = self.scratch.borrow_mut();
        let s = &mut *scratch;
        s.shapes.clear();
        s.boxes.clear();
        s.slots.clear();
        for (i, &e) in entities.iter().enumerate() {
            out[i].clear();
            if let Some(shape) = self.placed(e) {
                s.boxes.push(self.boxed(shape.bounds(), &filter));
                s.shapes.push(shape);
                s.slots.push(i);
            }
        }
        self.overlaps_into(s, &|_| filter, Some(entities), out);
    }

    /// Tests each request's candidates against its placed shape, into the list
    /// of the request's slot; never a slot's own entity, where one is given.
    fn overlaps_into(
        &self,
        s: &mut Scratch,
        filter: &dyn Fn(usize) -> Filter,
        own: Option<&[Entity]>,
        out: &mut [Vec<Overlap>],
    ) {
        s.note(false);
        self.found(&s.boxes, &mut s.found);
        for (r, &slot) in s.slots.iter().enumerate() {
            let (f, me) = (filter(slot), own.map(|o| o[slot]));
            out[slot].clear();
            for &e in &s.found[r] {
                if Some(e) == me {
                    continue;
                }
                let Some(b) = self.candidate(e, &f, true) else {
                    continue;
                };
                if overlaps(&s.shapes[r], &b) {
                    out[slot].push(Overlap::new(e));
                }
            }
            if let Some(answer) = self.answer {
                let asked = Asking::Overlap(&s.shapes[r], me, &mut out[slot]);
                answer(self.sources, &f, asked, self.seeds(), &mut |_| {});
            }
        }
    }

    /// Calls `hit` with each hit of each cast, by the cast's place.
    fn sweep_hits(&self, casts: &[Cast], hit: &mut dyn FnMut(usize, Hit)) {
        let mut scratch = self.scratch.borrow_mut();
        let s = &mut *scratch;
        s.shapes.clear();
        s.motions.clear();
        s.boxes.clear();
        for c in casts {
            let motion = crate::pair::check_motion(c.motion);
            let shape = request(&c.shape, &c.pose);
            s.boxes
                .push(self.boxed(shape.swept_bounds(motion), &c.filter));
            s.shapes.push(shape);
            s.motions.push(motion);
        }
        s.note(false);
        self.found(&s.boxes, &mut s.found);
        for (r, c) in casts.iter().enumerate() {
            for &e in &s.found[r] {
                let Some(b) = self.candidate(e, &c.filter, false) else {
                    continue;
                };
                if let Some(f) = swept(&s.shapes[r], s.motions[r], &b, self.steps) {
                    hit(r, self.found_hit(e, f));
                }
            }
            if let Some(answer) = self.answer {
                let asked = Asking::Sweep(&s.shapes[r], c.motion);
                answer(self.sources, &c.filter, asked, self.seeds(), &mut |h| {
                    hit(r, h)
                });
            }
        }
    }

    /// The first collider the shape touches as it moves along its motion.
    pub fn sweep(&self, cast: &Cast) -> Option<Hit> {
        let mut out = [None];
        self.sweep_each(std::slice::from_ref(cast), &mut out);
        out[0]
    }

    /// [`Colliders::sweep`] for each cast, into the result of the same place.
    pub fn sweep_each(&self, casts: &[Cast], out: &mut [Option<Hit>]) {
        batch(casts.len(), out.len());
        out.fill(None);
        self.sweep_hits(casts, &mut |r, h| first(&mut out[r], h));
    }

    /// Every collider the shape touches as it moves along its motion, each where
    /// it first does.
    pub fn sweep_all(&self, cast: &Cast) -> Vec<Hit> {
        let mut out = [Vec::new()];
        self.sweep_all_each(std::slice::from_ref(cast), &mut out);
        let [out] = out;
        out
    }

    /// [`Colliders::sweep_all`] for each cast, into the list of the same place.
    pub fn sweep_all_each(&self, casts: &[Cast], out: &mut [Vec<Hit>]) {
        batch(casts.len(), out.len());
        out.iter_mut().for_each(Vec::clear);
        self.sweep_hits(casts, &mut |r, h| out[r].push(h));
        self.sort_hits(out);
    }
}

/// Refuses a batch with a result for other than each request.
#[track_caller]
fn batch(requests: usize, results: usize) {
    if requests != results {
        refusal::batch_mismatch(requests, results);
    }
}

/// Keeps the first of two hits in their order.
fn first(best: &mut Option<Hit>, h: Hit) {
    if best.is_none_or(|b| h.order(&b).is_lt()) {
        *best = Some(h);
    }
}

/// A request's shape, placed, refused by name when it cannot be.
#[track_caller]
fn request(shape: &Shape, pose: &Pose) -> Placed {
    place(shape, Vec3::ZERO, pose, 0).unwrap_or_else(|why| refusal::query_unplaced(why))
}
