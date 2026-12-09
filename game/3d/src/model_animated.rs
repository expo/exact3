//! Animated model instance sync and stand-in counting (`M: Moving`).

use super::*;

/// Moves a stand-in's record from the count of its old class and shape to its new.
pub(super) fn count<M: Moving>(a: &Attached<M>, old: Option<u64>, new: Option<u64>) {
    let mut s = a.assets.0.borrow_mut();
    for (sort, up) in [(old, false), (new, true)].iter().filter(|_| old != new) {
        let Some(sort) = sort else { continue };
        let key = (sort >> 56 & !STAND, (sort >> 32 & 255) as usize);
        let stands = &mut s.models[(sort >> 40 & 0xffff) as usize].stands;
        match (stands.binary_search_by_key(&key, |e| e.0), up) {
            (Ok(i), true) => stands[i].1 += 1,
            (Err(i), true) => stands.insert(i, (key, 1)),
            (Ok(i), false) if stands[i].1 > 1 => stands[i].1 -= 1,
            (at, false) => drop(stands.remove(at.expect("a stand-in counted"))),
        }
    }
}

pub(super) fn sync<M: Moving>(
    a: &Attached<M>,
    changes: &Changes<'_>,
    out: &mut Records<'_>,
    rule: PoseOrder,
    stand: &mut StandIns,
) {
    let mut s = a.assets.0.borrow_mut();
    let stand_part = [STAND_PART, SPOT_PART][usize::from(a.seeded(SolidsFault::StandInOnSpot))];
    let mut visits = 0;
    for (owner, look) in changes.of::<ModelLook>() {
        visits += 1;
        let had = out.record(owner, 1);
        if let Some(h) = had {
            let m = &mut s.models[(h.words[1] & SHAPE) as usize];
            let drawn = &mut m.drawn[drawn_slot(h.sort >> 56)][winding(h.words)];
            *drawn = drawn.saturating_sub(1);
        }
        let own = had
            .filter(|h| h.words[1] & OWN != 0)
            .and_then(|h| h.payload);
        let next = look.map(|look| {
            let i = s
                .models
                .binary_search_by_key(&look.model.0, |m| m.entry.handle)
                .expect("M-absent: declare the model in assets");
            let Cells::Grid([_, materials]) = s.models[i].entry.cells else {
                unreachable!()
            };
            assert!(
                look.material < materials,
                "M-material: name a material index in the model"
            );
            assert!(
                look.base
                    .into_iter()
                    .flatten()
                    .chain(look.metallic)
                    .chain(look.roughness)
                    .all(|f| (0.0..=1.0).contains(&f))
                    && look
                        .emissive
                        .into_iter()
                        .flatten()
                        .all(|f| f.is_finite() && (0.0..60000.0).contains(&f)),
                "M-factor: give finite base, metallic and roughness in 0..1 and emission in 0..60000"
            );
            i
        });
        let first_row = a.motion.motion().and_then(|motion| {
            motion
                .borrow_mut()
                .row(out.view(), owner, next.map(|i| s.models[i].entry.handle))
        });
        let previous = had.map(|h| (h.words[1] & SHAPE) as usize);
        if let Some(i) = previous.filter(|i| Some(*i) != next) {
            for part in 0..s.models[i].payloads.len() {
                out.remove(owner, part as u32 + 1);
            }
        }
        // A stand-in while the model has not arrived; one written before is kept
        // until its owner's look changes, and not drawn once the model is.
        let stands = look
            .zip(next)
            .and_then(|(l, i)| l.stand_in.clone().filter(|_| !s.models[i].ready));
        if stands.is_some() || out.record(owner, stand_part).is_some() {
            let i = next.unwrap_or(0);
            assert!(
                i < 1 << 16 && stands.as_ref().is_none_or(|solid| solid.shape.0 < 256),
                "M-stand: a stand-in names shape {:?} of model {i}: give one of the first 256 shapes, under 65,536 models",
                stands.as_ref().map(|solid| solid.shape.0)
            );
            let no_cast = look.is_some_and(|l| !l.casts_shadows());
            stand.push((
                owner.clone(),
                stands.clone(),
                (STAND | (NO_CAST * u64::from(no_cast))) << 56 | (i as u64) << 40,
            ));
        }
        let Some((look, i)) = look.zip(next) else {
            if let Some(own) = own {
                out.free_payload(own);
            }
            continue;
        };
        let unready = a.seeded(SolidsFault::StoodWithoutStandIn) && !s.models[i].ready;
        let class = CLASS
            | (STOOD * u64::from(stands.is_some() || unready))
            | (MODEL_NO_CAST * u64::from(!look.casts_shadows()));
        let overrides = look.base.is_some()
            || look.emissive.is_some()
            || look.metallic.is_some()
            || look.roughness.is_some()
            || look.has_effects()
            || first_row.is_some();
        let payload = overrides.then(|| {
            let bytes = look.pack_override(first_row);
            match own {
                Some(p) => {
                    out.update_payload(p, &bytes);
                    p
                }
                None => out.payload(&bytes),
            }
        });
        let m = &mut s.models[i];
        let tie = match owner {
            Owner::Entity(e) => e.index,
            Owner::Instance { .. } => u32::MAX,
        };
        let pose = changes.pose(owner);
        let turned = rule(CLASS << 56, &pose) >> 56 & MIRRORED != 0;
        m.drawn[drawn_slot(class)][usize::from(turned)] += 1;
        for (part, &shared) in m.payloads.iter().enumerate() {
            let sort = rule(
                class << 56 | u64::from(m.first + part as u32) << 32 | u64::from(tie),
                &pose,
            );
            let counted = if part == 0 && turned { TURNED } else { 0 };
            let words = [
                shared.index(),
                i as u32 | (overrides as u32 * OWN) | counted,
            ];
            let draw = Draw::new(sort)
                .payload(payload.unwrap_or(shared))
                .words(words)
                .ordered_by_pose(true);
            let old = out.record(owner, part as u32 + 1);
            if old.is_none_or(|old| {
                old.sort != sort
                    || old.payload != Some(payload.unwrap_or(shared))
                    || old.words != words
            }) {
                out.set(owner, part as u32 + 1, draw);
            }
        }
        if let Some(own) = own.filter(|p| Some(*p) != payload) {
            out.free_payload(own);
        }
    }
    // A move that turns an owner's handedness moves it to the other winding's count.
    let moved = changes
        .changed_poses()
        .filter(|_| !a.seeded(SolidsFault::TurnsUncounted));
    for (owner, pose) in moved {
        visits += 1;
        let Some(h) = out
            .record(owner, 1)
            .filter(|h| h.sort >> 56 & !(MIRRORED | STOOD | MODEL_NO_CAST) == CLASS)
        else {
            continue;
        };
        let turned = rule(CLASS << 56, pose) >> 56 & MIRRORED != 0;
        let was = winding(h.words);
        if usize::from(turned) == was {
            continue;
        }
        let drawn = &mut s.models[(h.words[1] & SHAPE) as usize].drawn[drawn_slot(h.sort >> 56)];
        drawn[was] = drawn[was].saturating_sub(1);
        drawn[usize::from(turned)] += 1;
        let sort = rule(h.sort, pose);
        let payload = h.payload.expect("a model's record names its payload");
        let words = [h.words[0], h.words[1] ^ TURNED];
        out.set(
            owner,
            1,
            Draw::new(sort)
                .payload(payload)
                .words(words)
                .ordered_by_pose(true),
        );
    }
    if cfg!(debug_assertions) {
        s.work[1].set(s.work[1].get() + visits);
    }
    drop(s);
    if let Some(motion) = a.motion.motion() {
        motion.borrow_mut().sync(changes, out);
    }
}
