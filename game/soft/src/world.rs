//! Paged copy-on-write storage (`SoftWorld`) allocating one isolated 64-row slab page per body.

use crate::cuts::{
    build_banner, build_jelly, build_rope, clamp_f32, dist_f32, safe_normalize,
    tet_signed_six_volume, BannerSpec, JellySpec, RopeSpec, SoftKind, SoftTopology,
};
use exact_game_core::data::{
    encode, shared_sort_by_key, About, Data, DecodeError, Hasher, Named, Reader, SavedField, Shape,
    Shared, Writer,
};
use exact_game_core::math::Vec3;
use exact_game_core::{PagedDifference, PagedMap, PagedResource, PagedVec};
use exact_game_derive::Data;
use std::cell::Cell;

/// Number of `SoftBodySlab` slots in one leaf page (`size_of::<SoftBodySlab>() > 128`).
pub const SLAB_ROWS: u32 = 64;

/// Seeded faults used by W1 verification tests.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoftSeed {
    #[default]
    None,
    WakeAlways,
    ZeroVolumeConstraint,
    SkipSleepSnap,
}

/// Development-only solver counters (never affects saved hashes or control flow).
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoftWork {
    pub awake_bodies_stepped: u64,
    pub sleeping_bodies_skipped: u64,
    pub distance_solves: u64,
    pub volume_solves: u64,
}

/// Unique stable identifier for a soft body within [`SoftWorld`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Data)]
pub struct SoftBodyId(pub u32);

/// Per-particle state stored four-abreast in slab rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct SoftParticle {
    pub pos: Vec3,
    pub prev_tick_pos: Vec3,
    pub vel: Vec3,
    pub inv_mass: f32,
}

/// Kinematic pin constraint tying a particle to an anchor point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct SoftPin {
    pub anchor: Vec3,
    pub prev_anchor: Vec3,
    pub particle_idx: u16,
    pub active: bool,
}

/// Body-level metadata stored at row 0 of the body's slab.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct SoftBodyHeader {
    pub id: SoftBodyId,
    pub kind: SoftKind,
    pub asleep: bool,
    pub quiet_ticks: u16,
    pub wake_requested: bool,
    pub visible: bool,
    pub particle_count: u16,
    pub pin_count: u16,
    pub color: [f32; 4],
    pub trim_color: [f32; 4],
    pub translucency: f32,
    pub roughness: f32,
    pub aero_k: f32,
    pub gravity_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub particle_radius: f32,
    pub rope_half_width: f32,
    pub still_threshold: f32,
    pub wind_wake_threshold: f32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
}

/// One row of the paged CoW slab arena (`> 128` bytes forces `64` rows/page).
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub enum SoftBodySlab {
    Empty,
    Header(SoftBodyHeader),
    Pins([SoftPin; 4]),
    Particles([SoftParticle; 4]),
}

const _: () = assert!(std::mem::size_of::<SoftBodySlab>() > 128);

/// Directory entry mapping a body id to its isolated page slab and shared cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct SoftBodyEntry {
    pub slab_start: u32,
    pub slab_pages: u32,
    pub cut_idx: u32,
}

/// Reusable freed page run inside `slabs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct SlabRun {
    pub start: u32,
    pub pages: u32,
}

/// Axis-aligned static pedestal/box collider in world space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct StaticBox {
    pub min: Vec3,
    pub max: Vec3,
}

/// Spherical static collider in world space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct StaticSphere {
    pub center: Vec3,
    pub radius: f32,
}

/// World wind velocity field and transient gust envelope.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct WindState {
    pub base_dir: Vec3,
    pub base_strength: f32,
    pub gust_dir: Vec3,
    pub gust_strength: f32,
    pub gust_ticks_left: u32,
    pub gust_total_ticks: u32,
    pub tick: u64,
}

impl Default for WindState {
    fn default() -> Self {
        Self {
            base_dir: Vec3::new(1.0, 0.05, 0.25),
            base_strength: 0.0,
            gust_dir: Vec3::X,
            gust_strength: 0.0,
            gust_ticks_left: 0,
            gust_total_ticks: 0,
            tick: 0,
        }
    }
}

/// Canonical saved state of [`SoftWorld`].
#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.soft.world")]
pub struct SoftWorldState {
    pub next_id: u32,
    pub floor_y: f32,
    pub wind: WindState,
    pub slabs: PagedVec<SoftBodySlab>,
    pub bodies: PagedMap<SoftBodyId, SoftBodyEntry>,
    pub free_slabs: PagedVec<SlabRun>,
    pub boxes: PagedVec<StaticBox>,
    pub spheres: PagedVec<StaticSphere>,
    #[data(owned)]
    pub cuts: Vec<Shared<SoftTopology>>,
}

impl std::fmt::Debug for SoftWorldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoftWorldState")
            .field("next_id", &self.next_id)
            .field("floor_y", &self.floor_y)
            .field("wind", &self.wind)
            .field("bodies", &self.bodies.len())
            .field("slabs", &self.slabs.len())
            .field("cuts", &self.cuts.len())
            .finish()
    }
}

impl Default for SoftWorldState {
    fn default() -> Self {
        Self {
            next_id: 1,
            floor_y: 0.0,
            wind: WindState::default(),
            slabs: PagedVec::new(),
            bodies: PagedMap::new(),
            free_slabs: PagedVec::new(),
            boxes: PagedVec::new(),
            spheres: PagedVec::new(),
            cuts: Vec::new(),
        }
    }
}

/// Soft-body world resource holding cloths, ropes, jellies, wind, and static colliders.
#[derive(Debug)]
pub struct SoftWorld {
    pub(crate) state: SoftWorldState,
    cuts_hash: Cell<Option<u64>>,
    #[cfg(debug_assertions)]
    pub(crate) seed: SoftSeed,
    #[cfg(debug_assertions)]
    pub(crate) work: Cell<SoftWork>,
}

impl Default for SoftWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for SoftWorld {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
            cuts_hash: Cell::new(self.cuts_hash.get()),
            #[cfg(debug_assertions)]
            seed: self.seed,
            #[cfg(debug_assertions)]
            work: Cell::new(self.work.get()),
        }
    }
}

impl PartialEq for SoftWorld {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
    }
}

impl Named for SoftWorld {
    const NAME: &'static str = "exact.soft.world";
}

impl Data for SoftWorld {
    fn encode(&self, w: &mut Writer) {
        self.state.encode(w);
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let state = SoftWorldState::decode(r)?;
        Ok(Self::from_state(state))
    }

    fn shape() -> Shape {
        SoftWorldState::shape()
    }

    fn skip(r: &mut Reader) -> Result<(), DecodeError> {
        SoftWorldState::skip(r)
    }

    fn about() -> About {
        SoftWorldState::about()
    }
}

impl SavedField for SoftWorld {
    const INLINE: bool = false;
}

#[inline]
pub(crate) fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn diff_value<T: Data>(tag: u32, a: &T, b: &T) -> Option<PagedDifference> {
    let ba = encode(a);
    let bb = encode(b);
    if ba == bb {
        return None;
    }
    let mut sa = String::new();
    let mut sb = String::new();
    T::shape()
        .render(&mut Reader::new(&ba), &mut sa)
        .expect("canonical field renders");
    T::shape()
        .render(&mut Reader::new(&bb), &mut sb)
        .expect("canonical field renders");
    Some(PagedDifference {
        field: vec![tag],
        a: sa,
        b: sb,
    })
}

impl PagedResource for SoftWorld {
    fn paged_hash(&self, cached: bool) -> u64 {
        let mut sw = Writer::new();
        self.state.next_id.encode(&mut sw);
        self.state.floor_y.encode(&mut sw);
        self.state.wind.encode(&mut sw);
        let mut sh = Hasher::new();
        sh.bytes(sw.as_bytes());
        let scalars = sh.finish();

        let cuts = if cached {
            if let Some(h) = self.cuts_hash.get() {
                h
            } else {
                let mut cw = Writer::new();
                self.state.cuts.encode(&mut cw);
                let mut ch = Hasher::new();
                ch.bytes(cw.as_bytes());
                let h = ch.finish();
                self.cuts_hash.set(Some(h));
                h
            }
        } else {
            let mut cw = Writer::new();
            self.state.cuts.encode(&mut cw);
            let mut ch = Hasher::new();
            ch.bytes(cw.as_bytes());
            ch.finish()
        };

        mix64(scalars)
            ^ mix64(self.state.slabs.digest(cached)).rotate_left(7)
            ^ mix64(self.state.bodies.digest(cached)).rotate_left(15)
            ^ mix64(self.state.free_slabs.digest(cached)).rotate_left(23)
            ^ mix64(self.state.boxes.digest(cached)).rotate_left(31)
            ^ mix64(self.state.spheres.digest(cached)).rotate_left(41)
            ^ mix64(cuts).rotate_left(53)
    }

    fn paged_difference(&self, other: &Self) -> Option<PagedDifference> {
        if let Some(d) = diff_value(0, &self.state.next_id, &other.state.next_id) {
            return Some(d);
        }
        if let Some(d) = diff_value(1, &self.state.floor_y, &other.state.floor_y) {
            return Some(d);
        }
        if let Some(d) = diff_value(2, &self.state.wind, &other.state.wind) {
            return Some(d);
        }
        if let Some(d) = PagedDifference::vector(&self.state.slabs, &other.state.slabs, vec![3]) {
            return Some(d);
        }
        if let Some(d) = self
            .state
            .bodies
            .first_difference(&other.state.bodies, vec![4])
        {
            return Some(d);
        }
        if let Some(d) =
            PagedDifference::vector(&self.state.free_slabs, &other.state.free_slabs, vec![5])
        {
            return Some(d);
        }
        if let Some(d) = PagedDifference::vector(&self.state.boxes, &other.state.boxes, vec![6]) {
            return Some(d);
        }
        if let Some(d) = PagedDifference::vector(&self.state.spheres, &other.state.spheres, vec![7])
        {
            return Some(d);
        }
        diff_value(8, &self.state.cuts, &other.state.cuts)
    }
}

pub(crate) fn compute_bounds(particles: &[SoftParticle], radius: f32) -> (Vec3, Vec3) {
    let Some(first) = particles.first() else {
        return (Vec3::ZERO, Vec3::ZERO);
    };
    let mut min_p = first.pos;
    let mut max_p = first.pos;
    for p in particles.iter().skip(1) {
        min_p = Vec3::new(
            min_p.x.min(p.pos.x),
            min_p.y.min(p.pos.y),
            min_p.z.min(p.pos.z),
        );
        max_p = Vec3::new(
            max_p.x.max(p.pos.x),
            max_p.y.max(p.pos.y),
            max_p.z.max(p.pos.z),
        );
    }
    let pad = Vec3::splat(radius);
    (min_p - pad, max_p + pad)
}

impl SoftWorldState {
    #[inline]
    pub(crate) fn read_header(&self, entry: &SoftBodyEntry) -> SoftBodyHeader {
        let page = self
            .slabs
            .read_page(entry.slab_start)
            .expect("body slab page exists");
        match page[0] {
            SoftBodySlab::Header(h) => h,
            _ => panic!("slab row 0 must hold SoftBodyHeader"),
        }
    }

    pub(crate) fn read_slab(
        &self,
        entry: &SoftBodyEntry,
        pins: &mut Vec<SoftPin>,
        particles: &mut Vec<SoftParticle>,
    ) -> SoftBodyHeader {
        pins.clear();
        particles.clear();
        let header = self.read_header(entry);
        let pin_count = usize::from(header.pin_count);
        let part_count = usize::from(header.particle_count);
        let pin_rows = pin_count.div_ceil(4);
        let part_rows = part_count.div_ceil(4);
        let total_rows = 1 + pin_rows + part_rows;

        let mut row_cursor = 0usize;
        let mut pins_read = 0usize;
        let mut parts_read = 0usize;

        for p_idx in 0..entry.slab_pages {
            if row_cursor >= total_rows {
                break;
            }
            let page = self
                .slabs
                .read_page(entry.slab_start + p_idx * SLAB_ROWS)
                .expect("slab page present");
            for slot in page {
                if row_cursor >= total_rows {
                    break;
                }
                if row_cursor == 0 {
                    // already read header
                } else if row_cursor <= pin_rows {
                    if let SoftBodySlab::Pins(arr) = slot {
                        for item in arr {
                            if pins_read < pin_count {
                                pins.push(*item);
                                pins_read += 1;
                            }
                        }
                    }
                } else if let SoftBodySlab::Particles(arr) = slot {
                    for item in arr {
                        if parts_read < part_count {
                            particles.push(*item);
                            parts_read += 1;
                        }
                    }
                }
                row_cursor += 1;
            }
        }
        header
    }

    pub(crate) fn write_slab(
        &mut self,
        entry: &SoftBodyEntry,
        header: &SoftBodyHeader,
        pins: &[SoftPin],
        particles: &[SoftParticle],
        clear_trailing: bool,
    ) {
        let pin_rows = pins.len().div_ceil(4);
        let part_rows = particles.len().div_ceil(4);
        let total_rows = 1 + pin_rows + part_rows;

        let mut row_cursor = 0usize;
        for p_idx in 0..entry.slab_pages {
            if !clear_trailing && row_cursor >= total_rows {
                break;
            }
            let mut guard = self
                .slabs
                .write_page(entry.slab_start + p_idx * SLAB_ROWS)
                .expect("slab page present");
            let page = &mut *guard;
            for slot in page.iter_mut() {
                let next_val = if row_cursor == 0 {
                    SoftBodySlab::Header(*header)
                } else if row_cursor <= pin_rows {
                    let base = (row_cursor - 1) * 4;
                    let mut arr = [SoftPin::default(); 4];
                    for (k, dst) in arr.iter_mut().enumerate() {
                        if base + k < pins.len() {
                            *dst = pins[base + k];
                        }
                    }
                    SoftBodySlab::Pins(arr)
                } else if row_cursor < total_rows {
                    let base = (row_cursor - 1 - pin_rows) * 4;
                    let mut arr = [SoftParticle::default(); 4];
                    for (k, dst) in arr.iter_mut().enumerate() {
                        if base + k < particles.len() {
                            *dst = particles[base + k];
                        }
                    }
                    SoftBodySlab::Particles(arr)
                } else if clear_trailing {
                    SoftBodySlab::Empty
                } else {
                    break;
                };
                *slot = next_val;
                row_cursor += 1;
            }
        }
    }

    fn clear_slab(&mut self, entry: &SoftBodyEntry) {
        for p_idx in 0..entry.slab_pages {
            let mut guard = self
                .slabs
                .write_page(entry.slab_start + p_idx * SLAB_ROWS)
                .expect("slab page present");
            for slot in guard.iter_mut() {
                *slot = SoftBodySlab::Empty;
            }
        }
    }

    fn alloc_slab(&mut self, needed_pages: u32) -> u32 {
        let mut best_exact: Option<u32> = None;
        let mut best_fit: Option<(u32, u32)> = None;
        for i in 0..self.free_slabs.len() {
            let run = *self.free_slabs.get(i).unwrap();
            if run.pages == needed_pages {
                best_exact = Some(i);
                break;
            }
            if run.pages > needed_pages {
                let replace = best_fit.is_none_or(|(_, best_p)| run.pages < best_p);
                if replace {
                    best_fit = Some((i, run.pages));
                }
            }
        }
        if let Some(i) = best_exact {
            return self.free_slabs.swap_remove(i).unwrap().start;
        }
        if let Some((i, _)) = best_fit {
            let mut run = self.free_slabs.get_mut(i).unwrap();
            let start = run.start;
            run.start += needed_pages * SLAB_ROWS;
            run.pages -= needed_pages;
            return start;
        }
        let start = self.slabs.len();
        debug_assert!(start.is_multiple_of(SLAB_ROWS));
        let total = needed_pages * SLAB_ROWS;
        for _ in 0..total {
            self.slabs.push(SoftBodySlab::Empty);
        }
        start
    }
}

impl SoftWorld {
    /// Creates an empty soft-body world with `floor_y = 0.0` and calm wind.
    pub fn new() -> Self {
        Self::from_state(SoftWorldState::default())
    }

    fn from_state(state: SoftWorldState) -> Self {
        Self {
            state,
            cuts_hash: Cell::new(None),
            #[cfg(debug_assertions)]
            seed: SoftSeed::None,
            #[cfg(debug_assertions)]
            work: Cell::new(SoftWork::default()),
        }
    }

    fn intern_cut(&mut self, topology: SoftTopology) -> u32 {
        for (i, existing) in self.state.cuts.iter().enumerate() {
            if existing.digest == topology.digest && **existing == topology {
                return i as u32;
            }
        }
        let idx = self.state.cuts.len() as u32;
        self.state.cuts.push(Shared::new(topology));
        self.cuts_hash.set(None);
        idx
    }

    /// Spawns a custom soft body from a validated [`SoftTopology`].
    pub fn spawn_custom(
        &mut self,
        topology: SoftTopology,
        color: [f32; 4],
        trim_color: [f32; 4],
        translucency: f32,
        roughness: f32,
    ) -> SoftBodyId {
        self.spawn_custom_offset(
            topology,
            Vec3::ZERO,
            color,
            trim_color,
            translucency,
            roughness,
        )
    }

    fn spawn_custom_offset(
        &mut self,
        topology: SoftTopology,
        offset: Vec3,
        color: [f32; 4],
        trim_color: [f32; 4],
        translucency: f32,
        roughness: f32,
    ) -> SoftBodyId {
        for tet in &topology.tets {
            assert!(tet.rest_vol > 0.0, "every tet rest_vol must be positive");
        }
        let id = SoftBodyId(self.state.next_id);
        self.state.next_id += 1;

        let part_count = topology.rest_positions.len();
        assert!(part_count <= u16::MAX as usize && part_count > 0);
        assert!(topology.default_pins.len() <= u16::MAX as usize);

        let mut particles = Vec::with_capacity(part_count);
        for (&rest_pos, &inv_mass) in topology
            .rest_positions
            .iter()
            .zip(topology.inv_masses.iter())
        {
            let pos = rest_pos + offset;
            particles.push(SoftParticle {
                pos,
                prev_tick_pos: pos,
                vel: Vec3::ZERO,
                inv_mass,
            });
        }

        let mut pins = Vec::with_capacity(topology.default_pins.len());
        for &p_idx in &topology.default_pins {
            let anchor = particles[p_idx as usize].pos;
            pins.push(SoftPin {
                anchor,
                prev_anchor: anchor,
                particle_idx: p_idx,
                active: true,
            });
        }

        let (bounds_min, bounds_max) = compute_bounds(&particles, topology.particle_radius);
        let header = SoftBodyHeader {
            id,
            kind: topology.kind,
            asleep: false,
            quiet_ticks: 0,
            wake_requested: true,
            visible: true,
            particle_count: part_count as u16,
            pin_count: pins.len() as u16,
            color,
            trim_color,
            translucency: clamp_f32(translucency, 0.0, 2.0),
            roughness: clamp_f32(roughness, 0.04, 1.0),
            aero_k: topology.aero_k,
            gravity_scale: topology.gravity_scale,
            damping: topology.damping,
            friction: topology.friction,
            particle_radius: topology.particle_radius,
            rope_half_width: topology.rope_half_width,
            still_threshold: topology.still_threshold,
            wind_wake_threshold: topology.wind_wake_threshold,
            bounds_min,
            bounds_max,
        };

        let pin_rows = pins.len().div_ceil(4);
        let part_rows = particles.len().div_ceil(4);
        let total_rows = 1 + pin_rows + part_rows;
        let needed_pages = (total_rows as u32).div_ceil(SLAB_ROWS);
        let slab_start = self.state.alloc_slab(needed_pages);
        let cut_idx = self.intern_cut(topology);

        let entry = SoftBodyEntry {
            slab_start,
            slab_pages: needed_pages,
            cut_idx,
        };
        self.state
            .write_slab(&entry, &header, &pins, &particles, true);
        self.state.bodies.insert(id, entry);
        id
    }

    /// Spawns a billowing swallowtail silk pennant from [`BannerSpec`].
    pub fn spawn_banner(&mut self, spec: &BannerSpec) -> SoftBodyId {
        let topo = build_banner(spec);
        self.spawn_custom(
            topo,
            spec.color,
            spec.trim_color,
            spec.translucency,
            spec.roughness,
        )
    }

    /// Spawns a swinging 1D rope chain from [`RopeSpec`].
    pub fn spawn_rope(&mut self, spec: &RopeSpec) -> SoftBodyId {
        let topo = build_rope(spec);
        self.spawn_custom(topo, spec.color, spec.trim_color, 0.05, spec.roughness)
    }

    /// Spawns a volume-preserving rounded 3x3x3 jelly cushion from [`JellySpec`].
    pub fn spawn_jelly(&mut self, spec: &JellySpec) -> SoftBodyId {
        let topo = build_jelly(spec);
        self.spawn_custom_offset(
            topo,
            spec.center,
            spec.color,
            spec.trim_color,
            spec.translucency,
            spec.roughness,
        )
    }

    /// Drops a squishy jelly cushion at `origin`, evicting the oldest active jelly if `max_jellies` is reached.
    pub fn drop_jelly(&mut self, origin: Vec3, color: [f32; 4], max_jellies: usize) -> SoftBodyId {
        let trim = [
            (color[0] + 0.35).min(1.0),
            (color[1] + 0.35).min(1.0),
            (color[2] + 0.35).min(1.0),
            1.0,
        ];
        let spec = JellySpec {
            center: origin,
            color,
            trim_color: trim,
            ..JellySpec::default()
        };
        self.drop_jelly_spec(&spec, max_jellies)
    }

    /// Drops a custom-configured jelly cushion, evicting the oldest active jelly when at `max_jellies`.
    pub fn drop_jelly_spec(&mut self, spec: &JellySpec, max_jellies: usize) -> SoftBodyId {
        if max_jellies > 0 {
            let mut jelly_ids = Vec::new();
            for (id, entry) in self.state.bodies.iter() {
                if self.state.read_header(entry).kind == SoftKind::Jelly {
                    jelly_ids.push(*id);
                }
            }
            shared_sort_by_key(&mut jelly_ids, |id| id.0 as u64);
            let mut count = jelly_ids.len();
            let mut cursor = 0usize;
            while count >= max_jellies && cursor < jelly_ids.len() {
                self.despawn(jelly_ids[cursor]);
                cursor += 1;
                count -= 1;
            }
        }
        self.spawn_jelly(spec)
    }

    /// Removes a soft body and returns its page slab to the free list.
    pub fn despawn(&mut self, id: SoftBodyId) -> bool {
        let Some(entry) = self.state.bodies.remove(&id) else {
            return false;
        };
        self.state.clear_slab(&entry);
        self.state.free_slabs.push(SlabRun {
            start: entry.slab_start,
            pages: entry.slab_pages,
        });
        true
    }

    /// Sets the analytical floor plane height and wakes any bodies currently near or below it.
    pub fn set_floor_y(&mut self, y: f32) {
        self.state.floor_y = y;
        self.wake_all();
    }

    pub fn floor_y(&self) -> f32 {
        self.state.floor_y
    }

    /// Adds a static axis-aligned box collider and wakes any intersecting sleepers.
    pub fn add_box(&mut self, min: Vec3, max: Vec3) {
        let lo = Vec3::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z));
        let hi = Vec3::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z));
        self.state.boxes.push(StaticBox { min: lo, max: hi });
        self.wake_overlapping(lo, hi);
    }

    /// Adds a static sphere collider and wakes any intersecting sleepers.
    pub fn add_sphere(&mut self, center: Vec3, radius: f32) {
        let r = radius.max(0.0);
        self.state.spheres.push(StaticSphere { center, radius: r });
        let ext = Vec3::splat(r);
        self.wake_overlapping(center - ext, center + ext);
    }

    /// Removes all box and sphere colliders and wakes resting bodies.
    pub fn clear_colliders(&mut self) {
        self.state.boxes = PagedVec::new();
        self.state.spheres = PagedVec::new();
        self.wake_all();
    }

    pub fn boxes(&self) -> impl Iterator<Item = StaticBox> + '_ {
        self.state.boxes.iter().copied()
    }

    pub fn spheres(&self) -> impl Iterator<Item = StaticSphere> + '_ {
        self.state.spheres.iter().copied()
    }

    /// Sets ambient wind direction and speed (`m/s`).
    pub fn set_wind(&mut self, base_dir: Vec3, base_strength: f32) {
        let dir = safe_normalize(base_dir);
        self.state.wind.base_dir = if dir.dot(dir) > 0.0 { dir } else { Vec3::X };
        self.state.wind.base_strength = base_strength.max(0.0);
    }

    pub fn wind(&self) -> WindState {
        self.state.wind
    }

    /// Triggers a deterministic wind gust envelope lasting `duration_ticks`.
    pub fn trigger_gust(&mut self, dir: Vec3, strength: f32, duration_ticks: u32) {
        let n = safe_normalize(dir);
        self.state.wind.gust_dir = if n.dot(n) > 0.0 { n } else { Vec3::X };
        self.state.wind.gust_strength = strength.max(0.0);
        self.state.wind.gust_ticks_left = duration_ticks;
        self.state.wind.gust_total_ticks = duration_ticks;
    }

    /// Applies an immediate velocity impulse near `world_point` on `id` and wakes that body.
    pub fn pluck(&mut self, id: SoftBodyId, world_point: Vec3, impulse: Vec3, radius: f32) -> bool {
        let Some(entry) = self.state.bodies.get(&id).copied() else {
            return false;
        };
        let mut pins = Vec::new();
        let mut particles = Vec::new();
        let mut header = self.state.read_slab(&entry, &mut pins, &mut particles);
        let r = radius.max(0.05);

        let mut hit = false;
        for p in &mut particles {
            if p.inv_mass <= 0.0 {
                continue;
            }
            let d = dist_f32(p.pos, world_point);
            if d <= r {
                let w = 0.35 + 0.65 * (1.0 - d / r);
                p.vel += impulse * w;
                hit = true;
            }
        }
        if !hit {
            let mut best: Option<(usize, f32)> = None;
            for (i, p) in particles.iter().enumerate() {
                if p.inv_mass <= 0.0 {
                    continue;
                }
                let d = dist_f32(p.pos, world_point);
                if best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((i, d));
                }
            }
            if let Some((idx, d)) = best.filter(|&(_, d)| d <= r * 3.0) {
                let w = (1.0 - d / (r * 3.0)).max(0.25);
                particles[idx].vel += impulse * w;
                hit = true;
            }
        }
        if !hit {
            return false;
        }
        header.asleep = false;
        header.quiet_ticks = 0;
        header.wake_requested = true;
        self.state
            .write_slab(&entry, &header, &pins, &particles, false);
        true
    }

    /// Moves a pin anchor by its pin slot index without overwriting `prev_anchor`.
    pub fn set_pin(&mut self, id: SoftBodyId, pin_idx: usize, anchor: Vec3) -> bool {
        let Some(entry) = self.state.bodies.get(&id).copied() else {
            return false;
        };
        let mut pins = Vec::new();
        let mut particles = Vec::new();
        let mut header = self.state.read_slab(&entry, &mut pins, &mut particles);
        let Some(pin) = pins.get_mut(pin_idx) else {
            return false;
        };
        pin.anchor = anchor;
        pin.active = true;
        header.asleep = false;
        header.quiet_ticks = 0;
        header.wake_requested = true;
        self.state
            .write_slab(&entry, &header, &pins, &particles, false);
        true
    }

    /// Moves or attaches a pin anchor by particle index.
    pub fn set_pin_by_particle(&mut self, id: SoftBodyId, particle_idx: u16, anchor: Vec3) -> bool {
        let Some(entry) = self.state.bodies.get(&id).copied() else {
            return false;
        };
        let mut pins = Vec::new();
        let mut particles = Vec::new();
        let header = self.state.read_slab(&entry, &mut pins, &mut particles);
        if let Some(pos) = pins.iter().position(|p| p.particle_idx == particle_idx) {
            drop((pins, particles, header));
            return self.set_pin(id, pos, anchor);
        }
        false
    }

    /// Shows or hides a soft body during rendering.
    pub fn set_visible(&mut self, id: SoftBodyId, visible: bool) -> bool {
        let Some(entry) = self.state.bodies.get(&id).copied() else {
            return false;
        };
        let mut guard = self.state.slabs.write_page(entry.slab_start).unwrap();
        if let SoftBodySlab::Header(ref mut h) = guard[0] {
            h.visible = visible;
            return true;
        }
        false
    }

    fn wake_all(&mut self) {
        let ids: Vec<SoftBodyId> = self.state.bodies.iter().map(|(id, _)| *id).collect();
        for id in ids {
            let entry = *self.state.bodies.get(&id).unwrap();
            let h = self.state.read_header(&entry);
            if h.asleep && !h.wake_requested {
                let mut guard = self.state.slabs.write_page(entry.slab_start).unwrap();
                if let SoftBodySlab::Header(ref mut mut_h) = guard[0] {
                    mut_h.wake_requested = true;
                    mut_h.quiet_ticks = 0;
                }
            }
        }
    }

    fn wake_overlapping(&mut self, c_min: Vec3, c_max: Vec3) {
        let ids: Vec<SoftBodyId> = self.state.bodies.iter().map(|(id, _)| *id).collect();
        for id in ids {
            let entry = *self.state.bodies.get(&id).unwrap();
            let h = self.state.read_header(&entry);
            if !h.asleep || h.wake_requested {
                continue;
            }
            let overlaps = h.bounds_max.x >= c_min.x
                && h.bounds_min.x <= c_max.x
                && h.bounds_max.y >= c_min.y
                && h.bounds_min.y <= c_max.y
                && h.bounds_max.z >= c_min.z
                && h.bounds_min.z <= c_max.z;
            if overlaps {
                let mut guard = self.state.slabs.write_page(entry.slab_start).unwrap();
                if let SoftBodySlab::Header(ref mut mut_h) = guard[0] {
                    mut_h.wake_requested = true;
                    mut_h.quiet_ticks = 0;
                }
            }
        }
    }

    pub fn body_count(&self) -> usize {
        self.state.bodies.len()
    }

    pub fn body_ids(&self) -> Vec<SoftBodyId> {
        self.state.bodies.iter().map(|(id, _)| *id).collect()
    }

    pub fn body_kind(&self, id: SoftBodyId) -> Option<SoftKind> {
        let entry = self.state.bodies.get(&id)?;
        Some(self.state.read_header(entry).kind)
    }

    pub fn body_header(&self, id: SoftBodyId) -> Option<SoftBodyHeader> {
        let entry = self.state.bodies.get(&id)?;
        Some(self.state.read_header(entry))
    }

    pub fn topology(&self, id: SoftBodyId) -> Option<&SoftTopology> {
        let entry = self.state.bodies.get(&id)?;
        Some(&self.state.cuts[entry.cut_idx as usize])
    }

    pub fn is_asleep(&self, id: SoftBodyId) -> Option<bool> {
        let entry = self.state.bodies.get(&id)?;
        Some(self.state.read_header(entry).asleep)
    }

    /// True if any simulated body is awake or has a pending wake condition.
    pub fn any_awake(&self) -> bool {
        let wind_peak = crate::solver::wind_peak_speed(&self.state.wind);
        for (_, entry) in self.state.bodies.iter() {
            let h = self.state.read_header(entry);
            if !h.asleep || h.wake_requested {
                return true;
            }
            let pin_count = usize::from(h.pin_count);
            if pin_count > 0 {
                let page = self.state.slabs.read_page(entry.slab_start).unwrap();
                let pin_rows = pin_count.div_ceil(4);
                let mut seen = 0usize;
                for r in 0..pin_rows.min(page.len().saturating_sub(1)) {
                    if let SoftBodySlab::Pins(arr) = page[1 + r] {
                        for p in arr {
                            if seen < pin_count {
                                if p.active && p.anchor != p.prev_anchor {
                                    return true;
                                }
                                seen += 1;
                            }
                        }
                    }
                }
            }
            if h.aero_k > 0.0 && wind_peak > h.wind_wake_threshold {
                return true;
            }
        }
        false
    }

    pub fn particle_count(&self, id: SoftBodyId) -> Option<usize> {
        let entry = self.state.bodies.get(&id)?;
        Some(usize::from(self.state.read_header(entry).particle_count))
    }

    pub fn particle(&self, id: SoftBodyId, idx: usize) -> Option<SoftParticle> {
        let entry = self.state.bodies.get(&id)?;
        let h = self.state.read_header(entry);
        if idx >= usize::from(h.particle_count) {
            return None;
        }
        let pin_rows = usize::from(h.pin_count).div_ceil(4);
        let row_in_slab = 1 + pin_rows + idx / 4;
        let lane = idx % 4;
        let page_offset = (row_in_slab as u32 / SLAB_ROWS) * SLAB_ROWS;
        let row_in_page = row_in_slab % SLAB_ROWS as usize;
        let page = self.state.slabs.read_page(entry.slab_start + page_offset)?;
        match page[row_in_page] {
            SoftBodySlab::Particles(arr) => Some(arr[lane]),
            _ => None,
        }
    }

    pub fn particle_pos(&self, id: SoftBodyId, idx: usize) -> Option<Vec3> {
        self.particle(id, idx).map(|p| p.pos)
    }

    pub fn particle_prev_tick_pos(&self, id: SoftBodyId, idx: usize) -> Option<Vec3> {
        self.particle(id, idx).map(|p| p.prev_tick_pos)
    }

    pub fn particle_vel(&self, id: SoftBodyId, idx: usize) -> Option<Vec3> {
        self.particle(id, idx).map(|p| p.vel)
    }

    pub fn interpolated_particle_pos(
        &self,
        id: SoftBodyId,
        idx: usize,
        phase: f32,
    ) -> Option<Vec3> {
        let p = self.particle(id, idx)?;
        let t = clamp_f32(phase, 0.0, 1.0);
        Some(p.prev_tick_pos + (p.pos - p.prev_tick_pos) * t)
    }

    /// World position of a rope chain's middle node (ideal for attaching lanterns and lights).
    pub fn rope_midpoint(&self, id: SoftBodyId) -> Option<Vec3> {
        let count = self.particle_count(id)?;
        if count == 0 {
            return None;
        }
        self.particle_pos(id, count / 2)
    }

    /// Phase-interpolated world position of a rope chain's middle node for 120 Hz look sync.
    pub fn rope_midpoint_interpolated(&self, id: SoftBodyId, phase: f32) -> Option<Vec3> {
        let count = self.particle_count(id)?;
        if count == 0 {
            return None;
        }
        self.interpolated_particle_pos(id, count / 2, phase)
    }

    pub fn body_bounds(&self, id: SoftBodyId) -> Option<(Vec3, Vec3)> {
        let h = self.body_header(id)?;
        Some((h.bounds_min, h.bounds_max))
    }

    pub fn body_rest_volume(&self, id: SoftBodyId) -> Option<f32> {
        let entry = self.state.bodies.get(&id)?;
        let topo = &self.state.cuts[entry.cut_idx as usize];
        Some(topo.tets.iter().map(|t| t.rest_vol).sum())
    }

    pub fn body_volume(&self, id: SoftBodyId) -> Option<f32> {
        let entry = self.state.bodies.get(&id)?;
        let mut pins = Vec::new();
        let mut particles = Vec::new();
        self.state.read_slab(entry, &mut pins, &mut particles);
        let topo = &self.state.cuts[entry.cut_idx as usize];
        let mut vol = 0.0f32;
        for tet in &topo.tets {
            let six = tet_signed_six_volume(
                particles[tet.indices[0] as usize].pos,
                particles[tet.indices[1] as usize].pos,
                particles[tet.indices[2] as usize].pos,
                particles[tet.indices[3] as usize].pos,
            );
            vol += six / 6.0;
        }
        Some(vol)
    }

    pub fn min_tet_volume(&self, id: SoftBodyId) -> Option<f32> {
        let entry = self.state.bodies.get(&id)?;
        let mut pins = Vec::new();
        let mut particles = Vec::new();
        self.state.read_slab(entry, &mut pins, &mut particles);
        let topo = &self.state.cuts[entry.cut_idx as usize];
        let mut min_v: Option<f32> = None;
        for tet in &topo.tets {
            let v = tet_signed_six_volume(
                particles[tet.indices[0] as usize].pos,
                particles[tet.indices[1] as usize].pos,
                particles[tet.indices[2] as usize].pos,
                particles[tet.indices[3] as usize].pos,
            ) / 6.0;
            min_v = Some(min_v.map_or(v, |m| m.min(v)));
        }
        min_v
    }

    /// Injects a deterministic W1 test fault into development builds.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject_seed(&mut self, seed: SoftSeed) {
        self.seed = seed;
    }

    #[cfg(debug_assertions)]
    pub fn seed(&self) -> SoftSeed {
        self.seed
    }

    #[cfg(debug_assertions)]
    pub fn work(&self) -> SoftWork {
        self.work.get()
    }

    #[cfg(debug_assertions)]
    pub fn reset_work(&mut self) {
        self.work.set(SoftWork::default());
        self.state.slabs.work().reset();
        self.state.bodies.work().reset();
    }

    #[cfg(debug_assertions)]
    pub fn slab_counters(&self) -> exact_game_store::Counters {
        self.state.slabs.work().counters()
    }
}
