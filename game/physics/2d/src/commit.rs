use super::*;
pub(crate) fn finalize(
    w: &mut World,
    d: &mut Derived,
    s: &mut SolverScratch,
    next: Option<ManifoldKey>,
) -> Result<StepReport, StepError> {
    let l = *w.resource::<Limits>();
    let mut report = StepReport::default();
    for r in &s.rows {
        report.work.constraint_rows += r.width();
        let jn = array(check_vec2(r.j)?);
        let jt = array(check_vec2(r.t)?);
        if r.joint.is_none() {
            s.maps[r.locator].2 = ManifoldImpulse2D { jn, jt };
            report.points += r.count as u64;
            report.manifolds += 1;
        }
    }
    let remove = &mut s.previous;
    sort_unique(remove);
    let mut maps = s.maps.iter().peekable();
    remove.retain(|k| {
        while maps.next_if(|m| m.0 < *k).is_some() {}
        maps.next_if(|m| m.0 == *k).is_none()
    });
    let size = (w.resource::<ManifoldMetas2D>().0.len() as u64)
        .checked_sub(remove.len() as u64)
        .and_then(|size| size.checked_add(s.inserted))
        .ok_or(StepError::Overflow("manifolds"))?;
    capacity("manifolds", size, l.max_manifolds)?;
    capacity("map row slots", size, l.max_map_row_slots)?;
    let touching_set = w.resource::<TouchingSet>();
    let mut observed = touching_set.0.sorted_reader();
    s.observations
        .retain(|(p, present)| observed(p).is_some() != *present);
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
    capacity("touching", count, l.max_touching_pairs)?;
    let impacts = Impacts::new(std::mem::take(&mut s.ccd.impacts))?;
    let mut diagnostics = *w.resource::<SolverDiagnostics>();
    diagnostics.clamped_ccd = diagnostics
        .clamped_ccd
        .checked_add(s.ccd.clamped)
        .ok_or(StepError::Overflow("clamped CCD"))?;
    let (config, gravity) = d.settings.unwrap();
    let slop = config.slop;
    diagnostics.accepted_settings = Some(AcceptedSettings {
        config,
        gravity: [gravity.acceleration[0], gravity.acceleration[1], 0.],
    });
    diagnostics.accepted_shape_table = Some(d.shape_digest);
    // Release the validation roots before publishing into the saved maps.
    d.saved_pairs = None;
    d.movers.clear();
    for mut b in s.bodies.drain(..) {
        let e = b.id.to_entity();
        let p = d.get_mut(e.index).unwrap();
        if b.dynamic() || b.target.is_some() {
            if b.pose != p.body.pose {
                p.parts.place(&b, &mut p.placed);
                w.insert(e, Transform(b.pose));
                report.work.written_rows += 1;
            }
            if b.saved != p.body.saved {
                set(w, e, b.saved);
                report.work.written_rows += 1;
            }
            if b.target.is_some() {
                w.insert(e, KinematicTarget::default());
            }
            if b.force != Forces2D::default() {
                set(w, e, Forces2D::default());
            }
            b.force = Forces2D::default();
            b.wake = false;
            b.target = None;
            b.sync();
            p.body = b;
            if p.body.awake() {
                d.movers.push(e.index);
            } else {
                p.bound = p.resting_bound(slop);
                let bound = p.bound;
                d.grid.remove(e.index);
                d.grid.update(w, e, bound, MARGIN);
            }
            report.active_bodies += u64::from(b.dynamic());
        }
    }
    for &(e, edge) in &s.deleted {
        d.incidence(edge, false);
        d.joints.retain(|(id, _)| *id != e);
        w.despawn(e);
    }
    for r in &s.rows {
        if let Some(e) = r.joint {
            let impulse = norm_zero(r.j.x);
            if w.get::<JointImpulse2D>(e)
                .is_none_or(|old| old.impulse.to_bits() != impulse.to_bits())
            {
                set(w, e, JointImpulse2D { impulse });
            }
        }
    }
    for &k in remove.iter() {
        w.resource_mut::<ManifoldMetas2D>().0.remove(&k);
        w.resource_mut::<ManifoldImpulses2D>().0.remove(&k);
        d.incidence(k, false);
    }
    let meta = |&(k, m, _, old, slot): &MapRow| {
        if m.is_some() && old.is_none() {
            d.incidence(k, true);
        }
        m.map(|v| (k, v, slot))
    };
    let bits = |x: ManifoldImpulse2D| [x.jn, x.jt].map(|a| a.map(f32::to_bits));
    let hot = |&(k, _, v, old, _): &MapRow| {
        (old.map(|p| bits(p.0)) != Some(bits(v))).then_some((k, v, old.map_or(u32::MAX, |p| p.1)))
    };
    let mut cold = s.maps.iter().filter_map(meta).peekable();
    let mut hot = s.maps.iter().filter_map(hot).peekable();
    if cold.peek().is_some() {
        w.resource_mut::<ManifoldMetas2D>().0.insert_hinted(cold);
    }
    if hot.peek().is_some() {
        w.resource_mut::<ManifoldImpulses2D>().0.insert_hinted(hot);
    }
    let mut changes = Vec::with_capacity(s.observations.len());
    for (p, present) in s.observations.drain(..) {
        let phase = if present { Phase::Began } else { Phase::Ended };
        changes.push(Contact::new(p.low.to_entity(), p.high.to_entity(), phase));
        if present {
            w.resource_mut::<TouchingSet>().0.insert(p, ());
        } else {
            w.resource_mut::<TouchingSet>().0.remove(&p);
        }
        d.incidence(touching(p), present);
    }
    let events = finish_observation(w, changes, next);
    report.work.published_events = (events.len() + impacts.as_slice().len()) as u64;
    publish(w, PublishedContacts(events));
    publish(w, impacts);
    publish(w, diagnostics);
    w.propagate();
    Ok(report)
}
