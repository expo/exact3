//! Deterministic XPBD cloth, ropes, and volume-preserving soft bodies (LLP 1208.008 & 1183.008.020).
//!
//! `SoftWorld` stores each soft body in its own isolated copy-on-write 64-row slab page inside a
//! `PagedVec`, steps active bodies in sorted body order with pure `f32` arithmetic (`4` substeps per
//! tick), skips sleeping bodies with zero page copies after `30` consecutive quiet ticks, and
//! presents through `SoftRenderer` using 120 Hz vertex pulling into a per-view `frame_buffer`.

#![forbid(unsafe_code)]

pub mod cuts;
pub mod renderer;
pub mod solver;
pub mod world;

use exact_game_core::{components, Registration};

pub use cuts::{
    build_banner, build_jelly, build_rope, orient_tet, tet_signed_six_volume, BannerSpec,
    DistanceConstraint, EdgeKind, JellySpec, RopeSpec, SoftKind, SoftTopology, SoftTriangle,
    TetConstraint,
};
pub use renderer::{SoftLighting, SoftRenderer, SoftSceneLook, MAX_VERTICES};
pub use solver::{step, step_world, wind_at, wind_peak_speed, QUIET_TICKS_TO_SLEEP, SUBSTEPS};
#[doc(hidden)]
pub use world::SoftSeed;
#[cfg(debug_assertions)]
pub use world::SoftWork;
pub use world::{
    SlabRun, SoftBodyEntry, SoftBodyHeader, SoftBodyId, SoftBodySlab, SoftParticle, SoftPin,
    SoftWorld, SoftWorldState, StaticBox, StaticSphere, WindState, SLAB_ROWS,
};

components! {
    resources: [SoftWorld],
    looks: [SoftSceneLook, SoftLighting],
}

/// Registers `exact-game-soft` resource and look components together with paged storage ops.
pub fn register(registration: Registration) -> Registration {
    registration.list(list()).paged::<SoftWorld>()
}
