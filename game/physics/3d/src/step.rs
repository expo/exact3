use super::*;

/// Begin a schema-authorized cold rebuild at the current accepted boundary.
pub fn begin_cold_rebuild(w: &mut World) {
    let mut upper = EntityKey::default();
    w.query::<&exact_game_collide::Collider>()
        .for_each_entity(|e, _| upper = upper.max(EntityKey::from_entity(e)));
    start_observation_rebuild(w, upper);
    w.insert_resource(ManifoldMetas3D::default());
    w.insert_resource(ManifoldImpulses3D::default());
    let mut joints = Vec::new();
    w.query::<&JointImpulse3D>()
        .for_each_entity(|e, _| joints.push(e));
    for e in joints {
        set(w, e, JointImpulse3D::default());
    }
}
pub fn rebuilt_equals(w: &World) -> bool {
    let key = w.capability::<Physics3D>().key;
    let compare = |mut d: Derived, brute: bool| {
        let mut dirty = Vec::new();
        d.refresh(w, &key, &mut dirty, false).ok()?;
        // A step's wake flag is not index state: bounds are compared unwoken.
        for p in d.slots.iter_mut().flatten() {
            p.body.wake = false;
        }
        dirty.extend(d.ids());
        sort_unique(&mut dirty);
        let mut result = Vec::new();
        for i in dirty {
            d.update_bound(i, false).ok()?;
        }
        for id in d.ids() {
            if brute {
                let p = d.get(id).unwrap();
                for other in d.ids().filter(|&j| j > id) {
                    result.extend(d.candidate(p, other, p.bound));
                }
            } else {
                d.neighbors(id, |j| j > id, &mut result);
            }
        }
        sort_unique(&mut result);
        let mut movers = d.movers.clone();
        movers.sort_unstable();
        d.movers = movers;
        Some((result, d.fingerprint()))
    };
    compare(w.capability::<Physics3D>().state.0.clone(), false)
        .zip(compare(Derived::default(), true))
        .is_some_and(|(a, b)| a == b)
}
#[derive(Default)]
pub(crate) struct Buffers {
    #[cfg(test)]
    pub(super) cold_visits: usize,
    /// Candidates the cold walk enumerated this step.
    #[cfg(test)]
    pub(super) cold_listed: usize,
    #[cfg(test)]
    pub(crate) part_visits: u64,
    #[cfg(test)]
    pub(crate) seed: crate::work_laws::Seed,
    /// Seed: walk every candidate of a cold rebuild but keep only the first.
    #[cfg(test)]
    pub(super) cold_walk_seed: bool,
    frontier: Vec<u32>,
    newly: Vec<u32>,
    required: Vec<u32>,
    tested: Vec<Pair>,
    cold_keys: Vec<ManifoldKey>,
    cold_neighbors: ColdNeighbors,
    cold_only: Vec<Pair>,
    /// Tested pairs with a subshape culled by the bodies' predicted bounds.
    culled: Vec<Pair>,
    incident: Vec<Pair>,
    extra: Vec<Pair>,
    awake: Vec<u32>,
    visiting: Vec<u32>,
    slot: Vec<usize>,
    joints: Vec<usize>,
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
            + bytes(&self.cold_keys)
            + bytes(&self.cold_only)
            + bytes(&self.incident)
            + bytes(&self.extra)
            + bytes(&self.awake)
            + bytes(&self.visiting)
            + bytes(&self.slot)
            + bytes(&self.joints)
            + bytes(&self.culled)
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
    check_subnormals()?;
    if !w.capability::<Physics3D>().initialised && !Physics3D::initialised(w) {
        return Err(StepError::Invalid("physics resources not set"));
    }
    w.capability_mut::<Physics3D>().settle_unopened();
    let mut state = std::mem::take(&mut w.capability_mut::<Physics3D>().state);
    let prior = state.0.since.or(state.1.retry_since);
    #[cfg(test)]
    {
        use crate::work_laws::Seed;
        state.0.broad_visits.set(0);
        state.0.tree.visits.set(0);
        state.1.cold_visits = 0;
        state.1.cold_listed = 0;
        state.1.part_visits = 0;
        state.2.solver_visits = 0;
        state.2.repeat_solver = state.1.seed == Seed::Solver;
        state.2.ccd.phase_sweep = 0;
        state.2.ccd.repeat_distance = state.1.seed == Seed::Sweep;
    }
    state.1.extra.clear();
    let reopened = state.1.reopened.take();
    let indices = match state.0.since {
        None => Indices::Rebuilt,
        Some(_) => reopened.unwrap_or_default(),
    };
    let result = loop {
        if let Some(result) = attempt(w, &mut state).transpose() {
            break result;
        }
    };
    let counted = state.2.gather_work.take();
    #[cfg(test)]
    if state.1.seed == crate::work_laws::Seed::Retain {
        let v = &mut state.1.frontier;
        v.reserve_exact(v.capacity() + 1 - v.len());
    }
    let result = result.map(|mut report| {
        report.work.active_gathers = counted.active_gathers;
        report.work.stamped_slots = counted.stamped_slots;
        report.work.joint_visits = counted.joint_visits;
        report.indices = indices;
        report
    });
    let d = &mut state.0;
    if result.is_ok() {
        d.saved_pairs = Some(SavedPairs::capture(w, &w.resource::<ManifoldMetas3D>().0));
        d.accepted(engine::marks(w, &w.capability::<Physics3D>().key).revision());
    } else {
        let retry = std::mem::take(&mut d.retry);
        let targets = std::mem::take(&mut d.retry_targets);
        let known = std::mem::take(&mut d.known);
        *d = Derived::default();
        d.known = known;
        if prior.is_some() {
            d.retry = retry;
            d.retry_targets = targets;
        }
        state.1.invalidate();
        state.1.retry_since = prior;
    }
    let cap = w.capability_mut::<Physics3D>();
    if let Ok(report) = result {
        cap.last = report;
    }
    cap.state = state;
    result
}
/// The settings the step admits before it reads a row.
pub(super) fn admit(w: &World) -> Result<(), StepError> {
    w.resource::<PhysicsConfig>()
        .validate(&w.resource::<Limits>())?;
    check_vec3(vec3(w.resource::<Gravity3D>().acceleration))?;
    Ok(())
}
impl Tier for Physics3D {
    const NAME: &'static str = "physics-3d";
    fn initialised(w: &World) -> bool {
        initialised::<Gravity3D, ManifoldMetas3D, ManifoldImpulses3D>(w)
    }
    /// Repair the retained index from store marks without treating them as
    /// game edits. A fresh capability has no revision and reads the whole index.
    fn reopen(&mut self, w: &World, carried: Owed) {
        let (d, b, _) = &mut self.state;
        d.retry.clear();
        d.retry_targets.clear();
        b.retry_since = None;
        b.cold_neighbors.reset();
        let ids = &mut b.frontier;
        let repair = admit(w).and_then(|()| d.refresh(w, &self.key, ids, true));
        let repair = repair.and_then(|()| ids.iter().try_for_each(|&i| d.update_bound(i, false)));
        let revision = engine::marks(w, &self.key).revision();
        b.reopened = Some(match d.since.is_some() && repair.is_ok() {
            true => Indices::Repaired,
            false => Indices::Rebuilt,
        });
        if repair.is_ok() {
            d.since = Some(revision);
        } else {
            *d = Derived::default();
            b.retry_since = Some(revision);
            w.query::<&Joint3D>()
                .for_each_entity(|e, j| d.known.push((e, *j)));
            d.known.sort_unstable_by_key(|(e, _)| e.index);
        }
        d.retry = carried.edited;
        d.retry_targets = carried.targeted;
        b.reserve(d.slots.len().max(d.adjacent.len()));
    }
    /// What `edited` collects, kept where a child's pose is refused: the step
    /// refuses the same edit, and its repair owes every row collected.
    fn owe(&mut self, w: &World, owed: &mut Owed) {
        let (d, b, _scratch) = &mut self.state;
        profile_start!(owed_clock);
        let since = d.since.or(b.retry_since);
        let accepted = || w.resource::<SolverDiagnostics>().accepted_settings;
        owed.fresh = since.is_none() && accepted().is_some();
        owed.edited.clear();
        owed.targeted.clear();
        let Some(since) = since else {
            profile_end!(owed_clock, _scratch.profile, "owed", 0);
            return;
        };
        // Nothing carried and nothing marked since the accepted step owes
        // nothing, as `edited` would find.
        let slots = w.resource::<Limits>().max_entity_slots as usize;
        let idle = d.retry.is_empty() && d.retry_targets.is_empty() && d.adjacent.len() <= slots;
        if idle && since == engine::marks(w, &self.key).revision() {
            profile_end!(owed_clock, _scratch.profile, "owed", 0);
            return;
        }
        let (edited, targeted) = (&mut owed.edited, &mut owed.targeted);
        let mut walk = Vec::new();
        let (joints, _) = d.edited(w, &self.key, since, edited, targeted, &mut walk);
        let _ = joints.apply(&mut d.known, |_, _, _| Ok(()));
        d.retry.clone_from(edited);
        d.retry_targets.clone_from(targeted);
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
) -> Result<Option<StepReport>, StepError> {
    let engine_key = w.capability::<Physics3D>().key;
    admit(w)?;
    let c = *w.resource::<PhysicsConfig>();
    let l = *w.resource::<Limits>();
    let g = vec3(w.resource::<Gravity3D>().acceleration);
    let h = c.dt / c.substeps as f32;
    let cold = *w.resource::<RebuildState>();
    let previous = w.resource::<SolverDiagnostics>().accepted_settings;
    let settings = AcceptedSettings {
        config: c,
        gravity: array(g),
    };
    let wake = previous.is_some_and(|p| p != settings);
    let clear_seeds =
        previous.is_some_and(|p| p.config.dt != c.dt || p.config.substeps != c.substeps);
    profile_start!(update);
    if let Some(since) = b.retry_since.take() {
        // Rebuild the index, then replay edits since the last accepted revision.
        let pending = std::mem::take(&mut d.retry);
        let rebuilt = d
            .refresh(w, &engine_key, &mut b.frontier, false)
            .and_then(|()| {
                b.frontier
                    .iter()
                    .try_for_each(|&i| d.update_bound(i, false))
            });
        d.retry = pending;
        rebuilt?;
        d.since = Some(since);
    }
    let fresh = d.since.is_none();
    d.refresh(w, &engine_key, &mut b.frontier, false)?;
    profile_end!(
        update,
        scratch.profile,
        "refresh proxies and read marks",
        b.frontier.len()
    );
    if wake {
        for p in d.slots.iter_mut().flatten() {
            p.body.wake = true;
            b.frontier.push(p.id.index);
        }
        sort_unique(&mut b.frontier);
    }
    capacity("bodies", d.bodies as u64, l.max_bodies)?;
    capacity("colliders", d.colliders as u64, l.max_colliders)?;
    capacity("joints", d.joints.len() as u64, l.max_joints)?;
    if !fresh && cold.pending == 0 && b.frontier.is_empty() && d.movers.is_empty() {
        scratch.clear();
        return commit::finalize(w, d, scratch, None).map(Some);
    }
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
    b.culled.clear();
    b.required.clone_from(&d.movers);
    if !fresh || wake {
        b.required.extend_from_slice(&b.frontier);
    }
    if fresh && d.shape_changed {
        w.query::<&ShapeRef>().for_each_entity(|e, _| {
            if let Some(p) = d.get(e.index) {
                let root = p.body.id.index;
                b.required.push(root);
                b.required.extend_from_slice(d.children(root));
            }
        });
    }
    for &i in &b.required {
        // A target-only write that prescribes no motion wakes nothing.
        let held = d.get(i).is_some_and(|p| !p.body.wake && d.held(&p.body));
        if !held {
            b.awake[i as usize] = b.epoch;
        }
    }
    b.frontier.extend_from_slice(&d.movers);
    scratch.clear();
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
            d.update_bound(id, marked(&b.awake, id))?;
        }
        profile_end!(
            bounds,
            scratch.profile,
            "broadphase update",
            b.frontier.len()
        );
        profile_start!(pairs);
        let first = b.tested.len();
        let batch = b.frontier.len() > 32 && b.frontier.len() > d.colliders / 2;
        if batch {
            // The tree is taken out so the visit can read the other proxies.
            let mut tree = std::mem::take(&mut d.tree);
            tree.overlapping(|i, j| {
                if marked(&b.visiting, i) || marked(&b.visiting, j) {
                    let p = d.get(i).unwrap();
                    b.tested.extend(d.candidate(p, j, p.bound));
                }
            });
            d.tree = tree;
        }
        b.newly.clear();
        for &id in b.frontier.iter() {
            b.incident.clear();
            let include = |j: u32| j > id || !marked(&b.visiting, j);
            if !batch {
                d.neighbors(id, include, &mut b.incident);
            }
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
                    for id in std::iter::once(root).chain(d.children(root).iter().copied()) {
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
    sort_unique(&mut b.tested);
    capacity("active pairs", b.tested.len() as u64, l.max_active_pairs)?;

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
    b.tested.extend_from_slice(&b.cold_only);
    sort_unique(&mut b.tested);

    sort_unique(&mut b.required);
    for &i in b.required.iter() {
        if let Some(p) = d.get(i).filter(|p| p.id == p.body.id) {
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
    let admitted = l.scratch_bytes(0, b.tested.len() as u64, 128)?;
    let admitted = l.scratch_bytes(admitted, scratch.bodies.len() as u64, 256)?;
    let soft = SoftCoeffs::compute(h, c.contact_hertz, c.contact_damping_ratio);
    let metas = w.resource::<ManifoldMetas3D>();
    let impulses = w.resource::<ManifoldImpulses3D>();
    let mut meta_at = metas.0.sorted_reader();
    let mut impulse_at = impulses.0.sorted_reader();
    let mut culled = std::mem::take(&mut b.culled);
    let cold_keys = &b.cold_keys;
    #[cfg(test)]
    let (part_visits, repeat_patch) =
        (&mut b.part_visits, b.seed == crate::work_laws::Seed::Narrow);
    for &pair in b.tested.iter() {
        let active = marked(&b.awake, pair.low.index) || marked(&b.awake, pair.high.index);
        let mut touch = false;
        let cold_only = b.cold_only.binary_search(&pair).is_ok();
        let swept_candidate = b.extra.contains(&pair);
        let ends = d.body(pair.low).zip(d.body(pair.high));
        // A saved pair whose parts now share a root (a reparent) is retired like a
        // separated one: a row needs two distinct bodies.
        let Some((a, b)) = ends.filter(|(a, b)| {
            a.body.id != b.body.id
                && a.allows(b)
                && (cold_only || a.bound.intersects(&b.bound) || swept_candidate)
        }) else {
            scratch.observations.push((pair, false));
            continue;
        };
        let mechanical = [a, b].iter().all(|p| p.collider.is_some_and(|c| !c.sensor))
            && (a.body.dynamic() || b.body.dynamic());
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
        for (i, j) in full.chain(parts) {
            #[cfg(test)]
            {
                *part_visits += 1;
            }
            let k = boundary::key(pair, i as u32, j as u32);
            if !swept_candidate
                && (!a.placed.cluster_intersects(i, b.bound, c.slop)
                    || !b.placed.cluster_intersects(j, a.bound, c.slop))
            {
                if culled.last() != Some(&pair) {
                    culled.push(pair);
                }
                continue;
            }
            let swept = (a.body.rigid.ccd_mode | b.body.rigid.ccd_mode) & !NO_SLEEP == 1;
            let restitution =
                || combine_restitution(a.material.restitution, b.material.restitution);
            let ids = || [a.body.id, b.body.id].map(|k| slot(k.index));
            profile_start!(read_prior);
            let old = meta_at(&k);
            // A replaced shape table, or an edited static surface (its collider,
            // shape reference or pose), invalidates the accepted approach side.
            let edited =
                |p: &Proxy| !p.body.dynamic() && d.reread.binary_search(&p.id.index).is_ok();
            let approach = old
                .filter(|_| !d.shape_changed && !edited(a) && !edited(b))
                .map_or(V::ZERO, |(m, _)| vec3(m.normal));
            if swept && active && mechanical {
                l.scratch_bytes(admitted, scratch.ccd.sweeps.len() as u64 + 1, SWEEP_STRIDE)?;
                scratch.ccd.sweeps.push((k, ids(), restitution(), approach));
            }
            profile_end!(
                read_prior,
                scratch.profile,
                "prior lookup and sweep admission",
                1
            );
            let mut test = || {
                geometry::contact(
                    &a.placed.part(i),
                    &b.placed.part(j),
                    approach,
                    c.slop,
                    &mut scratch.geometry,
                )
            };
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
            let p = test();
            #[cfg(physics_profile)]
            scratch.profile.narrow(
                narrow,
                a.placed.profile_shape(),
                b.placed.profile_shape(),
                p.count,
            );
            profile_start!(match_points);
            scratch.degraded += u64::from(p.degraded);
            let gap = p.nearest().map_or(f32::INFINITY, |p| p.0);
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
            if swept && gap > 0. {
                profile_end!(match_points, scratch.profile, "manifold matching", 0);
                continue;
            }
            let mid = (a.body.p + b.body.p) * 0.5;
            let bucket = gravity_bucket(mid, g, 4.)?;
            let meta = ManifoldMeta3D {
                features: p.points.map(|pt| pt.feature),
                normal: array(p.n),
                count: p.count as u8,
                ..Default::default()
            };
            let prior = impulse_at(&k);
            let seed = old.zip(prior).filter(|_| !clear_seeds);
            let mut r = Row {
                ids,
                key: k,
                bucket,
                locator: scratch.maps.len(),
                n: p.n,
                mu,
                restitution: restitution(),
                coeff: Some(soft),
                swept,
                count: p.count,
                ..Default::default()
            };

            let old_frame = seed.map(|((m, _), _)| tangent_basis_3d(vec3(m.normal)));
            let (t1, t2) = tangent_basis_3d(p.n);
            r.basis = [t1, t2];
            // A save names a feature as the build that wrote it did.
            let named = [a.placed.part(i), b.placed.part(j)];
            for (i, pt) in p.points[..p.count].iter().enumerate() {
                r.anchors[0][i] = unrotate(a.body.rot, pt.a - a.body.p);
                r.anchors[1][i] = unrotate(b.body.rot, pt.b - b.body.p);
                if let Some(((m, _), (v, _))) = seed {
                    let features = &m.features[..usize::from(m.count).min(4)];
                    let same = |f: &[u32; 2]| {
                        [named[0].canonical(f[0]), named[1].canonical(f[1])] == pt.feature
                    };
                    if let Some(j) = features.iter().position(same) {
                        let old = vec3(m.normal);
                        let (u, t) = old_frame.unwrap();
                        let impulse = check_vec3(old * v.jn[j] + u * v.jt1[j] + t * v.jt2[j])?;
                        r.j[i] = impulse.dot(p.n).max(0.);
                        r.t[i] = disk([impulse.dot(t1), impulse.dot(t2)], mu * r.j[i]);
                    }
                }
            }
            if active {
                scratch.rows.push(r);
            }
            scratch.inserted += u64::from(old.is_none());
            let hint = old.map_or(u32::MAX, |p| p.1);
            let changed = (old.map(|p| p.0) != Some(meta)).then_some(meta);
            scratch
                .maps
                .push((k, changed, ManifoldImpulse3D::default(), prior, hint));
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
        if !(0.0..=0.25 / h).contains(&j.hertz)
            || check_finite(j.rest_length)? < 0.
            || check_finite(j.damping_ratio)? < 0.
        {
            return Err(StepError::Invalid("joint"));
        }
        for v in j.anchors {
            check_vec3(vec3(v))?;
        }
        if !j.endpoints.iter().any(|k| marked(&b.awake, k.index)) {
            continue;
        }
        let ids = j.endpoints.map(|k| slot(k.index));
        let seed = if clear_seeds {
            0.
        } else {
            read::<JointImpulse3D>(w, e).impulse
        };
        let anchors = std::array::from_fn(|i| {
            vec3(j.anchors[i]) - vec3(scratch.bodies[ids[i]].mass.local_centre)
        });
        scratch.rows.push(Row {
            ids,
            key: key(pair, 0, 0),
            joint: Some(e),
            anchors: anchors.map(|v| [v, V::ZERO, V::ZERO, V::ZERO]),
            rest: j.rest_length,
            n: V::X,
            coeff: Some(SoftCoeffs::compute(h, j.hertz, j.damping_ratio)),
            count: 1,
            j: [seed, 0., 0., 0.],
            ..Default::default()
        });
    }
    drop((meta_at, impulse_at));
    drop((metas, impulses));
    let rows = scratch.rows.iter().map(Row::width).sum();
    capacity("constraint rows", rows, l.max_constraint_rows)?;
    let sweeps = scratch.ccd.sweeps.len() as u64;
    let bytes = l.scratch_bytes(admitted, sweeps, SWEEP_STRIDE)?;
    let bytes = l.scratch_bytes(bytes, rows, 192)?;
    scratch.solve(w, d, u64::from(l.max_scratch_bytes) - bytes)?;
    let n = b.extra.len();
    b.culled = culled;
    // A changed trajectory can reach a subshape its first bounds culled.
    for p in scratch.ccd.discovered.drain(..) {
        let unseen = b.tested.binary_search(&p).is_err() || b.culled.binary_search(&p).is_ok();
        if unseen && !b.extra.contains(&p) {
            b.extra.push(p);
        }
    }
    if b.extra.len() > n {
        return Ok(None);
    }
    commit::finalize(w, d, scratch, next).map(Some)
}
