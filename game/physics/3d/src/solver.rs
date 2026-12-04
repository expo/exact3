mod lanes;
pub(crate) use lanes::anchors;
mod row;
use super::*;
pub(crate) use row::*;

pub(crate) type MapRow = (
    ManifoldKey,
    Option<ManifoldMeta3D>,
    ManifoldImpulse3D,
    Option<(ManifoldImpulse3D, u32)>,
    u32,
);
#[derive(Default)]
pub(crate) struct SolverScratch {
    /// Seed: rolling resistance unbounded by the normal impulse.
    #[cfg(test)]
    pub(crate) roll_seed: bool,
    /// Seed: each row reads the roll at its solve position, not its own.
    #[cfg(test)]
    pub(crate) order_seed: bool,
    #[cfg(test)]
    pub(crate) probe: crate::support_tests::LoadProbe,
    pub bodies: Vec<Body>,
    /// Compact solver-owned body velocity and pose arrays, sized once and synced
    /// around drift and at finalization so inner passes stay in L1 cache.
    vels: Vec<BodyVel>,
    poses: Vec<BodyPose>,
    speed_l1: Vec<(f32, f32)>,
    /// Where a step is watched for pushes, the contact keys whose normal
    /// impulse was positive in any substep.
    pub(crate) pushes: Option<Vec<ManifoldKey>>,
    #[cfg(physics_profile)]
    pub profile: Profile,
    pub gather_work: WorkCell,
    #[cfg(test)]
    pub(crate) solver_visits: u64,
    #[cfg(test)]
    pub(crate) repeat_solver: bool,
    roots: Vec<usize>,
    minimum: Vec<u16>,
    order: Vec<RowOrder>,
    counts: Vec<u32>,
    scratch_seq: Vec<usize>,
    sequence: Vec<usize>,
    batches: Batches,
    groups: Vec<Group>,
    packs: Vec<lanes::Pack>,
    pack_aux: Vec<lanes::PackAux>,
    scalar_points: Vec<RowPoints>,
    /// Whether the last solve took the batched walk.
    pub(crate) wide: bool,
    /// The scratch the last solve's admission left, and what the batched walk
    /// would have charged.
    #[cfg(test)]
    pub(crate) room: [u64; 2],
    /// Take the row walk whatever the scratch: the order and arithmetic of the step
    /// before batches, which the batched walk is compared with.
    #[cfg(any(test, physics_lanes_check))]
    pub(crate) scalar: bool,
    /// The scalar reference each pack operation is compared with.
    #[cfg(physics_lanes_check)]
    pub(crate) shadow: lanes::check::Shadow,
    /// Skip the first group of the first velocity pass, timer intact: a seeded
    /// shortfall the phase check must refuse.
    #[cfg(physics_profile)]
    pub seed_skip_group: bool,
    pub previous: Vec<ManifoldKey>,
    pub observations: Vec<(Pair, bool)>,
    pub maps: Vec<MapRow>,
    pub deleted: Vec<(Entity, ManifoldKey)>,
    pub inserted: u64,
    pub rows: Vec<Row>,
    /// Each row's rolling resistance, in a world that registers the column;
    /// empty otherwise, so an ordinary world's rows carry none of it.
    pub(crate) rolls: Vec<Roll>,
    /// Whether the world registers rolling resistance.
    pub(crate) rolling: bool,
    pub geometry: GeoScratch,
    pub degraded: u64,
    pub visits: u64,
    /// Batch setups since the last step's report.
    pub(crate) batch_setups: u64,
    pub ccd: ccd::Drift,
}
/// A swept pair: its key, its bodies' slots, its restitution and its accepted
/// approach side (zero when none).
pub(crate) type Sweep = (ManifoldKey, [usize; 2], f32, V, ccd::Support);
/// A row's island, kind, gravity bucket, manifold key and joint, then its index.
type RowOrder = (usize, bool, i32, ManifoldKey, Option<Entity>, usize);
/// Row `i`'s rolling resistance after its pass, against the normal impulse the
/// pass left (LLP 1188 D2).
fn roll(rolls: &mut [Roll], rows: &[Row], i: usize, b: &mut [Body]) -> u64 {
    match rolls.get_mut(i) {
        Some(r) if r.arm > 0. && rows[i].joint.is_none() => {
            r.resist(&rows[i], b);
            1
        }
        _ => 0,
    }
}
/// The held supports' relaxation over the live state, visiting rows in the
/// order they were gathered: in the batched walk the velocities are in `vels`
/// and a packed row's impulses and gaps in its pack.
type Live<'a> = (bool, &'a [Group], &'a [lanes::Pack], &'a [lanes::PackAux]);
fn relax_held(
    ccd: &mut ccd::Drift,
    (wide, groups, packs, aux): Live,
    rows: &[Row],
    points: &[RowPoints],
    b: &mut [Body],
    vels: &mut [BodyVel],
) {
    if !wide {
        ccd.relax_held_supports(b, rows, |k| k, |r| rows[r].bears_load(&points[r]));
        return;
    }
    let mut loaded = vec![false; rows.len()];
    for g in groups {
        let p = g.pack as usize;
        if g.lanes {
            for k in 0..g.rows().len() {
                loaded[aux[p].rows[k] as usize] = packs[p].bears_load(&aux[p], k);
            }
        } else {
            loaded[g.rows[0]] = rows[g.rows[0]].bears_load(&points[p]);
        }
    }
    for (body, vel) in b.iter_mut().zip(vels.iter()) {
        body.v = vel.v;
        body.spin = vel.spin;
    }
    ccd.relax_held_supports(b, rows, |k| k, |r| loaded[r]);
    for (body, vel) in b.iter().zip(vels.iter_mut()) {
        vel.v = body.v;
        vel.spin = body.spin;
    }
}

fn root(roots: &mut [usize], mut i: usize) -> usize {
    while i != roots[i] {
        roots[i] = roots[roots[i]];
        i = roots[i];
    }
    i
}
/// Portable bytes the batched walk holds per row, per body and per step, charged
/// against the scratch the step's admission leaves, whatever the target's sizes:
/// batch index, group, and half a pack plus its auxiliary buffer (a pack holds
/// two to four rows), plus compact body velocities, poses and speeds.
#[cfg(test)]
pub(crate) const ROW_BYTES: u64 = 832;
pub(crate) const GROUP_BYTES: u64 = 40;
pub(crate) const PACK_BYTES: u64 = 2976;
pub(crate) const PACK_AUX_BYTES: u64 = 704;
pub(crate) const WIDE_ROW_BYTES: u64 = 16 + GROUP_BYTES + (PACK_BYTES + PACK_AUX_BYTES) / 2;
pub(crate) const WIDE_BODY_BYTES: u64 = 64;
pub(crate) const WIDE_STEP_BYTES: u64 = 16;
/// Rows run in lanes where the target has vector lanes. A wasm32 module
/// without `simd128` links the row walk alone, which writes the same bits.
const LANES: bool = !cfg!(all(target_arch = "wasm32", not(target_feature = "simd128")));
pub(crate) fn wide_bytes(rows: usize, bodies: usize) -> u64 {
    rows as u64 * WIDE_ROW_BYTES + bodies as u64 * WIDE_BODY_BYTES + WIDE_STEP_BYTES
}

#[cold]
#[inline(never)]
fn resize_packs(
    packs: &mut Vec<lanes::Pack>,
    pack_aux: &mut Vec<lanes::PackAux>,
    lane_count: usize,
) {
    if packs.len() < lane_count {
        packs.resize_with(lane_count, lanes::Pack::default);
    } else {
        packs.truncate(lane_count);
    }
    if pack_aux.len() < lane_count {
        pack_aux.resize_with(lane_count, lanes::PackAux::default);
    } else {
        pack_aux.truncate(lane_count);
    }
}

#[cold]
#[inline(never)]
fn resize_scalar(scalar_points: &mut Vec<RowPoints>, scalar_count: usize) {
    if scalar_points.len() < scalar_count {
        scalar_points.resize_with(scalar_count, RowPoints::default);
    } else {
        scalar_points.truncate(scalar_count);
    }
}

#[cold]
#[inline(never)]
fn prepare_mixed(
    pack: &mut lanes::Pack,
    aux: &mut lanes::PackAux,
    rows: &mut [Row],
    group: &[usize],
    orders: &[[u8; 4]],
    b: &[Body],
    slop: f32,
) {
    let mut pts = [RowPoints::default(); lanes::L];
    for (k, &i) in group.iter().enumerate() {
        pts[k].order = orders[k];
        rows[i].refresh(&mut pts[k], b, slop);
    }
    pack.fill(aux, rows, group, &pts[..group.len()], b);
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn run_solve_pass(
    wide: bool,
    groups: &[Group],
    sequence: &[usize],
    packs: &mut [lanes::Pack],
    pack_aux: &mut [lanes::PackAux],
    rows: &mut [Row],
    scalar_points: &mut [RowPoints],
    rolls: &mut [Roll],
    b: &mut [Body],
    vels: &mut [BodyVel],
    c: PhysicsConfig,
    h: f32,
    relax: bool,
    skip: usize,
    with_roll: bool,
    visits: &mut u64,
    #[cfg(test)] solver_visits: &mut u64,
    #[cfg(physics_lanes_check)] (shadow, op): (&mut lanes::check::Shadow, lanes::check::Op),
) -> u64 {
    #[cfg(physics_profile)]
    let mut total = 0u64;
    if wide {
        for g in &groups[skip..] {
            #[cfg(test)]
            for &i in g.rows() {
                *solver_visits += rows[i].width();
            }
            *visits += g.solve(
                packs,
                pack_aux,
                rows,
                scalar_points,
                b,
                vels,
                c,
                h,
                relax,
                #[cfg(physics_lanes_check)]
                (shadow, op),
            );
            #[cfg(physics_profile)]
            {
                total += g.width(rows);
            }
        }
    } else {
        for &i in &sequence[skip..] {
            #[cfg(test)]
            {
                *solver_visits += rows[i].width();
            }
            *visits += rows[i].solve_inner(&mut scalar_points[i], b, c, h, relax);
            if with_roll {
                *visits += roll(rolls, rows, i, b);
            }
            #[cfg(physics_profile)]
            {
                total += rows[i].width();
            }
        }
    }
    #[cfg(physics_profile)]
    {
        total
    }
    #[cfg(not(physics_profile))]
    {
        0
    }
}

#[inline(never)]
fn load_ends(ids: [usize; 2], vels: &[BodyVel], b: &mut [Body]) {
    for i in ids {
        b[i].v = vels[i].v;
        b[i].spin = vels[i].spin;
    }
}

#[inline(never)]
fn store_ends(ids: [usize; 2], vels: &mut [BodyVel], b: &[Body]) {
    for i in ids {
        vels[i].v = b[i].v;
        vels[i].spin = b[i].spin;
    }
}

impl SolverScratch {
    /// Order `rows` by `(island, is_joint, bucket, key, joint)` into `sequence`.
    /// Contact rows enter in ascending `key` order, so when all rows are contacts
    /// and gravity buckets span a bounded range, two stable linear counting passes
    /// produce the exact canonical order without comparisons.
    /// Counting runs where its counters fit in `room`; it returns the room it
    /// took, which the batched walk does not have.
    #[inline(never)]
    fn order_rows(&mut self, room: u64) -> u64 {
        let rows = &self.rows;
        let b = &self.bodies;
        let roots = &self.roots;
        let n = rows.len();
        self.sequence.clear();
        if n == 0 {
            return 0;
        }
        let island_of = |i: usize| {
            let [a, z] = rows[i].ids;
            roots[if b[a].dynamic() { a } else { z }]
        };
        let all_contacts = rows.last().is_some_and(|r| r.joint.is_none());
        if all_contacts {
            let (mut lo, mut hi) = (i32::MAX, i32::MIN);
            let mut single = true;
            let first = island_of(0);
            for (i, r) in rows.iter().enumerate() {
                lo = lo.min(r.bucket);
                hi = hi.max(r.bucket);
                single &= island_of(i) == first;
            }
            let span = i64::from(hi) - i64::from(lo) + 1;
            let bytes = boundary::counting_bytes(span as u64, b.len() as u64, n as u64, !single);
            if span <= 4096 && bytes <= room {
                let bucket_of = |i: usize| (i64::from(rows[i].bucket) - i64::from(lo)) as usize;
                let dst = if single {
                    &mut self.sequence
                } else {
                    &mut self.scratch_seq
                };
                boundary::counting_sort_indices(
                    &mut self.counts,
                    span as usize,
                    None,
                    n,
                    &bucket_of,
                    dst,
                );
                if !single {
                    boundary::counting_sort_indices(
                        &mut self.counts,
                        b.len(),
                        Some(&self.scratch_seq),
                        n,
                        &island_of,
                        &mut self.sequence,
                    );
                }
                #[cfg(any(test, physics_lanes_check))]
                {
                    let counted = std::mem::take(&mut self.sequence);
                    self.sort_rows();
                    assert!(
                        counted == self.sequence,
                        "the counted row order differs from the sorted order"
                    );
                }
                return bytes;
            }
        }
        self.sort_rows();
        0
    }

    /// The row order by comparison. Contacts are gathered in key order, so
    /// counting by bucket and then island gives the same order.
    fn sort_rows(&mut self) {
        let (rows, b, roots) = (&self.rows, &self.bodies, &self.roots);
        let island_of = |i: usize| {
            let [a, z] = rows[i].ids;
            roots[if b[a].dynamic() { a } else { z }]
        };
        self.order.clear();
        self.order.extend(
            rows.iter()
                .enumerate()
                .map(|(i, r)| (island_of(i), r.joint.is_some(), r.bucket, r.key, r.joint, i)),
        );
        sort(&mut self.order);
        self.sequence.clear();
        self.sequence.extend(self.order.iter().map(|o| o.5));
    }

    /// Choose the walk and group rows by batch without copying `self.rows`.
    fn arrange(&mut self, room: u64) -> bool {
        #[cfg(test)]
        {
            self.room = [room, wide_bytes(self.rows.len(), self.bodies.len())];
        }
        #[cfg(any(test, physics_lanes_check))]
        let forced = self.scalar;
        #[cfg(not(any(test, physics_lanes_check)))]
        let forced = false;
        // A row that rolls runs in the row walk: the lanes carry no rolling step.
        let rolls = self.rolls.iter().any(|r| r.arm > 0.);
        // A step with no row sets up no batch.
        let fits = wide_bytes(self.rows.len(), self.bodies.len()) <= room;
        self.wide = !forced && !rolls && !self.rows.is_empty() && fits;
        if !self.wide {
            return false;
        }
        self.batch_setups += 1;
        let rows = &self.rows;
        let ordered = self.sequence.iter().map(|&i| (i, rows[i].ids.map(Some)));
        self.batches.colour(self.bodies.len(), ordered);
        #[cfg(test)]
        {
            self.solver_visits += self.batches.work();
        }
        group(&self.rows, &self.batches, &mut self.groups);
        true
    }
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.bodies)
            + bytes(&self.vels)
            + bytes(&self.poses)
            + bytes(&self.speed_l1)
            + bytes(&self.roots)
            + bytes(&self.minimum)
            + bytes(&self.previous)
            + bytes(&self.observations)
            + bytes(&self.maps)
            + bytes(&self.deleted)
            + bytes(&self.rows)
            + bytes(&self.rolls)
            + bytes(&self.order)
            + bytes(&self.counts)
            + bytes(&self.scratch_seq)
            + bytes(&self.sequence)
            + self.batches.held_bytes()
            + bytes(&self.groups)
            + bytes(&self.packs)
            + bytes(&self.pack_aux)
            + bytes(&self.scalar_points)
            + self.ccd.held_bytes()
            + self.geometry.held_bytes()
    }
    pub fn gather(&mut self, body: &Body) {
        self.gather_work.bump(|work| work.active_gathers += 1);
        self.bodies.push(*body);
    }

    pub fn clear(&mut self) {
        self.bodies.clear();
        self.previous.clear();
        self.observations.clear();
        self.maps.clear();
        self.deleted.clear();
        self.rows.clear();
        self.rolls.clear();
        self.wide = false;
        self.inserted = 0;
        self.degraded = 0;
        self.visits = 0;
        self.ccd.sweeps.clear();
        self.ccd.impacts.clear();
        // A retried attempt reports what it applies, not what the abandoned
        // one did.
        #[cfg(test)]
        {
            self.ccd.responses.clear();
            self.ccd.audit.clamps.clear();
            self.ccd.audit.redirections.clear();
            if let Some(samples) = &mut self.ccd.audit.law {
                samples.clear();
            }
        }
        if let Some(pushes) = &mut self.pushes {
            pushes.clear();
        }
        self.ccd.pushed = self.pushes.as_ref().map(|_| Vec::new());
        #[cfg(test)]
        {
            if let Some(c) = &mut self.ccd.audit.record {
                c.retry();
            }
            self.ccd.audit.cost.reset(self.ccd.audit.counts[0]);
        }
        #[cfg(physics_sweep_progress)]
        self.ccd.progress.reset();
        self.ccd.discovered.clear();
        self.ccd.clamped = 0;
        self.ccd.uncertified_prescribed = 0;
    }
    /// Solve the step's rows. `room` is the scratch the step's admission leaves:
    /// the batched walk runs when its storage fits there, the row walk otherwise.
    pub fn solve(
        &mut self,
        w: &World,
        d: &Derived,
        ground: &mut impl ground::Ground,
        room: u64,
        mut paths: impl FnMut(&[(u32, exact_game_spatial::Aabb)]),
    ) -> Result<(), StepError> {
        profile_start!(islands);
        let (c, gravity) = d.settings.unwrap();
        let l = *w.resource::<Limits>();
        let b = &mut self.bodies;
        let roots = &mut self.roots;
        roots.clear();
        roots.extend(0..b.len());
        let contacts = self.rows.iter().map(|r| r.ids);
        for [a, z] in contacts.chain(self.ccd.sweeps.iter().map(|s| s.1)) {
            if b[a].dynamic() && b[z].dynamic() {
                let [x, y] = [a, z].map(|i| root(roots, i));
                roots[x.max(y)] = x.min(y);
            }
        }
        for i in 0..b.len() {
            roots[i] = root(roots, i);
        }
        let counted = self.order_rows(room);
        #[cfg(test)]
        if self.order_seed {
            let rolls = self.rolls.clone();
            for (&i, &r) in self.sequence.iter().zip(&rolls) {
                self.rolls[i] = r;
            }
        }
        let wide = LANES && self.arrange(room - counted);
        #[cfg(test)]
        {
            self.room = [room, self.room[1] + counted];
        }
        let (b, roots) = (&mut self.bodies, &self.roots);
        let (rows, sequence, groups) = (&mut self.rows, &self.sequence, &self.groups);
        let rolls = &mut self.rolls;
        profile_end!(islands, self.profile, "islands/order", rows.len());
        macro_rules! visit {
            ($row:expr) => {
                #[cfg(test)]
                {
                    self.solver_visits += $row.width();
                }
            };
            ($group:expr, $rows:expr) => {
                #[cfg(test)]
                for &i in $group.rows() {
                    self.solver_visits += $rows[i].width();
                }
            };
        }
        // Coordinates each profiled pass visits, counted where rows are visited.
        macro_rules! tally {
            ($count:ident, $width:expr) => {
                #[cfg(physics_profile)]
                {
                    $count += $width;
                }
            };
        }
        profile_start!(prepare);
        #[cfg(physics_profile)]
        let mut prepared = 0;
        let h = c.dt / c.substeps as f32;
        let packs = &mut self.packs;
        let pack_aux = &mut self.pack_aux;
        let scalar_points = &mut self.scalar_points;
        let vels = &mut self.vels;
        let poses = &mut self.poses;
        let speed_l1 = &mut self.speed_l1;
        #[cfg(physics_lanes_check)]
        let shadow = &mut self.shadow;
        // One check of group `$g` after operation `$op`, whose scalar form is `$f`.
        macro_rules! check {
            ($op:ident, $g:expr, $f:expr) => {
                #[cfg(physics_lanes_check)]
                shadow.group(
                    lanes::check::Op::$op,
                    $g,
                    (packs, pack_aux, rows, scalar_points),
                    vels,
                    0,
                    $f,
                );
            };
        }

        if wide {
            #[cfg(physics_lanes_check)]
            shadow.begin(rows, b, c);
            vels.clear();
            vels.extend(b.iter().map(|body| BodyVel {
                v: body.v,
                spin: body.spin,
            }));
            poses.resize(b.len(), BodyPose::default());
            speed_l1.resize(b.len(), (0., 0.));
            let lane_count = groups.iter().filter(|g| g.lanes).count();
            let scalar_count = groups.len() - lane_count;
            if packs.len() != lane_count || pack_aux.len() != lane_count {
                resize_packs(packs, pack_aux, lane_count);
            }
            if scalar_points.len() != scalar_count {
                resize_scalar(scalar_points, scalar_count);
            }
            let mut orders = [[0u8; 4]; lanes::L];
            for g in groups {
                if g.lanes {
                    for (k, &i) in g.rows().iter().enumerate() {
                        visit!(rows[i]);
                        orders[k] = rows[i].order();
                        visit!(rows[i]);
                        tally!(prepared, rows[i].width());
                    }
                    let p = g.pack as usize;
                    if !packs[p].prepare_four(&mut pack_aux[p], rows, g.rows(), &orders, b, c.slop)
                    {
                        prepare_mixed(
                            &mut packs[p],
                            &mut pack_aux[p],
                            rows,
                            g.rows(),
                            &orders,
                            b,
                            c.slop,
                        );
                    }
                } else {
                    let i = g.rows[0];
                    let rp = &mut scalar_points[g.pack as usize];
                    visit!(rows[i]);
                    rows[i].prepare(rp);
                    visit!(rows[i]);
                    rows[i].refresh(rp, b, c.slop);
                    tally!(prepared, rows[i].width());
                }
                check!(Prepare, g, |r, rp, b| {
                    *rp = RowPoints::default();
                    r.prepare(rp);
                    r.refresh(rp, b, c.slop);
                    0
                });
            }
        } else {
            packs.clear();
            pack_aux.clear();
            if scalar_points.len() != rows.len() {
                resize_scalar(scalar_points, rows.len());
            }
            for &i in sequence {
                let rp = &mut scalar_points[i];
                *rp = RowPoints::default();
                visit!(rows[i]);
                rows[i].prepare(rp);
                visit!(rows[i]);
                rows[i].refresh(rp, b, c.slop);
                tally!(prepared, rows[i].width());
            }
        }
        #[cfg(test)]
        if self.repeat_solver {
            let mut tmp = RowPoints::default();
            for _ in 0..512 {
                for &i in sequence {
                    visit!(rows[i]);
                    rows[i].refresh(&mut tmp, b, c.slop);
                }
            }
        }
        profile_end!(prepare, self.profile, "prepare", prepared);
        let mut episodes = false;
        let mut any_bounce = false;
        for sub in 0..c.substeps {
            profile_start!(accelerate);
            let g = vec3(gravity.acceleration);
            for (i, body) in b.iter_mut().enumerate() {
                #[cfg(test)]
                {
                    self.solver_visits += 1;
                }
                if wide {
                    body.v = vels[i].v;
                    body.spin = vels[i].spin;
                }
                body.accelerate(g, h);
                let va = body.v.x.abs() + body.v.y.abs() + body.v.z.abs();
                if wide {
                    vels[i].v = body.v;
                    vels[i].spin = body.spin;
                    let wa = body.spin.x.abs() + body.spin.y.abs() + body.spin.z.abs();
                    speed_l1[i] = (va, wa);
                }
                // Twice the maximum surface speed bounds every relative approach.
                let speed = va + body.spin.length() * body.radius;
                episodes |= 4. * speed >= c.restitution_threshold;
            }
            #[cfg(physics_lanes_check)]
            if wide {
                shadow.accelerate(g, h, vels);
            }
            profile_end!(accelerate, self.profile, "accelerate", sub, 0, b.len());
            if episodes {
                profile_start!(capture);
                #[cfg(physics_profile)]
                let mut captured = 0;
                if wide {
                    any_bounce = false;
                    for g in groups {
                        if g.lanes {
                            let p = g.pack as usize;
                            visit!(g, rows);
                            any_bounce |= packs[p].capture(
                                &mut pack_aux[p],
                                vels,
                                speed_l1,
                                h,
                                c.restitution_threshold,
                            );
                            tally!(captured, g.width(rows));
                        } else {
                            let i = g.rows[0];
                            let rp = &mut scalar_points[g.pack as usize];
                            visit!(rows[i]);
                            load_ends(rows[i].ids, vels, b);
                            rows[i].capture(rp, b, h, c.restitution_threshold);
                            any_bounce |= rp.points[..rows[i].count]
                                .iter()
                                .any(|pt| pt.approach < -c.restitution_threshold);
                            tally!(captured, rows[i].width());
                        }
                        check!(Capture, g, |r, rp, b| {
                            r.capture(rp, b, h, c.restitution_threshold);
                            0
                        });
                    }
                } else {
                    for &i in sequence {
                        visit!(rows[i]);
                        rows[i].capture(&mut scalar_points[i], b, h, c.restitution_threshold);
                        tally!(captured, rows[i].width());
                    }
                }
                profile_end!(capture, self.profile, "capture", sub, 0, captured);
            }
            profile_start!(warm);
            #[cfg(physics_profile)]
            let mut warmed = 0;
            if wide {
                for g in groups {
                    if g.lanes {
                        visit!(g, rows);
                        packs[g.pack as usize].warm(vels);
                        tally!(warmed, g.width(rows));
                    } else {
                        let i = g.rows[0];
                        let rp = &scalar_points[g.pack as usize];
                        visit!(rows[i]);
                        load_ends(rows[i].ids, vels, b);
                        rows[i].warm(rp, b);
                        store_ends(rows[i].ids, vels, b);
                        tally!(warmed, rows[i].width());
                    }
                    check!(Warm, g, |r, rp, b| {
                        r.warm(rp, b);
                        0
                    });
                }
            } else {
                for &i in sequence {
                    visit!(rows[i]);
                    rows[i].warm(&scalar_points[i], b);
                    tally!(warmed, rows[i].width());
                }
            }
            rolls.iter_mut().for_each(|r| r.spent = V::ZERO);
            profile_end!(warm, self.profile, "warm", sub, 0, warmed);
            for _iteration in 0..c.velocity_iterations {
                profile_start!(velocity);
                #[cfg(physics_profile)]
                let skip = usize::from(self.seed_skip_group && sub == 0);
                #[cfg(not(physics_profile))]
                let skip = 0;
                let _solved = run_solve_pass(
                    wide,
                    groups,
                    sequence,
                    packs,
                    pack_aux,
                    rows,
                    scalar_points,
                    rolls,
                    b,
                    vels,
                    c,
                    h,
                    false,
                    skip,
                    c.relaxation_iterations == 0,
                    &mut self.visits,
                    #[cfg(test)]
                    &mut self.solver_visits,
                    #[cfg(physics_lanes_check)]
                    (shadow, lanes::check::Op::Velocity),
                );
                profile_end!(velocity, self.profile, "velocity", sub, _iteration, _solved);
            }
            if wide {
                #[cfg(physics_lanes_check)]
                shadow.bodies(lanes::check::Op::Velocity, vels);
                for (body, vel) in b.iter_mut().zip(vels.iter()) {
                    body.v = vel.v;
                    body.spin = vel.spin;
                }
            }
            profile_start!(drift);
            #[cfg(test)]
            self.probe.before_drift(b, h);
            self.ccd.drift(b, (w, d, &*ground), sub, c, l)?;
            ground.paths(d, &self.ccd.changed_paths);
            paths(&self.ccd.changed_paths);
            #[cfg(physics_profile)]
            if self.ccd.sweeps.is_empty() {
                self.profile.record(drift, "drift", sub, 0, b.len() as u64);
            } else {
                self.profile.record(
                    drift,
                    "sweeps and drift",
                    sub,
                    0,
                    self.ccd.sweeps.len() as u64,
                );
            }
            if wide {
                for ((body, vel), pose) in b.iter().zip(vels.iter_mut()).zip(poses.iter_mut()) {
                    vel.v = body.v;
                    vel.spin = body.spin;
                    pose.p = body.p;
                    pose.rot = body.rot;
                }
                #[cfg(physics_lanes_check)]
                shadow.drifted(b);
            }
            profile_start!(relax);
            #[cfg(physics_profile)]
            let (mut refresh_ns, mut refreshed, mut relaxed) = (0, 0, 0);
            let solve = c.relaxation_iterations != 0;
            // A refresh reads poses, which the relaxation pass does not move.
            if wide {
                for g in groups {
                    if g.lanes {
                        let p = g.pack as usize;
                        visit!(g, rows);
                        profile_start!(row_refresh);
                        packs[p].refresh(&mut pack_aux[p], poses);
                        tally!(refreshed, g.width(rows));
                        #[cfg(physics_profile)]
                        {
                            refresh_ns += row_refresh.elapsed().as_nanos();
                        }
                    } else {
                        let i = g.rows[0];
                        visit!(rows[i]);
                        profile_start!(row_refresh);
                        rows[i].relax_refresh(&mut scalar_points[g.pack as usize], b);
                        tally!(refreshed, rows[i].width());
                        #[cfg(physics_profile)]
                        {
                            refresh_ns += row_refresh.elapsed().as_nanos();
                        }
                    }
                    check!(Refresh, g, |r, rp, b| {
                        r.relax_refresh(rp, b);
                        0
                    });
                    if solve {
                        visit!(g, rows);
                        self.visits += g.solve(
                            packs,
                            pack_aux,
                            rows,
                            scalar_points,
                            b,
                            vels,
                            c,
                            h,
                            true,
                            #[cfg(physics_lanes_check)]
                            (shadow, lanes::check::Op::RelaxFirst),
                        );
                        tally!(relaxed, g.width(rows));
                    }
                }
            } else {
                for &i in sequence {
                    visit!(rows[i]);
                    profile_start!(row_refresh);
                    rows[i].relax_refresh(&mut scalar_points[i], b);
                    tally!(refreshed, rows[i].width());
                    #[cfg(physics_profile)]
                    {
                        refresh_ns += row_refresh.elapsed().as_nanos();
                    }
                    if solve {
                        visit!(rows[i]);
                        self.visits += rows[i].solve_inner(&mut scalar_points[i], b, c, h, true);
                        self.visits += roll(rolls, rows, i, b);
                        tally!(relaxed, rows[i].width());
                    }
                }
            }
            #[cfg(physics_profile)]
            self.profile
                .relax(relax, refresh_ns, sub, [refreshed, relaxed], solve);
            for _iteration in 1..c.relaxation_iterations {
                profile_start!(relax);
                let _relaxed = run_solve_pass(
                    wide,
                    groups,
                    sequence,
                    packs,
                    pack_aux,
                    rows,
                    scalar_points,
                    rolls,
                    b,
                    vels,
                    c,
                    h,
                    true,
                    0,
                    true,
                    &mut self.visits,
                    #[cfg(test)]
                    &mut self.solver_visits,
                    #[cfg(physics_lanes_check)]
                    (shadow, lanes::check::Op::Relax),
                );
                profile_end!(relax, self.profile, "relax", sub, _iteration, _relaxed);
            }
            if episodes {
                profile_start!(bounce);
                #[cfg(physics_profile)]
                let mut bounced = 0;
                if wide {
                    if any_bounce {
                        for g in groups {
                            if g.lanes {
                                let p = g.pack as usize;
                                visit!(g, rows);
                                if pack_aux[p].may_bounce {
                                    packs[p].bounce(&mut pack_aux[p], vels, b, c);
                                }
                                tally!(bounced, g.width(rows));
                            } else {
                                let i = g.rows[0];
                                let rp = &mut scalar_points[g.pack as usize];
                                visit!(rows[i]);
                                load_ends(rows[i].ids, vels, b);
                                rows[i].bounce(rp, b, c);
                                store_ends(rows[i].ids, vels, b);
                                tally!(bounced, rows[i].width());
                            }
                            check!(Bounce, g, |r, rp, b| {
                                r.bounce(rp, b, c);
                                0
                            });
                        }
                    } else {
                        // No row may bounce: neither may the reference's.
                        #[cfg(physics_lanes_check)]
                        for g in groups {
                            check!(Bounce, g, |r, rp, b| {
                                r.bounce(rp, b, c);
                                0
                            });
                        }
                    }
                } else {
                    for &i in sequence {
                        visit!(rows[i]);
                        rows[i].bounce(&mut scalar_points[i], b, c);
                        tally!(bounced, rows[i].width());
                    }
                }
                profile_end!(bounce, self.profile, "bounce", sub, 0, bounced);
            }
            if self.ccd.holds_supports() {
                let live = (wide, &groups[..], &packs[..], &pack_aux[..]);
                relax_held(&mut self.ccd, live, rows, scalar_points, b, vels);
            }
            #[cfg(physics_lanes_check)]
            if wide {
                shadow.held(&mut self.ccd, vels);
            }
            // A watched step reports each substep's positive normal impulses.
            if let Some(pushes) = &mut self.pushes {
                record_pushes(pushes, wide, groups, packs, pack_aux, rows);
            }
        }
        // Write final velocities and pack impulses back once after all substeps.
        if wide {
            for (body, vel) in b.iter_mut().zip(vels.iter()) {
                body.v = vel.v;
                body.spin = vel.spin;
            }
            for (pack, aux) in packs.iter().zip(pack_aux.iter()) {
                pack.writeback(aux, rows);
            }
            #[cfg(physics_lanes_check)]
            shadow.finish(rows);
        }
        if d.swept_colliders != 0 || ground.swept() {
            for body in b.iter() {
                body.check_sweep_domain(h, f32::INFINITY)?;
            }
        }
        if let Some((pushes, swept)) = self.pushes.as_mut().zip(self.ccd.pushed.as_mut()) {
            pushes.append(swept);
        }
        profile_start!(sleep);
        let minimum = &mut self.minimum;
        minimum.clear();
        minimum.resize(b.len(), u16::MAX);
        let below = |v: f32, limit| v == 0. || v < limit;
        for (i, body) in b.iter_mut().enumerate().filter(|(_, b)| b.dynamic()) {
            let quiet = !body.wake
                && body.rigid.ccd_mode & NO_SLEEP == 0
                && below(body.v.length(), c.linear_sleep_speed)
                && below(body.spin.length(), c.angular_sleep_speed);
            #[cfg(test)]
            let quiet = quiet
                && self.ccd.fault != crate::support_tests::SupportFault::NeverQuiet
                && !(self.ccd.clamped > 0
                    && self.ccd.fault == crate::support_tests::SupportFault::ResetOnClamp);
            body.saved.quiet_ticks = u16::from(quiet)
                * body
                    .saved
                    .quiet_ticks
                    .saturating_add(1)
                    .min(c.quiet_ticks as u16);
            minimum[roots[i]] = minimum[roots[i]].min(body.saved.quiet_ticks);
        }
        for [a, z] in self.rows.iter().map(|r| r.ids) {
            if b[a].moving_prescription() || b[z].moving_prescription() {
                minimum[roots[a]] = 0;
                minimum[roots[z]] = 0;
            }
        }
        for (i, b) in b.iter_mut().enumerate() {
            if b.dynamic() {
                let count = minimum[roots[i]];
                if count == 0 {
                    b.saved.quiet_ticks = 0;
                }
                let asleep = u32::from(count) >= c.quiet_ticks;
                b.saved.flags = if asleep { FLAG_ASLEEP } else { 0 };
                #[cfg(test)]
                if asleep && self.ccd.fault == crate::support_tests::SupportFault::ExtraDrift {
                    b.drift(h)?;
                }
                #[cfg(test)]
                let asleep =
                    asleep && self.ccd.fault != crate::support_tests::SupportFault::KeepVelocity;
                b.saved.linear = array(check_vec3(if asleep { V::ZERO } else { b.v })?);
                b.saved.angular = array(check_vec3(if asleep { V::ZERO } else { b.spin })?);
            }
            b.pose = rigid_pose(b.target.unwrap_or(b.pose))?;
        }
        profile_end!(sleep, self.profile, "sleep", b.len());
        Ok(())
    }
}

/// Two to `lanes::L` contact rows of one batch, or one row solved alone.
#[derive(Clone, Copy)]
pub(crate) struct Group {
    rows: [usize; lanes::L],
    len: u8,
    lanes: bool,
    /// The group's index among the lane groups.
    pack: u32,
}
impl Group {
    fn single(i: usize, slot: u32) -> Self {
        let mut rows = [0; lanes::L];
        rows[0] = i;
        Self {
            rows,
            len: 1,
            lanes: false,
            pack: slot,
        }
    }
    fn rows(&self) -> &[usize] {
        &self.rows[..self.len as usize]
    }
    #[cfg(physics_profile)]
    fn width(&self, rows: &[Row]) -> u64 {
        self.rows().iter().map(|&i| rows[i].width()).sum()
    }
    #[allow(clippy::too_many_arguments)]
    fn solve(
        &self,
        packs: &mut [lanes::Pack],
        pack_aux: &mut [lanes::PackAux],
        rows: &mut [Row],
        scalar_points: &mut [RowPoints],
        b: &mut [Body],
        vels: &mut [BodyVel],
        c: PhysicsConfig,
        h: f32,
        relax: bool,
        #[cfg(physics_lanes_check)] (shadow, op): (&mut lanes::check::Shadow, lanes::check::Op),
    ) -> u64 {
        let p = self.pack as usize;
        let visits = if self.lanes {
            lanes::solve(&mut packs[p], vels, &c, h, relax)
        } else {
            let i = self.rows[0];
            load_ends(rows[i].ids, vels, b);
            let visits = rows[i].solve_inner(&mut scalar_points[p], b, c, h, relax);
            store_ends(rows[i].ids, vels, b);
            visits
        };
        #[cfg(physics_lanes_check)]
        shadow.group(
            op,
            self,
            (packs, pack_aux, rows, scalar_points),
            vels,
            visits,
            |r, rp, b| r.solve_inner(rp, b, c, h, relax),
        );
        #[cfg(not(physics_lanes_check))]
        let _ = pack_aux;
        visits
    }
}
/// Split each batch into groups of contact rows and single joint rows, using
/// `batches.order()` directly without copying `rows`.
fn group(rows: &[Row], batches: &Batches, groups: &mut Vec<Group>) {
    groups.clear();
    let (mut packs, mut scalars) = (0u32, 0u32);
    for k in 0..batches.len() {
        let mut open = Group {
            lanes: true,
            ..Group::single(0, 0)
        };
        open.len = 0;
        for &i in batches.batch(k) {
            if rows[i].joint.is_some() {
                groups.push(Group::single(i, scalars));
                scalars += 1;
                continue;
            }
            open.rows[open.len as usize] = i;
            open.len += 1;
            if open.len as usize == lanes::L {
                open.pack = packs;
                packs += 1;
                groups.push(open);
                open.len = 0;
            }
        }
        // A lone row costs less through the scalar row, which the lanes equal.
        if open.len == 1 {
            groups.push(Group::single(open.rows[0], scalars));
            scalars += 1;
        } else if open.len != 0 {
            open.pack = packs;
            packs += 1;
            groups.push(open);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/relax.rs"]
mod relaxation_tests;

#[cfg(all(test, debug_assertions))]
#[test]
fn seeded_duplicate_gather_counts_both_gathers_after_one_body_is_dropped() {
    let mut scratch = SolverScratch::default();
    let body = Body::default();
    scratch.gather(&body);
    scratch.gather(&body);
    scratch.bodies.pop();
    assert_eq!(scratch.bodies.len(), 1);
    assert_eq!(
        scratch.gather_work.take().active_gathers,
        2,
        "each gather counts even when the body is dropped"
    );
}

/// The contact keys whose normal impulse is positive after a substep, for a
/// watched step; kept out of line, off the unwatched path.
#[cold]
#[inline(never)]
fn record_pushes(
    pushes: &mut Vec<ManifoldKey>,
    wide: bool,
    groups: &[Group],
    packs: &[lanes::Pack],
    pack_aux: &[lanes::PackAux],
    rows: &[Row],
) {
    if wide {
        for g in groups {
            if g.lanes {
                let p = g.pack as usize;
                packs[p].record_pushes(&pack_aux[p], rows, pushes);
            } else {
                let r = &rows[g.rows[0]];
                if r.joint.is_none() && r.j[..r.count].iter().any(|&j| j > 0.) {
                    pushes.push(r.key);
                }
            }
        }
    } else {
        let pushed = rows
            .iter()
            .filter(|r| r.joint.is_none() && r.j[..r.count].iter().any(|&j| j > 0.));
        pushes.extend(pushed.map(|r| r.key));
    }
}

/// Two contacts gathered out of key order in one island and bucket: the
/// counting sort keeps the gathered order, which the order check refuses.
#[cfg(test)]
#[test]
#[should_panic(expected = "the counted row order differs from the sorted order")]
fn seeded_rows_gathered_out_of_key_order_are_refused() {
    let mut s = SolverScratch {
        bodies: vec![Body::default(); 2],
        roots: vec![0, 1],
        ..Default::default()
    };
    for low_subshape in [2, 1] {
        s.rows.push(Row {
            ids: [0, 1],
            key: ManifoldKey {
                low_subshape,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    s.order_rows(u64::MAX);
}
