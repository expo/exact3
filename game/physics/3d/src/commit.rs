use super::*;
pub(crate) fn finalize(
    w: &mut World,
    d: &mut Derived,
    s: &mut SolverScratch,
    next: Option<ManifoldKey>,
    ground: &mut impl ground::Ground,
) -> Result<ToolReport, StepError> {
    profile_start!(verify);
    let l = *w.resource::<Limits>();
    let mut report = StepReport {
        scalar_visits: s.visits,
        uncertified_prescribed: s.ccd.uncertified_prescribed,
        ..StepReport::default()
    };
    let mut work = Work::default();
    for r in &s.rows {
        work.constraint_rows += r.width();
        let mut impulse = ManifoldImpulse3D::default();
        for i in 0..r.count {
            impulse.jn[i] = check_finite(r.j[i])?;
            impulse.jt1[i] = check_finite(r.t[i][0])?;
            impulse.jt2[i] = check_finite(r.t[i][1])?;
        }
        if r.joint.is_none() {
            s.maps[r.locator].2 = impulse;
            report.points += r.count as u64;
            report.manifolds += 1;
            let support = r.j[..r.count].iter().filter(|&&j| j > 0.).count() as u64;
            #[cfg(physics_profile)]
            s.profile.contact(r.count, support as usize);
            report.support_points += support;
            report.support_manifolds += u64::from(support > 0);
        }
    }
    {
        let metas = w.resource::<ManifoldMetas3D>();
        let impulses = w.resource::<ManifoldImpulses3D>();
        let mut meta_at = metas.0.sorted_reader();
        let mut impulse_at = impulses.0.sorted_reader();
        s.ccd.retained_faces(d, ground, &s.bodies, |k, n| {
            if let Err(i) = s.maps.binary_search_by_key(&k, |r| r.0) {
                let old = meta_at(&k);
                let meta = ManifoldMeta3D {
                    normal: array(n),
                    ..Default::default()
                };
                let changed = (old.map(|p| p.0) != Some(meta)).then_some(meta);
                s.maps.insert(
                    i,
                    (
                        k,
                        changed,
                        Default::default(),
                        impulse_at(&k),
                        old.map_or(u32::MAX, |p| p.1),
                    ),
                );
                s.inserted += u64::from(old.is_none());
            }
        });
    }
    let remove = &mut s.previous;
    sort_unique(remove);
    let mut maps = s.maps.iter().peekable();
    remove.retain(|k| {
        while maps.next_if(|m| m.0 < *k).is_some() {}
        maps.next_if(|m| m.0 == *k).is_none()
    });
    let size = (w.resource::<ManifoldMetas3D>().0.len() as u64)
        .checked_sub(remove.len() as u64)
        .and_then(|size| size.checked_add(s.inserted))
        .ok_or(StepError::Overflow("manifolds"))?;
    capacity("max_manifolds", size, l.max_manifolds)?;
    capacity(
        "max_map_row_slots",
        ground.map_rows(w, remove, &s.maps, size)?,
        l.max_map_row_slots,
    )?;
    let touching_set = w.resource::<TouchingSet>();
    let mut observed = touching_set.0.sorted_reader();
    let mut renewed = Vec::new();
    s.observations.retain(|(p, present)| {
        let was = observed(p).is_some();
        if was && *present && ground.discontinuous(*p) {
            for phase in [Phase::Ended, Phase::Began] {
                renewed.push(Contact::new(p.low.to_entity(), p.high.to_entity(), phase));
            }
        }
        was != *present
    });
    let added = s
        .observations
        .iter()
        .filter(|(_, present)| *present)
        .count();
    let removed = s.observations.len() - added;
    let count = (touching_set.0.len() as u64)
        .checked_sub(removed as u64)
        .and_then(|count| count.checked_add(added as u64))
        .ok_or(StepError::Overflow("touching"))?;
    drop(observed);
    drop(touching_set);
    capacity("max_touching_pairs", count, l.max_touching_pairs)?;
    #[cfg(test)]
    if s.ccd.fault == crate::support_tests::SupportFault::PublishSupport {
        for (key, _, impulses, ..) in &s.maps {
            let impulse = impulses.jn.iter().sum();
            if impulse > 0. {
                s.ccd.impacts.push(Impact {
                    low: key.low,
                    high: key.high,
                    impulse,
                    normal: [0., 1., 0.],
                    ..Default::default()
                });
            }
        }
    }
    let mut impacts = Impacts::new(std::mem::take(&mut s.ccd.impacts))?;
    #[cfg(test)]
    let all = impacts.clone();
    s.ccd.over_capacity = impacts.keep_first(l.max_impacts);
    // Seed: keep the canonical suffix in place of the prefix.
    #[cfg(test)]
    if s.ccd.fault == crate::support_tests::SupportFault::KeepLastImpacts {
        let all = all.as_slice();
        impacts = Impacts::new(all[all.len() - impacts.as_slice().len()..].to_vec())?;
    }
    #[cfg(test)]
    if s.ccd.fault == crate::support_tests::SupportFault::InvertImpactTieBreak {
        if let Some(i) = impacts
            .as_slice()
            .windows(2)
            .position(|w| w[0].substep == w[1].substep && w[0].toi_bits == w[1].toi_bits)
        {
            impacts.swap_for_seed(i, i + 1);
        }
    }
    let mut diagnostics = *w.resource::<SolverDiagnostics>();
    diagnostics.clamped_ccd = diagnostics
        .clamped_ccd
        .checked_add(s.ccd.clamped)
        .ok_or(StepError::Overflow("clamped CCD"))?;
    diagnostics.degraded_narrowphase = diagnostics.degraded_narrowphase.saturating_add(s.degraded);
    let (config, gravity) = d.settings.unwrap();
    let slop = config.slop;
    diagnostics.accepted_settings = Some(AcceptedSettings {
        config,
        gravity: gravity.acceleration,
    });
    diagnostics.accepted_shape_table = Some(d.shape_digest);
    // Release the validation roots before publishing into the saved maps.
    d.saved_pairs = None;
    profile_end!(verify, s.profile, "commit validation", work.constraint_rows);
    profile_start!(bodies);
    for e in d.holds.drain(..) {
        w.insert(e, KinematicTarget::default());
    }
    d.movers.clear();
    for mut b in s.bodies.drain(..) {
        let e = b.id.to_entity();
        if b.dynamic() || b.target.is_some() {
            let p = d.get_mut(e.index).unwrap();
            if b.pose != p.body.pose {
                w.insert(e, Transform(b.pose));
                work.written_rows += 1;
            }
            if b.saved != p.body.saved {
                set(w, e, b.saved);
                work.written_rows += 1;
            }
            if b.target.is_some() {
                w.insert(e, KinematicTarget::default());
            }
            if b.force != Forces3D::default() {
                set(w, e, Forces3D::default());
            }
            b.force = Forces3D::default();
            b.wake = false;
            b.target = None;
            b.sync();
            let moved = b.pose != p.body.pose;
            for j in 0..=d.children(e.index).len() {
                let id = if j == 0 {
                    e.index
                } else {
                    d.children(e.index)[j - 1]
                };
                let p = d.get_mut(id).unwrap();
                // Each child has its own angular support radius about the common root.
                let radius = p.body.radius;
                p.body = Body { radius, ..b };
                if moved {
                    p.parts.place(&p.body, &mut p.placed);
                }
                if b.awake() {
                    d.movers.push(id)
                } else {
                    p.bound = p.resting_bound(slop);
                    let bound = p.bound;
                    d.tree.update(id, bound);
                }
            }
            report.active_bodies += u64::from(b.dynamic());
        }
    }
    profile_end!(
        bodies,
        s.profile,
        "body writes and marks",
        work.written_rows
    );
    profile_start!(maps_commit);
    for &(e, edge) in &s.deleted {
        d.incidence(edge, false);
        d.joints.retain(|(id, _)| *id != e);
        w.despawn(e);
    }
    // Joint impulses are published in gathered order, which `s.rows` preserves.
    for r in &s.rows {
        if let Some(e) = r.joint {
            let impulse = norm_zero(r.j[0]);
            if w.get::<JointImpulse3D>(e)
                .is_none_or(|old| old.impulse.to_bits() != impulse.to_bits())
            {
                set(w, e, JointImpulse3D { impulse });
            }
        }
    }
    for &k in remove.iter() {
        w.resource_mut::<ManifoldMetas3D>().0.remove(&k);
        #[cfg(test)]
        let keep_impulse = s.ccd.fault == crate::support_tests::SupportFault::LeakRemovedImpulses;
        #[cfg(not(test))]
        let keep_impulse = false;
        if !keep_impulse {
            w.resource_mut::<ManifoldImpulses3D>().0.remove(&k);
        }
        d.incidence(k, false);
    }
    report.changed_manifold_rows = 2 * remove.len() as u64;
    let meta = |&(k, m, _, old, slot): &MapRow| {
        if m.is_some() && old.is_none() {
            d.incidence(k, true);
        }
        m.map(|v| (k, v, slot))
    };
    let bits = |x: ManifoldImpulse3D| [x.jn, x.jt1, x.jt2].map(|a| a.map(f32::to_bits));
    let hot = |&(k, _, v, old, _): &MapRow| {
        (old.map(|p| bits(p.0)) != Some(bits(v))).then_some((k, v, old.map_or(u32::MAX, |p| p.1)))
    };
    let mut cold_count = 0;
    let mut hot_count = 0;
    let mut cold = s
        .maps
        .iter()
        .filter_map(meta)
        .inspect(|_| cold_count += 1)
        .peekable();
    let mut hot = s
        .maps
        .iter()
        .filter_map(hot)
        .inspect(|_| hot_count += 1)
        .peekable();
    if cold.peek().is_some() {
        w.resource_mut::<ManifoldMetas3D>().0.insert_hinted(cold);
    }
    if hot.peek().is_some() {
        w.resource_mut::<ManifoldImpulses3D>().0.insert_hinted(hot);
    }
    report.changed_manifold_rows += cold_count + hot_count;
    profile_end!(maps_commit, s.profile, "manifold writes", s.maps.len());
    profile_start!(publication);
    let mut changes = if renewed.is_empty() {
        Vec::with_capacity(s.observations.len())
    } else {
        renewed.reserve(s.observations.len());
        renewed
    };
    for (p, present) in s.observations.drain(..) {
        let phase = if present { Phase::Began } else { Phase::Ended };
        changes.push(Contact::new(p.low.to_entity(), p.high.to_entity(), phase));
        if present {
            w.resource_mut::<TouchingSet>().0.insert(p, ());
        } else {
            #[cfg(test)]
            let leak_touching =
                s.ccd.fault == crate::support_tests::SupportFault::LeakEndedTouching;
            #[cfg(not(test))]
            let leak_touching = false;
            if !leak_touching {
                w.resource_mut::<TouchingSet>().0.remove(&p);
            }
        }
        d.incidence(touching(p), present);
    }
    #[cfg(test)]
    let (was_pending, mid_changes) = (w.resource::<RebuildState>().pending != 0, changes.clone());
    #[allow(unused_mut)]
    let mut events = finish_observation(w, changes, next);
    #[cfg(test)]
    match s.ccd.fault {
        crate::support_tests::SupportFault::PublishMidRebuild
            if w.resource::<RebuildState>().pending != 0 =>
        {
            events = Contacts::new(mid_changes);
        }
        crate::support_tests::SupportFault::DropBeganReconcile
            if was_pending && w.resource::<RebuildState>().pending == 0 =>
        {
            events = Contacts::new(
                events
                    .iter()
                    .copied()
                    .filter(|c| c.phase != Phase::Began)
                    .collect(),
            );
        }
        crate::support_tests::SupportFault::LeakBaselineTouching
            if was_pending && w.resource::<RebuildState>().pending == 0 =>
        {
            if let Some(ended) = events.iter().find(|c| c.phase == Phase::Ended) {
                let pair = Pair::new(
                    EntityKey::from_entity(ended.low),
                    EntityKey::from_entity(ended.high),
                )
                .unwrap();
                w.resource_mut::<TouchingSet>().0.insert(pair, ());
            }
        }
        _ => {}
    }
    work.published_events = (events.len() + impacts.as_slice().len()) as u64;
    publish(w, PublishedContacts(events));
    publish(w, impacts);
    publish(w, diagnostics);
    profile_end!(
        publication,
        s.profile,
        "events and receipts",
        work.published_events
    );
    profile_start!(propagate);
    w.propagate();
    profile_end!(propagate, s.profile, "propagate", report.active_bodies);
    Ok(ToolReport {
        report,
        work,
        ..ToolReport::default()
    })
}
