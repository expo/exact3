use super::*;
use exact_game_math::{atan2, Quat};

#[derive(Clone, Copy, Default)]
pub(crate) struct Body {
    pub id: EntityKey,
    pub pose: Pose,
    pub target: Option<Pose>,
    pub rigid: RigidBody3D,
    pub mass: MassProps3D,
    pub force: Forces3D,
    pub saved: Velocity3D,
    pub p: V,
    pub rot: Quat,
    pub inertia: Mat3Sym,
    pub axes: tumble::Axes,
    pub v: V,
    pub spin: V,
    pub momentum: Option<exact_game_physics_core::wide::Point>,
    pub prescribed_linear: V,
    /// A zero-rate endpoint changes a collider's placed bounds in this family.
    pub endpoint_moves: bool,
    pub wake: bool,
    pub radius: f32,
}
pub(crate) fn rigid_pose(p: Pose) -> Result<Pose, StepError> {
    let p = check_pose(p)?;
    let q = p.rotation;
    let unit = (q.length() - 1.).abs() <= 1e-4;

    valid(p.scale == Vec3::ONE && unit, "rigid pose")?;
    Ok(p)
}
pub(crate) fn read<C: Stored + Copy + Default>(w: &World, e: Entity) -> C {
    w.get::<C>(e).map(|v| *v).unwrap_or_default()
}
impl Body {
    pub fn read(w: &World, e: Entity, dt: f32) -> Result<Self, StepError> {
        let mut b = Self {
            id: EntityKey::from_entity(e),
            rigid: read(w, e),
            saved: read(w, e),
            force: read(w, e),
            mass: read(w, e),
            ..Default::default()
        };
        let (rigid, mass, force, saved) = (b.rigid, b.mass, b.force, b.saved);
        let pose = w
            .get::<Transform>(e)
            .ok_or(StepError::Invalid("missing rigid pose"))?;
        let pose = rigid_pose(pose.0)?;
        valid(w.parent(e).is_none(), "parented root")?;
        let damping = [rigid.linear_damping, rigid.angular_damping];
        for x in [mass.inv_mass].into_iter().chain(damping) {
            valid(check_finite(x)? >= 0., "body coefficients")?;
        }
        check_finite(rigid.gravity_scale)?;
        validate_inertia(mass.inv_inertia)?;
        for v in [
            saved.linear,
            force.force,
            mass.local_centre,
            saved.angular,
            force.torque,
        ] {
            check_vec3(vec3(v))?;
        }
        valid(
            rigid.reserved == [0; 2] && saved.flags & !FLAG_ASLEEP == 0,
            "reserved body flags",
        )?;
        let kind = rigid.motion_kind;
        let mobile = kind != 2 || mass.inv_mass > 0.;
        valid(
            kind <= 2 && rigid.ccd_mode & !NO_SLEEP <= 1 && mobile,
            "body",
        )?;
        let target = read::<KinematicTarget>(w, e);
        let prescribed = target.active == 1 && kind == 1;
        valid(target.active == 0 || prescribed, "kinematic target")?;
        if target.active == 1 {
            let endpoint = rigid_pose(target.pose)?;
            b.target = (endpoint != pose).then_some(endpoint);
        }
        b.pose = pose;
        if kind != 2 {
            b.mass.inv_mass = 0.;
            b.mass.inv_inertia = [0.; 6];
        }
        b.axes = tumble::Axes::of(b.mass.inv_inertia);
        b.sync();
        if let Some(t) = b.target {
            b.prescribed_linear = (t.translation - pose.translation) / dt;
            b.spin = if b.prescribed_linear == V::ZERO && t.rotation == pose.rotation {
                V::ZERO
            } else {
                let q = canonical_quat(t.rotation * pose.rotation.inverse())?;
                let axis = V::new(q.x, q.y, q.z);
                axis.normalize_or_zero() * (2. * atan2(axis.length(), q.w) / dt)
            };
            b.v = b.prescribed_linear + b.spin.cross(b.centre_offset());
        }
        Ok(b)
    }
    pub fn sync(&mut self) {
        self.endpoint_moves = false;
        self.momentum = None;
        self.rot = orthonormal(self.pose.rotation);
        self.p = self.pose.translation + self.centre_offset();
        self.v = vec3(self.saved.linear) * f32::from(self.dynamic());
        self.inertia = world_inv_inertia(self.rot, self.mass.inv_inertia);
        self.spin = vec3(self.saved.angular);
        if self.axes == tumble::Axes::Singular {
            self.spin = project_spin(self.rot, self.mass.inv_inertia, self.spin);
        }
    }
    pub fn dynamic(&self) -> bool {
        self.rigid.motion_kind == 2
    }
    pub fn moving_prescription(&self) -> bool {
        self.target.is_some()
            && (self.prescribed_linear != V::ZERO || self.spin != V::ZERO || self.endpoint_moves)
    }
    pub fn awake(&self) -> bool {
        self.dynamic() && (self.saved.flags & FLAG_ASLEEP == 0 || self.force != Forces3D::default())
            || self.target.is_some()
    }
    pub fn accelerate(&mut self, g: V, h: f32) {
        if self.dynamic() {
            let r = self.rigid;
            // Division by an undamped body's exact one is skipped; it changes no bit.
            let damp = |v: V, damping: f32| {
                if damping == 0. {
                    v
                } else {
                    v / (1. + h * damping)
                }
            };
            let force = g * r.gravity_scale + vec3(self.force.force) * self.mass.inv_mass;
            self.v = damp(self.v + force * h, r.linear_damping);
            let torque = mul_vec(self.inertia, vec3(self.force.torque));
            self.spin = damp(self.spin + torque * h, r.angular_damping);
        }
    }
    #[inline]
    pub fn centre_offset(&self) -> V {
        let q = self.rot;
        let [cx, cy, cz] = self.mass.local_centre;
        // Rotating positive zero adds two signed-zero terms to each positive-zero
        // component. With a finite quaternion both additions return positive zero.
        if (cx.to_bits() | cy.to_bits() | cz.to_bits()) == 0
            && (q.x.is_finite() & q.y.is_finite() & q.z.is_finite() & q.w.is_finite())
        {
            V::ZERO
        } else {
            q.rotate(vec3(self.mass.local_centre))
        }
    }
    pub(crate) fn angular_component(&self) -> f32 {
        self.spin
            .x
            .abs()
            .max(self.spin.y.abs())
            .max(self.spin.z.abs())
    }
    pub fn origin(&self) -> V {
        self.pose.translation
    }
    pub fn drift(&mut self, h: f32) -> Result<(), StepError> {
        self.drift_along(h, tumble::Turn::new(self, h))
    }
    pub fn drift_along(&mut self, h: f32, turn: tumble::Turn) -> Result<(), StepError> {
        let authored = self.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT;
        let start = self.pose;
        let centre = vec3(self.mass.local_centre);
        let previous = self.p - self.centre_offset();
        if self.target.is_some() {
            let speed = self.spin.length();
            if speed > 0. {
                let turn = rotation_about_axis(self.spin / speed, speed * h);
                self.rot = canonical_quat((turn * self.rot).normalize())?;
                self.pose.rotation = self.rot;
            }
            let offset = self.centre_offset();
            self.pose.translation = start.translation + self.prescribed_linear * h;
            self.v = self.prescribed_linear + self.spin.cross(offset);
        } else {
            if self.spin != V::ZERO {
                self.rot = integrate_quat(self.rot, turn.rate, h)?;
                self.pose.rotation = self.rot;
                turn.finish(self);
                self.inertia = world_inv_inertia(self.rot, self.mass.inv_inertia);
            }
            if authored {
                self.pose.translation =
                    wide::advance_origin(start, self.pose.rotation, centre, self.v, h);
            }
        }
        let offset = self.centre_offset();
        if authored {
            self.p = self.pose.translation + offset;
        } else {
            self.p = if self.target.is_some() {
                (previous + self.prescribed_linear * h) + offset
            } else {
                self.p + self.v * h
            };
            self.pose.translation = self.p - offset;
        }
        Ok(())
    }
}
pub(super) fn validate_inertia(i: Mat3Sym) -> Result<(), StepError> {
    for x in i {
        check_finite(x)?;
    }
    let [x, y, z, a, b, c] = i.map(f64::from);
    valid(
        x >= 0.
            && y >= 0.
            && z >= 0.
            && x * y >= a * a
            && x * z >= b * b
            && y * z >= c * c
            && x * (y * z - c * c) + a * (b * c - a * z) + b * (a * c - b * y) >= 0.,
        "inverse inertia",
    )
}
fn project_spin(q: Quat, i: Mat3Sym, v: V) -> V {
    let [x, y, z, a, b, c] = i;
    if a == 0. && b == 0. && c == 0. {
        let u = unrotate(q, v);
        return q.rotate(V::new(
            u.x * f32::from(x > 0.),
            u.y * f32::from(y > 0.),
            u.z * f32::from(z > 0.),
        ));
    }
    let cols = [V::new(x, a, b), V::new(a, y, c), V::new(b, c, z)];
    let best = |arr: [V; 3]| {
        arr.into_iter()
            .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
            .unwrap()
            .normalize_or_zero()
    };
    let n = best([
        cols[0].cross(cols[1]),
        cols[1].cross(cols[2]),
        cols[2].cross(cols[0]),
    ]);
    let local = unrotate(q, v);
    let axis = best(cols);
    q.rotate(if n == V::ZERO {
        axis * local.dot(axis)
    } else {
        local - n * local.dot(n)
    })
}
