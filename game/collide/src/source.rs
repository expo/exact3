//! Geometry that is not a collider, shown to queries, walks and triggers: a
//! source. Tiles are one; [`Heightfield`] is another.

use crate::near::{self, Core};
use crate::pair::{overlaps, swept, Touch, STEPS};
use crate::placed::Placed;
use crate::wide::W;
use crate::world::{Filter, Hit, Overlap};
use crate::Seed;
use exact_game_core::math::Vec3;
use exact_game_core::Entity;
use std::any::Any;
use std::rc::Rc;

/// A part of a source: a cell of a grid ([`Part::cell`]), any cell, or an
/// index ([`Part::index`]), a triangle's or a particle's; which, the source
/// says. Parts order as their bits do, and a cell's as the cell, by `x` then
/// `y`. A cell is its two coordinates, each in 32 bits biased by 2^31, `x`
/// above `y`; an index is the low 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Part(u64);

impl Part {
    /// The part that is a cell.
    pub fn cell([x, y]: [i32; 2]) -> Part {
        let biased = |v: i32| u64::from(v as u32 ^ (1 << 31));
        Part(biased(x) << 32 | biased(y))
    }

    /// The part that is an index.
    pub fn index(i: u32) -> Part {
        Part(u64::from(i))
    }

    /// The cell of a part made by [`Part::cell`].
    pub fn as_cell(self) -> [i32; 2] {
        let unbiased = |v: u64| (v as u32 ^ (1 << 31)) as i32;
        [unbiased(self.0 >> 32), unbiased(self.0)]
    }

    /// The index of a part made by [`Part::index`].
    pub fn as_index(self) -> u32 {
        self.0 as u32
    }
}

/// Geometry a tick shows its queries ([`crate::Colliders::with`]), a walk and a
/// trigger update beside the colliders: who owns it and the tests the
/// colliders answer; and, for a trigger update, what changed since a point it
/// states itself ([`Changes`]).
///
/// Its hits and its pairs name its owner, and a hit names the [`Part`] it
/// touched. A query's filter takes it as a collider on [`Source::on`] that is
/// no sensor; a sensor pairs with it when the sensor touches one of those
/// layers. It is shown only while its owner lives: a query, a walk or a
/// trigger update shown one whose owner is gone refuses it (E0317). Every
/// method is required.
pub trait Source {
    /// The entity its hits and pairs name.
    fn owner(&self) -> Entity;
    /// The layers it is on.
    fn on(&self) -> u32;
    /// Calls `hit` with each part `shape` touches as it moves along `motion`,
    /// and where it first does ([`crate::sweep`]'s answer for that part).
    fn sweep(&self, shape: &Placed, motion: Vec3, hit: &mut dyn FnMut(Part, Touch));
    /// Whether `shape` overlaps a part.
    fn overlaps(&self, shape: &Placed) -> bool;
}

/// A source a trigger update watches, which says what changed since a point it
/// states itself. Apart from [`Source`], so a game that only walks or asks
/// against a source links none of it.
pub trait Changes: Source {
    /// Calls `changed` with each part whose geometry differs from the source
    /// `seen` holds (or, for a source that reports a region, its least part)
    /// and the least and greatest corners of its box, then makes `seen` hold
    /// the source as it is now; and says whether `seen` held one. Where it held
    /// none, every box may have changed. What `seen` holds is the source's own
    /// (a cheap copy of its pages), kept by its caller between ticks and shared
    /// with a checkpoint: replace it, or write it in place only where no one
    /// else holds it ([`Rc::get_mut`]).
    /// A [`Heightfield`]'s development audit alone writes in place, shared or not.
    fn changes(
        &self,
        seen: &mut Option<Rc<dyn Any>>,
        changed: &mut dyn FnMut(Part, Vec3, Vec3),
    ) -> bool;
}

/// What a query asks the sources shown to it.
pub(crate) enum Asking<'q> {
    /// The parts a ray from a point along a motion meets.
    Ray(Vec3, Vec3),
    /// The parts a shape meets along a motion.
    Sweep(&'q Placed, Vec3),
    /// Each owner of a part a shape overlaps, put in a list in entity order;
    /// never the entity named.
    Overlap(&'q Placed, Option<Entity>, &'q mut Vec<Overlap>),
}

/// How the sources answer a query; [`answer`].
pub(crate) type Answer = fn(&[&dyn Source], &Filter, Asking<'_>, u32, &mut dyn FnMut(Hit));

/// Answers a query from each source its filter takes, as a collider answers
/// it: a hit under the owner's name with its part; a ray that starts
/// inside a part reports it at the ray's origin with no normal, as it reports
/// a collider it starts inside.
pub(crate) fn answer(
    sources: &[&dyn Source],
    filter: &Filter,
    mut asked: Asking<'_>,
    seeds: u32,
    hit: &mut dyn FnMut(Hit),
) {
    for source in sources
        .iter()
        .filter(|s| filter.allows(s.owner(), s.on(), false))
    {
        let owner = source.owner();
        let mut point = None;
        let (shape, motion, ray) = match &mut asked {
            Asking::Overlap(shape, me, out) => {
                let o = Overlap::new(owner);
                if Some(owner) != *me && source.overlaps(shape) {
                    if let Err(at) = out.binary_search(&o) {
                        out.insert(at, o);
                    }
                }
                continue;
            }
            Asking::Ray(origin, motion) => {
                let at = Placed::of(Core::Point(W::of(*origin)), 0.0, seeds);
                (&*point.insert(at), *motion, Some(*origin))
            }
            Asking::Sweep(shape, motion) => (*shape, *motion, None),
        };
        source.sweep(shape, motion, &mut |part, t| {
            let mut h = Hit::of(owner, &t);
            h.part = Some(part);
            if let Some(origin) = ray {
                h.depth = 0.0;
                if t.distance == 0.0 && t.depth > 0.0 {
                    (h.point, h.normal) = (origin, Vec3::ZERO);
                }
            }
            hit(h);
        });
    }
}

/// Heights sampled on a grid, as a source of two triangles a cell.
///
/// The sample `[i, j]` is at `x = origin.x + i * spacing`, `y = height([i, j])`,
/// `z = origin.z + j * spacing`, each product taken in `f64` from the `f32`
/// spacing (exact for `|i|` below 2^29) and rounded once by its sum. The cell
/// `[i, j]` holds the samples `[i, j]` to `[i + 1, j + 1]`, cut along the
/// diagonal from `[i, j]` to `[i + 1, j + 1]`. Its cells are those from `min`
/// to before `max`; a hit names its cell ([`Part::cell`]).
///
/// `version` names its heights: 0 where a game says nothing. A trigger update
/// knows a heightfield by its grid (origin, spacing and cells) and its version,
/// and reads no height to know it, at any size: the first
/// [`Changes::changes`] reports it whole, and none after while both stay the
/// same; another grid or another version is another field, reported whole. A
/// game whose heights change (a crater, a tide) changes the version when they
/// do, from state it saves, so a rollback, a load and a fork see the same
/// version at the same tick.
///
/// A development build checks the claim. Each update shown a field it knows
/// reads one window of at most 4,096 samples, the one after the window the last
/// read, in `z` then `x` order and round again, and refuses the field (E0319)
/// where a window's heights differ from what it read there the first time. A
/// height is read as a value: every NaN alike, and both zeros. So heights that
/// change under one version, once each window has been read, are refused
/// within as many updates as the field has windows. A release build keeps none
/// of it.
pub struct Heightfield<H: Fn([i32; 2]) -> f32> {
    pub owner: Entity,
    pub on: u32,
    pub origin: Vec3,
    pub spacing: f32,
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub height: H,
    pub version: u64,
    seeds: u32,
}

/// The most cells a test reads: past it, a request is refused.
const CELLS: i64 = 1 << 16;

impl<H: Fn([i32; 2]) -> f32> Heightfield<H> {
    /// A heightfield owned by `owner`, on `on`, of the cells from `min` to before
    /// `max`.
    pub fn new(
        owner: Entity,
        on: u32,
        origin: Vec3,
        spacing: f32,
        min: [i32; 2],
        max: [i32; 2],
        height: H,
    ) -> Self {
        Heightfield {
            owner,
            on,
            origin,
            spacing,
            min,
            max,
            height,
            version: 0,
            seeds: 0,
        }
    }

    /// The same heightfield, its heights named `version`.
    pub fn versioned(mut self, version: u64) -> Self {
        self.version = version;
        self
    }

    /// The same heightfield with behaviours broken on purpose (LLP 1177.010 W1),
    /// honoured in a development build only.
    #[doc(hidden)]
    pub fn seeded(mut self, seeds: &[Seed]) -> Self {
        self.seeds = crate::bits(seeds);
        self
    }

    /// The cell's two triangles, placed.
    fn triangles(&self, [i, j]: [i32; 2]) -> [Placed; 2] {
        let (s, o, h) = (f64::from(self.spacing), W::of(self.origin), &self.height);
        let at = |x, z| {
            W::new(
                f64::from(x) * s + o.x,
                f64::from(h([x, z])),
                f64::from(z) * s + o.z,
            )
        };
        let [a, b, c, d] = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, y)| at(i + x, j + y));
        let tris = match crate::has(self.seeds, Seed::OtherDiagonal) {
            true => [[a, b, d], [b, c, d]],
            false => [[a, b, c], [a, c, d]],
        };
        tris.map(|t| {
            Placed::of(
                Core::Triangle(t, near::Facet(&near::Triangles)),
                0.0,
                self.seeds,
            )
        })
    }

    /// Calls `each` with each cell whose closed column the box from `lo` to
    /// `hi` reaches: a cell's edges are its own and its neighbour's, so a box
    /// whose least corner lies on a grid line reaches the cell before it too.
    /// A span is seen empty before it is narrowed to `i32`, where a bound past
    /// either end would saturate onto a cell.
    fn cells(&self, (lo, hi): (W, W), mut each: impl FnMut([i32; 2])) {
        let (s, o) = (f64::from(self.spacing), W::of(self.origin));
        let open = crate::has(self.seeds, Seed::CellsOpen);
        let narrowed = crate::has(self.seeds, Seed::SpanNarrowed);
        let span = |lo: f64, hi: f64, o: f64, min: i32, max: i32| {
            let from = match open {
                true => ((lo - o) / s).floor(),
                false => ((lo - o) / s).ceil() - 1.0,
            };
            let from = from.max(f64::from(min));
            let to = ((hi - o) / s).floor().min(f64::from(max) - 1.0);
            match from <= to || narrowed {
                true => (from as i32, to as i32),
                false => (1, 0),
            }
        };
        let (x0, x1) = span(lo.x, hi.x, o.x, self.min[0], self.max[0]);
        let (z0, z1) = span(lo.z, hi.z, o.z, self.min[1], self.max[1]);
        let n =
            (i64::from(x1) - i64::from(x0) + 1).max(0) * (i64::from(z1) - i64::from(z0) + 1).max(0);
        assert!(n <= CELLS, "a test past 65536 cells: shorten it");
        for j in z0..=z1 {
            for i in x0..=x1 {
                each([i, j]);
            }
        }
    }
}

impl<H: Fn([i32; 2]) -> f32> Source for Heightfield<H> {
    fn owner(&self) -> Entity {
        self.owner
    }
    fn on(&self) -> u32 {
        self.on
    }
    fn sweep(&self, shape: &Placed, motion: Vec3, hit: &mut dyn FnMut(Part, Touch)) {
        let m = W::of(motion);
        self.cells(shape.swept_bounds(m), |cell| {
            let found = self
                .triangles(cell)
                .iter()
                .filter_map(|t| swept(shape, m, t, STEPS))
                .min_by(|a, b| a.t.total_cmp(&b.t));
            if let Some(f) = found {
                hit(Part::cell(cell), f.touch());
            }
        });
    }
    fn overlaps(&self, shape: &Placed) -> bool {
        let mut found = false;
        self.cells(shape.bounds(), |cell| {
            found |= self.triangles(cell).iter().any(|t| overlaps(shape, t))
        });
        found
    }
}

/// What a heightfield's [`Changes::changes`] keeps of it: its origin's and
/// spacing's bits, its cells and its version; in a development build, what its
/// audit has read.
struct Grid {
    key: ([u32; 4], [i32; 4], u64),
    #[cfg(debug_assertions)]
    audit: std::cell::RefCell<Audit>,
}

impl<H: Fn([i32; 2]) -> f32> Changes for Heightfield<H> {
    fn changes(
        &self,
        seen: &mut Option<Rc<dyn Any>>,
        changed: &mut dyn FnMut(Part, Vec3, Vec3),
    ) -> bool {
        let _ = changed;
        let o = self.origin;
        let bits = [o.x, o.y, o.z, self.spacing].map(f32::to_bits);
        let version = match crate::has(self.seeds, Seed::VersionUnkept) {
            true => 0,
            false => self.version,
        };
        let key = (
            bits,
            [self.min[0], self.min[1], self.max[0], self.max[1]],
            version,
        );
        let kept = seen.as_ref().and_then(|s| s.downcast_ref::<Grid>());
        let kept = kept.filter(|g| g.key == key);
        let held = match crate::has(self.seeds, Seed::GridUnkept) {
            true => seen.is_some(),
            false => kept.is_some(),
        };
        #[cfg(debug_assertions)]
        if let Some(g) = kept {
            self.audit(&mut g.audit.borrow_mut());
        }
        if !held {
            *seen = Some(Rc::new(Grid {
                key,
                #[cfg(debug_assertions)]
                audit: Default::default(),
            }));
        }
        held
    }
}

/// What a development build's audit of a known heightfield has read: the
/// window it reads next, and the digest of each window it has read, by window.
#[cfg(debug_assertions)]
#[derive(Default)]
struct Audit {
    next: u64,
    read: Vec<u64>,
}

/// The most samples the audit reads of a heightfield in one update.
#[cfg(debug_assertions)]
const WINDOW: u128 = 4096;

#[cfg(debug_assertions)]
use exact_game_data::Hasher;

#[cfg(debug_assertions)]
impl<H: Fn([i32; 2]) -> f32> Heightfield<H> {
    /// Reads the field's next window of samples, in `z` then `x` order, and
    /// refuses the field where the window's digest differs from the one read
    /// there before. A field with no cells has no samples and reads none.
    fn audit(&self, audit: &mut Audit) {
        let has = |seed| crate::has(self.seeds, seed);
        if has(Seed::Unaudited) {
            return;
        }
        let along = |a: usize| match self.min[a] < self.max[a] || has(Seed::EmptyRead) {
            true => u64::from(self.max[a].abs_diff(self.min[a])) + 1,
            false => 0,
        };
        let (nx, nz) = (along(0), along(1));
        let n = match has(Seed::SamplesNarrowed) {
            true => u128::from(nx * nz),
            false => u128::from(nx) * u128::from(nz),
        };
        if n == 0 {
            return;
        }
        let w = match has(Seed::WindowStill) {
            true => 0,
            false => audit.next,
        };
        let (from, to) = match has(Seed::Unwindowed) {
            true => (0, n),
            false => (u128::from(w) * WINDOW, n.min((u128::from(w) + 1) * WINDOW)),
        };
        let (mut i, mut j) = (
            (from % u128::from(nx)) as u64,
            (from / u128::from(nx)) as u64,
        );
        let mut digest = Hasher::new();
        for _ in from..to {
            let at = |min: i32, k: u64| min.wrapping_add_unsigned(k as u32);
            let y = (self.height)([at(self.min[0], i), at(self.min[1], j)]);
            let value = match (y.is_nan(), y == 0.0, has(Seed::BitsDigested)) {
                (_, _, true) => y.to_bits(),
                (true, _, _) => 0x7fc0_0000,
                (_, true, _) => 0,
                _ => y.to_bits(),
            };
            digest.u64(u64::from(value));
            i += 1;
            if i == nx {
                (i, j) = (0, j + 1);
            }
        }
        let digest = digest.finish();
        match usize::try_from(w).ok().and_then(|w| audit.read.get(w)) {
            Some(&was) if was != digest => {
                crate::refusal::heights_changed(self.owner, self.version)
            }
            Some(_) => {}
            None => audit.read.push(digest),
        }
        audit.next = ((u128::from(w) + 1) % n.div_ceil(WINDOW)) as u64;
    }
}

impl Part {
    /// The complete subshape key, including both coordinates of a cell.
    #[inline]
    pub fn bits(self) -> u64 {
        self.0
    }
}
