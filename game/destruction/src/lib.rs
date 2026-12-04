//! Showstopper III (`exact-game-destruction`): deterministic pre-fractured rigid-body
//! destruction, 6-way directional lit blast plumes, screen-space shockwave refraction,
//! and projected ground scorch decals (LLP 1208.007).
#![forbid(unsafe_code)]

mod blast;
mod decals;
mod plumes;
mod shockwave;
mod text;

pub use blast::{
    blast_falloff, blast_flash_light, blast_impulse_magnitude, camera_trauma, camera_trauma_hz,
    detonate, entity_fuse_progress, fuse_progress, step_destruction, try_detonate, ActiveBlast,
    BlastOutcome, DebrisShard, Destructible, DestructionState, FractureRecipe, FractureTable,
    PendingBlast, ScorchMark, ShardSpec, DEFAULT_BLAST_DURATION_TICKS, DEFAULT_MAX_DEBRIS,
    INHERIT_MATERIAL, MASS_CONSERVATION_EPS, MAX_ACTIVE_BLASTS, MAX_PENDING_BLASTS, MAX_SCORCH,
    RECIPE_ARCH_KEYSTONE, RECIPE_EXPLOSIVE_BARREL, RECIPE_MASONRY_BLOCK, RECIPE_TOWER_PILLAR,
    RECIPE_WOODEN_CRATE,
};
pub use decals::{ScorchDecal, ScorchDecalRenderer};
pub use plumes::{BlastPlume, BlastPlumeRenderer, PlumeLighting, MAX_PUFFS};
pub use shockwave::{ShockwaveDistort, SHOCKWAVE_DURATION_SECS};

use exact_game_core::{components, World};

components! {
    saved: [Destructible, DebrisShard],
    resources: [DestructionState],
    looks: [BlastPlume, PlumeLighting, ScorchDecal, ShockwaveDistort],
}

/// Installs the initial saved [`DestructionState`] resource in game setup.
pub fn initialize(w: &mut World, max_debris: Option<usize>) {
    let state = match max_debris {
        Some(cap) => DestructionState::with_max_debris(cap),
        None => DestructionState::default(),
    };
    w.insert_resource(state);
}
