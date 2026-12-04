//! Spatial rigid-body simulation under LLP 1188.
#![forbid(unsafe_code)]
// The unit tests include shared fixture files by path, some in more than one module.
#![cfg_attr(test, allow(clippy::duplicate_mod))]
#[cfg(test)]
extern crate self as exact_game_physics_3d;
use exact_game_core::{
    engine::{self, EngineKey},
    Entity, Revision, Stored, Transform, World,
};
pub use exact_game_physics_core::*;

#[derive(Clone)]
struct Grid;
impl exact_game_spatial::Grid for Grid {
    const CELL: f32 = 2.;
    const COARSE: u32 = 64;
}
type Workspace = (Derived, step::Buffers, SolverScratch);
pub struct Physics3D {
    key: EngineKey,
    state: Workspace,
    last: ToolReport,
    owed: Owed,
    reopened: bool,
    initialised: bool,
    /// Whether the world had accepted a step at the last boundary.
    accepted: bool,
    /// Whether the registration holds the rolling resistance column.
    rolling: bool,
    kernel: fn(&mut World) -> Result<StepReport, StepError>,
}
impl Physics3D {
    #[cfg(physics_profile)]
    pub fn take_profile(&mut self) -> Profile {
        std::mem::take(&mut self.state.2.profile)
    }
    /// Seed: the next steps skip the first group of their first velocity pass and
    /// keep its timer, which the phase check must refuse.
    #[cfg(physics_profile)]
    #[doc(hidden)]
    pub fn seed_skip_solver_group(&mut self) {
        self.state.2.seed_skip_group = true;
    }
}
pub fn register(reg: Registration) -> Registration {
    registered(reg, |key| Box::new(Physics3D::new(key, false)))
}
/// As [`register`], with the rolling resistance column (LLP 1188 D2), which
/// a world registered by [`register`] does not hold or save.
pub fn register_rolling(reg: Registration) -> Registration {
    registered(rolling_list(reg), |key| Box::new(Physics3D::new(key, true)))
}
fn registered(
    reg: Registration,
    make: fn(EngineKey) -> Box<dyn exact_game_core::Capability>,
) -> Registration {
    let reg = exact_game_collide::register::<Grid>(reg.list(list()));
    register_3d(reg, make, Physics3D::boundary)
}
impl Physics3D {
    fn new(key: EngineKey, rolling: bool) -> Self {
        Self {
            key,
            state: Default::default(),
            last: ToolReport::default(),
            owed: Owed::default(),
            reopened: false,
            initialised: false,
            accepted: false,
            rolling,
            kernel: step::ordinary,
        }
    }
}
tier_capability!(Physics3D);
/// Install the initial saved boundary in game setup. Games using shape references supply Shapes3D.
pub fn initialize(w: &mut World, limits: Option<Limits>) {
    w.insert_resource(Shapes3D::seal(Vec::new(), Vec::new()).expect("empty shape table"));
    w.insert_resource(limits.unwrap_or_default());
    w.insert_resource(PhysicsConfig::default());
    w.insert_resource(Gravity3D {
        acceleration: [0., -10., 0.],
    });
    w.insert_resource(ManifoldMetas3D::default());
    w.insert_resource(ManifoldImpulses3D::default());
    w.insert_resource(TouchingSet::default());
    w.insert_resource(BaselineTouchingSet::default());
    w.insert_resource(PublishedContacts::default());
    w.insert_resource(Impacts::default());
    w.insert_resource(SolverDiagnostics::default());
    w.insert_resource(RebuildState::default());
}
/// Set an engine-owned body or joint column using the spatial capability.
pub fn set<C: Stored>(w: &mut World, e: Entity, c: C) {
    let key = w.capability::<Physics3D>().key;
    engine::insert(w, &key, e, c);
}
#[derive(Default, Debug, Clone, Copy)]
pub struct StepReport {
    pub active_bodies: u64,
    pub manifolds: u64,
    pub points: u64,
    /// Contact manifolds with a point carrying support, and those points: a point
    /// qualifies when its final normal impulse is positive, so an open speculative
    /// gap counts in `manifolds` and `points` but not here.
    pub support_manifolds: u64,
    pub support_points: u64,
    pub scalar_visits: u64,
    pub changed_manifold_rows: u64,
    /// Pairs the advance budget ended before the sweep certified, accepted
    /// with their paths unchanged (LLP 1188 D4).
    pub uncertified_prescribed: u64,
}
/// What a step did that only a tool reads. None of it is saved or a function
/// of the saved state: a world loaded, forked or rolled back reports
/// differently from one that kept running, and a development build counts
/// work a release build does not. A tick holds the world, not the
/// simulation, so it cannot read this; every field of [`StepReport`] it can
/// read is a function of the saved state and the tick's inputs.
#[derive(Default, Debug, Clone, Copy)]
pub struct ToolReport {
    /// The most recent accepted step's report on this branch.
    pub report: StepReport,
    pub work: Work,
    pub indices: Indices,
    /// Impacts past `max_impacts` the step did not publish: the published
    /// list is the first `max_impacts` in canonical order (LLP 1188 D7).
    pub impacts_over_capacity: u64,
    /// The steps of the attempt that coloured rows into batches for the
    /// batched walk.
    pub batch_setups: u64,
}
/// The tools' view of the most recent accepted step.
pub fn tool_report(sim: &mut exact_game_core::Sim) -> ToolReport {
    sim.edit(|w| w.capability::<Physics3D>().last)
}
mod authored;
#[path = "../../core/src/tier_authoring.rs"]
mod authoring;
mod body;
mod tumble;
pub use authored::Inertia;
pub use authoring::{
    apply_force, apply_impulse, apply_torque, body_of, body_parts, is_asleep, mass_properties_of,
    remove_body, replace_shape, set_damping, set_motion, set_rolling_resistance, spawn_body,
    spawn_joint, BodyDef, JointDef, MassProperties,
};
use exact_game_physics_core::boundary::*;
mod broadphase;
mod ccd;
mod commit;
mod geometry;
#[path = "../../core/src/tier_inputs.rs"]
mod inputs;

#[path = "../../core/src/tier_kinematic.rs"]
mod kinematic;
pub use kinematic::{move_kinematic, step_with_pushes, KinematicMotion};
mod solver;
mod spatial_math;
pub use spatial_math::*;
#[path = "../../core/src/tier_query.rs"]
mod query_api;
mod step;
use body::*;
use broadphase::*;
use exact_game_math::{Pose, Quat, Vec3};
#[cfg(all(debug_assertions, not(doctest), not(doc)))]
pub use query_api::query_counted;
pub use query_api::{query, ray_first};
type V = Vec3;
mod tree;
use geometry::*;
pub use geometry::{ConvexHull3D, Shapes3D, TriMesh3D};
use solver::*;
pub use step::{begin_cold_rebuild, rebuilt_equals, step};
exact_game_core::components! {resources:[Shapes3D],}
fn vec3([x, y, z]: [f32; 3]) -> V {
    V::new(x, y, z)
}
fn array(v: V) -> [f32; 3] {
    [v.x, v.y, v.z].map(norm_zero)
}
fn unrotate(q: Quat, v: V) -> V {
    q.inverse().rotate(v)
}
fn valid(condition: bool, reason: &'static str) -> Result<(), StepError> {
    condition.then_some(()).ok_or(StepError::Invalid(reason))
}

#[cfg(test)]
#[path = "../tests/unit/expand.rs"]
mod expand_tests;
#[cfg(test)]
#[path = "../tests/unit/fallback.rs"]
mod fallback_tests;
#[cfg(test)]
#[path = "../tests/unit/saved_rows.rs"]
mod saved_row_tests;
#[cfg(test)]
#[path = "../tests/unit/sequences.rs"]
mod sequence_tests;

#[cfg(test)]
#[path = "../tests/unit/geometry_corpus.rs"]
mod geometry_corpus;

#[cfg(test)]
#[path = "../tests/unit/restore.rs"]
mod restore_contract;

#[cfg(test)]
#[path = "../tests/unit/work.rs"]
mod work_laws;

#[cfg(test)]
#[path = "../../core/tests/shared/candidate_shape.rs"]
mod candidate_shape;

#[cfg(test)]
#[path = "../../hulls/src/hulls.rs"]
#[allow(dead_code)]
mod added_hulls;

#[cfg(test)]
#[path = "../tests/common/query_shapes.rs"]
mod query_test_shapes;

#[cfg(all(test, debug_assertions))]
#[path = "../tests/unit/mesh_cost.rs"]
mod mesh_cost;

#[cfg(test)]
#[path = "../tests/unit/support.rs"]
mod support_tests;

#[cfg(test)]
#[path = "../tests/unit/identical.rs"]
mod identical_write_tests;

#[cfg(test)]
#[path = "../tests/unit/spin.rs"]
mod spin_tests;

#[cfg(test)]
#[path = "../tests/unit/edge.rs"]
mod edge_tests;

#[cfg(test)]
#[path = "../tests/unit/through.rs"]
mod through_tests;

#[cfg(test)]
#[path = "../tests/unit/publication.rs"]
mod publication_tests;

#[cfg(test)]
#[path = "../tests/unit/sweep_families.rs"]
mod sweep_families;

#[cfg(test)]
#[path = "../tests/unit/tunnels.rs"]
mod tunnel_tests;

#[cfg(test)]
#[path = "../../core/tests/shared/capture.rs"]
mod capture;

/// A sealed mesh index selected by an optional terrain registration.
#[doc(hidden)]
pub mod mesh_windows;

#[path = "../../sources/src/tier.rs"]
pub mod sources;
impl sources::Kind for sources::rigid::HeightReceipt {}
impl sources::Kind for sources::Receipt {}
const SOURCE_PLANAR: bool = false;
#[path = "../../sources/src/contact_world.rs"]
mod contact_world;
#[path = "../../sources/src/hooks.rs"]
mod ground;
mod source_geometry;

#[cfg(test)]
#[path = "../tests/common/ground.rs"]
mod ground_fixture;
