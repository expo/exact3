use super::*;

/// Begin a schema-authorized cold rebuild at the current accepted boundary.
pub fn begin_cold_rebuild(w: &mut World) {
    let mut upper = EntityKey::default();
    w.query::<&exact_game_collide::Collider>()
        .for_each_entity(|e, _| upper = upper.max(EntityKey::from_entity(e)));
    start_observation_rebuild(w, upper);
    w.insert_resource(ManifoldMetas2D::default());
    w.insert_resource(ManifoldImpulses2D::default());
    let mut joints = Vec::new();
    w.query::<&JointImpulse2D>()
        .for_each_entity(|e, _| joints.push(e));
    for e in joints {
        set(w, e, JointImpulse2D::default());
    }
}
/// Whether the retained index equals one rebuilt from the saved rows. A tools
/// check: how an index was obtained is not saved, so a tick cannot read it.
pub fn rebuilt_equals(sim: &mut exact_game_core::Sim) -> bool {
    sim.edit(|w| rebuilt_equals_in(w))
}
pub(crate) fn rebuilt_equals_in(w: &World) -> bool {
    let key = w.capability::<Physics2D>().key;
    let compare = |mut d: Derived| {
        d.refresh(w, &key, &mut Vec::new(), false).ok()?;
        // A step's wake flag is not index state: bounds are compared unwoken.
        for p in d.slots.iter_mut().flatten() {
            p.body.wake = false;
        }
        let mut result = Vec::new();
        for i in d.ids().collect::<Vec<_>>() {
            d.update_bound(w, i, false).ok()?;
        }
        for id in d.ids() {
            d.neighbors(id, |j| j > id, &mut result);
        }
        sort_unique(&mut result);
        let mut movers = d.movers.clone();
        sort(&mut movers);
        d.movers = movers;
        Some((result, d.fingerprint()))
    };
    compare(w.capability::<Physics2D>().state.0.clone())
        .zip(compare(Derived::default()))
        .is_some_and(|(a, b)| a == b)
}
#[derive(Default)]
pub(crate) struct Buffers {
    /// Seed: the report counts a rebuilt index as an active body.
    #[cfg(test)]
    pub(crate) report_seed: bool,
    #[cfg(test)]
    pub(super) cold_visits: usize,
    /// Candidates the cold walk enumerated this step.
    #[cfg(test)]
    pub(super) cold_listed: usize,
    #[cfg(test)]
    pub(crate) part_visits: u64,
    #[cfg(test)]
    pub(crate) seed: crate::work_laws::Seed,
    #[cfg(test)]
    pub(super) single_capsule_seed: bool,
    /// Seed: walk every candidate of a cold rebuild but keep only the first.
    #[cfg(test)]
    pub(super) cold_walk_seed: bool,
    frontier: Vec<u32>,
    newly: Vec<u32>,
    required: Vec<u32>,
    tested: Vec<Pair>,
    pair_tmp: Vec<Pair>,
    pair_counts: Vec<u32>,
    cold_keys: Vec<ManifoldKey>,
    cold_neighbors: ColdNeighbors,
    cold_only: Vec<Pair>,
    incident: Vec<Pair>,
    extra: Vec<Pair>,
    awake: Vec<u32>,
    visiting: Vec<u32>,
    slot: Vec<usize>,
    joints: Vec<usize>,
    /// Joints whose row the step reads as edited: each starts without its
    /// warm impulse.
    reseed: Vec<u32>,
    epoch: u32,
    pub(super) retry_since: Option<Revision>,
    /// How the last reopen obtained the index: repaired from the store's marks
    /// after a same-store restore, or read whole; the next step reports it.
    reopened: Option<Indices>,
}
impl Buffers {
    /// Sizes the stamp and slot buffers for `n` slots, as a step does; returns
    /// how many entries it initialised.
    fn reserve(&mut self, n: usize) -> usize {
        let grown = n.saturating_sub(self.awake.len()) * 3;
        self.awake.resize(n, 0);
        self.visiting.resize(n, 0);
        self.slot.resize(n, 0);
        grown
    }
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.frontier)
            + bytes(&self.newly)
            + bytes(&self.required)
            + bytes(&self.tested)
            + bytes(&self.pair_tmp)
            + bytes(&self.pair_counts)
            + bytes(&self.cold_keys)
            + bytes(&self.cold_only)
            + bytes(&self.incident)
            + bytes(&self.extra)
            + bytes(&self.awake)
            + bytes(&self.visiting)
            + bytes(&self.slot)
            + bytes(&self.joints)
            + bytes(&self.reseed)
    }
    pub fn invalidate(&mut self) {
        self.epoch = 0;
        self.awake.fill(0);
        self.visiting.fill(0);
        self.slot.fill(0);
        self.retry_since = None;
        self.reopened = None;
        self.cold_neighbors.reset();
    }
}
/// The portable scratch charge of one scheduled sweep.
const SWEEP_STRIDE: u64 = 64;
pub fn step(w: &mut World) -> Result<StepReport, StepError> {
    with_ground(w, &mut ())
}
pub(crate) fn with_ground(
    w: &mut World,
    ground: &mut impl ground::Ground,
) -> Result<StepReport, StepError> {
    check_subnormals()?;
    if !w.capability::<Physics2D>().initialised && !Physics2D::initialised(w) {
        return Err(StepError::Invalid("physics resources not set"));
    }
    w.capability_mut::<Physics2D>().settle_unopened();
    let mut state = std::mem::take(&mut w.capability_mut::<Physics2D>().state);
    state.0.rolling = w.capability::<Physics2D>().rolling;
    state.2.rolling = state.0.rolling;
    let prior = state.0.since.or(state.1.retry_since);
    #[cfg(test)]
    {
        use crate::work_laws::Seed;
        state.0.broad_visits.set(0);

        state.1.cold_visits = 0;
        state.1.cold_listed = 0;
        state.1.part_visits = 0;
        state.2.solver_visits = 0;
        state.2.repeat_solver = state.1.seed == Seed::Solver;
        state.2.ccd.phase_sweep = 0;
        state.2.ccd.responses.clear();
        state.2.ccd.audit.clamps.clear();
        state.2.ccd.audit.redirections.clear();
        state.2.ccd.repeat_distance = state.1.seed == Seed::Sweep;
    }
    state.1.extra.clear();
    let reopened = state.1.reopened.take();
    let indices = match state.0.since {
        None => Indices::Rebuilt,
        Some(_) => reopened.unwrap_or_default(),
    };
    let result = loop {
        #[cfg(test)]
        state.2.probe.clear_tick();
        if let Some(result) = attempt(w, &mut state, ground).transpose() {
            break result;
        }
    };
    let counted = state.2.gather_work.take();
    let setups = core::mem::take(&mut state.2.batch_setups);
    #[cfg(test)]
    if state.1.seed == crate::work_laws::Seed::Retain {
        let v = &mut state.1.frontier;
        v.reserve_exact(v.capacity() + 1 - v.len());
    }
    let result = result.map(|mut tools| {
        tools.work.active_gathers = counted.active_gathers;
        tools.batch_setups = setups;
        tools.work.stamped_slots = counted.stamped_slots;
        tools.work.joint_visits = counted.joint_visits;
        tools.indices = indices;
        #[cfg(test)]
        if state.1.report_seed {
            tools.report.active_bodies += u64::from(indices == Indices::Rebuilt);
        }
        tools
    });
    let d = &mut state.0;
    if result.is_ok() {
        d.saved_pairs = Some(SavedPairs::capture(w, &w.resource::<ManifoldMetas2D>().0));
        d.since = Some(engine::marks(w, &w.capability::<Physics2D>().key).revision());
        d.rows_current = true;
        d.retry.clear();
        d.retry_targets.clear();
        d.classified = None;
    } else {
        let retry = std::mem::take(&mut d.retry);
        let targets = std::mem::take(&mut d.retry_targets);
        let known = std::mem::take(&mut d.known);
        let classified = d.classified;
        *d = Derived::default();
        d.retry = retry;
        d.retry_targets = targets;
        d.classified = classified;
        d.known = known;
        state.1.invalidate();
        state.1.retry_since = prior;
    }
    let cap = w.capability_mut::<Physics2D>();
    if let Ok(tools) = result {
        cap.last = ToolReport {
            impacts_over_capacity: state.2.ccd.over_capacity,
            ..tools
        };
    }
    #[cfg(test)]
    if result.is_ok() {
        state.2.ccd.audit.cost.publish(state.2.ccd.audit.counts[0]);
    }
    #[cfg(physics_sweep_progress)]
    if result.is_ok() {
        state.2.ccd.progress.publish();
    }
    cap.state = state;
    result.map(|tools| tools.report)
}
/// The settings the step admits before it reads a row.
pub(super) fn admit(w: &World) -> Result<(), StepError> {
    w.resource::<PhysicsConfig>()
        .validate(&w.resource::<Limits>())?;
    check_vec2(vec2(w.resource::<Gravity2D>().acceleration))?;
    Ok(())
}
impl Tier for Physics2D {
    const NAME: &'static str = "physics-2d";
    fn initialised(w: &World) -> bool {
        initialised::<Gravity2D, ManifoldMetas2D, ManifoldImpulses2D>(w)
    }
    /// Repair the retained index from store marks without treating them as
    /// game edits. A fresh capability has no revision and reads the whole index.
    fn reopen(&mut self, w: &World, carried: Owed) {
        self.state.0.rolling = self.rolling;
        let (d, b, _) = &mut self.state;
        d.retry.clear();
        d.retry_targets.clear();
        b.retry_since = None;
        b.cold_neighbors.reset();
        let ids = &mut b.frontier;
        let repair = admit(w).and_then(|()| d.refresh(w, &self.key, ids, true));
        let repair =
            repair.and_then(|()| ids.iter().try_for_each(|&i| d.update_bound(w, i, false)));
        let revision = engine::marks(w, &self.key).revision();
        b.reopened = Some(match d.since.is_some() && repair.is_ok() {
            true => Indices::Repaired,
            false => Indices::Rebuilt,
        });
        if repair.is_ok() {
            d.since = Some(revision);
            d.rows_current = true;
        } else {
            *d = Derived::default();
            b.retry_since = Some(revision);
            w.query::<&Joint2D>()
                .for_each_entity(|e, j| d.known.push((e, *j)));
            sort_by_key(&mut d.known, |(e, _)| e.index);
        }
        d.retry = carried.edited;
        d.retry_targets = carried.targeted;
        b.reserve(d.slots.len().max(d.adjacent.len()));
    }
    fn owe(&mut self, w: &World, owed: &mut Owed) {
        self.state.0.rolling = self.rolling;
        let (d, b, _scratch) = &mut self.state;
        profile_start!(owed_clock);
        let since = d.since.or(d.classified).or(b.retry_since);
        let accepted = || w.resource::<SolverDiagnostics>().accepted_settings;
        owed.fresh = since.is_none() && accepted().is_some();
        let (edited, targeted) = (&mut owed.edited, &mut owed.targeted);
        edited.clear();
        targeted.clear();
        // Nothing carried and nothing marked since the accepted step owes
        // nothing, as `edited` would find.
        let slots = w.resource::<Limits>().max_entity_slots as usize;
        let idle = d.retry.is_empty() && d.retry_targets.is_empty() && d.adjacent.len() <= slots;
        if idle && since == Some(engine::marks(w, &self.key).revision()) {
            profile_end!(owed_clock, _scratch.profile, "owed", 0);
            return;
        }
        if since.is_some() {
            let (joints, _) = d.edited(w, &self.key, since, edited, targeted, &mut Vec::new());
            let _ = joints.apply(&mut d.known, |_, _, _| Ok(()));
            d.retry.clone_from(edited);
            d.classified = Some(engine::marks(w, &self.key).revision());
            d.retry_targets.clone_from(targeted);
        }
        profile_end!(
            owed_clock,
            _scratch.profile,
            "owed",
            owed.edited.len() + owed.targeted.len()
        );
    }
}
fn attempt(
    w: &mut World,
    (d, b, scratch): &mut Workspace,
    ground: &mut impl ground::Ground,
) -> Result<Option<ToolReport>, StepError> {
    let engine_key = w.capability::<Physics2D>().key;
    admit(w)?;
    let c = *w.resource::<PhysicsConfig>();
    let l = *w.resource::<Limits>();
    let g = vec2(w.resource::<Gravity2D>().acceleration);
    let h = c.dt / c.substeps as f32;
    let cold = *w.resource::<RebuildState>();
    let previous = w.resource::<SolverDiagnostics>().accepted_settings;
    let settings = AcceptedSettings {
        config: c,
        gravity: [g.x, g.y, 0.],
    };
    let wake = previous.is_some_and(|p| p != settings);
    let clear_seeds =
        previous.is_some_and(|p| p.config.dt != c.dt || p.config.substeps != c.substeps);
    profile_start!(update);
    if let Some(since) = b.retry_since.take() {
        // Rebuild the index, then replay edits since the last accepted revision.
        d.refresh(w, &engine_key, &mut b.frontier, false)?;
        for &i in &b.frontier {
            d.update_bound(w, i, false)?;
        }
        d.since = Some(d.classified.unwrap_or(since));
    }
    let fresh = d.since.is_none();
    d.refresh(w, &engine_key, &mut b.frontier, false)?;
    // A joint whose row differs from the one the last accepted step read, or
    // whose edit is owed, starts without its warm impulse (LLP 1188 D3): a
    // row changed and restored before the step keeps it.
    b.reseed.clear();
    b.reseed.extend(
        d.retry
            .iter()
            .copied()
            .filter(|&id| d.known.binary_search_by_key(&id, |(e, _)| e.index).is_ok()),
    );
    sort_unique(&mut b.reseed);
    profile_end!(
        update,
        scratch.profile,
        "refresh proxies and read marks",
        b.frontier.len()
    );
    let before = b.frontier.len();
    ground.wake(w, d, &mut b.frontier)?;
    if wake {
        for p in d.slots.iter_mut().flatten() {
            p.body.wake = true;
            b.frontier.push(p.id.index);
        }
        sort_unique(&mut b.frontier);
    }
    capacity("max_bodies", d.bodies as u64, l.max_bodies)?;
    capacity("max_colliders", d.colliders as u64, l.max_colliders)?;
    capacity("max_joints", d.joints.len() as u64, l.max_joints)?;
    b.epoch = b.epoch.wrapping_add(1);
    if b.epoch == 0 {
        b.invalidate();
        b.epoch = 1;
    }
    let stamped = b.reserve(d.slots.len().max(d.adjacent.len()));
    scratch
        .gather_work
        .bump(|work| work.stamped_slots += stamped as u64);
    b.tested.clear();
    b.required.clone_from(&d.movers);
    if !fresh || wake {
        b.required.extend_from_slice(&b.frontier);
    } else {
        ground.reopened(&b.frontier, before, &mut b.required);
    }
    if fresh && d.shape_changed {
        w.query::<&ShapeRef>().for_each_entity(|e, _| {
            if let Some(p) = d.get(e.index) {
                b.required.extend(d.family(p.body.id.index));
            }
        });
    }
    for &i in &b.required {
        let held = d.get(i).is_some_and(|p| {
            !p.body.wake
                && (p.body.target.is_some() && !p.body.moving_prescription() || d.held(&p.body))
        });
        if !held {
            b.awake[i as usize] = b.epoch;
        }
    }
    b.frontier.extend_from_slice(&d.movers);
    scratch.clear();
    ground.retire(d, &mut scratch.previous);
    let removed = std::mem::take(&mut d.removed);
    #[cfg(test)]
    let removed = removed && d.cold_seed != 2;
    if cold.pending == 0 || !b.frontier.is_empty() || removed {
        b.cold_neighbors.reset();
    }
    #[cfg(test)]
    if b.seed == crate::work_laws::Seed::Broad {
        for _ in 0..64 {
            for id in d.ids() {
                b.incident.clear();
                d.neighbors(id, |_| true, &mut b.incident);
                std::hint::black_box(&b.incident);
            }
        }
    }
    let epoch = b.epoch;
    let marked = |stamps: &[u32], id: u32| stamps.get(id as usize) == Some(&epoch);
    while !b.frontier.is_empty() {
        profile_start!(bounds);
        sort_unique(&mut b.frontier);
        for &id in b.frontier.iter() {
            b.visiting[id as usize] = b.epoch;
            d.update_bound(w, id, marked(&b.awake, id))?;
        }
        profile_end!(
            bounds,
            scratch.profile,
            "broadphase update",
            b.frontier.len()
        );
        profile_start!(pairs);
        let first = b.tested.len();
        b.newly.clear();
        for &id in b.frontier.iter() {
            b.incident.clear();
            let include = |j: u32| j > id || !marked(&b.visiting, j);
            d.neighbors(id, include, &mut b.incident);
            let active = marked(&b.awake, id);
            for &k in d.incident(id) {
                if k.low_subshape == u32::MAX - 1 {
                    if active {
                        b.newly.extend([k.low.index, k.high.index]);
                    }
                } else {
                    let owner = id == k.low.index || !marked(&b.awake, k.low.index);
                    if active && owner && k.low_subshape != u32::MAX {
                        scratch.previous.push(k);
                    }
                    if id == k.low.index || include(k.low.index) {
                        b.incident.push(pair(k));
                    }
                }
            }
            sort_unique(&mut b.incident);
            b.tested.extend_from_slice(&b.incident);
        }
        b.tested.extend_from_slice(&b.extra);
        for id in b.frontier.drain(..) {
            b.visiting[id as usize] = 0;
        }
        for &p in &b.tested[first..] {
            let (a, z) = (p.low.index, p.high.index);
            if marked(&b.awake, a) == marked(&b.awake, z) {
                continue;
            }
            let other = if marked(&b.awake, a) { z } else { a };
            let sensor = |i| d.get(i).and_then(|p| p.collider).is_some_and(|c| c.sensor);
            if !(sensor(a) || sensor(z)) {
                b.newly.push(other);
            }
        }
        for &j in b.newly.iter() {
            if let Some(p) = d.get(j).filter(|_| !marked(&b.awake, j)) {
                let root = p.body.id.index;
                b.required.push(root);
                if p.body.dynamic() {
                    for id in d.family(root) {
                        if !marked(&b.awake, id) {
                            b.awake[id as usize] = b.epoch;
                            b.frontier.push(id);
                        }
                    }
                }
            }
        }
        profile_end!(
            pairs,
            scratch.profile,
            "pair finding",
            b.tested.len() - first
        );
    }
    profile_start!(gather);
    ground.discover(
        w,
        d,
        &|id| marked(&b.awake, id),
        &mut b.required,
        &mut b.tested,
    )?;
    boundary::sort_unique_pairs(&mut b.tested, &mut b.pair_tmp, &mut b.pair_counts);
    capacity(
        "max_active_pairs",
        b.tested.len() as u64,
        l.max_active_pairs,
    )?;

    #[cfg(test)]
    if cold.pending != 0 && b.cold_walk_seed {
        b.cold_visits += d.ids().count();
    }
    let next = cold_keys(
        cold,
        l.rebuild_keys_per_tick,
        |low| {
            let (&key, ()) = d.collider_keys.range(&low).next()?;
            (key < cold.upper_key).then_some(key)
        },
        |pair| {
            d.cold_candidate(
                pair,
                cold.upper_key,
                &mut b.cold_neighbors,
                #[cfg(test)]
                (&mut b.cold_visits, &mut b.cold_listed),
            )
        },
        &mut b.cold_keys,
    );
    b.cold_only.clear();
    for &k in &b.cold_keys {
        let p = pair(k);
        if b.tested.binary_search(&p).is_err() && b.cold_only.last() != Some(&p) {
            b.cold_only.push(p);
        }
    }
    if !b.cold_only.is_empty() {
        b.tested.extend_from_slice(&b.cold_only);
        sort_unique(&mut b.tested);
    }

    sort_unique(&mut b.required);
    ground.reserve_roots(&mut b.slot, &b.required);
    for &i in b.required.iter() {
        if let Some(p) = d
            .get(i)
            .filter(|p| p.id == p.body.id)
            .or_else(|| ground.root(i))
        {
            b.slot[i as usize] = scratch.bodies.len();
            scratch.gather(&p.body);
        }
    }
    profile_end!(
        gather,
        scratch.profile,
        "sort pairs and gather",
        b.tested.len()
    );
    let slot = |i: u32| b.slot[i as usize];
    // Every scheduled sweep is charged against the scratch limit before it is
    // appended, on top of the pairs and bodies already admitted.
    let admitted = l.scratch_bytes(ground.scratch(), b.tested.len() as u64, 128)?;
    let admitted = l.scratch_bytes(admitted, scratch.bodies.len() as u64, 256)?;
    let soft = SoftCoeffs::compute(h, c.contact_hertz, c.contact_damping_ratio);
    let metas = w.resource::<ManifoldMetas2D>();
    let impulses = w.resource::<ManifoldImpulses2D>();
    let mut meta_at = metas.0.sorted_reader();
    let mut impulse_at = impulses.0.sorted_reader();
    let cold_keys = &b.cold_keys;
    #[cfg(test)]
    let (part_visits, repeat_patch) =
        (&mut b.part_visits, b.seed == crate::work_laws::Seed::Narrow);
    #[cfg(test)]
    let single_capsule_seed = b.single_capsule_seed;
    for &pair in b.tested.iter() {
        let active = marked(&b.awake, pair.low.index) || marked(&b.awake, pair.high.index);
        let mut touch = false;
        let cold_only = b.cold_only.binary_search(&pair).is_ok();
        let selected = ground.select(pair);
        let swept_candidate = b.extra.contains(&pair) || selected.is_some_and(|s| !s.is_empty());
        let ends = ground.base(d, pair.low).zip(ground.base(d, pair.high));
        let Some((a, b)) = ends.filter(|(a, b)| {
            a.body.id != b.body.id
                && a.allows(b)
                && (cold_only || a.bound.intersects(&b.bound) || swept_candidate)
        }) else {
            scratch.observations.push((pair, false));
            continue;
        };
        let active = active
            || selected.is_some_and(|s| !s.is_empty())
                && (a.body.moving_prescription() || b.body.moving_prescription());
        let solid = [a, b].iter().all(|p| p.collider.is_some_and(|c| !c.sensor));
        let mechanical = solid && (a.body.dynamic() || b.body.dynamic());
        let blocking =
            mechanical || solid && (a.body.moving_prescription() || b.body.moving_prescription());
        let cold_parts = || {
            let first = cold_keys.partition_point(|&k| boundary::pair(k) < pair);
            cold_keys[first..]
                .iter()
                .take_while(|&&k| boundary::pair(k) == pair)
        };
        let full = (0..if cold_only { 0 } else { a.placed.len() })
            .flat_map(|i| (0..b.placed.len()).map(move |j| (i, j)));
        let parts = cold_only
            .then(cold_parts)
            .into_iter()
            .flatten()
            .map(|k| (k.low_subshape as usize, k.high_subshape as usize));
        for (i, j) in ground.parts(selected, full.chain(parts)) {
            #[cfg(test)]
            {
                *part_visits += 1;
            }
            let k = boundary::key(pair, i as u32, j as u32);
            let ([a, b], local) = ground.resolve([a, b], k);
            let (i, j) = (local.low_subshape as usize, local.high_subshape as usize);
            let swept = (a.body.rigid.ccd_mode | b.body.rigid.ccd_mode) & !NO_SLEEP == 1;
            let restitution =
                || combine_restitution(a.material.restitution, b.material.restitution);
            let ids = || [a.body.id, b.body.id].map(|k| slot(k.index));
            if swept && active && blocking {
                l.scratch_bytes(admitted, scratch.ccd.sweeps.len() as u64 + 1, SWEEP_STRIDE)?;
            }
            profile_start!(read_prior);
            let old = meta_at(&k);
            profile_end!(
                read_prior,
                scratch.profile,
                "prior lookup and sweep admission",
                1
            );
            let edited =
                |p: &Proxy| !p.body.dynamic() && d.retry.binary_search(&p.id.index).is_ok();
            let approach = old
                .filter(|_| !d.shape_changed && !edited(a) && !edited(b) && !ground.invalid(k))
                .map_or(V::ZERO, |(m, _)| {
                    ccd::Drift::approach(a, i, b, j, vec2(m.normal))
                });
            // Where the coordinates' spacing exceeds the slop, a swept pair's
            // witnesses are placed about the first root (D4: coarse
            // coordinates), so neither arm nor gap loses a body's extent.
            let o = a.body.origin();
            let coarse = o.x.abs().max(o.y.abs()) * f32::EPSILON > c.slop;
            let about = (swept && coarse)
                .then(|| [(a, i), (b, j)].map(|(p, k)| p.parts.placed_about(&p.body, k, o)));
            let test = || match &about {
                Some([(ga, ia), (gb, ib)]) => {
                    ground.narrow::<false>(k, &ga.part(*ia), &gb.part(*ib), approach)
                }
                None => ground.narrow::<false>(k, &a.placed.part(i), &b.placed.part(j), approach),
            };
            let shift = if about.is_some() { o } else { V::ZERO };
            #[cfg(test)]
            {
                if repeat_patch {
                    for _ in 0..512 {
                        std::hint::black_box(test());
                        *part_visits += 1;
                    }
                }
            }
            profile_start!(narrow);
            let mut p = test();
            ground.name(k, &mut p);
            #[cfg(physics_profile)]
            scratch.profile.narrow(
                narrow,
                a.placed.profile_shape(),
                b.placed.profile_shape(),
                p.count,
            );
            profile_start!(match_points);
            #[cfg(test)]
            let mut p = if single_capsule_seed
                && [a, b].iter().any(|p| {
                    p.collider.is_some_and(|c| {
                        matches!(c.shape, exact_game_collide::Shape::Capsule { .. })
                    })
                }) {
                Patch {
                    count: p.count.min(1),
                    ..p
                }
            } else {
                p
            };
            let gap = p.nearest().map_or(f32::INFINITY, |p| p.0);
            if swept && active && blocking {
                scratch.ccd.sweeps.push((
                    k,
                    ids(),
                    restitution(),
                    approach,
                    ccd::Support::at_gap(gap, c.slop),
                ));
            }
            if !ground.merge(d, k, approach, shift, &mut p) {
                continue;
            }
            let gap = if selected.is_some() {
                p.nearest().map_or(f32::INFINITY, |p| p.0)
            } else {
                gap
            };
            touch |= gap <= 0.;
            if p.count == 0
                || !mechanical
                || (!active && (cold.pending == 0 || gap > 0. || old.is_some()))
            {
                profile_end!(match_points, scratch.profile, "manifold matching", 0);
                continue;
            }
            let ids = ids();
            let mu = check_finite(combine_friction(a.material.friction, b.material.friction))?;
            // A swept pair has no speculative row in open space; within the
            // slop it rests on its manifold as an unswept pair does.
            if swept && gap > c.slop {
                profile_end!(match_points, scratch.profile, "manifold matching", 0);
                continue;
            }
            let mid = (a.body.p + b.body.p) * 0.5;
            let bucket = gravity_bucket(space(mid), space(g), 4.)?;
            let meta = ManifoldMeta2D {
                features: p.points.map(|pt| pt.feature),
                normal: array(p.n),
                count: p.count as u8,
                ..Default::default()
            };
            let prior = impulse_at(&k);
            let seed = old
                .zip(prior)
                .filter(|_| !clear_seeds && !ground.invalid(k));
            let depth = a.parts.sweep_slop(c.slop).min(b.parts.sweep_slop(c.slop));
            #[cfg(test)]
            let depth =
                scratch
                    .ccd
                    .fault
                    .depth(a.body.dynamic() && b.body.dynamic(), depth, c.slop);
            let depth = ground.depth(k, depth);
            let thin = depth < c.slop;
            let mut r = Row {
                ids,
                key: k,
                bucket,
                locator: scratch.maps.len(),
                n: p.n,
                mu,
                restitution: restitution(),
                // Thin solids cannot carry the soft spring's compression beyond
                // their contact band. Solve the normal without impulse decay.
                coeff: Some(if thin {
                    SoftCoeffs {
                        bias_rate: soft.bias_rate,
                        ..SoftCoeffs::HARD
                    }
                } else {
                    soft
                }),
                depth,
                swept,
                disc_radius: [a.parts.disc_radius(), b.parts.disc_radius()],
                count: p.count,
                ..Default::default()
            };
            let mut jn = [0.; 2];
            let mut jt = [0.; 2];
            let t_new = tangent_2d(p.n);
            let old_t = seed.map(|((m, _), _)| {
                if m.normal == meta.normal {
                    t_new
                } else {
                    tangent_2d(vec2(m.normal))
                }
            });
            for (i, pt) in p.points[..p.count].iter().enumerate() {
                // Where the placement's spacing exceeds a thousandth of a
                // swept disc's radius, its anchor is its core, `R * (a - c)`
                // of D2, not the rounded point.
                let core = |end: usize, point: V, body: &Body, out: V| {
                    let radius = r.disc_radius[end];
                    let far = body.p.x.abs().max(body.p.y.abs()) * f32::EPSILON;
                    let p = body.p - shift;
                    if swept && radius != 0. && far > 1e-3 * radius {
                        pt.core[end] - p
                    } else {
                        (point - p) + out * r.disc_radius[end]
                    }
                };
                r.anchors[0][i] = unrotate(a.body.rot, core(0, pt.a, &a.body, -p.n));
                r.anchors[1][i] = unrotate(b.body.rot, core(1, pt.b, &b.body, p.n));
                if let Some(((m, _), (v, _))) = seed {
                    let features = &m.features[..usize::from(m.count).min(2)];
                    let found = if features.get(i) == Some(&pt.feature) {
                        Some(i)
                    } else {
                        features.iter().position(|f| *f == pt.feature)
                    };
                    if let Some(j) = found {
                        let old = vec2(m.normal);
                        let impulse = check_vec2(old * v.jn[j] + old_t.unwrap() * v.jt[j])?;
                        jn[i] = impulse.dot(p.n).max(0.);
                        let limit = mu * jn[i];
                        jt[i] = clamp_ordered(impulse.dot(t_new), -limit, limit);
                    }
                }
            }
            #[cfg(test)]
            if scratch.probe.condition != crate::support_tests::Condition::Actual {
                let travel = (b.body.v - a.body.v).length()
                    + a.body.spin.abs() * a.body.radius
                    + b.body.spin.abs() * b.body.radius;
                let hard = swept
                    && (-depth..=0.).contains(&gap)
                    && travel * h <= depth
                    && scratch.probe.hard_support(
                        a.body.dynamic() && b.body.dynamic(),
                        h,
                        [a.body.mass.inv_mass, b.body.mass.inv_mass],
                        jn.iter().sum(),
                        gap + depth,
                    );
                r.coeff = Some(if thin || hard {
                    SoftCoeffs {
                        bias_rate: soft.bias_rate,
                        ..SoftCoeffs::HARD
                    }
                } else {
                    soft
                });
            }
            #[cfg(test)]
            if active && scratch.probe.pair == Some([a.body.id.index, b.body.id.index]) {
                scratch.probe.hard = r.coeff.map(|s| s.impulse_scale == 0.);
            }
            if active {
                r.j = vec2(jn);
                r.t = vec2(jt);
                scratch.rows.push(r);
                if scratch.rolling {
                    let arm = a.rolling.max(b.rolling);
                    #[cfg(test)]
                    let arm = if scratch.roll_seed && arm > 0. {
                        f32::INFINITY
                    } else {
                        arm
                    };
                    scratch.rolls.push(solver::Roll {
                        arm,
                        ..Default::default()
                    });
                }
            }
            scratch.inserted += u64::from(old.is_none());
            let hint = old.map_or(u32::MAX, |p| p.1);
            let changed = (old.map(|p| p.0) != Some(meta)).then_some(meta);
            scratch
                .maps
                .push((k, changed, ManifoldImpulse2D::default(), prior, hint));
            profile_end!(match_points, scratch.profile, "manifold matching", p.count);
        }
        if !cold_only || touch {
            scratch.observations.push((pair, touch));
        }
    }
    // A fresh rebuild or new settings read every joint; otherwise those incident
    // to a stamped body, which every edited joint and removed endpoint is.
    b.joints.clear();
    if fresh || wake {
        b.joints.extend(0..d.joints.len());
    } else {
        for &i in b.required.iter().filter(|&&i| marked(&b.awake, i)) {
            for k in d.incident(i).filter(|k| k.low_subshape == u32::MAX - 1) {
                let at = d
                    .joints
                    .binary_search_by_key(&k.high_subshape, |(e, _)| e.index);
                b.joints.extend(at.ok());
            }
        }
        sort_unique(&mut b.joints);
    }
    let visits = b.joints.len() as u64;
    scratch.gather_work.bump(|work| work.joint_visits += visits);
    for &at in &b.joints {
        let (e, j) = d.joints[at];
        let [a, z] = j.endpoints;
        let pair = Pair::new(a, z)?;
        if !j
            .endpoints
            .into_iter()
            .all(|k| d.body(k).is_some_and(|p| p.id == p.body.id))
        {
            scratch.deleted.push((e, key(pair, u32::MAX - 1, e.index)));
            continue;
        }
        let coeff = joint_coefficients(h, j.rest_length, j.hertz, j.damping_ratio)?;
        for v in j.anchors {
            check_vec2(vec2(v))?;
        }
        if !j.endpoints.iter().any(|k| marked(&b.awake, k.index)) {
            continue;
        }
        let ids = j.endpoints.map(|k| slot(k.index));
        let seed = if clear_seeds || b.reseed.binary_search(&e.index).is_ok() {
            0.
        } else {
            read::<JointImpulse2D>(w, e).impulse
        };
        let anchors = std::array::from_fn(|i| {
            vec2(j.anchors[i]) - vec2(scratch.bodies[ids[i]].mass.local_centre)
        });
        scratch.rows.push(Row {
            ids,
            key: key(pair, 0, 0),
            joint: Some(e),
            anchors: anchors.map(|v| [v, V::ZERO]),
            rest: j.rest_length,
            n: V::new(1., 0.),
            coeff: Some(coeff),
            count: 1,
            j: V::new(seed, 0.),
            ..Default::default()
        });
        if scratch.rolling {
            scratch.rolls.push(solver::Roll::default());
        }
    }
    drop((meta_at, impulse_at));
    drop((metas, impulses));
    let rows = scratch.rows.iter().map(Row::width).sum();
    capacity("max_constraint_rows", rows, l.max_constraint_rows)?;
    let sweeps = scratch.ccd.sweeps.len() as u64;
    let bytes = l.scratch_bytes(admitted, sweeps, SWEEP_STRIDE)?;
    let bytes = l.scratch_bytes(bytes, rows, 192)?;
    // The rolling solve order holds one index per row: eight bytes on every target.
    let bytes = l.scratch_bytes(bytes, scratch.rolls.len() as u64, 8)?;
    scratch.solve(w, d, ground, u64::from(l.max_scratch_bytes) - bytes)?;
    let n = b.extra.len();
    for p in scratch.ccd.discovered.drain(..) {
        if b.tested.binary_search(&p).is_err() && !b.extra.contains(&p) {
            b.extra.push(p);
        }
    }
    if ground.retry() || b.extra.len() > n {
        return Ok(None);
    }
    commit::finalize(w, d, scratch, next, ground).map(Some)
}

#[cfg(test)]
#[path = "../tests/unit/retained.rs"]
pub(crate) mod retained;
