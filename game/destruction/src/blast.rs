//! Deterministic pre-fractured rigid-body destruction, chain-reaction barrels,
//! FIFO debris eviction, and radial blast impulse solver (LLP 1208.007 §1).

use exact_game_core::data::shared_sort_by_key;
use exact_game_core::{Data, Entity, Transform, World};
use exact_game_math::{exp, sqrt, Pose, Vec3};
use exact_game_physics_3d::{
    apply_impulse, body_parts, remove_body, spawn_body, BodyDef, BodyMass, BodyShape, MassProps3D,
    Material, Motion, MotionKind, RigidBody3D, Shape, Velocity3D,
};

/// Maximum simultaneous active blast records kept in saved state.
pub const MAX_ACTIVE_BLASTS: usize = 16;
/// Maximum simultaneous pending chain-reaction blast records kept in saved state.
pub const MAX_PENDING_BLASTS: usize = 32;
/// Ring-buffer capacity for persistent ground scorch marks.
pub const MAX_SCORCH: usize = 64;
/// Default FIFO dynamic debris cap sized well inside typical `physics_3d::Limits`.
pub const DEFAULT_MAX_DEBRIS: usize = 96;
/// Default blast visual duration in ticks (2.5 s at 60 Hz).
pub const DEFAULT_BLAST_DURATION_TICKS: u32 = 150;
/// Sentinel `ShardSpec::material_id` that inherits the intact `Destructible::material_id`.
pub const INHERIT_MATERIAL: u32 = u32::MAX;

/// Built-in fracture recipe IDs shipped in [`FractureTable::builtin`].
pub const RECIPE_MASONRY_BLOCK: u16 = 0;
pub const RECIPE_TOWER_PILLAR: u16 = 1;
pub const RECIPE_ARCH_KEYSTONE: u16 = 2;
pub const RECIPE_WOODEN_CRATE: u16 = 3;
pub const RECIPE_EXPLOSIVE_BARREL: u16 = 4;

/// Maximum allowable deviation of `sum(shard.mass_share)` from `1.0` (LLP 1208.007).
pub const MASS_CONSERVATION_EPS: f32 = 1e-4;

#[inline]
pub(crate) fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

/// Deterministic 32-bit mix hash using explicit wrapping arithmetic (`overflow-checks = true`).
#[inline]
pub(crate) fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
pub(crate) fn hash_combine(a: u32, b: u32) -> u32 {
    hash_u32(a.wrapping_mul(0x9e37_79b9).wrapping_add(b).wrapping_add(1))
}

#[inline]
pub(crate) fn hash_unit(seed: u32, a: u32, b: u32) -> f32 {
    let h = hash_combine(hash_combine(seed, a), b);
    (h & 0x00ff_ffff) as f32 / 16_777_216.0
}

#[inline]
fn hash_signed(seed: u32, a: u32, b: u32) -> f32 {
    hash_unit(seed, a, b) * 2.0 - 1.0
}

/// One pre-fractured rigid-body shard inside a [`FractureRecipe`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShardSpec {
    pub offset: Vec3,
    pub half: Vec3,
    pub mass_share: f32,
    pub material_id: u32,
}

/// Static/data-driven shard layout for breaking an intact [`Destructible`] body.
#[derive(Clone, Debug, PartialEq)]
pub struct FractureRecipe {
    pub shards: Vec<ShardSpec>,
    pub friction: f32,
    pub restitution: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
}

impl FractureRecipe {
    /// Creates a fracture recipe with masonry-like contact defaults.
    pub fn new(shards: Vec<ShardSpec>) -> Self {
        Self {
            shards,
            friction: 0.65,
            restitution: 0.12,
            linear_damping: 0.08,
            angular_damping: 0.12,
        }
    }

    /// Sum of `mass_share` across all shards in deterministic order.
    pub fn mass_share_sum(&self) -> f32 {
        let mut sum = 0.0f32;
        for shard in &self.shards {
            sum += shard.mass_share;
        }
        sum
    }

    /// Validates non-empty geometry, positive dimensions, and mass conservation within `1e-4`.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.shards.is_empty() {
            return Err("fracture recipe has no shards");
        }
        for shard in &self.shards {
            if !shard.offset.x.is_finite()
                || !shard.offset.y.is_finite()
                || !shard.offset.z.is_finite()
            {
                return Err("fracture shard offset must be finite");
            }
            if !shard.half.x.is_finite()
                || !shard.half.y.is_finite()
                || !shard.half.z.is_finite()
                || shard.half.x <= 0.005
                || shard.half.y <= 0.005
                || shard.half.z <= 0.005
            {
                return Err("fracture shard half-extents must be positive and finite");
            }
            if !shard.mass_share.is_finite() || shard.mass_share <= 0.0 {
                return Err("fracture shard mass_share must be positive and finite");
            }
        }
        let sum = self.mass_share_sum();
        if !sum.is_finite() || (sum - 1.0).abs() > MASS_CONSERVATION_EPS {
            return Err("fracture recipe violates mass conservation");
        }
        Ok(())
    }
}

/// Indexed table of [`FractureRecipe`] entries, including built-in recipes.
#[derive(Clone, Debug, PartialEq)]
pub struct FractureTable {
    recipes: Vec<FractureRecipe>,
}

impl Default for FractureTable {
    fn default() -> Self {
        Self::builtin()
    }
}

impl FractureTable {
    /// Creates an empty recipe table.
    pub fn empty() -> Self {
        Self {
            recipes: Vec::new(),
        }
    }

    /// Returns the built-in table with recipes 0..=4:
    /// masonry block, tower pillar, arch keystone, wooden crate, and explosive barrel.
    pub fn builtin() -> Self {
        let mut table = Self::empty();
        // 0: Masonry block (6 asymmetric stone chunks, dyadic mass shares sum to exact 1.0)
        table.push(FractureRecipe {
            shards: vec![
                ShardSpec {
                    offset: Vec3::new(-0.26, -0.18, -0.18),
                    half: Vec3::new(0.24, 0.20, 0.22),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.26, -0.16, 0.16),
                    half: Vec3::new(0.24, 0.22, 0.20),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.22, 0.20, 0.18),
                    half: Vec3::new(0.20, 0.18, 0.19),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.24, 0.22, -0.18),
                    half: Vec3::new(0.21, 0.17, 0.18),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, -0.18, 0.22),
                    half: Vec3::new(0.18, 0.16, 0.16),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.02, 0.18, -0.02),
                    half: Vec3::new(0.19, 0.16, 0.17),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
            ],
            friction: 0.72,
            restitution: 0.10,
            linear_damping: 0.08,
            angular_damping: 0.14,
        });

        // 1: Tower pillar (6 vertical column drums & split masonry halves, sum = 1.0)
        table.push(FractureRecipe {
            shards: vec![
                ShardSpec {
                    offset: Vec3::new(-0.16, -0.68, 0.0),
                    half: Vec3::new(0.20, 0.34, 0.28),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.16, -0.68, 0.0),
                    half: Vec3::new(0.20, 0.34, 0.28),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, 0.0, -0.16),
                    half: Vec3::new(0.28, 0.34, 0.18),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, 0.0, 0.16),
                    half: Vec3::new(0.28, 0.34, 0.18),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.14, 0.68, 0.08),
                    half: Vec3::new(0.20, 0.30, 0.22),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.14, 0.68, -0.08),
                    half: Vec3::new(0.20, 0.30, 0.22),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
            ],
            friction: 0.74,
            restitution: 0.08,
            linear_damping: 0.08,
            angular_damping: 0.15,
        });

        // 2: Arch keystone (5 wedge-like voussoir stone segments, sum = 1.0)
        table.push(FractureRecipe {
            shards: vec![
                ShardSpec {
                    offset: Vec3::new(0.0, 0.14, 0.0),
                    half: Vec3::new(0.26, 0.22, 0.24),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.30, -0.06, 0.10),
                    half: Vec3::new(0.20, 0.18, 0.20),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.30, -0.06, -0.10),
                    half: Vec3::new(0.20, 0.18, 0.20),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.14, -0.22, -0.16),
                    half: Vec3::new(0.16, 0.14, 0.16),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.14, -0.22, 0.16),
                    half: Vec3::new(0.16, 0.14, 0.16),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
            ],
            friction: 0.70,
            restitution: 0.10,
            linear_damping: 0.08,
            angular_damping: 0.14,
        });

        // 3: Wooden crate (6 timber plank & beam splinters, sum = 1.0)
        table.push(FractureRecipe {
            shards: vec![
                ShardSpec {
                    offset: Vec3::new(-0.22, -0.18, 0.0),
                    half: Vec3::new(0.07, 0.26, 0.34),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.22, -0.18, 0.0),
                    half: Vec3::new(0.07, 0.26, 0.34),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, 0.24, -0.18),
                    half: Vec3::new(0.34, 0.07, 0.16),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, 0.24, 0.18),
                    half: Vec3::new(0.34, 0.07, 0.16),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.18, 0.04, 0.22),
                    half: Vec3::new(0.22, 0.14, 0.07),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.18, 0.04, -0.22),
                    half: Vec3::new(0.22, 0.14, 0.07),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
            ],
            friction: 0.58,
            restitution: 0.22,
            linear_damping: 0.10,
            angular_damping: 0.10,
        });

        // 4: Explosive barrel (5 drum lids & curved sheet-steel stave fragments, sum = 1.0)
        table.push(FractureRecipe {
            shards: vec![
                ShardSpec {
                    offset: Vec3::new(0.0, 0.36, 0.0),
                    half: Vec3::new(0.26, 0.06, 0.26),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, -0.36, 0.0),
                    half: Vec3::new(0.26, 0.06, 0.26),
                    mass_share: 0.25,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.22, 0.0, 0.0),
                    half: Vec3::new(0.08, 0.30, 0.22),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(-0.22, 0.0, 0.08),
                    half: Vec3::new(0.08, 0.30, 0.20),
                    mass_share: 0.1875,
                    material_id: INHERIT_MATERIAL,
                },
                ShardSpec {
                    offset: Vec3::new(0.0, 0.04, -0.22),
                    half: Vec3::new(0.20, 0.28, 0.08),
                    mass_share: 0.125,
                    material_id: INHERIT_MATERIAL,
                },
            ],
            friction: 0.45,
            restitution: 0.28,
            linear_damping: 0.06,
            angular_damping: 0.08,
        });

        table
    }

    /// Appends a recipe and returns its `recipe_id`.
    pub fn push(&mut self, recipe: FractureRecipe) -> u16 {
        let id = self.recipes.len() as u16;
        self.recipes.push(recipe);
        id
    }

    /// Looks up a recipe by ID.
    pub fn get(&self, recipe_id: u16) -> Option<&FractureRecipe> {
        self.recipes.get(recipe_id as usize)
    }

    /// Number of registered recipes.
    pub fn len(&self) -> usize {
        self.recipes.len()
    }

    /// True if no recipes are registered.
    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }

    /// Validates every recipe in the table.
    pub fn validate(&self) -> Result<(), &'static str> {
        for recipe in &self.recipes {
            recipe.validate()?;
        }
        Ok(())
    }
}

/// Saved component attached to an intact breakable rigid body (or explosive barrel).
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.destructible")]
pub struct Destructible {
    pub recipe_id: u16,
    pub break_impulse: f32,
    pub explosive_radius: f32,
    pub explosive_power: f32,
    pub material_id: u32,
}

impl Destructible {
    /// Non-explosive breakable structure (masonry block, pillar, arch keystone, crate).
    pub const fn structure(recipe_id: u16, break_impulse: f32, material_id: u32) -> Self {
        Self {
            recipe_id,
            break_impulse,
            explosive_radius: 0.0,
            explosive_power: 0.0,
            material_id,
        }
    }

    /// Explosive fuel drum that queues a delayed chain detonation when triggered by a blast.
    pub const fn barrel(
        break_impulse: f32,
        explosive_radius: f32,
        explosive_power: f32,
        material_id: u32,
    ) -> Self {
        Self {
            recipe_id: RECIPE_EXPLOSIVE_BARREL,
            break_impulse,
            explosive_radius,
            explosive_power,
            material_id,
        }
    }

    /// True if fracturing/triggering this body queues a secondary radial blast.
    #[inline]
    pub fn is_explosive(&self) -> bool {
        self.explosive_radius > 0.0 && self.explosive_power > 0.0
    }
}

/// Saved component attached to each dynamic shard spawned from a fractured [`Destructible`].
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.debris_shard")]
pub struct DebrisShard {
    pub spawn_tick: u64,
    pub material_id: u32,
    pub half: Vec3,
}

/// Saved record of a live explosion driving Tier B plumes, shockwaves, flash lamps, and trauma.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.active_blast")]
pub struct ActiveBlast {
    pub origin: Vec3,
    pub radius: f32,
    pub power: f32,
    pub start_tick: u64,
    pub duration_ticks: u32,
    pub seed: u32,
}

/// Saved record of a delayed chain-reaction barrel detonation (`+4..=8` ticks).
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.pending_blast")]
pub struct PendingBlast {
    pub origin: Vec3,
    pub radius: f32,
    pub power: f32,
    pub queued_tick: u64,
    pub trigger_tick: u64,
    pub seed: u32,
    pub source: Option<Entity>,
}

/// Saved persistent ground scorch decal mark left by a detonation.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.scorch_mark")]
pub struct ScorchMark {
    pub center: Vec3,
    pub radius: f32,
    pub start_tick: u64,
    pub seed: u32,
}

/// Saved resource owning all destruction state (zero process-wide globals per P12).
#[derive(Clone, Debug, PartialEq, Data)]
#[data(name = "exact.destruction.state")]
pub struct DestructionState {
    #[data(owned)]
    pub active_blasts: Vec<ActiveBlast>,
    #[data(owned)]
    pub pending_blasts: Vec<PendingBlast>,
    #[data(owned)]
    pub debris: Vec<Entity>,
    pub max_debris: u32,
    #[data(owned)]
    pub scorch_marks: Vec<ScorchMark>,
    pub scorch_cursor: u32,
}

impl Default for DestructionState {
    fn default() -> Self {
        Self::with_max_debris(DEFAULT_MAX_DEBRIS)
    }
}

impl DestructionState {
    /// Creates destruction state with a custom FIFO debris entity cap.
    pub fn with_max_debris(max_debris: usize) -> Self {
        Self {
            active_blasts: Vec::new(),
            pending_blasts: Vec::new(),
            debris: Vec::new(),
            max_debris: max_debris.min(u32::MAX as usize) as u32,
            scorch_marks: Vec::new(),
            scorch_cursor: 0,
        }
    }

    /// Configured maximum number of live dynamic [`DebrisShard`] bodies.
    #[inline]
    pub fn max_debris(&self) -> usize {
        self.max_debris as usize
    }

    /// Records a new [`ActiveBlast`], evicting the oldest if at [`MAX_ACTIVE_BLASTS`].
    pub fn push_active_blast(&mut self, blast: ActiveBlast) {
        if self.active_blasts.len() >= MAX_ACTIVE_BLASTS {
            self.active_blasts.remove(0);
        }
        self.active_blasts.push(blast);
    }

    /// Records a ground [`ScorchMark`] into the [`MAX_SCORCH`] ring buffer.
    pub fn push_scorch_mark(&mut self, mark: ScorchMark) {
        if self.scorch_marks.len() < MAX_SCORCH {
            self.scorch_marks.push(mark);
        } else {
            let slot = (self.scorch_cursor as usize) % MAX_SCORCH;
            self.scorch_marks[slot] = mark;
        }
        self.scorch_cursor = self.scorch_cursor.wrapping_add(1);
    }

    /// True if `entity` already has a pending barrel fuse queued.
    pub fn is_barrel_primed(&self, entity: Entity) -> bool {
        self.pending_blasts.iter().any(|p| p.source == Some(entity))
    }

    /// Enqueues a [`PendingBlast`] if capacity (`MAX_PENDING_BLASTS`) allows.
    pub fn push_pending_blast(&mut self, pending: PendingBlast) -> bool {
        if self.pending_blasts.len() >= MAX_PENDING_BLASTS {
            return false;
        }
        self.pending_blasts.push(pending);
        true
    }
}

/// Summary returned by [`detonate`] and [`step_destruction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlastOutcome {
    pub fractured_count: u32,
    pub spawned_shards: u32,
    pub impulses_applied: u32,
    pub barrels_primed: u32,
    pub evicted_debris: u32,
}

impl BlastOutcome {
    fn accumulate(&mut self, other: Self) {
        self.fractured_count = self.fractured_count.saturating_add(other.fractured_count);
        self.spawned_shards = self.spawned_shards.saturating_add(other.spawned_shards);
        self.impulses_applied = self.impulses_applied.saturating_add(other.impulses_applied);
        self.barrels_primed = self.barrels_primed.saturating_add(other.barrels_primed);
        self.evicted_debris = self.evicted_debris.saturating_add(other.evicted_debris);
    }
}

/// Smooth monotonic quadratic blast falloff `(1 - d / R)^2` in `[0, 1]`, strictly `0` at `d >= R`.
#[inline]
pub fn blast_falloff(distance: f32, radius: f32) -> f32 {
    if !distance.is_finite() || !radius.is_finite() || radius <= 0.0 || distance >= radius {
        return 0.0;
    }
    let d = distance.max(0.0);
    let t = 1.0 - d / radius;
    t * t
}

/// Radial blast impulse magnitude `power * (1 - d / R)^2`, strictly `0` outside `radius`.
#[inline]
pub fn blast_impulse_magnitude(distance: f32, radius: f32, power: f32) -> f32 {
    if !power.is_finite() || power <= 0.0 {
        return 0.0;
    }
    power * blast_falloff(distance, radius)
}

/// Progress in `[0.0, 1.0]` along a pending chain-reaction barrel fuse so barrels pulse
/// white-orange right before blowing.
#[inline]
pub fn fuse_progress(pending: &PendingBlast, tick: u64, phase: f32) -> f32 {
    let total = pending
        .trigger_tick
        .saturating_sub(pending.queued_tick)
        .max(1) as f32;
    let p = clamp_f32(phase, 0.0, 1.0);
    let elapsed = (tick as i64 - pending.queued_tick as i64) as f32 + p;
    clamp_f32(elapsed / total, 0.0, 1.0)
}

/// Fuse progress in `[0.0, 1.0]` for a specific primed barrel entity, if any.
pub fn entity_fuse_progress(
    state: &DestructionState,
    entity: Entity,
    tick: u64,
    phase: f32,
) -> Option<f32> {
    state
        .pending_blasts
        .iter()
        .find(|p| p.source == Some(entity))
        .map(|pending| fuse_progress(pending, tick, phase))
}

/// Presentation camera trauma accumulator in `[0.0, 1.0]` assuming 60 Hz ticks.
#[inline]
pub fn camera_trauma(state: &DestructionState, tick: u64, phase: f32) -> f32 {
    camera_trauma_hz(state, tick, phase, 60.0)
}

/// Presentation camera trauma accumulator in `[0.0, 1.0]` at a given simulation tick rate.
pub fn camera_trauma_hz(state: &DestructionState, tick: u64, phase: f32, tick_hz: f32) -> f32 {
    let hz = tick_hz.max(1.0);
    let p = clamp_f32(phase, 0.0, 1.0);
    let mut total = 0.0f32;
    for blast in &state.active_blasts {
        let elapsed_ticks = (tick as i64 - blast.start_tick as i64) as f32 + p;
        if elapsed_ticks < 0.0 {
            continue;
        }
        let age_s = elapsed_ticks / hz;
        if age_s > 2.5 {
            continue;
        }
        let weight = clamp_f32(blast.power / 120.0, 0.25, 1.0);
        total += weight * exp(-age_s * 4.5);
    }
    clamp_f32(total, 0.0, 1.0)
}

/// Warm transient flash light `(linear_rgb, intensity_cd, range_m)` for `exact_game_3d::Lamp`,
/// decaying exponentially from `80,000 cd` over `0.35 s` (LLP 1208.007 §4).
pub fn blast_flash_light(
    blast: &ActiveBlast,
    tick: u64,
    phase: f32,
    tick_hz: f32,
) -> Option<([f32; 3], f32, f32)> {
    let hz = tick_hz.max(1.0);
    let p = clamp_f32(phase, 0.0, 1.0);
    let elapsed_ticks = (tick as i64 - blast.start_tick as i64) as f32 + p;
    if elapsed_ticks < 0.0 {
        return None;
    }
    let age_s = elapsed_ticks / hz;
    if age_s >= 0.45 {
        return None;
    }
    let decay = exp(-age_s / 0.11);
    let intensity = 80_000.0 * clamp_f32(blast.power / 100.0, 0.4, 1.8) * decay;
    if intensity < 50.0 {
        return None;
    }
    let range = (blast.radius * 2.5).max(4.0);
    Some(([1.0, 0.62, 0.22], intensity, range))
}

#[inline]
fn entity_sort_key(e: Entity) -> u64 {
    ((e.index as u64) << 32) | (e.generation as u64)
}

fn box_mass_props(mass: f32, half: Vec3) -> MassProps3D {
    let m = mass.max(1e-3);
    let inv_mass = 1.0 / m;
    let hx2 = half.x * half.x;
    let hy2 = half.y * half.y;
    let hz2 = half.z * half.z;
    let i_xx = (m * (hy2 + hz2) / 3.0).max(1e-5);
    let i_yy = (m * (hx2 + hz2) / 3.0).max(1e-5);
    let i_zz = (m * (hx2 + hy2) / 3.0).max(1e-5);
    MassProps3D {
        local_centre: [0.0, 0.0, 0.0],
        inv_mass,
        inv_inertia: [1.0 / i_xx, 1.0 / i_yy, 1.0 / i_zz, 0.0, 0.0, 0.0],
    }
}

fn blast_impulse_vec(
    origin: Vec3,
    target: Vec3,
    radius: f32,
    power: f32,
    scale: f32,
    seed: u32,
    salt: u32,
) -> (Vec3, Vec3) {
    let delta = target - origin;
    let dist = sqrt(delta.dot(delta));
    let falloff = blast_falloff(dist, radius);
    let mag = power * falloff * scale;
    if mag <= 0.0 || !mag.is_finite() {
        return (Vec3::ZERO, target);
    }
    let radial = if dist > 1e-4 {
        delta / dist
    } else {
        let rx = hash_signed(seed, salt, 1);
        let rz = hash_signed(seed, salt, 2);
        Vec3::new(rx, 1.0, rz).normalize_or_zero()
    };
    let lift = 0.35 + 0.25 * falloff;
    let dir = Vec3::new(radial.x, radial.y + lift, radial.z).normalize_or_zero();
    let lever = Vec3::new(
        hash_signed(seed, salt, 3) * 0.28,
        hash_signed(seed, salt, 4) * 0.28,
        hash_signed(seed, salt, 5) * 0.28,
    );
    (dir * mag, target + lever)
}

fn ensure_state(world: &mut World) {
    if world.try_resource::<DestructionState>().is_none() {
        world.insert_resource(DestructionState::default());
    }
}

fn evict_debris_for(world: &mut World, needed: usize) -> u32 {
    let to_remove = {
        let mut state = world.resource_mut::<DestructionState>();
        state.debris.retain(|&e| world.alive(e));
        let cap = state.max_debris();
        let mut list = Vec::new();
        while state.debris.len().saturating_add(needed) > cap && !state.debris.is_empty() {
            list.push(state.debris.remove(0));
        }
        list
    };
    let mut evicted = 0u32;
    for entity in to_remove {
        if world.alive(entity) && remove_body(world, entity).is_ok() {
            evicted = evicted.saturating_add(1);
        }
    }
    evicted
}

struct Candidate {
    entity: Entity,
    pose: Pose,
    motion_kind: u8,
    destructible: Option<Destructible>,
}

/// Fallible detonation returning an error if a triggered [`FractureRecipe`] violates mass
/// conservation or has invalid geometry.
pub fn try_detonate(
    world: &mut World,
    recipes: &FractureTable,
    origin: Vec3,
    radius: f32,
    power: f32,
    tick: u64,
    seed: u32,
) -> Result<BlastOutcome, &'static str> {
    detonate_inner(world, recipes, origin, radius, power, tick, seed, None, &[])
}

/// Executes a deterministic radial detonation at `origin`, fracturing [`Destructible`] bodies,
/// priming explosive barrels for delayed chain detonations, enforcing the FIFO debris cap,
/// and applying radial + off-center impulses in strict sorted [`Entity`] order.
///
/// # Panics
/// Panics if a matched [`FractureRecipe`] fails validation (e.g., violates mass conservation).
pub fn detonate(
    world: &mut World,
    recipes: &FractureTable,
    origin: Vec3,
    radius: f32,
    power: f32,
    tick: u64,
    seed: u32,
) -> BlastOutcome {
    detonate_inner(world, recipes, origin, radius, power, tick, seed, None, &[])
        .expect("fracture recipe validation")
}

#[allow(clippy::too_many_arguments)]
fn detonate_inner(
    world: &mut World,
    recipes: &FractureTable,
    origin: Vec3,
    radius: f32,
    power: f32,
    tick: u64,
    seed: u32,
    source_barrel: Option<Entity>,
    due_sources: &[Entity],
) -> Result<BlastOutcome, &'static str> {
    if !origin.x.is_finite()
        || !origin.y.is_finite()
        || !origin.z.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
        || !power.is_finite()
        || power <= 0.0
    {
        return Err("blast parameters must be finite and positive");
    }
    ensure_state(world);

    let mut candidates = Vec::new();
    for (entity, (transform, rigid)) in world.query::<(&Transform, &RigidBody3D)>().iter() {
        let destructible = world.get::<Destructible>(entity).map(|d| *d);
        candidates.push(Candidate {
            entity,
            pose: transform.0,
            motion_kind: rigid.motion_kind,
            destructible,
        });
    }
    shared_sort_by_key(&mut candidates, |c| entity_sort_key(c.entity));

    let mut outcome = BlastOutcome::default();

    for cand in candidates {
        if !world.alive(cand.entity) {
            continue;
        }
        let is_self_barrel = source_barrel == Some(cand.entity);
        let delta = cand.pose.translation - origin;
        let dist = sqrt(delta.dot(delta));
        if !is_self_barrel && dist >= radius {
            continue;
        }
        let impulse_mag = blast_impulse_magnitude(dist, radius, power);

        if let Some(dest) = cand.destructible {
            let triggered = is_self_barrel || impulse_mag >= dest.break_impulse;
            if triggered {
                // Explosive barrel caught in another blast queues a 4..=8 tick chain detonation.
                if dest.is_explosive() && !is_self_barrel {
                    let already_primed = due_sources.contains(&cand.entity)
                        || world
                            .resource::<DestructionState>()
                            .is_barrel_primed(cand.entity);
                    if !already_primed {
                        let h = hash_combine(seed, cand.entity.index);
                        let delay = 4u64 + u64::from(h % 5);
                        let chain_seed = hash_combine(h, tick as u32);
                        let pending = PendingBlast {
                            origin: cand.pose.translation,
                            radius: dest.explosive_radius,
                            power: dest.explosive_power,
                            queued_tick: tick,
                            trigger_tick: tick.saturating_add(delay),
                            seed: chain_seed,
                            source: Some(cand.entity),
                        };
                        let queued = world
                            .resource_mut::<DestructionState>()
                            .push_pending_blast(pending);
                        if queued {
                            outcome.barrels_primed = outcome.barrels_primed.saturating_add(1);
                        }
                    }
                    // Give the primed barrel a visible jolt while its fuse burns.
                    if cand.motion_kind == MotionKind::DYNAMIC {
                        let (imp, pt) = blast_impulse_vec(
                            origin,
                            cand.pose.translation,
                            radius,
                            power,
                            0.35,
                            seed,
                            cand.entity.index,
                        );
                        if imp != Vec3::ZERO
                            && apply_impulse(world, cand.entity, imp, Some(pt)).is_ok()
                        {
                            outcome.impulses_applied = outcome.impulses_applied.saturating_add(1);
                        }
                    }
                    continue;
                }

                // Non-explosive destructible (or firing barrel itself): fracture now.
                let recipe = recipes
                    .get(dest.recipe_id)
                    .ok_or("unknown fracture recipe id")?;
                recipe.validate()?;

                let intact_vel = world
                    .get::<Velocity3D>(cand.entity)
                    .map(|v| *v)
                    .unwrap_or_default();
                let intact_mass_props = world
                    .get::<MassProps3D>(cand.entity)
                    .map(|m| *m)
                    .unwrap_or_default();
                let intact_mat = body_parts(world, cand.entity)
                    .next()
                    .and_then(|part| world.get::<Material>(part).map(|m| *m));

                let intact_mass =
                    if intact_mass_props.inv_mass > 0.0 && intact_mass_props.inv_mass.is_finite() {
                        1.0 / intact_mass_props.inv_mass
                    } else {
                        let mut vol = 0.0f32;
                        for s in &recipe.shards {
                            vol += 8.0 * s.half.x * s.half.y * s.half.z;
                        }
                        (vol * 200.0).max(1.0)
                    };

                // Remove intact rigid body BEFORE spawning shards (LLP 1208.007 §1).
                remove_body(world, cand.entity).map_err(|_| "failed to remove intact body")?;
                outcome.fractured_count = outcome.fractured_count.saturating_add(1);

                let max_debris = world.resource::<DestructionState>().max_debris();
                let spawn_limit = recipe.shards.len().min(max_debris);
                if spawn_limit == 0 {
                    continue;
                }
                let evicted = evict_debris_for(world, spawn_limit);
                outcome.evicted_debris = outcome.evicted_debris.saturating_add(evicted);

                let v_lin = Vec3::new(
                    intact_vel.linear[0],
                    intact_vel.linear[1],
                    intact_vel.linear[2],
                );
                let v_ang = Vec3::new(
                    intact_vel.angular[0],
                    intact_vel.angular[1],
                    intact_vel.angular[2],
                );
                let mat = intact_mat.unwrap_or(Material {
                    friction: recipe.friction,
                    restitution: recipe.restitution,
                });

                let mut spawned_list = Vec::with_capacity(spawn_limit);
                for (idx, spec) in recipe.shards.iter().take(spawn_limit).enumerate() {
                    let idx_u32 = idx as u32;
                    let world_offset = cand.pose.rotation.rotate(spec.offset);
                    let shard_pos = cand.pose.translation + world_offset;
                    let shard_pose = Pose {
                        translation: shard_pos,
                        rotation: cand.pose.rotation,
                        scale: Vec3::ONE,
                    };

                    let shard_mass = intact_mass * spec.mass_share;
                    let shard_salt = hash_combine(cand.entity.index, idx_u32);
                    let scatter_dir = Vec3::new(
                        hash_signed(seed, shard_salt, 10),
                        0.45 + hash_unit(seed, shard_salt, 11) * 0.85,
                        hash_signed(seed, shard_salt, 12),
                    )
                    .normalize_or_zero();
                    let scatter_speed = 0.8 + hash_unit(seed, shard_salt, 13) * 1.4;
                    let inherited_lin =
                        v_lin + v_ang.cross(world_offset) + scatter_dir * scatter_speed;

                    let mut def = BodyDef::new(Motion::Dynamic, shard_pose);
                    def.linear_velocity = inherited_lin;
                    def.angular_velocity = v_ang;
                    def.linear_damping = recipe.linear_damping;
                    def.angular_damping = recipe.angular_damping;
                    def.material = mat;
                    def.mass = BodyMass::Explicit(box_mass_props(shard_mass, spec.half));

                    let shard_entity = spawn_body(
                        world,
                        def,
                        &[BodyShape::new(Shape::Box { half: spec.half })],
                    )
                    .map_err(|_| "failed to spawn fracture shard body")?;

                    let mat_id = if spec.material_id == INHERIT_MATERIAL {
                        dest.material_id
                    } else {
                        spec.material_id
                    };
                    world.insert(
                        shard_entity,
                        DebrisShard {
                            spawn_tick: tick,
                            material_id: mat_id,
                            half: spec.half,
                        },
                    );

                    // Scale shard impulse by mass_share with mild deterministic spread so rubble tumbles.
                    let spread = 0.85 + hash_unit(seed, shard_salt, 14) * 0.30;
                    let (imp, pt) = blast_impulse_vec(
                        origin,
                        shard_pos,
                        radius,
                        power,
                        spec.mass_share * spread,
                        seed,
                        shard_salt,
                    );
                    if imp != Vec3::ZERO
                        && apply_impulse(world, shard_entity, imp, Some(pt)).is_ok()
                    {
                        outcome.impulses_applied = outcome.impulses_applied.saturating_add(1);
                    }
                    spawned_list.push(shard_entity);
                    outcome.spawned_shards = outcome.spawned_shards.saturating_add(1);
                }

                world
                    .resource_mut::<DestructionState>()
                    .debris
                    .extend(spawned_list);
                continue;
            }
        }

        // Non-fractured dynamic bodies (surviving structures, existing debris, props) get blasted.
        if cand.motion_kind == MotionKind::DYNAMIC && impulse_mag > 0.0 {
            let (imp, pt) = blast_impulse_vec(
                origin,
                cand.pose.translation,
                radius,
                power,
                1.0,
                seed,
                cand.entity.index,
            );
            if imp != Vec3::ZERO && apply_impulse(world, cand.entity, imp, Some(pt)).is_ok() {
                outcome.impulses_applied = outcome.impulses_applied.saturating_add(1);
            }
        }
    }

    // Record ActiveBlast and persistent ScorchMark into saved DestructionState.
    {
        let mut state = world.resource_mut::<DestructionState>();
        state.push_active_blast(ActiveBlast {
            origin,
            radius,
            power,
            start_tick: tick,
            duration_ticks: DEFAULT_BLAST_DURATION_TICKS,
            seed,
        });
        state.push_scorch_mark(ScorchMark {
            center: origin,
            radius: (radius * 0.72).max(0.8),
            start_tick: tick,
            seed,
        });
    }

    Ok(outcome)
}

/// Advances saved destruction state by one simulation tick: expires completed [`ActiveBlast`]s,
/// prunes despawned debris handles, and detonates any due [`PendingBlast`] chain reactions in
/// deterministic order.
pub fn step_destruction(world: &mut World, recipes: &FractureTable, tick: u64) -> BlastOutcome {
    ensure_state(world);

    let mut due = Vec::new();
    {
        let mut state = world.resource_mut::<DestructionState>();
        state
            .active_blasts
            .retain(|b| tick < b.start_tick.saturating_add(u64::from(b.duration_ticks)));
        state.debris.retain(|&e| world.alive(e));

        let mut remaining = Vec::with_capacity(state.pending_blasts.len());
        for pending in state.pending_blasts.drain(..) {
            if pending.trigger_tick <= tick {
                due.push(pending);
            } else {
                remaining.push(pending);
            }
        }
        state.pending_blasts = remaining;
    }

    shared_sort_by_key(&mut due, |p| {
        let src = p.source.map_or(u32::MAX, |e| e.index);
        ((p.trigger_tick & 0xffff_ffff) << 32) | u64::from(src)
    });

    let due_sources: Vec<Entity> = due.iter().filter_map(|p| p.source).collect();
    let mut total = BlastOutcome::default();
    for pending in due {
        if pending.source.is_some_and(|e| !world.alive(e)) {
            continue;
        }
        let origin = pending
            .source
            .and_then(|e| world.get::<Transform>(e).map(|t| t.0.translation))
            .unwrap_or(pending.origin);
        let outcome = detonate_inner(
            world,
            recipes,
            origin,
            pending.radius,
            pending.power,
            tick,
            pending.seed,
            pending.source,
            &due_sources,
        )
        .expect("pending fracture recipe validation");
        total.accumulate(outcome);
    }
    total
}
