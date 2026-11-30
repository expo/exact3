use crate::{PhysicsConfig, SoftCoeffs};
use exact_game_core::Data;

/// The named frequency must be positive and at most `max_hz()` in this world.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyRange {
    pub field: &'static str,
    // Debugging a refused step must not link float formatting into a game.
    max_hz_bits: u32,
}

impl FrequencyRange {
    pub fn max_hz(self) -> f32 {
        f32::from_bits(self.max_hz_bits)
    }
}

/// Inclusive limits of the swept-placement and signed-depth certificates.
pub const SWEEP_MAX_RATE: f32 = 8_388_608.;
pub const SWEEP_MAX_COORDINATE: f32 = 2_097_152.;
pub const SWEEP_MAX_SUPPORT_COORDINATE: f32 = 134_217_728.;
pub const SWEEP_MIN_RADIUS: f32 = 1. / 1_048_576.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SweepBound {
    Rate,
    Coordinate,
    SupportCoordinate,
    SolidRadius,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepError {
    Invalid(&'static str),
    FrequencyRange(FrequencyRange),
    SweepDomain {
        body: crate::EntityKey,
        bound: SweepBound,
        value_bits: u64,
    },
    IncompatiblePrescribedPaths(crate::Pair),
    /// The contacting roots and the prescribed root driving each, in contact order.
    PrescribedSqueeze {
        contact: crate::Pair,
        sources: [crate::EntityKey; 2],
    },
    Overflow(&'static str),
    Capacity {
        field: &'static str,
        required: u64,
        limit: u64,
    },
    SubnormalEnvironment,
}

/// The magnitudes a body may bring into a step (LLP 1188 D2): a dynamic
/// body's inverse mass, each term of its inverse inertia, its reach, which
/// bounds every lever arm, and each component of its linear and angular
/// velocity. Inside them, with a combined friction coefficient of at most
/// 2^28, no product in a solver kernel overflows binary32.
pub const MAX_INVERSE_MASS: f32 = 1048576.0;
pub const MIN_INVERSE_MASS: f32 = 1.0 / 1048576.0;
pub const MAX_INVERSE_INERTIA: f32 = 1048576.0;
pub const MAX_LEVER_ARM: f32 = 65536.0;
pub const MAX_SPEED: f32 = 16384.0;

/// Check one portable logical capacity before publishing the tick.
pub fn capacity(
    field: &'static str,
    required: u64,
    limit: impl Into<u64>,
) -> Result<(), StepError> {
    let limit = limit.into();
    if required > limit {
        Err(StepError::Capacity {
            field,
            required,
            limit,
        })
    } else {
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Data)]
#[data(name = "exact.physics.limits")]
pub struct Limits {
    pub max_bodies: u32,
    pub max_colliders: u32,
    pub max_active_pairs: u32,
    pub max_manifolds: u32,
    pub max_touching_pairs: u32,
    pub max_joints: u32,
    pub max_substeps: u32,
    pub max_iterations: u32,
    pub max_relaxation_iterations: u32,
    pub max_constraint_rows: u32,
    pub max_ccd_advances: u32,
    pub max_impacts: u32,
    pub max_scratch_bytes: u32,
    pub max_entity_slots: u32,
    pub max_map_row_slots: u32,
    pub rebuild_keys_per_tick: u32,
}

impl Default for Limits {
    /// The empty scene profile: it admits no body. A game supplies the
    /// capacities for its content, most simply with [`Limits::sized`].
    fn default() -> Self {
        Self {
            max_bodies: 0,
            max_colliders: 0,
            max_active_pairs: 0,
            max_manifolds: 0,
            max_touching_pairs: 0,
            max_joints: 0,
            max_substeps: 4,
            max_iterations: 1,
            max_relaxation_iterations: u32::MAX,
            max_constraint_rows: 0,
            max_ccd_advances: 16,
            max_impacts: 0,
            max_scratch_bytes: 0,
            max_entity_slots: 0,
            max_map_row_slots: 0,
            rebuild_keys_per_tick: 1,
        }
    }
}

impl Limits {
    /// Limits for a world of at most `bodies` collider parts on rigid roots (a
    /// root with several parts counts once for each), each a candidate of at
    /// most `contacts` others, of which at most `swept` sweep. A candidate is
    /// a part whose bounds for the tick (its shape, the slop and its motion)
    /// meet this part's, touching or not: two balls whose boxes overlap are
    /// candidates though they do not touch. A world with more candidates than
    /// `contacts` states is refused by `max_active_pairs`. With
    /// `pairs = bodies * contacts`, each product saturating at `u32::MAX`:
    ///
    /// | Field | Value | Why |
    /// |---|---|---|
    /// | `max_bodies`, `max_colliders`, `max_joints` | `bodies` | a root per part at most, a joint per body |
    /// | `max_touching_pairs`, `max_manifolds`, `max_map_row_slots` | `pairs` | each contact counted from both of its bodies, which leaves room for a second manifold of a compound pair |
    /// | `max_active_pairs` | `2 * pairs` | each candidate pair counted from both of its parts, with as many again for a compound pair's parts |
    /// | `max_constraint_rows` | `12 * pairs + bodies` | four points of a normal and two tangent rows (two points of two rows in 2D), and a row a joint |
    /// | `max_impacts` | `swept * contacts` | each swept body striking each of its contacts once a tick; more are reported, not refused |
    /// | `max_scratch_bytes` | `128 * active + 256 * bodies + 64 * (2 * swept * contacts + 1) + 192 * rows` | the strides the step charges for candidates, bodies, sweeps and rows |
    /// | `max_substeps`, `max_iterations`, `max_relaxation_iterations` | `16` | the configuration's caps, above the default 4, 1 and 1 |
    /// | `max_ccd_advances` | `16` | advances a swept trajectory takes in a substep before it is clamped |
    /// | `max_entity_slots` | `2^20` | every entity of the world, physics or not, is addressed by its index |
    /// | `rebuild_keys_per_tick` | `64` | keys a migrated world's rebuild examines a tick |
    pub fn sized(bodies: u32, contacts: u32, swept: u32) -> Self {
        let mul = |a: u32, b: u32| a.saturating_mul(b);
        let pairs = mul(bodies, contacts);
        let active = mul(2, pairs);
        let rows = mul(12, pairs).saturating_add(bodies);
        let sweeps = mul(2, mul(swept, contacts)).saturating_add(1);
        let scratch = [(active, 128), (bodies, 256), (sweeps, 64), (rows, 192)]
            .into_iter()
            .fold(0u32, |sum, (count, stride)| {
                sum.saturating_add(mul(count, stride))
            });
        Self {
            max_bodies: bodies,
            max_colliders: bodies,
            max_active_pairs: active,
            max_manifolds: pairs,
            max_touching_pairs: pairs,
            max_joints: bodies,
            max_substeps: 16,
            max_iterations: 16,
            max_relaxation_iterations: 16,
            max_constraint_rows: rows,
            max_ccd_advances: 16,
            max_impacts: mul(swept, contacts),
            max_scratch_bytes: scratch,
            max_entity_slots: 1 << 20,
            max_map_row_slots: pairs,
            rebuild_keys_per_tick: 64,
        }
    }

    pub fn validate(&self) -> Result<(), StepError> {
        if self.max_substeps == 0 || self.max_iterations == 0 {
            return Err(StepError::Invalid("solver iteration limits"));
        }
        if self.rebuild_keys_per_tick == 0 {
            return Err(StepError::Invalid("rebuild_keys_per_tick"));
        }
        Ok(())
    }

    /// Charge a run of scratch entries against the bytes already staged.
    pub fn scratch_bytes(&self, used: u64, count: u64, stride: u64) -> Result<u64, StepError> {
        let total = count
            .checked_mul(stride)
            .and_then(|n| used.checked_add(n))
            .ok_or(StepError::Overflow("scratch bytes"))?;
        capacity(
            "max_scratch_bytes",
            total,
            u64::from(self.max_scratch_bytes),
        )?;
        Ok(total)
    }
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            dt: 1.0 / 60.0,
            contact_hertz: 30.0,
            contact_damping_ratio: 1.0,
            slop: 0.005,
            max_push_out_speed: 3.0,
            restitution_threshold: 1.0,
            linear_sleep_speed: 0.05,
            angular_sleep_speed: 0.05,
            substeps: 4,
            velocity_iterations: 1,
            relaxation_iterations: 1,
            quiet_ticks: 30,
        }
    }
}

impl PhysicsConfig {
    pub fn validate(&self, limits: &Limits) -> Result<(), StepError> {
        limits.validate()?;
        if !self.dt.is_finite() || self.dt <= 0.0 {
            return Err(StepError::Invalid("dt"));
        }
        if self.substeps == 0 {
            return Err(StepError::Invalid("substeps"));
        }
        capacity("max_substeps", self.substeps.into(), limits.max_substeps)?;
        let h = self.dt / self.substeps as f32;
        if h == 0.0 {
            return Err(StepError::Invalid("dt / substeps"));
        }
        let max_hz = (0.25 / h).min(f32::MAX);
        if !self.contact_hertz.is_finite()
            || self.contact_hertz <= 0.0
            || self.contact_hertz > max_hz
        {
            return Err(StepError::FrequencyRange(FrequencyRange {
                field: "contact_hertz",
                max_hz_bits: max_hz.to_bits(),
            }));
        }
        for (name, value) in [
            ("contact_damping_ratio", self.contact_damping_ratio),
            ("slop", self.slop),
            ("max_push_out_speed", self.max_push_out_speed),
            ("restitution_threshold", self.restitution_threshold),
            ("linear_sleep_speed", self.linear_sleep_speed),
            ("angular_sleep_speed", self.angular_sleep_speed),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(StepError::Invalid(name));
            }
        }
        let soft = SoftCoeffs::compute(h, self.contact_hertz, self.contact_damping_ratio);
        if !soft.mass_scale.is_finite()
            || !soft.impulse_scale.is_finite()
            || !soft.bias_rate.is_finite()
        {
            return Err(StepError::Invalid("contact coefficients"));
        }
        if self.velocity_iterations == 0 {
            return Err(StepError::Invalid("velocity_iterations"));
        }
        let iterations = self.velocity_iterations.max(self.relaxation_iterations);
        capacity("max_iterations", iterations.into(), limits.max_iterations)?;
        capacity(
            "max_relaxation_iterations",
            self.relaxation_iterations.into(),
            limits.max_relaxation_iterations,
        )?;
        if !(1..=u32::from(u16::MAX)).contains(&self.quiet_ticks) {
            return Err(StepError::Invalid("quiet_ticks"));
        }
        Ok(())
    }
}
