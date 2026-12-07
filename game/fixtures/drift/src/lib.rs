//! `drift`: the small game the engine's acceptance check runs.
//!
//! Bodies sit on a grid. Some move; some of those are drifters, whose heading turns
//! by the engine's `sin`. A body that crosses the line emits a message and a cue. A
//! press of `gust` turns the wind. It uses one of everything the core has: saved
//! and derived components, a resource, looks, a cue, chance, input and a view.
//!
//! A body that has a `Transform` is drawn, as a sprite that says what it does, with
//! a marker over each mover past the line and a badge in a corner of each view.
//! An entity that has a `Transform` and no body is a prop: a mesh of three parts,
//! behind the sprites. [`drawn`] starts the fixture with a transform on every
//! body and three props; [`start`] gives none, and that world shows nothing and
//! its view has no camera.

#![deny(unsafe_code)]

use exact_game_2d::{Atlas, Sprite, Sprites};
use exact_game_core::math::{sin, Pose, Quat, Vec2, Vec3};
use exact_game_core::{
    components, Camera, Cleared, Component, CueKind, Curve, Data, Game, Identity, Input,
    InputEvent, InputKind, Lens, Player, Present, Read, Rebuild, Registration, Settings, Sim, Tick,
    Track, Transform, ViewTick, World,
};
use exact_game_mesh::{Mesh, Meshes, Model, ModelId, Part, Vertex};
use exact_game_render_core::Place;
use std::collections::HashMap; // exact:nondet-ok (used solely by Seeded::HashOrder fault test)

/// Where a body is and how fast it moves, in units and units a second.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Body {
    pub position: Vec2,
    pub velocity: Vec2,
}

/// A body whose heading wanders.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Drifter {
    pub phase: f32,
}

/// A body's distance from the origin: a cache the tick keeps and reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    pub distance: f32,
}

/// What pushes every moving body.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Wind {
    pub push: Vec2,
    pub gusts: u32,
}

/// A body's colour: a shade, and a gradient across the field.
#[derive(Clone, Debug, PartialEq)]
pub struct Tint(pub [f32; 3]);

/// A drifter's glow, which fades in after a gust.
#[derive(Clone, Debug, PartialEq)]
pub struct Glow(pub Track<f32>);

/// A body crossed the line.
pub const CROSSED: CueKind = CueKind::named("drift.crossed");

components! {
    saved: [Body, Drifter],
    derived: [Reach],
    looks: [Tint, Glow],
    resources: [Wind],
    cues: [CROSSED],
}

impl Rebuild for Reach {
    const READS: &'static [u64] = &[Body::ID];
    fn rebuild(w: &mut World, _: Cleared<'_>) {
        let reaches: Vec<_> = w
            .query::<&Body>()
            .iter()
            .map(|(e, body)| (e, reach(body)))
            .collect();
        for (entity, reach) in reaches {
            w.insert(entity, reach);
        }
    }
}

fn reach(body: &Body) -> Reach {
    Reach {
        distance: body.position.length(),
    }
}

/// A way the fixture is broken on purpose, for a check to refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Seeded {
    #[default]
    None,
    /// The tick visits bodies in the order a hash map gives them.
    HashOrder,
    /// The tick writes every body, moving or not.
    WriteAll,
    /// Chance comes from one stream that every roll advances.
    Stream,
}

/// What a host passes the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Args {
    pub bodies: u32,
    /// One body in this many moves. Zero: none does.
    pub movers: u32,
    /// The movers are the first bodies, not spread among them.
    pub clustered: bool,
    /// One mover in this many is a drifter. Zero: none is.
    pub drifters: u32,
    /// The index of a body that makes one more roll each tick, plus one. Zero: none.
    pub extra_roll: u32,
    pub seeded: Seeded,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            bodies: 64,
            movers: 2,
            clustered: false,
            drifters: 3,
            extra_roll: 0,
            seeded: Seeded::None,
        }
    }
}

/// The atlas's cells, each a flat colour: a still body, a mover, a drifter, a
/// marker, and white for a view's badge.
pub const COLOURS: [[u8; 4]; 5] = [
    [60, 90, 200, 255],
    [60, 200, 90, 255],
    [230, 200, 40, 255],
    [220, 40, 40, 255],
    [255, 255, 255, 255],
];
const WHITE: [u8; 4] = [255; 4];

/// The producer that draws the fixture, for a renderer.
pub fn sprites() -> Sprites {
    Sprites::new(Atlas::flat(16, 4, &COLOURS))
}

/// The model every prop shows.
pub const PROP: ModelId = ModelId(0);

/// One part of the prop: a rectangle of a width and a height, its centre in the
/// model, the quarter turns it is turned by, and its tint.
pub type Shape = ([f32; 2], [f32; 2], u32, [u8; 4]);

/// The prop's parts.
pub const PARTS: [Shape; 3] = [
    ([3.0, 1.5], [0.0, 0.0], 0, [240, 130, 30, 255]),
    ([1.0, 1.0], [-1.0, 1.25], 0, [150, 60, 200, 255]),
    ([1.5, 0.5], [1.25, 1.5], 1, [30, 160, 150, 255]),
];

/// Where each prop stands, and how far behind the field's plane.
pub const PROPS: ([[f32; 2]; 3], f32) = ([[-9.0, -12.0], [6.0, 5.0], [-8.0, 9.0]], -1.0);

/// The producer that draws the fixture's props, for a renderer.
pub fn meshes() -> Meshes {
    let (mut vertices, mut indices, mut parts) = (Vec::new(), Vec::new(), Vec::new());
    for ([width, height], [x, y], turns, tint) in PARTS {
        let first = (vertices.len() as u32, indices.len() as u32);
        for (cx, cy) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            vertices.push(Vertex {
                position: Vec3::new(cx * width, cy * height, 0.0),
                colour: WHITE,
            });
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|index| first.0 + index));
        let turn = core::f32::consts::FRAC_PI_2 * turns as f32;
        parts.push(Part {
            indices: first.1..first.1 + 6,
            pose: Pose {
                rotation: Quat::from_axis_angle(Vec3::Z, turn),
                ..at(Vec2::new(x, y))
            },
            tint,
        });
    }
    let mut meshes = Meshes::new();
    meshes.model(Model {
        vertices,
        indices,
        parts,
    });
    meshes
}

/// A pose at a point of the field's plane.
fn at(position: Vec2) -> Pose {
    Pose {
        translation: Vec3::new(position.x, position.y, 0.0),
        ..Pose::IDENTITY
    }
}

/// The width a view shows, in units: the field's 32 columns and a margin.
pub const VIEW_WIDTH: f32 = 34.0;

/// Bodies that reach this far turn back.
const EDGE: f32 = 40.0;
/// The line a crossing is counted at.
pub const LINE: f32 = 0.0;

/// A roll as a number in `-1..1`.
fn signed(roll: u64) -> f32 {
    (roll >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

pub struct Drift;

impl Game for Drift {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_mesh::list())
            .list(exact_game_render_core::list())
    }

    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(Wind {
            push: Vec2::ZERO,
            gusts: 0,
        });
        let count = args.bodies.checked_div(args.movers).unwrap_or(0);
        for i in 0..args.bodies {
            let mover = match args.clustered {
                true => (i < count).then_some(i),
                false => (args.movers > 0 && i % args.movers == 0).then(|| i / args.movers),
            };
            let position = Vec2::new((i % 32) as f32 - 15.5, (i / 32 % 32) as f32 - 15.5);
            let roll = |purpose| signed(w.roll(i as u64, purpose));
            let velocity = match mover {
                Some(_) => Vec2::new(roll("vx") * 6.0, roll("vy") * 6.0),
                None => Vec2::ZERO,
            };
            let phase = roll("phase") * 3.0;
            let body = Body { position, velocity };
            let entity = w.spawn((body, reach(&body)));
            if mover.is_some_and(|m| args.drifters > 0 && m % args.drifters == 0) {
                w.insert(entity, Drifter { phase });
            }
        }
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        tick::<true>(w, input, args);
    }

    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        p.each::<Body>(w, |entity, body, out| {
            let shade = if settings.dark { 0.25 } else { 1.0 };
            let field = body.position / 80.0;
            out.look(Tint([shade, 0.5 + field.x, 0.5 + field.y]));
            let (moves, drawn) = (body.velocity != Vec2::ZERO, w.has::<Transform>(entity));
            if drawn {
                // A body's cell and its layer say what it does: still, moving,
                // drifting.
                let kind = moves as u16 + (moves && w.has::<Drifter>(entity)) as u16;
                out.look(
                    Sprite::cell(kind, Vec2::splat(0.8))
                        .tint(WHITE)
                        .layer(kind as i16),
                );
            }
            if body.position.x >= LINE {
                let marker = out.instance("marker").look(Tint([1.0, 0.0, 0.0]));
                if moves && drawn {
                    let sprite = Sprite::cell(3, Vec2::splat(0.4)).tint(WHITE).layer(3);
                    marker.look(sprite).look(Place(at(body.position)));
                }
            }
        });
        p.each::<Transform>(w, |entity, _, out| {
            if !w.has::<Body>(entity) {
                out.look(Mesh {
                    model: PROP,
                    tint: WHITE,
                });
            }
        });
        p.each::<Drifter>(w, |_, drifter, out| {
            let gusts = out.resource::<Wind>(w).gusts as f32;
            let start = Tick(gusts as u64);
            out.look(Glow(Track {
                value: 0.0,
                target: gusts + drifter.phase,
                start,
                phase: Default::default(),
                ticks: 6,
                curve: Curve::EaseOut,
            }));
        });
        p.global(|out| {
            let push = w.resource::<Wind>().push;
            out.instance("wind").look(Tint([push.x, push.y, 0.0]));
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let (size, scale) = (v.size_points(), v.scale());
        let frame = v
            .instance("frame")
            .look(Tint([size.width, size.height, scale]));
        if w.query::<&Transform>().iter().next().is_some() {
            // A badge in the view's top left corner: this view's alone, and
            // coloured by its shape.
            let height = VIEW_WIDTH * size.height / size.width;
            let badge = Sprite::cell(4, Vec2::splat(1.5))
                .tint(match size.height > size.width {
                    true => [255, 0, 255, 255],
                    false => [0, 255, 255, 255],
                })
                .layer(4);
            let corner = Vec2::new(1.5 - VIEW_WIDTH * 0.5, height * 0.5 - 1.5);
            frame.look(badge).look(Place(at(corner)));
            // The camera frames the field's width, whatever the view's shape.
            v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(height)));
        }
        if let Some(wallet) = v.anchor("wallet") {
            for (entity, body) in w.query::<&Body>().iter() {
                if body.position.x >= LINE && body.velocity != Vec2::ZERO {
                    v.look(entity, Tint([wallet.x, wallet.y, 1.0]));
                }
            }
        }
    }
}

/// The seed every pinned run starts from.
pub const SEED: u64 = 0x00d2_1f70_5eed_0001;

/// The fixture's statement of its bindings, which its window and its page read:
/// the arrows or A and D move the first body, and Space gusts.
pub fn bindings() -> exact_game_input::Bindings {
    let mut bindings = exact_game_input::Bindings::new();
    for (action, key) in [
        ("right", "ArrowRight"),
        ("right", "KeyD"),
        ("left", "ArrowLeft"),
        ("left", "KeyA"),
        ("gust", "Space"),
    ] {
        let bound = bindings.bind_action(Player(0), action, key);
        bound.expect("the fixture's keys are distinct");
    }
    bindings
}

/// The input every pinned run plays: gusts, and a press released within one tick.
pub fn script() -> Vec<InputEvent> {
    let event = |at, kind| InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    };
    let (press, release) = (
        || InputKind::Pressed("gust".into()),
        || InputKind::Released("gust".into()),
    );
    vec![
        event(10, press()),
        event(12, release()),
        event(200, press()),
        event(200, release()),
        event(420, press()),
        event(421, InputKind::Axis("move".into(), [0.5, -1.0])),
        event(450, release()),
    ]
}

/// A simulation of the fixture with the pinned seed and script queued.
pub fn start(args: Args) -> Sim {
    started::<Drift>(args)
}

fn started<G: Game<Args = Args>>(args: Args) -> Sim {
    let mut sim = Sim::new::<G>(args, SEED, Identity::default()).expect("the fixture registers");
    for event in script() {
        sim.input(event).expect("the script is in the future");
    }
    sim
}

/// Drift as a page runs it: its tick is [`tick_pinned`], which reads no seed.
struct Pinned;

impl Game for Pinned {
    type Args = Args;

    fn registration() -> Registration {
        Drift::registration()
    }

    fn setup(w: &mut World, args: &Args) {
        Drift::setup(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        tick_pinned(w, input, args);
    }

    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        Drift::present(w, p, settings);
    }

    fn view(w: &Read, v: &mut ViewTick) {
        Drift::view(w, v);
    }
}

/// As [`start`], with a transform on every body and three props, so the fixture
/// is drawn.
pub fn drawn(args: Args) -> Sim {
    let mut sim = start(args);
    sim.edit(place_picture);
    sim
}

fn place_picture(w: &mut World) {
    let mut bodies = Vec::new();
    w.query::<&Body>()
        .for_each_entity(|entity, body| bodies.push((entity, body.position)));
    for (entity, position) in bodies {
        w.insert(entity, Transform(at(position)));
    }
    let (places, behind) = PROPS;
    for [x, y] in places {
        let translation = Vec3::new(x, y, behind);
        w.spawn(Transform(Pose {
            translation,
            ..Pose::IDENTITY
        }));
    }
}

/// The world's hash after `ticks` ticks of the pinned run, stepped by the tick a
/// page ships ([`tick_pinned`]): a seed in `args` is not read.
pub fn run(args: &Args, ticks: u64) -> u64 {
    let mut sim = started::<Pinned>(*args);
    sim.step(ticks);
    sim.hash()
}

/// The pinned run's hash, for a host that loads this crate as a module: the
/// architecture script's build alone exports it (`--cfg exact_architecture`), so a
/// page that links the crate exports nothing of it and links no second game.
#[cfg(all(target_arch = "wasm32", exact_architecture))]
#[no_mangle]
// Exported by name to the wasm host; `no_mangle` is an unsafe attribute.
#[allow(unsafe_code)]
pub extern "C" fn drift_hash(ticks: u32) -> u64 {
    run(&Args::default(), ticks as u64)
}

/// Drift's tick without its seeds: it reads every field of `args` but `seeded`. A
/// page calls it, and links no seeded path; the pinned run steps it.
pub fn tick_pinned(w: &mut World, input: &Input, args: &Args) {
    tick::<false>(w, input, args);
}

fn tick<const SEEDS: bool>(w: &mut World, input: &Input, args: &Args) {
    let seeded = if SEEDS { args.seeded } else { Seeded::None };
    if input.player(Player(0)).pressed("gust") {
        let mut wind = w.resource_mut::<Wind>();
        wind.gusts += 1;
        wind.push = Vec2::new(0.5, 0.25).rotate(wind.gusts as f32);
    }
    let (push, dt, time) = (
        w.resource::<Wind>().push,
        w.dt(),
        w.tick().0 as f32 * w.dt(),
    );
    // With `SEEDS` false every seeded path folds away, and the map with them.
    let mut order = (SEEDS && seeded == Seeded::HashOrder).then(HashMap::new); // exact:nondet-ok (intentional Seeded::HashOrder fault test)
    let mut stream = w.tick().0;
    let mut crossed = Vec::new();
    let mut moved = Vec::new();
    let mut bodies = w.query::<(&mut Body, &mut Reach, Option<&Drifter>)>();
    for (entity, (mut body, mut reach_now, drifter)) in bodies.iter() {
        if let Some(order) = order.as_mut().filter(|_| SEEDS) {
            order.insert(entity, body.velocity);
        }
        if seeded == Seeded::WriteAll {
            body.position += Vec2::ZERO;
        }
        if body.velocity == Vec2::ZERO {
            continue;
        }
        let mut velocity = body.velocity;
        if let Some(drifter) = drifter {
            velocity = velocity.rotate(sin(drifter.phase + time) * 0.05);
        }
        let jitter = match seeded {
            Seeded::Stream => {
                stream = stream
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                stream
            }
            _ => w.roll(entity, "jitter"),
        };
        if args.extra_roll == entity.index + 1 {
            match seeded {
                Seeded::Stream => stream = stream.wrapping_mul(6364136223846793005).wrapping_add(1),
                _ => drop(w.roll(entity, "extra")),
            }
        }
        velocity += Vec2::new(signed(jitter), signed(jitter >> 13)) * 0.01;
        if reach_now.distance > EDGE && body.position.dot(velocity) > 0.0 {
            velocity = -velocity;
        }
        let before = body.position;
        let after = before + (velocity + push) * dt;
        if (before.x < LINE) != (after.x < LINE) {
            crossed.push(entity);
        }
        *body = Body {
            position: after,
            velocity,
        };
        *reach_now = reach(&body);
        moved.push((entity, after));
    }
    drop(bodies);
    // A body that is drawn carries its position as a transform.
    for (entity, position) in moved {
        if let Some(mut transform) = w.get_mut::<Transform>(entity) {
            *transform = Transform(at(position));
        }
    }
    // Seeded: an update whose result depends on the order of a hash map.
    let mut nudge = 0.0;
    for (entity, velocity) in order.into_iter().filter(|_| SEEDS).flatten() {
        nudge += velocity.x * 1e-3 + 1e-3;
        w.require_mut::<Body>(entity).position.y += nudge;
    }
    for entity in crossed {
        w.emit("crossed", entity);
        w.cue(CROSSED, Some(entity), w.require::<Body>(entity).position);
    }
}

pub mod interactive;

#[cfg(not(target_arch = "wasm32"))]
mod hosted;
#[cfg(not(target_arch = "wasm32"))]
pub use hosted::{
    hosted, hosted_from_args, hosted_with_bundle, hosted_with_bundle_for, hosted_world,
    make_hosted, make_hosted_with_bundle,
};
