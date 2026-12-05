//! Cairn: a spatial game on the rigid-body physics. Three stones stand on a
//! plinth at the far end of a walled yard: a slab of two boxes, a boulder sealed
//! as a convex hull, and a cap. The player turns a launcher and throws up to
//! three balls past the thin posts of a gate. Each ball is swept, so the step
//! reports its impacts, which count strikes; at the throw's speed a ball moves a
//! tenth of a metre a substep, so a post would stop it unswept as well
//! (`tests/scenarios.rs`). The run is won when no stone is left on the plinth, and
//! lost when the balls are spent and everything has come to rest with a stone
//! still on it.
#![forbid(unsafe_code)]

mod view;

use exact_game_core::math::{sin_cos, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_physics_3d::{
    self as physics, BodyDef, BodyShape, ConvexHull3D, Motion, Query, QueryFilter, ShapeSource,
    Shapes3D, TriMesh3D,
};
use exact_game_physics_hulls::AddedHulls;
use exact_game_web::{Renderer, WebGame};

pub use view::{producers, PICTURE};

/// Balls a run has.
pub const BALLS: u8 = 3;
pub const BALL_RADIUS: f32 = 0.22;
/// The throw: speed along the aim, and the loft added upward.
pub const SPEED: f32 = 24.0;
pub const LOFT: f32 = 5.5;
/// Where balls leave from, and how far the launcher turns each way.
pub const LAUNCHER: Vec3 = Vec3::new(0., 0.6, 9.);
pub const TURN: f32 = 0.012;
pub const MAX_YAW: f32 = 0.4;
/// Ticks between throws.
pub const COOLDOWN: u16 = 40;
/// The plinth's centre and half extents; its top is where the stones stand.
pub const PLINTH: Vec3 = Vec3::new(0., 0.75, -4.);
pub const PLINTH_HALF: Vec3 = Vec3::new(1.2, 0.75, 1.2);
/// The gate's two thin posts, either side of the line to the plinth.
pub const POST_X: f32 = 1.1;
pub const POST_Z: f32 = 3.;
pub const POST_HALF: Vec3 = Vec3::new(0.04, 1.2, 0.04);
/// The centre of the yard's east wall, the side the camera looks from; no other part of
/// the yard lies east of x = 5.
pub const EAST_WALL_X: f32 = 5.5;
/// Collision layers.
pub const LEVEL: u32 = 1;
pub const STONE: u32 = 2;
pub const BALL: u32 = 4;

/// A retained mutation that an acceptance check must refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Seeded {
    #[default]
    None,
    /// Balls are thrown without the sweep, at their full speed.
    Unswept,
    /// The plinth's overlap ignores the stones' layer, so the run is won at once.
    PlinthUnwatched,
    /// Every stone's pose is written back unchanged each tick.
    RewritesResting,
    /// A load does not compute the sight again, so a loaded run draws none.
    SightNotRebuilt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Args {
    pub paused: bool,
    pub seeded: Seeded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Phase {
    Throwing,
    Won,
    /// The balls are spent and a stone rests on the plinth.
    Spent,
}

/// What a body of the game is, beside its physics rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum Piece {
    Stone(u8),
    Ball(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Cairn {
    pub phase: Phase,
    pub yaw: f32,
    pub thrown: u8,
    pub cooldown: u16,
    /// Stones whose bodies overlap the space above the plinth at the last tick.
    pub standing: u8,
    /// The yard's static body, which carries the sight.
    pub yard: Entity,
    /// Impacts the sweep found for balls above the strike's impulse.
    pub strikes: u16,
    pub ended_at: Option<Tick>,
}

/// The level sight: where a ball rolled level from the launcher along the aim would
/// first touch a wall, a post, a stone or another ball, while the run is being
/// played. It is not where a throw lands, which rises and falls. Only presentation
/// reads it, so it is derived: on the yard's body, neither saved nor hashed, and
/// computed again at a load.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sight(pub Option<Vec3>);

components! {
    saved: [Piece],
    derived: [Sight],
    resources: [Cairn, Args],
}

impl Rebuild for Sight {
    const READS: &'static [u64] = &[Cairn::ID, Args::ID, Transform::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        if w.resource::<Args>().seeded != Seeded::SightNotRebuilt {
            put_sight(w);
        }
    }
}

/// Writes the sight on the yard's body, from the run and the world as they stand.
fn put_sight(w: &mut World) {
    let run = *w.resource::<Cairn>();
    let point = (run.phase == Phase::Throwing)
        .then(|| sight(w, run.yaw))
        .flatten();
    if w.get::<Sight>(run.yard).is_none_or(|old| old.0 != point) {
        w.insert(run.yard, Sight(point));
    }
}

pub fn limits() -> physics::Limits {
    physics::Limits {
        max_entity_slots: 128,
        max_bodies: 32,
        max_colliders: 48,
        max_active_pairs: 512,
        max_manifolds: 512,
        max_touching_pairs: 512,
        max_constraint_rows: 8192,
        max_scratch_bytes: 4 << 20,
        max_map_row_slots: 1024,
        // The default is none, and a swept ball's first impact would refuse the
        // step. A swept ball resting against a wall reports an impact each substep,
        // so one tick of this yard has needed 65; more refuses the whole step.
        max_impacts: 1024,
        ..Default::default()
    }
}

pub fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    }
}

fn boxed(half: Vec3) -> physics::Shape {
    physics::Shape::Box { half }
}

fn part(source: impl Into<ShapeSource>, pose: Pose, layers: u32) -> BodyShape {
    BodyShape {
        pose,
        layers,
        touches: LEVEL | STONE | BALL,
        ..BodyShape::new(source)
    }
}

/// The boulder's points: an irregular squat solid with a flat top, sealed as their hull.
fn boulder() -> ConvexHull3D {
    let p = Vec3::new;
    let points = vec![
        p(-0.45, -0.3, -0.35),
        p(0.4, -0.3, -0.4),
        p(0.5, -0.3, 0.3),
        p(-0.35, -0.3, 0.45),
        p(-0.3, 0.3, -0.25),
        p(0.3, 0.3, -0.3),
        p(0.35, 0.3, 0.25),
        p(-0.25, 0.3, 0.3),
    ];
    ConvexHull3D::from_points(points).expect("the boulder's hull")
}

/// The scree behind the plinth: a static triangle mesh sloping down to the back wall.
fn scree() -> TriMesh3D {
    let p = Vec3::new;
    let vertices = vec![
        p(-4., 0., -5.2),
        p(4., 0., -5.2),
        p(-4., 1.2, -9.),
        p(4., 1.2, -9.),
    ];
    TriMesh3D::seal(vertices, vec![[0, 1, 3], [0, 3, 2]]).expect("the scree")
}

/// The yard: one static body of several boxes (floor, plinth, back, side and
/// front walls, the gate's posts) and the scree's mesh.
fn level(w: &mut World) -> Entity {
    let shapes = [
        (at(0., -0.5, 0.), Vec3::new(5., 0.5, 11.)),
        (
            Pose {
                translation: PLINTH,
                ..Pose::IDENTITY
            },
            PLINTH_HALF,
        ),
        (at(0., 1.5, -9.5), Vec3::new(5., 1.5, 0.5)),
        (at(-5.5, 1.5, 0.), Vec3::new(0.5, 1.5, 11.)),
        (at(EAST_WALL_X, 1.5, 0.), Vec3::new(0.5, 1.5, 11.)),
        (at(0., 0.5, 11.5), Vec3::new(5., 0.5, 0.5)),
        (at(-POST_X, POST_HALF.y, POST_Z), POST_HALF),
        (at(POST_X, POST_HALF.y, POST_Z), POST_HALF),
    ]
    .map(|(pose, half)| part(boxed(half), pose, LEVEL));
    let def = BodyDef::new(Motion::Static, Pose::IDENTITY);
    let yard = physics::spawn_body(w, def, &shapes).expect("the yard");
    let def = BodyDef::new(Motion::Static, Pose::IDENTITY);
    physics::spawn_body(
        w,
        def,
        &[part(ShapeSource::terrain(0), Pose::IDENTITY, LEVEL)],
    )
    .expect("the scree");
    yard
}

/// The three stones, stacked on the plinth from the bottom: the slab, a compound
/// of a long box and a short one across it; the boulder; and a cap.
fn stones(w: &mut World) {
    let top = PLINTH.y + PLINTH_HALF.y;
    let across = Pose {
        translation: Vec3::new(0., 0.25, 0.),
        rotation: Quat::from_axis_angle(Vec3::Y, core::f32::consts::FRAC_PI_2),
        ..Pose::IDENTITY
    };
    let slab = [
        part(boxed(Vec3::new(0.7, 0.12, 0.35)), Pose::IDENTITY, STONE),
        part(boxed(Vec3::new(0.6, 0.13, 0.3)), across, STONE),
    ];
    let bodies: [(Pose, Vec<BodyShape>); 3] = [
        (at(0., top + 0.13, PLINTH.z), slab.to_vec()),
        (
            at(0., top + 0.38 + 0.31, PLINTH.z),
            vec![part(ShapeSource::convex(0), Pose::IDENTITY, STONE)],
        ),
        (
            at(0.05, top + 0.38 + 0.73 + 0.2, PLINTH.z),
            vec![part(
                boxed(Vec3::new(0.25, 0.2, 0.25)),
                Pose::IDENTITY,
                STONE,
            )],
        ),
    ];
    for (i, (pose, shapes)) in bodies.into_iter().enumerate() {
        let mut def = BodyDef::new(Motion::Dynamic, pose);
        def.material.friction = 0.8;
        let e = physics::spawn_body(w, def, &shapes).expect("a stone");
        w.insert(e, Piece::Stone(i as u8));
    }
}

/// The aim's unit direction and a throw's velocity at `yaw`.
pub fn aim(yaw: f32) -> (Vec3, Vec3) {
    let (s, c) = sin_cos(yaw);
    let direction = Vec3::new(s, 0., -c);
    (direction, direction * SPEED + Vec3::Y * LOFT)
}

fn throw(w: &mut World, index: u8, yaw: f32, seeded: Seeded) {
    let mut def = BodyDef::new(
        Motion::Dynamic,
        Pose {
            translation: LAUNCHER,
            ..Pose::IDENTITY
        },
    );
    def.swept = seeded != Seeded::Unswept;
    def.mass = physics::BodyMass::Density(4.);
    // Nothing resists rolling: damping its spin lets a rolling ball come to rest
    // through friction, and leaves its flight alone.
    def.angular_damping = 1.0;
    def.material.restitution = 0.2;
    let ball = physics::Shape::Sphere {
        radius: BALL_RADIUS,
    };
    let e = physics::spawn_body(w, def, &[part(ball, Pose::IDENTITY, BALL)]).expect("a ball");
    w.insert(e, Piece::Ball(index));
    // The throw is an impulse on the ball at rest: its mass times the throw's
    // velocity, the mass read back from the row its density gave.
    let inverse = w
        .get::<physics::MassProps3D>(e)
        .expect("a ball's mass")
        .inv_mass;
    physics::apply_impulse(w, e, aim(yaw).1 * (1. / inverse), None).expect("the throw");
}

/// Where a ball rolled level from the launcher at `yaw` first touches anything: the
/// point of contact of a sphere swept along the aim at the launcher's height.
fn sight(w: &World, yaw: f32) -> Option<Vec3> {
    let asked = sight_query(yaw);
    let hits =
        physics::query(w, asked.request, asked.filter, asked.budget).expect("the sight's sweep");
    hits.first().map(|hit| hit.point)
}

/// A query the game asks of the physics: the request, its filter and how many hits.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub request: Query,
    pub filter: QueryFilter,
    pub budget: usize,
}

/// What a tick asks of the physics after its step, given the run it ends with: the
/// plinth's overlap, and the level sight while the run is played. The cost check
/// counts these through the tier's counted query.
pub fn asked(run: &Cairn, seeded: Seeded) -> Vec<Asked> {
    let sight = (run.phase == Phase::Throwing).then(|| sight_query(run.yaw));
    [Some(standing_query(seeded)), sight]
        .into_iter()
        .flatten()
        .collect()
}

/// The level sight's sweep at `yaw`.
pub fn sight_query(yaw: f32) -> Asked {
    let request = Query::Sweep {
        shape: physics::Shape::Sphere {
            radius: BALL_RADIUS,
        }
        .into(),
        pose: Pose {
            translation: LAUNCHER,
            ..Pose::IDENTITY
        },
        delta: aim(yaw).0 * 20.,
    };
    let filter = QueryFilter {
        layers: LEVEL | STONE | BALL,
        include_sensors: false,
        except: None,
    };
    Asked {
        request,
        filter,
        budget: 1,
    }
}

/// The stones above the plinth: an overlap over the space on top of it.
pub fn standing(w: &World, seeded: Seeded) -> u8 {
    let asked = standing_query(seeded);
    let hits =
        physics::query(w, asked.request, asked.filter, asked.budget).expect("the plinth's overlap");
    let mut seen = [physics::EntityKey::default(); 16];
    let mut count = 0usize;
    for hit in hits {
        if !seen[..count].contains(&hit.body) && count < seen.len() {
            seen[count] = hit.body;
            count += 1;
        }
    }
    count as u8
}

/// The overlap over the space on top of the plinth.
pub fn standing_query(seeded: Seeded) -> Asked {
    let top = PLINTH.y + PLINTH_HALF.y;
    let region = Query::OverlapRegion {
        min: Vec3::new(
            PLINTH.x - PLINTH_HALF.x,
            top + 0.02,
            PLINTH.z - PLINTH_HALF.z,
        ),
        max: Vec3::new(PLINTH.x + PLINTH_HALF.x, top + 3., PLINTH.z + PLINTH_HALF.z),
    };
    let layers = if seeded == Seeded::PlinthUnwatched {
        BALL
    } else {
        STONE
    };
    let filter = QueryFilter {
        layers,
        include_sensors: false,
        except: None,
    };
    Asked {
        request: region,
        filter,
        budget: 16,
    }
}

/// The impulse, in newton seconds, above which a swept impact is a strike: a swept
/// ball resting or rolling on the floor reports small impacts with it, up to one a
/// substep (`tests/found.rs`).
pub const STRIKE: f32 = 0.5;

/// The step's swept impacts that strike with a ball, either side.
fn ball_impacts(w: &World) -> u16 {
    let ball = |key: physics::EntityKey| {
        let e = key.to_entity();
        let root = w.parent(e).unwrap_or(e);
        matches!(w.get::<Piece>(root).map(|p| *p), Some(Piece::Ball(_)))
    };
    let impacts = w.resource::<physics::Impacts>();
    impacts
        .as_slice()
        .iter()
        .filter(|i| i.impulse > STRIKE && (ball(i.low) || ball(i.high)))
        .count() as u16
}

/// Whether every body of the game sleeps.
pub fn at_rest(w: &World) -> bool {
    let mut rest = true;
    w.query::<(&Piece, &physics::Velocity3D)>()
        .for_each(|(_, v)| rest &= v.flags & physics::FLAG_ASLEEP != 0);
    rest
}

pub struct CairnGame;

impl Game for CairnGame {
    type Args = Args;

    fn registration() -> Registration {
        physics::register(
            Registration::new()
                .pause("paused")
                .list(list())
                .list(exact_game_2d::list())
                .list(exact_game_render_core::list()),
        )
    }

    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(*args);
        physics::initialize(w, Some(limits()));
        let table = Shapes3D::seal(vec![boulder()], vec![scree()]).expect("the shape table");
        w.insert_resource(table);
        let yard = level(w);
        stones(w);
        w.insert_resource(Cairn {
            phase: Phase::Throwing,
            yaw: 0.,
            thrown: 0,
            cooldown: 0,
            standing: 3,
            yard,
            strikes: 0,
            ended_at: None,
        });
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        let mut run = *w.resource::<Cairn>();
        let player = input.player(Player(0));
        if run.phase == Phase::Throwing {
            let way = f32::from(i8::from(player.held("left")) - i8::from(player.held("right")));
            // `f32::clamp`'s bound check would link float formatting into the page.
            #[allow(clippy::manual_clamp)]
            let yaw = (run.yaw - way * TURN).max(-MAX_YAW).min(MAX_YAW);
            run.yaw = yaw;
            if player.pressed("throw") && run.cooldown == 0 && run.thrown < BALLS {
                throw(w, run.thrown, run.yaw, args.seeded);
                run.thrown += 1;
                run.cooldown = COOLDOWN;
            }
        }
        run.cooldown = run.cooldown.saturating_sub(1);
        if args.seeded == Seeded::RewritesResting {
            let mut poses = Vec::new();
            w.query::<(&Piece, &Transform)>()
                .for_each_entity(|e, (_, pose)| poses.push((e, *pose)));
            for (e, pose) in poses {
                w.insert(e, pose);
            }
        }
        physics::step(w).expect("physics step");
        run.strikes += ball_impacts(w);
        // A ball that leaves the yard is gone.
        let mut lost = Vec::new();
        w.query::<(&Piece, &Transform)>()
            .for_each_entity(|e, (piece, pose)| {
                if matches!(piece, Piece::Ball(_)) && pose.0.translation.y < -2. {
                    lost.push(e);
                }
            });
        for e in lost {
            physics::remove_body(w, e).expect("a lost ball");
        }
        run.standing = standing(w, args.seeded);
        if run.phase == Phase::Throwing {
            run.phase = if run.standing == 0 {
                Phase::Won
            } else if run.thrown == BALLS && run.cooldown == 0 && at_rest(w) {
                Phase::Spent
            } else {
                Phase::Throwing
            };
            if run.phase != Phase::Throwing {
                run.ended_at = Some(w.tick());
                w.emit("cairn.ended", run.phase);
            }
        }
        if *w.resource::<Cairn>() != run {
            *w.resource_mut::<Cairn>() = run;
        }
        put_sight(w);
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        view::present(w, p);
    }

    fn view(_: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(view::CAMERA, Lens::orthographic(10.0)));
    }
}

/// The game's identity, which its saves carry and its page and tests give.
pub const IDENTITY: Identity = Identity {
    logic: 0x6361_6972_6e01,
    content: 0,
};

impl WebGame for CairnGame {
    fn identity() -> Identity {
        IDENTITY
    }
    fn producers(renderer: &mut Renderer) {
        view::producers(renderer);
    }
    fn inspect(sim: &Sim) -> String {
        let run = *sim.world().resource::<Cairn>();
        // The phase's wire name: written out, so the module keeps no `Debug` name.
        let phase = match run.phase {
            Phase::Throwing => "throwing",
            Phase::Won => "won",
            Phase::Spent => "spent",
        };
        format!(
            "{{\"phase\":\"{phase}\",\"thrown\":{},\"standing\":{}}}",
            run.thrown, run.standing
        )
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(CairnGame);
