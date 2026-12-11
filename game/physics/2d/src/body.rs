use super::*;
use exact_game_math::{atan2, Quat};

#[derive(Clone, Copy, Default)]
pub(crate) struct Body {
    pub id: EntityKey,
    pub pose: Pose,
    pub target: Option<Pose>,
    pub rigid: RigidBody2D,
    pub mass: MassProps2D,
    pub force: Forces2D,
    pub saved: Velocity2D,
    pub p: V,
    pub rot: V,
    pub v: V,
    pub spin: f32,
    pub prescribed_linear: V,
    pub wake: bool,
    pub radius: f32,
}
pub(crate) fn planar(p: Pose) -> Result<Pose, StepError> {
    let p = check_pose(p)?;
    let q = p.rotation;
    let unit = (q.length() - 1.).abs() <= 1e-4;
    let planar = q.x == 0. && q.y == 0.;
    valid(p.scale == Vec3::ONE && planar && unit, "rigid pose")?;
    Ok(p)
}
pub(crate) fn read<C: Stored + Copy + Default>(w: &World, e: Entity) -> C {
    w.get::<C>(e).map(|v| *v).unwrap_or_default()
}
impl Body {
    pub fn read(
        w: &World,
        e: Entity,
        dt: f32,
        automatic: Option<MassProps2D>,
    ) -> Result<Self, StepError> {
        let mut b = Self {
            id: EntityKey::from_entity(e),
            rigid: read(w, e),
            saved: read(w, e),
            force: read(w, e),
            mass: automatic.unwrap_or_else(|| read(w, e)),
            ..Default::default()
        };
        let (rigid, mass, force, saved) = (b.rigid, b.mass, b.force, b.saved);
        let pose = w
            .get::<Transform>(e)
            .ok_or(StepError::Invalid("missing rigid pose"))?;
        let pose = planar(pose.0)?;
        valid(w.parent(e).is_none(), "parented root")?;
        let damping = [rigid.linear_damping, rigid.angular_damping];
        for x in [mass.inv_mass, mass.inv_inertia].into_iter().chain(damping) {
            valid(check_finite(x)? >= 0., "body coefficients")?;
        }
        check_vec3(Vec3::new(rigid.gravity_scale, force.torque, saved.angular))?;
        for v in [saved.linear, force.force, mass.local_centre] {
            check_vec2(vec2(v))?;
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
            b.target = Some(planar(target.pose)?);
        }
        b.pose = pose;
        if kind != 2 {
            b.mass.inv_mass = 0.;
            b.mass.inv_inertia = 0.;
        }
        b.sync();
        if let Some(t) = b.target {
            let q = canonical_quat(t.rotation * pose.rotation.inverse())?;
            b.spin = 2. * atan2(q.z, q.w) / dt;
            b.prescribed_linear = (xy(t.translation) - xy(pose.translation)) / dt;
            b.v = b.prescribed_linear + tangent_2d(b.p - xy(pose.translation)) * b.spin;
        }
        Ok(b)
    }
    pub fn sync(&mut self) {
        self.rot = basis(orthonormal(self.pose.rotation));
        self.p = xy(self.pose.translation) + rotate(self.rot, vec2(self.mass.local_centre));
        self.v = vec2(self.saved.linear) * f32::from(self.dynamic());
        self.spin = self.saved.angular * f32::from(self.mass.inv_inertia > 0.);
    }
    pub fn dynamic(&self) -> bool {
        self.rigid.motion_kind == 2
    }
    pub fn awake(&self) -> bool {
        self.dynamic() && (self.saved.flags & FLAG_ASLEEP == 0 || self.force != Forces2D::default())
            || self.target.is_some()
    }
    pub fn moving_prescription(&self) -> bool {
        self.target.is_some() && (self.prescribed_linear != V::ZERO || self.spin != 0.)
    }
    pub fn sweep_motion(&self, radius: f32) -> (V, f32) {
        if self.target.is_some() {
            (
                self.prescribed_linear,
                radius + vec2(self.mass.local_centre).length(),
            )
        } else {
            (self.v, radius)
        }
    }
    pub fn accelerate(&mut self, g: V, h: f32) {
        if self.dynamic() {
            let r = self.rigid;
            self.v = (self.v
                + (g * r.gravity_scale + vec2(self.force.force) * self.mass.inv_mass) * h)
                / (1. + h * r.linear_damping);
            self.spin = (self.spin + h * self.mass.inv_inertia * self.force.torque)
                / (1. + h * r.angular_damping);
        }
    }
    pub fn centre_offset(&self) -> V {
        rotate(self.rot, vec2(self.mass.local_centre))
    }
    pub(crate) fn angular_component(&self) -> f32 {
        self.spin.abs()
    }
    pub fn origin(&self) -> V {
        xy(self.pose.translation)
    }
    pub fn drift(&mut self, h: f32) -> Result<(), StepError> {
        let authored = self.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT;
        let start = self.pose;
        let centre = space(vec2(self.mass.local_centre));
        let previous = self.p - rotate(self.rot, xy(centre));
        if self.spin != 0. {
            let delta = rotation_about_axis(Vec3::Z, self.spin * h);
            self.pose.rotation = canonical_quat((delta * self.pose.rotation).normalize())?;
            self.rot = basis(self.pose.rotation);
        }
        let offset = rotate(self.rot, xy(centre));
        if self.target.is_some() {
            self.v = self.prescribed_linear + tangent_2d(offset) * self.spin;
        }
        // Uninterrupted discrete worlds integrate the centre of mass. A
        // swept world needs the authored root at every sampled time.
        let root = if authored {
            let next = if self.target.is_some() {
                start.translation + space(self.prescribed_linear) * h
            } else {
                wide::advance_origin(start, self.pose.rotation, centre, space(self.v), h)
            };
            self.p = xy(next) + offset;
            xy(next)
        } else {
            self.p = if self.target.is_some() {
                (previous + self.prescribed_linear * h) + offset
            } else {
                self.p + self.v * h
            };
            self.p - offset
        };
        self.pose.translation.x = norm_zero(root.x);
        self.pose.translation.y = norm_zero(root.y);
        Ok(())
    }
}
pub(crate) fn basis(q: Quat) -> V {
    V::new(1. - 2. * q.z * q.z, 2. * q.z * q.w)
}
