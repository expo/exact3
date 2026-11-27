//! Fixed-width saved rows. Array coordinates follow X, Y, Z order.
use exact_game_core::{Data, Entity};
use exact_game_data::{About, DecodeError, Named, Reader, SavedField, Shape, Writer};
use exact_game_math::Pose;

macro_rules! row {
    ($name:ident, $wire:literal, [$($derive:ident),*], { $($field:ident: $ty:ty),* $(,)? }) => {
        #[repr(C)]
        #[derive(Clone, Copy, Debug, PartialEq, Data, $($derive),*)]
        #[data(name = $wire)]
        pub struct $name { $(pub $field: $ty),* }
    };
}

row!(EntityKey, "exact.physics.entity_key", [Default, Eq, PartialOrd, Ord], {
    index: u32, generation: u32
});
impl EntityKey {
    pub const fn from_entity(e: Entity) -> Self {
        Self {
            index: e.index,
            generation: e.generation,
        }
    }
    pub const fn to_entity(self) -> Entity {
        Entity {
            index: self.index,
            generation: self.generation,
        }
    }
}

row!(MotionKind, "exact.physics.motion_kind", [Default, Eq], { code: u8 });
impl MotionKind {
    pub const STATIC: u8 = 0;
    pub const KINEMATIC: u8 = 1;
    pub const DYNAMIC: u8 = 2;
}

row!(CcdMode, "exact.physics.ccd_mode", [Default, Eq], { code: u8 });
impl CcdMode {
    pub const SPECULATIVE: u8 = 0;
    pub const SWEPT: u8 = 1;
}

pub const FLAG_ASLEEP: u16 = 1;
impl Velocity2D {
    pub const FLAG_ASLEEP: u16 = FLAG_ASLEEP;
}
impl Velocity3D {
    pub const FLAG_ASLEEP: u16 = FLAG_ASLEEP;
}

macro_rules! body {
    ($name:ident, $wire:literal) => {
        row!($name, $wire, [], {
            motion_kind: u8, ccd_mode: u8, reserved: [u8; 2], gravity_scale: f32,
            linear_damping: f32, angular_damping: f32
        });
        impl Default for $name {
            fn default() -> Self {
                Self {
                    motion_kind: MotionKind::STATIC, ccd_mode: CcdMode::SPECULATIVE,
                    reserved: [0; 2], gravity_scale: 1.0, linear_damping: 0.0, angular_damping: 0.0
                }
            }
        }
    };
}
body!(RigidBody2D, "exact.physics.rigid_body_2d");
body!(RigidBody3D, "exact.physics.rigid_body_3d");

row!(Velocity2D, "exact.physics.velocity_2d", [Default], {
    linear: [f32; 2], angular: f32, quiet_ticks: u16, flags: u16
});
row!(Velocity3D, "exact.physics.velocity_3d", [Default], {
    linear: [f32; 3], angular: [f32; 3], quiet_ticks: u16, flags: u16
});
row!(Forces2D, "exact.physics.forces_2d", [Default], { force: [f32; 2], torque: f32 });
row!(Forces3D, "exact.physics.forces_3d", [Default], { force: [f32; 3], torque: [f32; 3] });
row!(MassProps2D, "exact.physics.mass_props_2d", [Default], {
    local_centre: [f32; 2], inv_mass: f32, inv_inertia: f32
});
// Symmetric inertia is stored in xx, yy, zz, xy, xz, yz order.
row!(MassProps3D, "exact.physics.mass_props_3d", [Default], {
    local_centre: [f32; 3], inv_mass: f32, inv_inertia: [f32; 6]
});
row!(Material, "exact.physics.material", [Default], { friction: f32, restitution: f32 });
row!(ShapeRef, "exact.physics.shape_ref", [Default, Eq], { table_kind: u32, ordinal: u32 });
row!(KinematicTarget, "exact.physics.kinematic_target", [Default], { pose: Pose, active: u32 });
row!(Gravity2D, "exact.physics.gravity_2d", [Default], { acceleration: [f32; 2] });
row!(Gravity3D, "exact.physics.gravity_3d", [Default], { acceleration: [f32; 3] });

row!(PhysicsConfig, "exact.physics.config", [], {
    dt: f32, contact_hertz: f32, contact_damping_ratio: f32, slop: f32,
    max_push_out_speed: f32, restitution_threshold: f32, linear_sleep_speed: f32,
    angular_sleep_speed: f32, substeps: u32, velocity_iterations: u32,
    relaxation_iterations: u32, quiet_ticks: u32
});

row!(Pair, "exact.physics.pair", [Default, Eq, PartialOrd, Ord], { low: EntityKey, high: EntityKey });
impl Pair {
    pub fn new(a: EntityKey, b: EntityKey) -> Result<Self, crate::StepError> {
        if a == b {
            return Err(crate::StepError::Invalid("pair endpoints"));
        }
        Ok(Self {
            low: a.min(b),
            high: a.max(b),
        })
    }
}

row!(ManifoldKey, "exact.physics.manifold_key", [Default, Eq, PartialOrd, Ord], {
    low: EntityKey, high: EntityKey, low_subshape: u32, high_subshape: u32
});
row!(ManifoldMeta2D, "exact.physics.manifold_meta_2d", [Default], {
    normal: [f32; 2], count: u8, reserved: [u8; 3], features: [[u32; 2]; 2]
});
row!(ManifoldImpulse2D, "exact.physics.manifold_impulse_2d", [Default], {
    jn: [f32; 2], jt: [f32; 2]
});
row!(ManifoldMeta3D, "exact.physics.manifold_meta_3d", [Default], {
    normal: [f32; 3], count: u8, reserved: [u8; 3], features: [[u32; 2]; 4]
});
row!(ManifoldImpulse3D, "exact.physics.manifold_impulse_3d", [Default], {
    jn: [f32; 4], jt1: [f32; 4], jt2: [f32; 4]
});

row!(Joint2D, "exact.physics.joint_2d", [Default], {
    endpoints: [EntityKey; 2], anchors: [[f32; 2]; 2], rest_length: f32, hertz: f32, damping_ratio: f32
});
row!(Joint3D, "exact.physics.joint_3d", [Default], {
    endpoints: [EntityKey; 2], anchors: [[f32; 3]; 2], rest_length: f32, hertz: f32, damping_ratio: f32
});
row!(JointImpulse2D, "exact.physics.joint_impulse_2d", [Default], { impulse: f32 });
row!(JointImpulse3D, "exact.physics.joint_impulse_3d", [Default], { impulse: f32 });
macro_rules! impact {
    ($($field:ident: $ty:ty),* $(,)?) => {
        row!(ImpactWire, "exact.physics.impact", [Default], { $($field: $ty),* });
        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct Impact { $(pub $field: $ty),* }
        impl Data for Impact {
            fn shape() -> Shape { ImpactWire::shape() }
            fn about() -> About { ImpactWire::about() }
            fn encode(&self, w: &mut Writer) {
                ImpactWire { $($field: self.$field),* }.encode(w);
            }
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                let at = r.position();
                let wire = ImpactWire::decode(r)?;
                if wire.impulse.to_bits() == (-0.0f32).to_bits() {
                    return Err(DecodeError::Invalid { at, what: "expected canonical impact impulse" });
                }
                Ok(Self { $($field: wire.$field),* })
            }
        }
        impl SavedField for Impact { const INLINE: bool = true; }
        impl Named for Impact { const NAME: &'static str = ImpactWire::NAME; }
    };
}
impact! {
    substep: u32, toi_bits: u32, low: EntityKey, high: EntityKey, low_subshape: u32,
    high_subshape: u32, normal: [f32; 3], impulse: f32,
}
row!(RebuildState, "exact.physics.rebuild_state", [Default, Eq], {
    pending: u8, reserved: [u8; 3], upper_key: EntityKey, cursor: ManifoldKey
});
row!(AcceptedSettings, "exact.physics.accepted_settings", [Default], {
    config: PhysicsConfig, gravity: [f32; 3]
});

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
#[data(name = "exact.physics.solver_diagnostics")]
pub struct SolverDiagnostics {
    pub degraded_narrowphase: u64,
    pub clamped_ccd: u64,
    #[data(default)]
    pub accepted_settings: Option<AcceptedSettings>,
    #[data(default)]
    pub accepted_shape_table: Option<u64>,
}
