mod lanes;
mod row;
use super::*;
use lanes::{BodyPose, BodyVel};
pub(crate) use row::*;

pub(crate) type MapRow = (
    ManifoldKey,
    Option<ManifoldMeta2D>,
    ManifoldImpulse2D,
    Option<(ManifoldImpulse2D, u32)>,
    u32,
);
type RowOrder = (usize, bool, i32, ManifoldKey, Option<Entity>, usize);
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
    order_buf: Vec<RowOrder>,
    counts: Vec<u32>,
    scratch_seq: Vec<usize>,
    sequence: Vec<usize>,
    batches: Batches,
    groups: Vec<Group>,
    packs: Vec<lanes::Pack>,
    pack_aux: Vec<lanes::PackAux>,
    pub(crate) wide: bool,
    #[cfg(test)]
    pub(crate) scalar: bool,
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
    #[cfg(physics_profile)]
    pub seed_skip_row: bool,
    /// The scalar reference each pack operation is compared with.
    #[cfg(physics_lanes_check)]
    pub(crate) shadow: lanes::check::Shadow,
    /// Batch setups since the last step's report.
    pub(crate) batch_setups: u64,
    pub ccd: ccd::Drift,
}
pub(crate) type Sweep = (ManifoldKey, [usize; 2], f32, V, ccd::Support);

/// A contact's rolling resistance (LLP 1188 D2), kept beside its row only in a
/// world that registers the column: the arm, and the angular impulse it holds
/// this substep.
#[derive(Clone, Copy, Default)]
pub(crate) struct Roll {
    pub arm: f32,
    pub(crate) spent: f32,
}
impl Roll {
    /// Opposes the bodies' relative spin. The angular impulse held this
    /// substep stays within the arm times the normal impulse the row holds
    /// now, so a pass that unloads the row takes back what the row no longer
    /// bears.
    fn resist(&mut self, row: &Row, b: &mut [Body]) {
        let [a, z] = row.ids;
        let k = b[a].mass.inv_inertia + b[z].mass.inv_inertia;
        let mut held = self.spent;
        if k > 0. {
            held += (b[z].spin - b[a].spin) / k;
        }
        let bound = self.arm * (row.j.x + row.j.y);
        if held.abs() > bound {
            held = if bound > 0. { bound.copysign(held) } else { 0. };
        }
        let change = held - self.spent;
        self.spent = held;
        b[a].spin += change * b[a].mass.inv_inertia;
        b[z].spin -= change * b[z].mass.inv_inertia;
    }
}

/// Row `i`'s rolling resistance after its pass, against the normal impulse the
/// pass left (LLP 1188 D2).
fn roll(rolls: &mut [Roll], row: &Row, i: usize, b: &mut [Body]) {
    if let Some(r) = rolls
        .get_mut(i)
        .filter(|r| r.arm > 0. && row.joint.is_none())
    {
        r.resist(row, b);
    }
}
/// Rows run in lanes where the target has vector lanes. A wasm32 module
/// without `simd128` links the row walk alone, which writes the same bits.
const LANES: bool = !cfg!(all(target_arch = "wasm32", not(target_feature = "simd128")));
/// Portable bytes the batched walk holds per row, per body and per step, charged
/// against the scratch the step's admission leaves, whatever the target's sizes.
const GROUP_BYTES: u64 = 40;
const PACK_BYTES: u64 = 648;
const PACK_AUX_BYTES: u64 = 384;
const WIDE_ROW_BYTES: u64 = 16 + GROUP_BYTES + (PACK_BYTES + PACK_AUX_BYTES) / 2;
const WIDE_BODY_BYTES: u64 = 40;
const WIDE_STEP_BYTES: u64 = 16;
fn wide_bytes(rows: usize, bodies: usize) -> u64 {
    rows as u64 * WIDE_ROW_BYTES + bodies as u64 * WIDE_BODY_BYTES + WIDE_STEP_BYTES
}

#[derive(Clone, Copy)]
struct Group {
    rows: [usize; lanes::L],
    len: u8,
    lanes: bool,
    pack: u32,
}
impl Group {
    fn single(i: usize) -> Self {
        let mut rows = [0; lanes::L];
        rows[0] = i;
        Self {
            rows,
            len: 1,
            lanes: false,
            pack: 0,
        }
    }
    fn rows(&self) -> &[usize] {
        &self.rows[..self.len as usize]
    }
    #[cfg(physics_profile)]
    fn width(&self, rows: &[Row]) -> u64 {
        self.rows().iter().map(|&i| rows[i].width()).sum()
    }
}

fn group(rows: &[Row], batches: &Batches, groups: &mut Vec<Group>) {
    groups.clear();
    let mut packs = 0u32;
    for k in 0..batches.len() {
        let mut open = Group {
            lanes: true,
            ..Group::single(0)
        };
        open.len = 0;
        for &i in batches.batch(k) {
            if rows[i].joint.is_some() {
                groups.push(Group::single(i));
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
        if open.len == 1 {
            groups.push(Group::single(open.rows[0]));
        } else if open.len != 0 {
            open.pack = packs;
            packs += 1;
            groups.push(open);
        }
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

/// The reference, the packs' auxiliary rows, the operation and the poses a
/// checked pass compares.
#[cfg(physics_lanes_check)]
type Check<'a> = (
    &'a mut lanes::check::Shadow,
    &'a mut [lanes::PackAux],
    lanes::check::Op,
    &'a [BodyPose],
);
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn run_solve_pass(
    wide: bool,
    groups: &[Group],
    sequence: &[usize],
    packs: &mut [lanes::Pack],
    rows: &mut [Row],
    rolls: &mut [Roll],
    b: &mut [Body],
    vels: &mut [BodyVel],
    c: PhysicsConfig,
    h: f32,
    relax: bool,
    skip: usize,
    with_roll: bool,
    #[cfg(test)] solver_visits: &mut u64,
    #[cfg(physics_lanes_check)] (shadow, aux, op, poses): Check,
) -> u64 {
    #[cfg(physics_profile)]
    let mut total = 0u64;
    if wide {
        for g in &groups[skip..] {
            #[cfg(test)]
            for &i in g.rows() {
                *solver_visits += rows[i].width();
            }
            if g.lanes {
                lanes::solve(&mut packs[g.pack as usize], vels, &c, h, relax);
            } else {
                let i = g.rows[0];
                load_ends(rows[i].ids, vels, b);
                rows[i].solve_inner(b, c, h, relax);
                store_ends(rows[i].ids, vels, b);
            }
            #[cfg(physics_lanes_check)]
            shadow.group(op, g, (packs, aux), rows, vels, poses, |r, b| {
                r.solve_inner(b, c, h, relax)
            });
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
            rows[i].solve_inner(b, c, h, relax);
            if with_roll {
                roll(rolls, &rows[i], i, b);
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

/// The held supports' relaxation over the live state, visiting rows in
/// `sequence`: in the batched walk the velocities are in `vels` and a packed
/// row's impulses and gaps in its pack.
#[allow(clippy::too_many_arguments)]
fn relax_held(
    ccd: &mut crate::ccd::Drift,
    wide: bool,
    groups: &[Group],
    (packs, aux): (&[lanes::Pack], &[lanes::PackAux]),
    rows: &[Row],
    sequence: &[usize],
    b: &mut [Body],
    vels: &mut [BodyVel],
) {
    let order = |k: usize| sequence[k];
    if !wide {
        ccd.relax_held_supports(b, rows, order, |r| rows[r].bears_load());
        return;
    }
    let mut loaded = vec![false; rows.len()];
    for g in groups {
        if g.lanes {
            let p = g.pack as usize;
            for k in 0..g.rows().len() {
                loaded[aux[p].rows[k] as usize] = packs[p].bears_load(&aux[p], k);
            }
        } else {
            loaded[g.rows[0]] = rows[g.rows[0]].bears_load();
        }
    }
    for (body, vel) in b.iter_mut().zip(vels.iter()) {
        body.v = vel.v;
        body.spin = vel.spin;
    }
    ccd.relax_held_supports(b, rows, order, |r| loaded[r]);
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
impl SolverScratch {
    /// Order `rows` by `(island, is_joint, bucket, key, joint)` into `sequence`
    /// without moving `Row` values.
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
        self.order_buf.clear();
        self.order_buf.extend(
            rows.iter()
                .enumerate()
                .map(|(i, r)| (island_of(i), r.joint.is_some(), r.bucket, r.key, r.joint, i)),
        );
        sort(&mut self.order_buf);
        self.sequence.clear();
        self.sequence.extend(self.order_buf.iter().map(|o| o.5));
    }

    fn arrange(&mut self, room: u64) -> bool {
        #[cfg(test)]
        let forced = self.scalar;
        #[cfg(not(test))]
        let forced = false;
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
            + bytes(&self.order_buf)
            + bytes(&self.counts)
            + bytes(&self.scratch_seq)
            + bytes(&self.sequence)
            + self.batches.held_bytes()
            + bytes(&self.groups)
            + bytes(&self.packs)
            + bytes(&self.pack_aux)
            + self.ccd.held_bytes()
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
    pub fn solve(
        &mut self,
        w: &World,
        d: &Derived,
        ground: &mut impl ground::Ground,
        room: u64,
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
        let (b, roots) = (&mut self.bodies, &self.roots);
        let (rows, sequence, groups) = (&mut self.rows, &self.sequence, &self.groups);
        let rolls = &mut self.rolls;
        profile_end!(islands, self.profile, "islands/order", rows.len());
        // Coordinates each profiled pass visits, counted where rows are visited.
        macro_rules! tally {
            ($count:ident, $width:expr) => {
                #[cfg(physics_profile)]
                {
                    $count += $width;
                }
            };
        }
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
        profile_start!(prepare);
        #[cfg(physics_profile)]
        let mut prepared = 0;
        let h = c.dt / c.substeps as f32;
        let packs = &mut self.packs;
        let pack_aux = &mut self.pack_aux;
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
                    (packs, pack_aux),
                    rows,
                    vels,
                    poses,
                    $f,
                );
            };
        }
        if wide {
            #[cfg(physics_lanes_check)]
            shadow.begin(rows, b, c);
            vels.clear();
            poses.clear();
            for body in b.iter() {
                vels.push(BodyVel {
                    v: body.v,
                    spin: body.spin,
                });
                poses.push(BodyPose {
                    p: body.p,
                    rot: body.rot,
                });
            }
            speed_l1.resize(b.len(), (0., 0.));
            let lane_count = groups.iter().filter(|g| g.lanes).count();
            packs.resize(lane_count, lanes::Pack::default());
            pack_aux.resize(lane_count, lanes::PackAux::default());
            for g in groups {
                if g.lanes {
                    let p = g.pack as usize;
                    visit!(g, rows);
                    packs[p].fill(&mut pack_aux[p], rows, g.rows(), b, poses, c.slop);
                    tally!(prepared, g.width(rows));
                } else {
                    let i = g.rows[0];
                    visit!(rows[i]);
                    rows[i].refresh(b, c.slop, true);
                    tally!(prepared, rows[i].width());
                }
                check!(Prepare, g, |r, b| r.refresh(b, c.slop, true));
            }
        } else {
            packs.clear();
            pack_aux.clear();
            for &i in sequence {
                visit!(rows[i]);
                rows[i].refresh(b, c.slop, true);
                tally!(prepared, rows[i].width());
            }
        }
        #[cfg(test)]
        if self.repeat_solver {
            for _ in 0..512 {
                for &i in sequence {
                    visit!(rows[i]);
                    rows[i].refresh(b, c.slop, true);
                }
            }
        }
        profile_end!(prepare, self.profile, "prepare", prepared);
        let mut episodes = false;
        let mut any_bounce = false;
        for sub in 0..c.substeps {
            profile_start!(accelerate);
            let g = vec2(gravity.acceleration);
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
                let va = body.v.x.abs() + body.v.y.abs();
                let wa = body.spin.abs();
                if wide {
                    vels[i].v = body.v;
                    vels[i].spin = body.spin;
                    speed_l1[i] = (va, wa);
                }
                // Twice the maximum surface speed bounds every relative approach.
                let speed = va + wa * body.radius;
                episodes |= 4. * speed >= c.restitution_threshold;
            }
            #[cfg(physics_lanes_check)]
            if wide {
                shadow.accelerate(g, h, vels, poses);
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
                            visit!(rows[i]);
                            load_ends(rows[i].ids, vels, b);
                            rows[i].capture(b, h, c.restitution_threshold);
                            any_bounce |= rows[i].approach[..rows[i].count]
                                .iter()
                                .any(|&a| a < -c.restitution_threshold);
                            tally!(captured, rows[i].width());
                        }
                        check!(Capture, g, |r, b| r.capture(b, h, c.restitution_threshold));
                    }
                } else {
                    for &i in sequence {
                        visit!(rows[i]);
                        rows[i].capture(b, h, c.restitution_threshold);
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
                        visit!(rows[i]);
                        load_ends(rows[i].ids, vels, b);
                        rows[i].warm(b);
                        store_ends(rows[i].ids, vels, b);
                        tally!(warmed, rows[i].width());
                    }
                    check!(Warm, g, |r, b| r.warm(b));
                }
            } else {
                for &i in sequence {
                    visit!(rows[i]);
                    rows[i].warm(b);
                    tally!(warmed, rows[i].width());
                }
            }
            rolls.iter_mut().for_each(|r| r.spent = 0.);
            profile_end!(warm, self.profile, "warm", sub, 0, warmed);
            for _iteration in 0..c.velocity_iterations {
                profile_start!(velocity);
                #[cfg(physics_profile)]
                let skip = usize::from(self.seed_skip_row && sub == 0);
                #[cfg(not(physics_profile))]
                let skip = 0;
                let _solved = run_solve_pass(
                    wide,
                    groups,
                    sequence,
                    packs,
                    rows,
                    rolls,
                    b,
                    vels,
                    c,
                    h,
                    false,
                    skip,
                    c.relaxation_iterations == 0,
                    #[cfg(test)]
                    &mut self.solver_visits,
                    #[cfg(physics_lanes_check)]
                    (shadow, pack_aux, lanes::check::Op::Velocity, poses),
                );
                profile_end!(velocity, self.profile, "velocity", sub, _iteration, _solved);
            }
            if wide {
                for (body, vel) in b.iter_mut().zip(vels.iter()) {
                    body.v = vel.v;
                    body.spin = vel.spin;
                }
            }
            #[cfg(physics_lanes_check)]
            if wide {
                shadow.bodies(lanes::check::Op::Velocity, vels, poses);
            }
            profile_start!(drift);
            #[cfg(test)]
            self.probe.before_drift(b, h);
            self.ccd.drift(b, (w, d, &*ground), sub, c, l)?;
            ground.paths(d, &self.ccd.changed_paths);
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
            if wide {
                for g in groups {
                    let (p, i) = (g.pack as usize, g.rows[0]);
                    visit!(g, rows);
                    profile_start!(row_refresh);
                    if g.lanes {
                        packs[p].refresh(&mut pack_aux[p], poses, c.slop, false);
                    } else {
                        rows[i].refresh(b, c.slop, false);
                    }
                    tally!(refreshed, g.width(rows));
                    #[cfg(physics_profile)]
                    {
                        refresh_ns += row_refresh.elapsed().as_nanos();
                    }
                    check!(Refresh, g, |r, b| r.refresh(b, c.slop, false));
                    if solve {
                        visit!(g, rows);
                        if g.lanes {
                            lanes::solve(&mut packs[p], vels, &c, h, true);
                        } else {
                            load_ends(rows[i].ids, vels, b);
                            rows[i].solve_inner(b, c, h, true);
                            store_ends(rows[i].ids, vels, b);
                        }
                        tally!(relaxed, g.width(rows));
                        check!(RelaxFirst, g, |r, b| r.solve_inner(b, c, h, true));
                    }
                }
            } else {
                for &i in sequence {
                    visit!(rows[i]);
                    profile_start!(row_refresh);
                    rows[i].refresh(b, c.slop, false);
                    tally!(refreshed, rows[i].width());
                    #[cfg(physics_profile)]
                    {
                        refresh_ns += row_refresh.elapsed().as_nanos();
                    }
                    if solve {
                        visit!(rows[i]);
                        rows[i].solve_inner(b, c, h, true);
                        roll(rolls, &rows[i], i, b);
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
                    rows,
                    rolls,
                    b,
                    vels,
                    c,
                    h,
                    true,
                    0,
                    true,
                    #[cfg(test)]
                    &mut self.solver_visits,
                    #[cfg(physics_lanes_check)]
                    (shadow, pack_aux, lanes::check::Op::Relax, poses),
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
                                visit!(rows[i]);
                                load_ends(rows[i].ids, vels, b);
                                rows[i].bounce(b, c);
                                store_ends(rows[i].ids, vels, b);
                                tally!(bounced, rows[i].width());
                            }
                            check!(Bounce, g, |r, b| r.bounce(b, c));
                        }
                    } else {
                        // No row may bounce: neither may the reference's.
                        #[cfg(physics_lanes_check)]
                        for g in groups {
                            check!(Bounce, g, |r, b| r.bounce(b, c));
                        }
                    }
                } else {
                    for &i in sequence {
                        visit!(rows[i]);
                        rows[i].bounce(b, c);
                        tally!(bounced, rows[i].width());
                    }
                }
                profile_end!(bounce, self.profile, "bounce", sub, 0, bounced);
            }
            if self.ccd.holds_supports() {
                let live = (&packs[..], &pack_aux[..]);
                relax_held(&mut self.ccd, wide, groups, live, rows, sequence, b, vels);
            }
            #[cfg(physics_lanes_check)]
            if wide {
                shadow.held(&mut self.ccd, sequence, vels, poses);
            }
            // A watched step reports each substep's positive normal impulses.
            if let Some(pushes) = &mut self.pushes {
                record_pushes(pushes, wide, groups, packs, pack_aux, rows);
            }
        }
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
                && below(body.spin.abs(), c.angular_sleep_speed);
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
                b.saved.linear = array(check_vec2(if asleep { V::ZERO } else { b.v })?);
                b.saved.angular = check_finite(if asleep { 0. } else { b.spin })?;
            }
            b.pose = planar(b.target.unwrap_or(b.pose))?;
        }
        profile_end!(sleep, self.profile, "sleep", b.len());
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/relax.rs"]
mod relaxation_tests;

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
                let (pack, aux) = (&packs[p], &pack_aux[p]);
                for k in 0..g.len as usize {
                    let count = aux.counts[k] as usize;
                    if [pack.j[0].0[k], pack.j[1].0[k]][..count]
                        .iter()
                        .any(|&j| j > 0.)
                    {
                        pushes.push(rows[aux.rows[k] as usize].key);
                    }
                }
            } else {
                let r = &rows[g.rows[0]];
                if r.joint.is_none() && [r.j.x, r.j.y][..r.count].iter().any(|&j| j > 0.) {
                    pushes.push(r.key);
                }
            }
        }
    } else {
        let pushed = rows
            .iter()
            .filter(|r| r.joint.is_none() && [r.j.x, r.j.y][..r.count].iter().any(|&j| j > 0.));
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
