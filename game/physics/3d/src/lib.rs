//! Spatial rigid-body simulation under LLP 1188.
#![forbid(unsafe_code)]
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
    last: StepReport,
    owed: Owed,
    reopened: bool,
    initialised: bool,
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
    /// Work counters for the most recent accepted step on this branch.
    pub fn last_report(&self) -> StepReport {
        self.last
    }
}
pub fn register(reg: Registration) -> Registration {
    let reg = exact_game_collide::register::<Grid>(reg.list(list()));
    register_3d(
        reg,
        |key| {
            Box::new(Physics3D {
                key,
                last: StepReport::default(),
                state: Default::default(),
                owed: Owed::default(),
                reopened: false,
                initialised: false,
            })
        },
        Physics3D::boundary,
    )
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
    if let Some(joint) = (&c as &dyn std::any::Any).downcast_ref::<Joint3D>() {
        if w.get::<Joint3D>(e).is_some_and(|old| *old != *joint) {
            engine::remove::<JointImpulse3D>(w, &key, e);
        }
    }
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
    pub work: Work,
    /// How this step obtained its derived indices.
    pub indices: Indices,
}
mod authored;
#[path = "../../core/src/tier_authoring.rs"]
mod authoring;
mod body;
pub use authoring::{
    apply_force, apply_impulse, apply_torque, body_parts, remove_body, replace_shape, set_motion,
    spawn_body, BodyDef,
};
use exact_game_physics_core::boundary::*;
mod broadphase;
mod ccd;
mod commit;
mod geometry;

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
