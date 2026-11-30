//! Seeded swept scenes through the spatial tier's interface (LLP 1188 D4).
#[path = "../../core/tests/drawn/mod.rs"]
mod drawn;

/// The spatial tier's names for what a drawn scene needs.
mod tier {
    use exact_game_core::math::{Pose, Vec3};
    use exact_game_core::{Entity, Sim, World};
    pub use exact_game_physics_3d::*;

    pub const SPATIAL: bool = true;

    pub fn still(w: &mut World) {
        w.insert_resource(Gravity3D::default());
    }

    pub fn define(motion: Motion, pose: Pose, v: [f32; 3], spin: [f32; 3]) -> BodyDef {
        let mut def = BodyDef::new(motion, pose);
        def.linear_velocity = Vec3::new(v[0], v[1], v[2]);
        def.angular_velocity = Vec3::new(spin[0], spin[1], spin[2]);
        def
    }

    /// Seal each list of triangles, three points at a time, as a mesh, in order.
    pub fn seal(w: &mut World, tables: &[Vec<[f32; 3]>]) -> Result<(), StepError> {
        let mut meshes = Vec::new();
        for table in tables {
            let mut vertices: Vec<[f32; 3]> = Vec::new();
            let mut index = |p: [f32; 3]| {
                let at = vertices
                    .iter()
                    .position(|v| *v == p)
                    .unwrap_or(vertices.len());
                if at == vertices.len() {
                    vertices.push(p);
                }
                at as u32
            };
            let triangles: Vec<[u32; 3]> = table
                .chunks(3)
                .map(|t| [index(t[0]), index(t[1]), index(t[2])])
                .collect();
            let vertices = vertices
                .iter()
                .map(|p| Vec3::new(p[0], p[1], p[2]))
                .collect();
            meshes.push(TriMesh3D::seal(vertices, triangles)?);
        }
        w.insert_resource(Shapes3D::seal(vec![], meshes)?);
        Ok(())
    }

    pub fn rates(sim: &Sim, e: Entity) -> ([f32; 3], [f32; 3]) {
        let v = sim
            .world()
            .get::<Velocity3D>(e)
            .map(|v| *v)
            .unwrap_or_default();
        (v.linear, v.angular)
    }

    pub fn mass(w: &World, e: Entity) -> (f32, [f32; 6]) {
        let m = mass_properties_of(w, e).unwrap();
        (m.mass, m.inertia)
    }
}
