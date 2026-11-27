use crate::{PhysicsConfig, SoftCoeffs};
use exact_game_core::Data;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepError {
    Invalid(&'static str),
    Overflow(&'static str),
    Capacity {
        field: &'static str,
        required: u64,
        limit: u64,
    },
    SubnormalEnvironment,
}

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
    /// The empty scene profile. A game supplies the capacities for its content.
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
        capacity("scratch bytes", total, u64::from(self.max_scratch_bytes))?;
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
        if !(1..=limits.max_substeps).contains(&self.substeps) {
            return Err(StepError::Invalid("substeps"));
        }
        let h = self.dt / self.substeps as f32;
        if h == 0.0
            || !self.contact_hertz.is_finite()
            || self.contact_hertz <= 0.0
            || self.contact_hertz > 0.25 / h
        {
            return Err(StepError::Invalid("contact_hertz"));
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
        if !(1..=limits.max_iterations).contains(&self.velocity_iterations) {
            return Err(StepError::Invalid("velocity_iterations"));
        }
        if self.relaxation_iterations > limits.max_iterations.min(limits.max_relaxation_iterations)
        {
            return Err(StepError::Invalid("relaxation_iterations"));
        }
        if !(1..=u32::from(u16::MAX)).contains(&self.quiet_ticks) {
            return Err(StepError::Invalid("quiet_ticks"));
        }
        Ok(())
    }
}
