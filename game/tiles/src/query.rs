//! Tile queries use the collision crate's one shape test.
use crate::{Layer, CHUNK, ONE_WAY, SOLID};
use exact_game_collide::{self as collide, Changes, Part, Placed, Shape, Source, Touch};
use exact_game_core::{
    math::{Pose, Vec2, Vec3},
    Entity,
};
use std::any::Any;
use std::rc::Rc;

/// The collision contact and the cell whose box it touched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileHit {
    pub cell: [i32; 2],
    pub touch: Touch,
}
fn placed(center: Vec3, half: Vec3) -> Placed {
    let placed = Placed::new(
        &Shape::Box { half },
        Vec3::ZERO,
        &Pose {
            translation: center,
            ..Pose::IDENTITY
        },
    );
    match placed {
        Ok(placed) => placed,
        Err(why) => unplaced(why),
    }
}
/// E0403: a cell's box cannot be placed. A page's delivery names the
/// code alone: the reason holds floats, and formatting them would link float formatting
/// into every page that has a tile layer. A native build of either profile prints it.
#[track_caller]
#[allow(unexpected_cfgs)]
fn unplaced(why: collide::Unplaced) -> ! {
    #[cfg(not(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    panic!("E0403: {why}");
    #[cfg(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    {
        let _ = why;
        panic!("E0403")
    }
}
fn tile(cell: [i32; 2]) -> Placed {
    placed(
        Vec3::new(cell[0] as f32 + 0.5, cell[1] as f32 + 0.5, 0.0),
        Vec3::new(0.5, 0.5, HALF_DEPTH),
    )
}
const MAX_CELLS: u64 = 65_536;
fn motion_check(motion: Vec3) {
    assert!(
        [motion.x, motion.y, motion.z]
            .into_iter()
            .all(f32::is_finite),
        "tile motion must be finite; supply finite components"
    );
}
fn blocks(flags: u8, bottom: f64, y: i32, down: bool) -> bool {
    flags & (SOLID | ONE_WAY) != 0
        && (flags & ONE_WAY == 0 || self::from_above!(down, bottom, f64::from(y) + 1.0))
}
/// Each row intersects the translated box during one interval; only columns touched in that interval are visited.
fn candidates(
    layer: &Layer,
    shape: &Placed,
    motion: [f64; 2],
    full: bool,
    fringe_first: bool,
    mut visit: impl FnMut([i32; 2], u8),
) -> (u64, u64) {
    let (lo, hi) = shape.bounds();
    let (lo, hi) = ([lo.x, lo.y], [hi.x, hi.y]);
    let low = [lo[0] + motion[0].min(0.0), lo[1] + motion[1].min(0.0)];
    let high = [hi[0] + motion[0].max(0.0), hi[1] + motion[1].max(0.0)];
    let fringe = if fringe_first { 1.0 } else { 0.0 };
    assert!(
        low.into_iter()
            .chain(high)
            .all(|v| v.is_finite() && v.abs() + fringe < 4_194_304.0),
        "E0404: keep swept bounds within 4194304 cells of the origin"
    );
    // Validate caller bounds before adding the collision test's touching fringe.
    let (lo, hi) = (lo.map(|v| v - 1.0), hi.map(|v| v + 1.0));
    let (low, high) = (low.map(|v| v - 1.0), high.map(|v| v + 1.0));
    assert!(
        low.into_iter()
            .chain(high)
            .all(|v| v > f64::from(i32::MIN) + 1.0 && v < f64::from(i32::MAX)),
        "E0404: shorten the query to keep candidate coordinates in the integer range"
    );
    // The chunks last read, by their column within a row of chunks: a row of
    // cells reads its chunks again only past sixteen columns.
    let mut cached = [None; 16];
    let (mut cells, mut chunks) = (0, 0);
    for y in low[1].ceil() as i32 - 1..=high[1].floor() as i32 {
        let (mut enter, mut exit) = (0.0f64, 1.0f64);
        if motion[1] != 0.0 && !full {
            let a = (f64::from(y) - hi[1]) / motion[1];
            let b = (f64::from(y) + 1.0 - lo[1]) / motion[1];
            enter = enter.max(a.min(b));
            exit = exit.min(a.max(b));
        }
        if enter > exit {
            continue;
        }
        let a = motion[0] * enter;
        let b = motion[0] * exit;
        let left = (lo[0] + a.min(b)).ceil() as i32 - 1;
        let right = (hi[0] + a.max(b)).floor() as i32;
        for x in left..=right {
            cells += 1;
            assert!(
                cells <= MAX_CELLS,
                "tile query exceeds 65536 cells; shorten the query"
            );
            let (key, at) = Layer::locate([x, y]);
            let slot = &mut cached[key[0].rem_euclid(16) as usize];
            let rows = match *slot {
                Some((k, rows)) if k == key => rows,
                _ => {
                    chunks += 1;
                    slot.insert((key, layer.chunks.get(&key))).1
                }
            };
            let flags = rows.map_or(0, |rows| rows[at].flags);
            visit([x, y], flags);
        }
    }
    (cells, chunks)
}
impl Layer {
    /// Tests a box against collidable tile boxes, including touching boundaries.
    pub fn overlap(&self, center: Vec2, half: Vec2) -> bool {
        self.overlap_checked(center, half, false)
    }
    #[cfg(debug_assertions)]
    pub fn seed_overlap_fringe(&self, center: Vec2, half: Vec2) -> bool {
        self.overlap_checked(center, half, true)
    }
    fn overlap_checked(&self, center: Vec2, half: Vec2, fringe_first: bool) -> bool {
        let shape = placed(
            Vec3::new(center.x, center.y, 0.0),
            Vec3::new(half.x, half.y, 0.0),
        );
        let mut found = false;
        candidates(self, &shape, [0.0; 2], false, fringe_first, |at, flags| {
            found |= blocks(flags, shape.bounds().0.y, at[1], true)
                && collide::overlaps(&shape, &tile(at));
        });
        found
    }
    /// The first cell a ray touches, by distance then cell coordinate.
    pub fn ray(&self, origin: Vec2, direction: Vec2, max: f32) -> Option<TileHit> {
        let origin = Vec3::new(origin.x, origin.y, 0.0);
        let direction = Vec3::new(direction.x, direction.y, 0.0);
        let d = collide::ray_direction(origin, direction, max);
        let shape = placed(origin, Vec3::ZERO);
        let mut first = None;
        candidates(
            self,
            &shape,
            [d[0] * f64::from(max), d[1] * f64::from(max)],
            false,
            false,
            |at, flags| {
                if blocks(flags, f64::from(origin.y), at[1], direction.y < 0.0) {
                    if let Some(touch) = collide::ray(origin, direction, max, &tile(at)) {
                        keep_first(&mut first, TileHit { cell: at, touch });
                    }
                }
            },
        );
        first
    }
    /// Sweeps an axis-aligned box. One-way cells block only downward crossings from above.
    pub fn sweep_box(&self, center: Vec2, half: Vec2, motion: Vec2) -> Option<TileHit> {
        let shape = placed(
            Vec3::new(center.x, center.y, 0.0),
            Vec3::new(half.x, half.y, 0.0),
        );
        self.first(&shape, Vec3::new(motion.x, motion.y, 0.0))
    }
    /// [`Layer::sweep_box`] that lists its hits in a fresh list first: a sweep
    /// that allocates, for a check to refuse.
    #[cfg(debug_assertions)]
    pub fn seed_sweep_listed(&self, center: Vec2, half: Vec2, motion: Vec2) -> Option<TileHit> {
        let v = |v: Vec2| Vec3::new(v.x, v.y, 0.0);
        let mut hits = Vec::new();
        self.sweep(&placed(v(center), v(half)), v(motion), |hit| hits.push(hit));
        hits.into_iter().reduce(|a, b| {
            let mut first = Some(a);
            keep_first(&mut first, b);
            first.unwrap()
        })
    }
    fn first(&self, shape: &Placed, motion: Vec3) -> Option<TileHit> {
        let mut first: Option<TileHit> = None;
        self.sweep(shape, motion, |hit| {
            keep_first(&mut first, hit);
        });
        first
    }
    pub fn sweep(&self, shape: &Placed, motion: Vec3, mut hit: impl FnMut(TileHit)) {
        motion_check(motion);
        candidates(
            self,
            shape,
            [f64::from(motion.x), f64::from(motion.y)],
            false,
            false,
            |at, flags| {
                if blocks(flags, shape.bounds().0.y, at[1], motion.y < 0.0) {
                    if let Some(touch) = collide::sweep(shape, motion, &tile(at)) {
                        hit(TileHit { cell: at, touch });
                    }
                }
            },
        );
    }
    #[cfg(debug_assertions)]
    pub fn sweep_work(&self, center: Vec2, half: Vec2, motion: Vec2, full: bool) -> (u64, u64) {
        let shape = placed(
            Vec3::new(center.x, center.y, 0.0),
            Vec3::new(half.x, half.y, 0.0),
        );
        candidates(
            self,
            &shape,
            [f64::from(motion.x), f64::from(motion.y)],
            full,
            false,
            |_, _| {},
        )
    }
}
fn keep_first(first: &mut Option<TileHit>, hit: TileHit) {
    if first.is_none_or(|old| {
        hit.touch
            .distance
            .total_cmp(&old.touch.distance)
            .then(hit.cell.cmp(&old.cell))
            .is_lt()
    }) {
        *first = Some(hit);
    }
}
/// A layer as a collision source: queries, walks and trigger updates see its
/// solid cells (and its one-way cells, crossed downward from above) under one
/// entity's name and layers, each hit naming its cell ([`Part::cell`]). Clone
/// the world's resource first, so this can
/// borrow that cheap shared-page snapshot while a walk borrows the world.
pub struct Obstacles<'a> {
    /// The cheap shared-page snapshot to query.
    pub layer: &'a Layer,
    /// The entity reported as the owner of tile contacts.
    pub entity: Entity,
    /// The collision layers it is on.
    pub on: u32,
}
impl Source for Obstacles<'_> {
    fn owner(&self) -> Entity {
        self.entity
    }
    fn on(&self) -> u32 {
        self.on
    }
    fn sweep(&self, shape: &Placed, motion: Vec3, hit: &mut dyn FnMut(Part, Touch)) {
        self.layer
            .sweep(shape, motion, |h| hit(Part::cell(h.cell), h.touch));
    }
    fn overlaps(&self, shape: &Placed) -> bool {
        let mut found = false;
        candidates(self.layer, shape, [0.0; 2], false, false, |at, flags| {
            found |= blocks(flags, shape.bounds().0.y, at[1], true)
                && collide::overlaps(shape, &tile(at));
        });
        found
    }
}
impl Changes for Obstacles<'_> {
    /// A changed chunk's part is its least cell, and its box reaches as far in
    /// `z` as a tile's. What it holds of the layer is replaced where a chunk
    /// changed, in place where no checkpoint shares it.
    fn changes(
        &self,
        seen: &mut Option<Rc<dyn Any>>,
        changed: &mut dyn FnMut(Part, Vec3, Vec3),
    ) -> bool {
        let Some(before) = seen.as_ref().and_then(|b| b.downcast_ref::<Layer>()) else {
            *seen = Some(Rc::new(self.layer.clone()));
            return false;
        };
        let mut any = false;
        self.layer.changes(before, |[x, y]| {
            let cell = [x * CHUNK, y * CHUNK];
            let lo = Vec3::new(cell[0] as f32, cell[1] as f32, -HALF_DEPTH);
            changed(
                Part::cell(cell),
                lo,
                lo + Vec3::new(CHUNK as f32, CHUNK as f32, 2.0 * HALF_DEPTH),
            );
            any = true;
        });
        match seen.as_mut().and_then(Rc::get_mut) {
            _ if !any => {}
            Some(held) => *held.downcast_mut::<Layer>().expect("a layer") = self.layer.clone(),
            None => *seen = Some(Rc::new(self.layer.clone())),
        }
        true
    }
}

pub const HALF_DEPTH: f32 = 1024.;

macro_rules! from_above {
    ($down:expr, $bottom:expr, $top:expr) => {
        $down && $bottom >= $top - 0.00001
    };
}
use from_above;

/// Whether a descending body starts at or above a one-way top's tolerance.
#[inline(always)]
pub fn crosses_top(down: bool, bottom: f64, top: f64) -> bool {
    from_above!(down, bottom, top)
}
