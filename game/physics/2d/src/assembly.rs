use super::*;
use exact_game_collide::Collider;

/// Area, centroid and central polar moment of one solid at unit density, in
/// binary32 and in the frame its centroid is given in.
#[derive(Clone, Copy, Default)]
pub(super) struct Moment {
    pub area: f32,
    pub centre: V,
    pub inertia: f32,
}

/// A contributing solid: its entity index and its moment in the root frame.
pub(super) type Solid = (u32, Moment);
/// A walk entry: an entity and its composed pose in the root frame, or the
/// first refusal on its path.
pub(super) type Walk = (Entity, Result<Pose, StepError>);

/// Locate the owning root and the child pose in that root's local frame.
pub(super) fn owner(w: &World, e: Entity) -> Result<Option<(Entity, Pose)>, StepError> {
    let mut local = Ok(Pose::IDENTITY);
    let mut root = e;
    while !w.has::<RigidBody2D>(root) {
        let Some(parent) = w.parent(root) else {
            return Ok(None);
        };
        let pose = w.get::<Transform>(root).map_or(Pose::IDENTITY, |p| p.0);
        local = local.and_then(|local| planar(pose).map(|pose| pose.compose(local)));
        root = parent;
    }
    Ok(Some((root, local?)))
}

/// Derive the mass once per dirty root (LLP 1188 D1). Sensors and surfaces
/// have no area. Each solid's moment is taken in its collider's own frame,
/// its centroid carried into the root frame by the collider offset and the
/// child's composed pose; the solids join in ascending entity order: area and
/// the area-weighted centroid, then each central inertia plus its area times
/// its squared distance from that centroid. Only the poses on paths to
/// contributing colliders are composed and checked.
pub(super) fn mass(
    w: &World,
    root: Entity,
    tables: &mut Option<Shapes2D>,
    (walk, solids): (&mut Vec<Walk>, &mut Vec<Solid>),
    #[cfg(test)] placed_seed: bool,
) -> Result<Option<MassProps2D>, StepError> {
    walk.clear();
    solids.clear();
    walk.push((root, Ok(Pose::IDENTITY)));
    while let Some((e, local)) = walk.pop() {
        if let Some(c) = w.get::<Collider>(e).filter(|c| !c.sensor) {
            let own = Collider {
                offset: Vec3::ZERO,
                ..*c
            };
            let moment = Geometry::read(Some(own), w, e, tables)?.moment(1.);
            if let Some(m) = moment {
                let local = local?;
                let centre =
                    xy(local.translation) + rotate(basis(local.rotation), xy(c.offset) + m.centre);
                solids.push((e.index, Moment { centre, ..m }));
            }
            // Seed: the moment of the solid as placed in the root frame.
            #[cfg(test)]
            if placed_seed && moment.is_some() {
                solids.pop();
                let mut placed = Geometry::read(Some(*c), w, e, tables)?;
                placed.attach(local?);
                solids.extend(placed.moment(1.).map(|m| (e.index, m)));
            }
        }
        for child in w.children(e) {
            if w.has::<RigidBody2D>(child) {
                continue;
            }
            let pose = w.get::<Transform>(child).map_or(Pose::IDENTITY, |p| p.0);
            walk.push((
                child,
                local.and_then(|l| planar(pose).map(|p| l.compose(p))),
            ));
        }
    }
    if !solids.iter().any(|s| s.0 != root.index) {
        return Ok(None);
    }
    solids.sort_unstable_by_key(|s| s.0);
    let area = solids.iter().fold(0., |sum, s| sum + s.1.area);
    let weighted = solids.iter().fold(V::ZERO, |sum, s| {
        V::new(
            sum.x + s.1.area * s.1.centre.x,
            sum.y + s.1.area * s.1.centre.y,
        )
    });
    let centre = V::new(weighted.x / area, weighted.y / area);
    let inertia = solids.iter().fold(0., |sum, s| {
        let d = s.1.centre - centre;
        sum + (s.1.inertia + s.1.area * (d.x * d.x + d.y * d.y))
    });
    valid(
        area > 0. && inertia > 0. && area.is_finite() && inertia.is_finite(),
        "compound area and inertia",
    )?;
    Ok(Some(MassProps2D {
        local_centre: array(check_vec2(centre)?),
        inv_mass: check_finite(area.recip())?,
        inv_inertia: check_finite(inertia.recip())?,
    }))
}

#[cfg(test)]
#[path = "../tests/unit/closed_form.rs"]
mod closed_form;
