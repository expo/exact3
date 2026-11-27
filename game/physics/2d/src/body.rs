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
        let kind = rigid.motion_kind;
        let mobile = kind != 2 || mass.inv_mass > 0.;
        valid(kind <= 2 && rigid.ccd_mode <= 1 && mobile, "body")?;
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
            b.v = (xy(t.translation) - xy(pose.translation)) / dt;
        }
        Ok(b)
    }
    pub fn sync(&mut self) {
        self.rot = basis(self.pose.rotation);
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
        self.target.is_some() && (self.v != V::ZERO || self.spin != 0.)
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
    pub fn origin(&self) -> V {
        self.p - rotate(self.rot, vec2(self.mass.local_centre))
    }
    pub fn drift(&mut self, h: f32) -> Result<(), StepError> {
        let origin = self.origin();
        self.p += self.v * h;
        if self.spin != 0. {
            let delta = rotation_about_axis(Vec3::Z, self.spin * h);
            self.pose.rotation = canonical_quat((delta * self.pose.rotation).normalize())?;
            self.rot = basis(self.pose.rotation);
            if self.target.is_some() {
                self.p = origin + self.v * h + rotate(self.rot, vec2(self.mass.local_centre));
            }
        }
        let p = self.origin();
        self.pose.translation.x = norm_zero(p.x);
        self.pose.translation.y = norm_zero(p.y);
        Ok(())
    }
}
pub(crate) fn basis(q: Quat) -> V {
    V::new(1. - 2. * q.z * q.z, 2. * q.z * q.w)
}
