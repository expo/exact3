//! The bench's directional light and uniform ambient environment in a float scene.
use super::Spin;
use exact_game_3d::{Environment, Material, MaterialId, Shape, ShapeId, Solid, Solids, Sun};
use exact_game_core::{math::Vec3, Present, Read};
use exact_game_post::Post;
use exact_game_render_core::Renderer;

pub fn present(w: &Read, p: &mut Present) {
    p.each::<Spin>(w, |_, _, out| {
        out.look(Solid::new(ShapeId(0), MaterialId(0)));
    });
    p.global(|out| {
        out.instance("sun").look(Sun::new(
            Vec3::new(-0.38, -0.77, -0.51),
            std::f32::consts::PI,
        ));
        let ambient = [0.35, 0.38, 0.45];
        let mut env = Environment::day();
        env.zenith = ambient;
        env.horizon = ambient;
        env.ground = ambient;
        env.ambient = 1.0;
        env.sun_disc = 0.0;
        env.fog.density = 0.0;
        out.instance("environment").look(env);
    });
}

pub fn producers(renderer: &mut Renderer, side: f32) {
    let mut solids = Solids::new();
    solids.shape(Shape::cuboid(Vec3::splat(side * 0.5)));
    solids.material(Material::new([1.; 3]).roughness(0.6));
    renderer.add(solids);
    renderer.add(Post::builtins().lit());
}
