use crate::*;
use exact_game_core::{components, engine::EngineKey, Capability};

components! {
    saved: [Material, ShapeRef, KinematicTarget],
    resources: [Limits, PhysicsConfig, RebuildState, SolverDiagnostics, PublishedContacts, Impacts, TouchingSet, BaselineTouchingSet],
}

mod planar {
    use super::*;
    components! {
        engine_saved: [RigidBody2D, Velocity2D, Forces2D, MassProps2D, Joint2D, JointImpulse2D],
        resources: [Gravity2D, ManifoldMetas2D, ManifoldImpulses2D],
    }
}

mod spatial {
    use super::*;
    components! {
        engine_saved: [RigidBody3D, Velocity3D, Forces3D, MassProps3D, Joint3D, JointImpulse3D],
        resources: [Gravity3D, ManifoldMetas3D, ManifoldImpulses3D],
    }
}

fn common(r: Registration) -> Registration {
    r.list(list())
        .paged::<TouchingSet>()
        .paged::<BaselineTouchingSet>()
}

/// Install the planar schema with its per-world solver constructor.
pub fn register_2d(r: Registration, make: fn(EngineKey) -> Box<dyn Capability>) -> Registration {
    common(r)
        .capability(Some(planar::list()), make)
        .paged::<ManifoldMetas2D>()
        .paged::<ManifoldImpulses2D>()
}

/// Install the spatial schema with its per-world solver constructor.
pub fn register_3d(r: Registration, make: fn(EngineKey) -> Box<dyn Capability>) -> Registration {
    common(r)
        .capability(Some(spatial::list()), make)
        .paged::<ManifoldMetas3D>()
        .paged::<ManifoldImpulses3D>()
}
