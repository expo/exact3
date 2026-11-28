use super::*;

pub(super) type Physics = Physics2D;
pub(super) type Mass = MassProps2D;
pub(super) type Rigid = RigidBody2D;
pub(super) type Velocity = Velocity2D;
pub(super) type Forces = Forces2D;
pub(super) type Spin = f32;
pub(super) use super::planar as rigid_pose;
pub(super) use exact_game_physics_core::{
    check_finite as finite_spin, check_vec2 as finite_vector,
};

pub(super) fn position(pose: Pose) -> V {
    xy(pose.translation)
}

pub(super) fn read_body(w: &World, root: Entity) -> Result<Body, StepError> {
    let dt = w
        .try_resource::<PhysicsConfig>()
        .ok_or(StepError::Invalid("physics resources not set"))?
        .dt;
    Body::read(w, root, dt, effective_mass(w, root, Motion::Dynamic)?)
}

/// The mass a step gives a root of this motion: its row, or for a dynamic
/// root without one, the assembly's density mass, as the step computes it.
pub(super) fn effective_mass(
    w: &World,
    root: Entity,
    motion: Motion,
) -> Result<Option<Mass>, StepError> {
    if w.has::<Mass>(root) || motion != Motion::Dynamic {
        return Ok(None);
    }
    let buffers = (&mut Vec::new(), &mut Vec::new());
    assembly::mass(
        w,
        root,
        &mut None,
        buffers,
        #[cfg(test)]
        false,
    )
}

pub(super) fn velocity(linear: V, angular: Spin) -> Result<Velocity, StepError> {
    Ok(Velocity {
        linear: array(finite_vector(linear)?),
        angular: finite_spin(angular)?,
        ..Velocity::default()
    })
}

pub(super) fn forces(force: V, torque: Spin) -> Result<Forces, StepError> {
    Ok(Forces {
        force: array(finite_vector(force)?),
        torque: finite_spin(torque)?,
    })
}

pub(super) fn force_vector(force: Forces) -> V {
    vec2(force.force)
}

pub(super) fn force_spin(force: Forces) -> Spin {
    force.torque
}

pub(super) fn moment(arm: V, force: V) -> Spin {
    cross(arm, force)
}

pub(super) fn angular_response(body: &Body, torque: Spin) -> Spin {
    body.mass.inv_inertia * torque
}

pub(super) fn shape_geometry(
    w: &World,
    shape: BodyShape,
    motion: Motion,
) -> Result<Geometry, StepError> {
    let (collider, reference) = shape.rows();
    valid(
        motion == Motion::Static || reference.is_none_or(|r| r.table_kind != 2),
        "static terrain body",
    )?;
    let table = reference.and_then(|_| w.try_resource::<Shapes2D>());
    Geometry::from_shape(collider, reference, table.as_deref())
        .map_err(|_| StepError::Invalid("body shape"))
}

pub(super) fn validate_mass(mass: Mass, motion: Motion) -> Result<(), StepError> {
    valid(
        finite_vector(vec2(mass.local_centre)).is_ok()
            && mass.inv_mass.is_finite()
            && mass.inv_mass >= 0.
            && (motion != Motion::Dynamic || mass.inv_mass > 0.)
            && mass.inv_inertia.is_finite()
            && mass.inv_inertia >= 0.,
        "body mass properties",
    )
}

pub(super) fn automatic_mass(
    parts: &[(BodyShape, Geometry)],
    density: f32,
) -> Result<Mass, StepError> {
    // Every length is taken at a power-of-two scale that brings the assembly
    // to unit size, and the moments are scaled back in binary64: a product
    // that would underflow or overflow at the authored size cannot.
    let reach = parts
        .iter()
        .map(|(shape, geometry)| position(shape.pose).length() + geometry.reach(V::ZERO))
        .fold(0f32, f32::max);
    let k = if reach > 0. && reach.is_finite() {
        -(reach.log2().floor() as i32).clamp(-60, 60)
    } else {
        0
    };
    let scale = 2f32.powi(k);
    let solids: Vec<_> = parts
        .iter()
        .filter(|(shape, _)| !shape.sensor)
        .filter_map(|(shape, geometry)| {
            let mut solid = geometry.moment(scale)?;
            solid.centre =
                position(shape.pose) * scale + rotate(basis(shape.pose.rotation), solid.centre);
            Some(solid)
        })
        .collect();
    if solids.is_empty() {
        return Ok(Mass::default());
    }
    let area: f32 = solids.iter().map(|solid| solid.area).sum();
    let weighted = solids
        .iter()
        .fold(V::ZERO, |sum, solid| sum + solid.centre * solid.area);
    let centre = weighted / area;
    let inertia: f32 = solids
        .iter()
        .map(|solid| solid.inertia + solid.area * (solid.centre - centre).length_squared())
        .sum();
    // Widened before the product, so a density whose product with a unit
    // moment leaves binary32 still gives a representable mass.
    let back =
        |x: f32, power: i32| (f64::from(density) * f64::from(x) * 2f64.powi(-power * k)) as f32;
    let (mass, inertia) = (back(area, 2), back(inertia, 4));
    valid(
        mass.is_finite() && mass > 0. && inertia.is_finite() && inertia > 0.,
        "body mass properties",
    )?;
    Ok(Mass {
        local_centre: array(finite_vector(centre / scale)?),
        inv_mass: mass.recip(),
        inv_inertia: inertia.recip(),
    })
}

pub(super) fn integrate_prescription(
    mut pose: Pose,
    linear: V,
    angular: Spin,
    dt: f32,
) -> Result<Pose, StepError> {
    let angle = angular * dt;
    valid(
        angle.abs() < std::f32::consts::PI,
        "kinematic velocity turns at least half a turn",
    )?;
    pose.translation += space(linear * dt);
    if angular != 0. {
        pose.rotation =
            (exact_game_math::Quat::from_axis_angle(Vec3::Z, angle) * pose.rotation).normalize();
    }
    Ok(pose)
}
