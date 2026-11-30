//! Seeded swept scenes through the planar tier's interface (LLP 1188 D4).
#[path = "../../core/tests/drawn/mod.rs"]
mod drawn;

/// The planar tier's names for what a drawn scene needs.
mod tier {
    use exact_game_core::math::{Pose, Vec2};
    use exact_game_core::{Entity, Sim, World};
    pub use exact_game_physics_2d::*;

    pub const SPATIAL: bool = false;

    pub fn still(w: &mut World) {
        w.insert_resource(Gravity2D::default());
    }

    pub fn define(motion: Motion, pose: Pose, v: [f32; 3], spin: [f32; 3]) -> BodyDef {
        let mut def = BodyDef::new(motion, pose);
        def.linear_velocity = Vec2::new(v[0], v[1]);
        def.angular_velocity = spin[2];
        def
    }

    /// Seal each list of points as a chain, in order.
    pub fn seal(w: &mut World, tables: &[Vec<[f32; 3]>]) -> Result<(), StepError> {
        let chains = tables
            .iter()
            .map(|t| t.iter().map(|p| Vec2::new(p[0], p[1])).collect())
            .collect();
        w.insert_resource(Shapes2D::seal(vec![], chains)?);
        Ok(())
    }

    pub fn rates(sim: &Sim, e: Entity) -> ([f32; 3], [f32; 3]) {
        let v = sim
            .world()
            .get::<Velocity2D>(e)
            .map(|v| *v)
            .unwrap_or_default();
        ([v.linear[0], v.linear[1], 0.], [0., 0., v.angular])
    }

    pub fn mass(w: &World, e: Entity) -> (f32, [f32; 6]) {
        let m = mass_properties_of(w, e).unwrap();
        (m.mass, [0., 0., m.inertia, 0., 0., 0.])
    }
}
