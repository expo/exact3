//! Lanterns placed by vertical queries on a sampled island.
#![forbid(unsafe_code)]
mod level;
mod picture;
use exact_game_core::{
    math::{Pose, Vec3},
    *,
};
use exact_game_physics_3d::{
    self as physics, BodyDef, BodyShape, Motion, Query, QueryFilter, ShapeSource, Shapes3D,
    TriMesh3D,
};
use exact_game_physics_heightfields::Heightfield;
pub use level::{Authored, Level};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Args {
    pub paused: bool,
}

const LEVEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/island.level"));
pub const IDENTITY: Identity = Identity {
    logic: data::fnv1a(b"lantern-isle.2"),
    content: data::fnv1a(LEVEL),
};

pub fn level() -> Level {
    data::decode(LEVEL).expect("baked island level")
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub enum Piece {
    Ground,
    Crate,
    Rock,
    Lantern(u8),
}

components! { saved: [Piece], resources: [Level, Args], }

pub struct LanternIsle;
pub const RADIUS: f32 = 0.2;

fn at(translation: Vec3) -> Pose {
    Pose {
        translation,
        ..Pose::IDENTITY
    }
}

fn island(seed: u64) -> TriMesh3D {
    let heights: [f32; 16] = std::array::from_fn(|i| {
        let row = (seed.wrapping_add(3 * (i / 4) as u64) % 5) as f32;
        [0., 0.5, 2., 2.][i % 4] + row * 0.125
    });
    TriMesh3D::heightfield([3, 3], [-6.; 2], [4.; 2], &heights).expect("sampled island")
}

/// The centre height of a lantern lowered from `origin` by at most twenty units.
pub fn landing(w: &World, origin: Vec3, radius: Option<f32>) -> Option<f32> {
    let ground = QueryFilter {
        layers: 1,
        ..QueryFilter::ALL
    };
    let hit = match radius {
        None => physics::ray_first(w, origin, -Vec3::Y, 20., ground).expect("island ray"),
        Some(radius) => {
            let cast = Query::Sweep {
                shape: physics::Shape::Sphere { radius }.into(),
                pose: at(origin),
                delta: -Vec3::Y * 20.,
            };
            physics::query(w, cast, ground, 1)
                .expect("lantern sweep")
                .pop()
        }
    };
    hit.map(|h| origin.y - h.distance)
}

impl Game for LanternIsle {
    type Args = Args;
    fn registration() -> Registration {
        exact_game_physics_heightfields::register(
            Registration::new()
                .list(list())
                .list(exact_game_render_core::list())
                .list(exact_game_mesh::list())
                .pause("paused"),
        )
    }
    fn setup(w: &mut World, args: &Args) {
        let level = level();
        w.insert_resource(*args);
        w.insert_resource(level);
        physics::initialize(w, Some(physics::Limits::sized(2, 1, 0)));
        {
            let mut config = w.resource_mut::<physics::PhysicsConfig>();
            // Resolve contact within the sweep tolerance and sleep during the remaining ticks.
            config.slop = 0.00001;
            config.substeps = 16;
            config.contact_hertz = 120.;
            config.quiet_ticks = 6;
        }
        w.insert_resource(Shapes3D::seal(vec![], vec![island(level.seed)]).expect("terrain table"));
        let ground = physics::spawn_body(
            w,
            BodyDef::new(Motion::Static, Pose::IDENTITY),
            &[BodyShape::new(ShapeSource::terrain(0))],
        )
        .expect("static island");
        w.insert(ground, Piece::Ground);
        w.spawn((Piece::Crate, Transform(at(level.cargo))));
        for (i, p) in level.lanterns.into_iter().enumerate() {
            let y = landing(w, Vec3::new(p.x, 10., p.z), None).expect("ground below lantern") + p.y;
            let centre = Vec3::new(p.x, y, p.z);
            w.spawn((Piece::Lantern(i as u8), Transform(at(centre))));
            w.spawn((
                Piece::Rock,
                Transform(at(centre + Vec3::new(0.65, -0.3, 0.))),
            ));
        }
        let mut centre = level.sweep;
        centre.y = landing(w, centre, Some(RADIUS)).expect("slope below lantern") + 0.75;
        let mut body = BodyDef::new(Motion::Dynamic, at(centre));
        body.gravity_scale = 0.25;
        // Zero inverse inertia keeps the settled lantern from rolling down the slope.
        body.mass = physics::BodyMass::Explicit(physics::MassProps3D {
            inv_mass: 1.,
            ..Default::default()
        });
        let mut shape = BodyShape::new(physics::Shape::Sphere { radius: RADIUS });
        shape.layers = 2;
        let lantern = physics::spawn_body(w, body, &[shape]).expect("falling lantern");
        w.insert(lantern, Piece::Lantern(3));
    }
    fn tick(w: &mut World, _: &Input, _: &Args) {
        physics::step(w).expect("island physics step");
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        picture::present(w, p);
    }
    fn view(_: &Read, v: &mut ViewTick) {
        picture::view(v);
    }
}

impl exact_game_web::WebGame for LanternIsle {
    fn identity() -> Identity {
        IDENTITY
    }
    fn inspect(sim: &Sim) -> String {
        let read = sim.world();
        let level = read.resource::<Level>();
        let mut micrometres = [0; 4];
        read.query::<(&Piece, &Transform)>()
            .for_each(|(piece, transform)| {
                if let Piece::Lantern(i) = *piece {
                    let clearance = level.lanterns.get(i as usize).map_or(0., |p| p.y);
                    let height = transform.0.translation.y - clearance;
                    micrometres[i as usize] = (height * 1_000_000.).round() as i32;
                }
            });
        format!(
            r#"{{"signUtf8":{:?},"heightsUm":{micrometres:?},"ready":true}}"#,
            level.sign.as_str().as_bytes()
        )
    }
    fn producers(r: &mut exact_game_web::Renderer) {
        picture::producers(r);
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(LanternIsle);
