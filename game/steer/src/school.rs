//! Batched school steering (separation, alignment, cohesion) over `exact-game-spatial`.
use crate::motion::{
    check_ge0, check_pose, forward_of, motion, w_add, w_len, w_scale, w_sub, w_unit_v, wp,
};
#[cfg(debug_assertions)]
use crate::motion::{proj, unit_or, Wide};
use crate::{is_fault, Plane, Steer};
use exact_game_core::data::{shared_sort_by_with, SortScratch};
use exact_game_core::{Entity, WorldPose};
use exact_game_math::{sin_cos, sqrt, Pose, Vec3};
use exact_game_spatial::{Filter, Near, Nearest, View};
type SchoolPose = (u32, Pose, Vec3);
/// Caller-owned school storage retained so steady ticks allocate nothing.
///
/// Safe across restores and worlds. Each nonempty call scans the whole `WorldPose` column. Pose
/// capacity keeps its highest seen index, but clearing stops at the column's current extent.
#[derive(Default)]
pub struct SchoolScratch {
    poses: Vec<Option<SchoolPose>>,
    requests: Vec<Nearest>,
    found: Vec<Vec<Near>>,
    sort: SortScratch,
}
impl exact_game_core::Scratch for SchoolScratch {
    fn clear(&mut self) {} // Every use overwrites its projection and result lists before reading.
}
impl SchoolScratch {
    /// Creates empty scratch; call once and keep it between school ticks, restores, and worlds.
    pub fn new() -> Self {
        Self::default()
    }
    fn pose(&self, entity: Entity) -> Option<SchoolPose> {
        self.poses
            .get(entity.index as usize)
            .and_then(|slot| slot.as_ref())
            .copied()
            .filter(|pose| pose.0 == entity.generation)
    }
}
fn order_near(found: &mut [Near], scratch: &mut SortScratch) {
    if found.len() > 32 {
        shared_sort_by_with(found, scratch, |a, b| a.entity.index.cmp(&b.entity.index));
        return;
    }
    for i in 1..found.len() {
        let mut at = i;
        while at > 0 && found[at].entity.index < found[at - 1].entity.index {
            found.swap(at, at - 1);
            at -= 1;
        }
    }
}
/// Rules for [`school_each`]: neighbourhood search, flocking weights, filter, and limits.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SchoolRule {
    pub radius: f32,
    pub max_neighbours: usize,
    pub separation_radius: f32,
    pub separation: f32,
    pub alignment: f32,
    pub cohesion: f32,
    pub filter: Filter,
    pub limits: crate::Limits,
}

impl SchoolRule {
    /// Creates a rule searching within `radius` for up to `max_neighbours` (`Filter::ALL`, unit weights).
    pub const fn new(radius: f32, max_neighbours: usize, limits: crate::Limits) -> Self {
        Self {
            radius,
            max_neighbours,
            separation_radius: 0.0,
            separation: 1.0,
            alignment: 1.0,
            cohesion: 1.0,
            filter: Filter::ALL,
            limits,
        }
    }
    /// Sets the separation radius and weight.
    pub const fn with_separation(mut self, radius: f32, weight: f32) -> Self {
        (self.separation_radius, self.separation) = (radius, weight);
        self
    }
    /// Sets the separation, alignment, and cohesion weights.
    pub const fn with_weights(mut self, separation: f32, alignment: f32, cohesion: f32) -> Self {
        (self.separation, self.alignment, self.cohesion) = (separation, alignment, cohesion);
        self
    }
    /// Sets the spatial neighbour filter (preserved alongside self-exclusion).
    pub const fn with_filter(mut self, filter: Filter) -> Self {
        self.filter = filter;
        self
    }
}
#[cfg(debug_assertions)]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchoolWork {
    /// Candidates returned by the spatial index before dropping self and truncating.
    pub returned: u64,
    /// Neighbours accumulated after dropping self and truncating to `max_neighbours`.
    pub visits: u64,
}
fn coincident_dir(a: Entity, b: Entity, plane: Option<Plane>) -> Vec3 {
    let key = |e: Entity| (e.generation as u64) << 32 | e.index as u64;
    let (lo, hi, sign) = match (a.index, a.generation) < (b.index, b.generation) {
        true => (key(a), key(b), 1.0f32),
        false => (key(b), key(a), -1.0f32),
    };
    let mut h = lo.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ hi.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    let angle = ((h >> 40) as f32 / 16_777_216.0) * core::f32::consts::TAU - core::f32::consts::PI;
    if let Some(p) = plane {
        return p.project(p.dir(angle) * sign);
    }
    let z = (((h >> 16) & 0xff_ffff) as f32 / 16_777_216.0) * 2.0 - 1.0;
    let (r, (s, c)) = (sqrt((1.0 - z * z).max(0.0)), sin_cos(angle));
    Vec3::new(r * c, z, r * s) * sign
}
fn steer_one(
    entity: Entity,
    from: Pose,
    ahead: Vec3,
    nb: impl IntoIterator<Item = (Entity, Pose, Vec3)>,
    rule: &SchoolRule,
) -> Steer {
    let (pl, max_s) = (rule.limits.effective_plane(), rule.limits.max_speed());
    let from_p = wp(from.translation, pl);
    let sep_r = f64::from(rule.separation_radius);
    let (mut apart, mut heading, mut rel_centre) = ([0.0f64; 3], [0.0f64; 3], [0.0f64; 3]);
    let mut count = 0usize;
    for (oe, op, other_ahead) in nb {
        count += 1;
        let other_p = wp(op.translation, pl);
        let away = w_sub(from_p, other_p);
        let d = w_len(away);
        if sep_r > 0.0 && d < sep_r {
            let push = match d > 0.0 {
                true => w_scale(away, (1.0 - d / sep_r) / d),
                false => wp(coincident_dir(entity, oe, pl), pl),
            };
            w_add(&mut apart, push, 1.0);
        }
        w_add(&mut heading, wp(other_ahead, pl), 1.0);
        w_add(&mut rel_centre, w_sub(other_p, from_p), 1.0);
    }
    #[cfg(debug_assertions)]
    if is_fault!(rule.limits, NarrowSchoolWeights) {
        let narrow = |w: Wide| Vec3::new(w[0] as f32, w[1] as f32, w[2] as f32);
        let mut w32 = ahead + narrow(apart) * rule.separation;
        if count != 0 {
            w32 += unit_or(narrow(heading), Vec3::ZERO) * rule.alignment;
            w32 += unit_or(narrow(rel_centre), Vec3::ZERO) * rule.cohesion;
        }
        return motion(from, unit_or(proj(w32, pl), ahead), max_s, rule.limits);
    }
    let (w_sep, w_ali, w_coh) = (
        f64::from(rule.separation),
        f64::from(rule.alignment),
        f64::from(rule.cohesion),
    );
    let mut want = wp(ahead, pl);
    w_add(&mut want, apart, w_sep);
    if count != 0 {
        let (hl, cl) = (w_len(heading), w_len(rel_centre));
        if hl > 1e-6 {
            w_add(&mut want, heading, w_ali / hl);
        }
        if cl > 0.0 {
            w_add(&mut want, rel_centre, w_coh / cl);
        }
    }
    let wl = w_len(want);
    let scale = 1.0 + w_len(apart) * w_sep + w_ali + w_coh;
    let dir = match wl > 1e-6 && wl > 1e-12 * scale {
        true => w_unit_v(want, wl, pl),
        false => ahead,
    };
    motion(from, dir, max_s, rule.limits)
}

#[cfg(debug_assertions)]
fn scan_all(movers: &[Entity], poses: &[Pose], rule: &SchoolRule, out: &mut [Steer]) -> (u64, u64) {
    use crate::motion::{w_dot, wide};
    let (mut returned, mut visits) = (0u64, 0u64);
    let r2 = f64::from(rule.radius) * f64::from(rule.radius);
    let (mut cands, mut chosen, mut sort) = (Vec::new(), Vec::new(), SortScratch::new());
    for (i, (&e, &from)) in movers.iter().zip(poses).enumerate() {
        let fw = wide(from.translation);
        cands.clear();
        for (j, (&oe, &op)) in movers.iter().zip(poses).enumerate() {
            if i != j {
                returned += 1;
                let d = w_sub(wide(op.translation), fw);
                let d2 = w_dot(d, d);
                if d2 <= r2 {
                    cands.push((d2, oe, op));
                }
            }
        }
        shared_sort_by_with(&mut cands, &mut sort, |a, b| {
            a.0.total_cmp(&b.0).then(a.1.index.cmp(&b.1.index))
        });
        cands.truncate(rule.max_neighbours);
        shared_sort_by_with(&mut cands, &mut sort, |a, b| a.1.index.cmp(&b.1.index));
        visits += cands.len() as u64;
        chosen.clear();
        chosen.extend(cands.iter().map(|&(_, oe, op)| {
            (
                oe,
                op,
                forward_of(op.rotation, rule.limits.effective_plane()),
            )
        }));
        out[i] = steer_one(
            e,
            from,
            forward_of(from.rotation, rule.limits.effective_plane()),
            chosen.iter().copied(),
            rule,
        );
    }
    (returned, visits)
}

fn school_impl(
    view: &View<'_>,
    movers: &[Entity],
    r: &SchoolRule,
    scratch: &mut SchoolScratch,
    out: &mut [Steer],
) -> (u64, u64) {
    let (ml, ol) = (movers.len(), out.len());
    if ml != ol {
        crate::refusal::school_len(ol, ml);
    }
    check_ge0("rule.radius", r.radius);
    check_ge0("rule.separation_radius", r.separation_radius);
    check_ge0("rule.separation", r.separation);
    check_ge0("rule.alignment", r.alignment);
    check_ge0("rule.cohesion", r.cohesion);
    if ml == 0 {
        return (0, 0);
    }
    let reader = view.reader();
    let plane = r.limits.effective_plane();
    let keep_projection = is_fault!(r.limits, KeepSchoolProjection);
    let mut clear_from = 0usize;
    reader
        .query::<&WorldPose>()
        .for_each_entity(|entity, world_pose| {
            let pose = reader.admit_world_pose(entity, world_pose);
            if is_fault!(r.limits, CheckAllSchoolPoses) {
                check_pose("school WorldPose", pose);
            }
            let at = entity.index as usize;
            scratch.poses.resize(scratch.poses.len().max(at + 1), None);
            if !keep_projection {
                scratch.poses[clear_from..=at].fill(None);
                clear_from = at + 1;
            }
            scratch.poses[at] = Some((entity.generation, pose, forward_of(pose.rotation, plane)));
        });
    if !keep_projection {
        scratch.poses.truncate(clear_from);
    }
    for (i, &e) in movers.iter().enumerate() {
        let Some(pose) = scratch.pose(e) else {
            crate::refusal::school_missing_pose(i, e.index, e.generation);
        };
        check_pose("mover WorldPose", pose.1);
    }
    #[cfg(debug_assertions)]
    if is_fault!(r.limits, ScanAllMovers) {
        let poses: Vec<Pose> = movers
            .iter()
            .map(|&entity| scratch.pose(entity).expect("a checked mover pose").1)
            .collect();
        return scan_all(movers, &poses, r, out);
    }
    let ov = is_fault!(r.limits, OverwriteFilter);
    let excludes_self = ov || r.filter == Filter::ALL;
    let k = r
        .max_neighbours
        .saturating_add(usize::from(r.max_neighbours > 0 && !excludes_self));
    scratch.requests.clear();
    scratch.requests.reserve(ml);
    for &mover in movers {
        let filter = if excludes_self {
            r.filter.except(mover)
        } else {
            r.filter
        };
        scratch.requests.push(Nearest {
            point: scratch.poses[mover.index as usize]
                .expect("a checked mover pose")
                .1
                .translation,
            max: Some(r.radius),
            k,
            filter,
        });
    }
    scratch
        .found
        .resize_with(scratch.found.len().max(ml), Vec::new);
    if is_fault!(r.limits, ShrinkNeighbourLists) {
        scratch.found.truncate(ml);
    }
    let found_lists = &mut scratch.found[..ml];
    if is_fault!(r.limits, FreshNeighbourLists) {
        found_lists.iter_mut().for_each(|list| *list = Vec::new());
    }
    view.nearest_each(&scratch.requests, found_lists);
    let idx_order = is_fault!(r.limits, IndexOrder);
    let (mut returned, mut visits) = (0u64, 0u64);
    for (i, found) in found_lists.iter_mut().enumerate() {
        let e = movers[i];
        let from = scratch.poses[e.index as usize]
            .as_ref()
            .copied()
            .expect("a checked mover pose");
        if cfg!(debug_assertions) {
            returned += found.len() as u64;
        }
        let mut keep = 0;
        for read in 0..found.len() {
            if found[read].entity != e {
                found[keep] = found[read];
                keep += 1;
            }
        }
        found.truncate(keep.min(r.max_neighbours));
        if !idx_order {
            order_near(found, &mut scratch.sort);
        }
        if cfg!(debug_assertions) {
            visits += found.len() as u64;
        }
        let neighbours = found.iter().filter_map(|n| {
            scratch
                .poses
                .get(n.entity.index as usize)
                .and_then(Option::as_ref)
                .copied()
                .filter(|pose| pose.0 == n.entity.generation)
                .map(|pose| {
                    check_pose("neighbour WorldPose", pose.1);
                    (n.entity, pose.1, pose.2)
                })
        });
        out[i] = steer_one(e, from.1, from.2, neighbours, r);
    }
    (returned, visits)
}

/// Steer every mover in `movers` as a school in one spatial batch against `view`.
///
/// Excludes self in an `ALL` request; for another filter, requests one extra, preserves the filter,
/// then drops self. It truncates to `rule.max_neighbours`, sums in ascending entity-index order,
/// and accumulates, weights, and normalizes in `f64` before narrowing once at the end.
///
/// # Cost
/// Spread movers scale linearly with `movers.len()`. In a single crowded cell of `M` movers,
/// `View::nearest_each` materializes all `M * M` `(request, occupant)` pairs before keeping `k`;
/// bounding a crowded cell to its neighbours requires a spatial nearest query that keeps at most
/// `k` candidates per request without materializing a cell's occupants for every request.
///
/// Refuses mismatched lengths, negative/non-finite weights or radii, missing mover `WorldPose`, or
/// invalid poses on a mover or a neighbour retained after filtering and truncation.
pub fn school_each(view: &View<'_>, movers: &[Entity], rule: &SchoolRule, out: &mut [Steer]) {
    let _ = school_impl(view, movers, rule, &mut SchoolScratch::new(), out);
}

/// [`school_each`] with storage that allocates nothing after its greatest-size call.
///
/// Keep the scratch across restores and worlds. A call scans the whole `WorldPose` column; pose
/// capacity follows its highest seen index, while clearing is bounded by its current extent.
pub fn school_each_buffered(
    view: &View<'_>,
    movers: &[Entity],
    rule: &SchoolRule,
    scratch: &mut SchoolScratch,
    out: &mut [Steer],
) {
    let _ = school_impl(view, movers, rule, scratch, out);
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn school_each_counted(
    v: &View<'_>,
    m: &[Entity],
    r: &SchoolRule,
    out: &mut [Steer],
) -> SchoolWork {
    let (returned, visits) = school_impl(v, m, r, &mut SchoolScratch::new(), out);
    SchoolWork { returned, visits }
}
