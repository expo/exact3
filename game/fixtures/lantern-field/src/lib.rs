//! Lantern Field: a keeper tends lanterns while moths gather at dusk.
//!
//! The simulation uses only saved causes. Presentation derives sprites, light
//! circles, counters and tracked flicker from them.

#![deny(unsafe_code)]

use exact_game_2d::{Atlas, Number, Order, Shape as DrawShape, Sprite, Sprites, Text};
use exact_game_camera::{Bounds, Follow};
use exact_game_collide::{self as collide, Collider, Shape as ColliderShape};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_fx::{effects, Effect, Emit};
use exact_game_input::{AxisConfig, Bindings, Composite};
use exact_game_physics_kinematic::{self as kinematic, touching, Character};
use exact_game_post::{ViewPost, Vignette};
use exact_game_render_core::Place;
#[cfg(exact_post_seed)]
use exact_game_render_core::RenderFault;
use exact_game_spatial::{self as spatial, Extent, Filter, Grid, Layers, Within};
use exact_game_steer::{
    blend_priority, blend_weighted, flee, school_each_buffered, seek, wander,
    Limits as SteerLimits, Plane, SchoolRule, SchoolScratch, Steer,
};
use exact_game_web::{Renderer, WebGame};

pub mod authored;
mod refusal;

const HZ: u32 = 60;
const ROUND_TICKS: u32 = HZ * 180;
const LANTERN_MAX: u16 = HZ as u16 * 100;
const RELIGHT_TICKS: u16 = HZ as u16 / 2;
const BELL_COOLDOWN: u16 = HZ as u16 * 4;
const BELL_RADIUS: f32 = 8.0;
const SENSE_RADIUS: f32 = 13.0;
const WALL_LAYER: u32 = 1;
const KEEPER_LAYER: u32 = 2;
const LANTERN_LAYER: u32 = 4;
const MOTH_LAYER: u32 = 8;

effects! { hz: HZ;
    pub SPARKS = Effect::burst(24).life(36).speed(2.0, 5.0).spread(3.0)
        .gravity([0.0, -4.0, 0.0]).size(0.18, 0.0)
        .colour([255, 205, 75, 255], [255, 100, 25, 0]).additive();
}

/// A retained mutation that an acceptance scenario must refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Seeded {
    #[default]
    None,
    LanternNeverBurns,
    KeeperCannotRelight,
    MothIgnoresBell,
    SaveDiverges,
    ReplayDiverges,
    ChanceOutsideWorld,
}

/// Arguments supplied by a host or a scenario.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Args {
    pub paused: bool,
    pub moths: u16,
    pub field_scale: u16,
    pub seeded: Seeded,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            paused: false,
            moths: 240,
            field_scale: 1,
            seeded: Seeded::None,
        }
    }
}

/// The player's saved state.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Keeper {
    /// Bits of distinct lantern entity indexes relit this round.
    pub lanterns_relit: u16,
}

/// One lantern's fuel and the time the keeper has stood beside it.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Lantern {
    #[data(unit = "ticks")]
    pub fuel: u16,
    #[data(unit = "ticks")]
    pub beside: u16,
}

/// One moth's velocity and remaining bell-scatter time.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Moth {
    pub velocity: Vec2,
    #[data(unit = "ticks")]
    pub scatter: u16,
}

/// The round and its counted cost readings.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Round {
    #[data(unit = "ticks")]
    pub ticks_left: u32,
    #[data(unit = "ticks")]
    pub score_ticks: u64,
    #[data(unit = "ticks")]
    pub bell_cooldown: u16,
    #[data(unit = "ticks")]
    pub bell_at: Tick,
    pub ended: bool,
    pub final_sent: bool,
    pub steering_calls: u32,
    pub spatial_entries: u32,
}

/// A numeric lantern flicker sampled by reports and producers that understand tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct Flicker(pub Track<f32>);

/// The expanding hand-bell ring as one tracked cause.
#[derive(Clone, Debug, PartialEq)]
pub struct BellRing(pub Track<f32>);

pub const BELL: CueKind = CueKind::named("lantern.bell");
pub const RELIGHT: CueKind = CueKind::named("lantern.relight");
pub const DARK: CueKind = CueKind::named("lantern.dark");

components! {
    saved: [Keeper, Lantern, Moth],
    looks: [Flicker, BellRing],
    resources: [Round],
    cues: [BELL, RELIGHT, DARK],
}

struct FieldGrid;
impl Grid for FieldGrid {
    const CELL: f32 = 4.0;
    const COARSE: u32 = 64;
}

struct PhysicsLimits;
impl kinematic::Limits for PhysicsLimits {
    const PAIRS: usize = 128;
}

fn at(point: Vec2) -> Pose {
    Pose {
        translation: Vec3::new(point.x, point.y, 0.0),
        ..Pose::IDENTITY
    }
}

fn point(pose: Pose) -> Vec2 {
    Vec2::new(pose.translation.x, pose.translation.y)
}

fn field_half(args: &Args) -> Vec2 {
    Vec2::new(18.0, 13.0) * args.field_scale as f32
}

fn find_keeper(w: &World) -> Entity {
    let mut found = None;
    w.query::<&Keeper>().for_each_entity(|e, _| {
        if found.is_none() {
            found = Some(e);
        }
    });
    found.expect("a keeper")
}

/// The game's atlas: keeper, lit lantern, dark lantern and moth.
pub fn sprites() -> Sprites {
    sprites_with_report::<false>()
}

/// The game's sprites, with optional CPU particle places for an inspecting caller.
pub fn sprites_with_report<const REPORT: bool>() -> Sprites {
    let sprites = Sprites::new(Atlas::flat(
        8,
        4,
        &[
            [90, 170, 220, 255],
            [255, 205, 75, 255],
            [65, 58, 72, 255],
            [205, 190, 215, 255],
        ],
    ))
    .shapes()
    .numbers()
    .text();
    let options = exact_game_2d::ParticleOptions {
        hz: HZ,
        slots: 24,
        ring_entries: 0,
    };
    if REPORT {
        sprites.particles_reported_with(EFFECTS, options)
    } else {
        sprites.particles_with(EFFECTS, options)
    }
}

/// Player-zero bindings for keyboard and pointer/touch targets.
pub fn bindings() -> Bindings {
    let mut bindings = Bindings::new();
    let axis = AxisConfig::new(0.0, 1.0).expect("the documented unit axis is valid");
    bindings
        .bind_composite(Player(0), "move", Composite::wasd(), axis)
        .expect("keyboard move controls are distinct");
    bindings
        .bind_action(Player(0), "ring", "Space")
        .expect("the keyboard bell control is distinct");
    bindings
        .bind_action(Player(0), "ring", "MouseLeft")
        .expect("the pointer bell target shares the action");
    bindings
        .validate()
        .expect("Lantern Field bindings are unambiguous");
    bindings
}

pub struct LanternField;

impl Game for LanternField {
    type Args = Args;

    fn registration() -> Registration {
        let registration = Registration::new()
            .hz(HZ)
            .pause("paused")
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_fx::list())
            .list(exact_game_post::list())
            .list(exact_game_render_core::list());
        // The seed: sound registered, and no sound hook exported; the page build refuses it.
        #[cfg(exact_sound_seed = "unhooked")]
        let registration = registration.list(exact_game_audio::list());
        kinematic::register::<PhysicsLimits>(collide::register::<FieldGrid>(registration))
    }

    fn setup(w: &mut World, args: &Args) {
        if !(200..=400).contains(&args.moths) {
            refusal::moths_range();
        }
        if args.field_scale == 0 {
            refusal::field_scale_zero();
        }
        w.insert_resource(Round {
            ticks_left: ROUND_TICKS,
            score_ticks: 0,
            bell_cooldown: 0,
            bell_at: Tick(0),
            ended: false,
            final_sent: false,
            steering_calls: 0,
            spatial_entries: 0,
        });
        touching::begin(w);
        spawn_walls(w, args);
        spawn_lanterns(w, args);
        spawn_keeper(w);
        spawn_moths(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        if w.resource::<Round>().ended {
            return;
        }
        move_keeper(w, input);
        ring_bell(w, input, args);
        steer_moths(w, args);
        update_lanterns(w, args);
        finish_tick(w, args);
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Keeper>(w, |_, _, out| {
            out.look(Sprite::cell(0, Vec2::splat(1.1)).layer(3));
            let round = out.resource::<Round>(w);
            let rang_at = round.bell_at;
            if rang_at.0 > 0 || round.bell_cooldown > 0 {
                out.look(Emit::burst(SPARKS).at(rang_at).layer(5));
            }
        });
        p.each::<Lantern>(w, |entity, lantern, out| {
            let lit = lantern.fuel > 0;
            out.look(Sprite::cell(if lit { 1 } else { 2 }, Vec2::splat(1.0)).layer(2));
            if lit {
                let phase = (w.tick().0 + entity.index as u64) % 17;
                let flicker = Track {
                    value: 0.92,
                    target: 1.0,
                    start: Tick(w.tick().0.saturating_sub(phase)),
                    phase: Default::default(),
                    ticks: 17,
                    curve: Curve::EaseInOut,
                };
                out.look(Flicker(flicker));
                let radius = 2.0 + 3.0 * lantern.fuel as f32 / LANTERN_MAX as f32;
                let pose = w.require::<Transform>(entity).0;
                out.instance("light")
                    .look(
                        DrawShape::circle(radius, [255, 190, 70, 38])
                            .blend(exact_game_2d::Blend::Alpha)
                            .layer(0),
                    )
                    .look(Place(pose));
            }
        });
        p.each::<Moth>(w, |_, _, out| {
            out.look(Sprite::cell(3, Vec2::new(0.32, 0.22)).layer(4));
        });
        p.global(|out| {
            let round = out.resource::<Round>(w);
            out.instance("score")
                .look(
                    Number::new((round.score_ticks / HZ as u64) as i64, 0.7, [255; 4])
                        .order(Order::Key(10)),
                )
                // A number grows leftward from its anchor: at 8.0 three digits clear the label.
                .look(Place(at(Vec2::new(8.0, 5.6))));
            out.instance("score-label")
                .look(Text::new("SCORE", 0.7, [255; 4]).order(Order::Key(10)))
                .look(Place(at(Vec2::new(3.7, 5.6))));
            out.instance("clock")
                .look(
                    Number::new((round.ticks_left / HZ) as i64, 0.7, [255; 4])
                        .minutes_seconds(true)
                        .order(Order::Key(10)),
                )
                .look(Place(at(Vec2::new(-7.5, 5.6))));
            if (round.bell_at.0 > 0 || round.bell_cooldown > 0)
                && w.tick().0 <= round.bell_at.0 + 20
            {
                let ring = Track {
                    value: 0.0,
                    target: BELL_RADIUS,
                    start: round.bell_at,
                    phase: Default::default(),
                    ticks: 20,
                    curve: Curve::EaseOut,
                };
                out.instance("bell").look(BellRing(ring)).look(
                    DrawShape::ring(ring.at(w.tick(), 0.0), 0.12, [130, 220, 255, 180])
                        .blend(exact_game_2d::Blend::Alpha),
                );
            }
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let (mut dark, mut total) = (0u32, 0u32);
        w.query::<&Lantern>().for_each(|lantern| {
            total += 1;
            dark += u32::from(lantern.fuel == 0);
        });
        v.post(Vignette {
            strength: dark as f32 / total.max(1) as f32,
            ..Vignette::default()
        });
        let mut keeper = None;
        w.query::<&Keeper>().for_each_entity(|e, _| {
            if keeper.is_none() {
                keeper = Some(e);
            }
        });
        if let Some(keeper) = keeper {
            let half = Vec2::new(18.0, 13.0);
            v.rig(|| {
                Follow::new(keeper, Lens::orthographic(13.0))
                    .offset(Vec3::new(0.0, 0.0, 10.0))
                    .dead_zone(Vec2::new(0.2, 0.16))
                    .half_life(5.0)
                    .look_ahead(8.0, 5.0)
                    .bounds(Bounds::new(-half, half))
            });
        }
    }
}

fn spawn_walls(w: &mut World, args: &Args) {
    let h = field_half(args);
    let wall = |half| Collider::new(ColliderShape::Box { half }).on(WALL_LAYER);
    for (p, half) in [
        (Vec2::new(-h.x, 0.0), Vec3::new(0.5, h.y, 1.0)),
        (Vec2::new(h.x, 0.0), Vec3::new(0.5, h.y, 1.0)),
        (Vec2::new(0.0, -h.y), Vec3::new(h.x, 0.5, 1.0)),
        (Vec2::new(0.0, h.y), Vec3::new(h.x, 0.5, 1.0)),
    ] {
        w.spawn((Transform(at(p)), wall(half)));
    }
}

fn spawn_lanterns(w: &mut World, args: &Args) {
    let scale = args.field_scale as f32;
    for p in [
        Vec2::new(-6.0, -3.5),
        Vec2::new(0.0, 3.0),
        Vec2::new(6.0, -3.5),
        Vec2::new(-8.0, 5.0),
        Vec2::new(8.0, 5.0),
    ] {
        w.spawn((
            Lantern {
                fuel: LANTERN_MAX,
                beside: 0,
            },
            Transform(at(p * scale)),
            Collider::sensor(ColliderShape::Sphere { radius: 1.4 })
                .on(LANTERN_LAYER)
                .touches(KEEPER_LAYER),
        ));
    }
}

fn spawn_keeper(w: &mut World) {
    let mut character = Character::new(0.42, 0.84).in_plane(Vec3::Z);
    character.touches = WALL_LAYER;
    w.spawn((
        Keeper { lanterns_relit: 0 },
        Transform(at(Vec2::ZERO)),
        Collider::new(ColliderShape::Capsule {
            radius: 0.42,
            half_height: 0.0,
        })
        .on(KEEPER_LAYER)
        .touches(LANTERN_LAYER),
        character,
    ));
}

fn spawn_moths(w: &mut World, args: &Args) {
    let half = field_half(args) - Vec2::splat(1.0);
    for i in 0..args.moths as u64 {
        let side = i % 4;
        let along = signed(w.roll(i, "moth.spawn"));
        let p = match side {
            0 => Vec2::new(-half.x, along * half.y),
            1 => Vec2::new(half.x, along * half.y),
            2 => Vec2::new(along * half.x, -half.y),
            _ => Vec2::new(along * half.x, half.y),
        };
        w.spawn((
            Moth {
                velocity: Vec2::ZERO,
                scatter: 0,
            },
            Transform(at(p)),
            Extent {
                half: Vec3::splat(0.2),
            },
            Layers(MOTH_LAYER),
        ));
    }
}

fn signed(roll: u64) -> f32 {
    (roll >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

fn move_keeper(w: &mut World, input: &Input) {
    let player = input.player(Player(0));
    let [x, y] = player.axis("move");
    let mut axis = Vec2::new(x, y);
    axis.x += i32::from(player.held("right")) as f32 - i32::from(player.held("left")) as f32;
    axis.y += i32::from(player.held("up")) as f32 - i32::from(player.held("down")) as f32;
    let length = axis.length();
    if length > 1.0 {
        axis = axis / length;
    }
    let keeper = find_keeper(w);
    kinematic::walk(
        w,
        keeper,
        Vec3::new(axis.x, axis.y, 0.0) * (4.5 / HZ as f32),
    );
}

fn ring_bell(w: &mut World, input: &Input, args: &Args) {
    let pressed = input.player(Player(0)).pressed("ring");
    let cooldown = w.resource::<Round>().bell_cooldown;
    if !pressed || cooldown > 0 {
        return;
    }
    let keeper = find_keeper(w);
    let center = point(w.require::<Transform>(keeper).0);
    w.cue(BELL, Some(keeper), center);
    let at_tick = w.tick();
    {
        let mut round = w.resource_mut::<Round>();
        round.bell_cooldown = BELL_COOLDOWN;
        round.bell_at = at_tick;
    }
    if args.seeded == Seeded::MothIgnoresBell {
        return;
    }
    w.propagate();
    let moths = spatial::of(w).within(
        Vec3::new(center.x, center.y, 0.0),
        BELL_RADIUS,
        Filter::layers(MOTH_LAYER),
    );
    for &moth in &moths {
        w.require_mut::<Moth>(moth).scatter = HZ as u16 * 2;
    }
}

#[derive(Default)]
struct SchoolBuffers {
    rows: Vec<(Entity, Moth, Pose)>,
    entities: Vec<Entity>,
    requests: Vec<Within>,
    nearby: Vec<Vec<Entity>>,
    school: Vec<Steer>,
    school_scratch: SchoolScratch,
}
impl Scratch for SchoolBuffers {
    fn clear(&mut self) {
        self.rows.clear();
        self.entities.clear();
        self.requests.clear();
        self.school.clear();
        // Each batch overwrites its lists. Keep their individual capacities.
        self.school_scratch.clear();
    }
}
#[derive(Default)]
struct LanternBuffers {
    beside: Vec<(Entity, Entity)>,
    moths: Vec<Vec3>,
    lanterns: Vec<(Entity, Lantern, Vec3)>,
}
impl Scratch for LanternBuffers {
    fn clear(&mut self) {
        self.beside.clear();
        self.moths.clear();
        self.lanterns.clear();
    }
}

fn steer_moths(w: &mut World, args: &Args) {
    w.with_scratch::<SchoolBuffers, _>(|w, scratch| {
        let SchoolBuffers {
            rows,
            entities,
            requests,
            nearby,
            school,
            school_scratch,
        } = scratch;
        w.propagate();
        collide::refresh(w);
        w.query::<(&Moth, &WorldPose)>()
            .for_each_entity(|e, (m, p)| {
                rows.push((e, *m, p.0));
                entities.push(e);
                requests.push(Within {
                    center: p.0.translation,
                    radius: SENSE_RADIUS,
                    filter: Filter::layers(LANTERN_LAYER),
                });
            });
        nearby.resize_with(nearby.len().max(rows.len()), Vec::new);
        school.resize(rows.len(), Steer::ZERO);
        let limits = SteerLimits::new(2.8, 4.0, HZ).in_plane(Plane::Xy);
        let rule = SchoolRule::new(3.5, 8, limits).with_weights(1.6, 0.35, 0.25);
        {
            let view = spatial::of(w);
            view.within_each(requests, &mut nearby[..rows.len()]);
            school_each_buffered(&view, entities, &rule, school_scratch, school);
        }
        let keeper = find_keeper(w);
        let keeper_point = w.require::<Transform>(keeper).0.translation;
        let mut entries = 0u32;
        for (i, &(entity, moth, pose)) in rows.iter().enumerate() {
            entries = entries.wrapping_add(nearby[i].len() as u32);
            let mut brightest: Option<(Entity, u16)> = None;
            for &e in &nearby[i] {
                if let Some(l) = w.get::<Lantern>(e) {
                    let better = brightest
                        .is_none_or(|(be, bf)| l.fuel > bf || (l.fuel == bf && e.index < be.index));
                    if better {
                        brightest = Some((e, l.fuel));
                    }
                }
            }
            let seek_light = brightest.map_or(Steer::ZERO, |(e, _)| {
                seek(pose, w.require::<WorldPose>(e).0.translation, 0.45, limits)
            });
            let roll = |n| match args.seeded {
                Seeded::ChanceOutsideWorld => (i as u64).wrapping_mul(17).wrapping_add(n as u64),
                _ => w.roll_n(entity, "lantern.moth.wander", n),
            };
            let roaming = wander(pose, roll, limits);
            let drawn = blend_weighted(
                pose,
                &[(seek_light, 1.8), (school[i], 0.7), (roaming, 0.25)],
                limits,
            );
            let escaping = flee(pose, keeper_point, BELL_RADIUS + 2.0, limits);
            let steer = if moth.scatter > 0 {
                blend_priority(pose, &[escaping, drawn], 0.05, limits)
            } else {
                blend_priority(pose, &[seek_light, drawn], 0.05, limits)
            };
            let next = pose.translation + steer.velocity * (1.0 / HZ as f32);
            *w.require_mut::<Transform>(entity) = Transform(Pose {
                translation: next,
                rotation: steer.facing,
                ..pose
            });
            let mut state = w.require_mut::<Moth>(entity);
            state.velocity = Vec2::new(steer.velocity.x, steer.velocity.y);
            state.scatter = state.scatter.saturating_sub(1);
        }
        let mut round = w.resource_mut::<Round>();
        round.steering_calls = (entities.len() as u32).wrapping_mul(6);
        round.spatial_entries = entries;
    });
}

fn update_lanterns(w: &mut World, args: &Args) {
    w.with_scratch::<LanternBuffers, _>(|w, scratch| {
        let LanternBuffers {
            beside,
            moths,
            lanterns,
        } = scratch;
        let _changes = touching::update(w);
        for &pair in w.resource::<touching::Touching>().pairs() {
            let (a_lantern, b_keeper) = (w.has::<Lantern>(pair.low), w.has::<Keeper>(pair.high));
            let (b_lantern, a_keeper) = (w.has::<Lantern>(pair.high), w.has::<Keeper>(pair.low));
            if a_lantern && b_keeper {
                beside.push((pair.low, pair.high));
            } else if b_lantern && a_keeper {
                beside.push((pair.high, pair.low));
            }
        }
        w.propagate();
        w.query::<(&Moth, &WorldPose)>()
            .for_each(|(_, p)| moths.push(p.0.translation));
        w.query::<(&Lantern, &WorldPose)>()
            .for_each_entity(|e, (l, p)| lanterns.push((e, *l, p.0.translation)));
        for &(entity, before, position) in lanterns.iter() {
            let mut attackers = 0u16;
            for &m in moths.iter() {
                if (m - position).length_squared() <= 0.75 * 0.75 {
                    attackers = attackers.wrapping_add(1);
                }
            }
            let mut keeper = None;
            for &(lantern, k) in beside.iter() {
                if lantern == entity {
                    keeper = Some((lantern, k));
                    break;
                }
            }
            let mut next = before;
            next.beside = if keeper.is_some() {
                next.beside.saturating_add(1)
            } else {
                0
            };
            if args.seeded != Seeded::LanternNeverBurns {
                next.fuel = next.fuel.saturating_sub(1u16.saturating_add(attackers));
            }
            if args.seeded != Seeded::KeeperCannotRelight && next.beside >= RELIGHT_TICKS {
                if next.fuel < LANTERN_MAX {
                    next.fuel = LANTERN_MAX;
                    if let Some((_, keeper)) = keeper {
                        w.cue(RELIGHT, Some(entity), ());
                        let mut state = w.require_mut::<Keeper>(keeper);
                        state.lanterns_relit |= 1u16 << (entity.index % 16);
                    }
                }
                next.beside = 0;
            }
            if before.fuel > 0 && next.fuel == 0 {
                w.cue(DARK, Some(entity), ());
            }
            *w.require_mut::<Lantern>(entity) = next;
        }
    });
}

fn finish_tick(w: &mut World, args: &Args) {
    let mut lit = 0u64;
    w.query::<&Lantern>()
        .for_each(|l| lit += u64::from(l.fuel > 0));
    let now = w.tick();
    let mut emit = None;
    {
        let mut round = w.resource_mut::<Round>();
        round.score_ticks = round.score_ticks.wrapping_add(lit);
        if args.seeded == Seeded::SaveDiverges {
            round.score_ticks = round.score_ticks.wrapping_add(1);
        }
        round.ticks_left = round.ticks_left.saturating_sub(1);
        round.bell_cooldown = round.bell_cooldown.saturating_sub(1);
        round.ended = lit == 0 || round.ticks_left == 0;
        if round.ended && !round.final_sent {
            round.final_sent = true;
            emit = Some(round.score_ticks / HZ as u64);
        }
    }
    if let Some(score) = emit {
        w.emit("final_score", score);
    }
    if args.seeded == Seeded::ReplayDiverges && now.0 == 100 {
        w.cue(BELL, None, ());
    }
    if now.0 == 0 && w.resource::<Round>().ended {
        unreachable!("a round with lit lanterns cannot end on its first tick");
    }
}

/// A new deterministic round.
pub fn start(args: Args, seed: u64) -> Sim {
    Sim::new::<LanternField>(args, seed, Identity::default()).expect("Lantern Field registers")
}

/// The pinned 600-tick architecture digest.
pub fn architecture_hash() -> u64 {
    architecture_hashes()
        .last()
        .expect("one architecture pin")
        .world
}

/// The architecture scenario's encoded start, input script and pins.
pub fn architecture_drive() -> Vec<u8> {
    scenarios()
        .remove(5)
        .drive()
        .expect("portable drive")
        .encode()
}

/// Every hash produced by the target-neutral architecture drive.
pub fn architecture_hashes() -> Vec<exact_game_scenario::DriveHash> {
    exact_game_scenario::drive::<LanternField>(&architecture_drive()).expect("architecture drive")
}

#[cfg(all(target_arch = "wasm32", exact_architecture))]
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn exact_scenario_drive_alloc(len: u32) -> u32 {
    let bytes = vec![0u8; len as usize].into_boxed_slice();
    Box::into_raw(bytes) as *mut u8 as u32
}

#[cfg(all(target_arch = "wasm32", exact_architecture))]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn exact_scenario_drive(ptr: u32, len: u32) -> u64 {
    // The architecture host obtained `ptr` from `exact_scenario_drive_alloc`
    // for exactly `len` bytes and does not change that allocation during this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let hashes = exact_game_scenario::drive::<LanternField>(bytes).expect("portable drive");
    let mut words = Vec::with_capacity(hashes.len() * 3);
    for hash in hashes {
        words.extend([hash.tick.0, hash.world, hash.emitted]);
    }
    let words = words.into_boxed_slice();
    let descriptor = (words.len() as u64) << 32 | Box::into_raw(words) as *mut u64 as u32 as u64;
    descriptor
}

#[cfg(all(target_arch = "wasm32", exact_architecture))]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn exact_scenario_drive_free_bytes(ptr: u32, len: u32) {
    // The pair is the live allocation returned by `exact_scenario_drive_alloc`.
    drop(unsafe {
        Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            ptr as *mut u8,
            len as usize,
        ))
    });
}

#[cfg(all(target_arch = "wasm32", exact_architecture))]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn exact_scenario_drive_free_words(ptr: u32, len: u32) {
    // The pair is the live word allocation returned by `exact_scenario_drive`.
    drop(unsafe {
        Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            ptr as *mut u64,
            len as usize,
        ))
    });
}

/// The six required drives. Their pins are filled by the acceptance tests.
pub fn scenarios() -> Vec<exact_game_scenario::Scenario> {
    scenarios_seeded(Seeded::None)
}

/// The same drives with one retained mutation enabled.
#[doc(hidden)]
pub fn scenarios_seeded(seeded: Seeded) -> Vec<exact_game_scenario::Scenario> {
    use exact_game_scenario::{
        Condition, ConditionValue, Expect, JournalRange, Pin, PlayerStart, Scenario, Start, Step,
    };
    fn ended(w: &Read<'_>) -> ConditionValue {
        let round = w.resource::<Round>();
        ConditionValue::new(round.ended, round.ticks_left.to_string())
    }
    fn bell_scattered(w: &Read<'_>) -> ConditionValue {
        let count = w
            .query::<&Moth>()
            .iter()
            .filter(|(_, m)| m.scatter > 0)
            .count();
        ConditionValue::new(count > 0, count.to_string())
    }
    fn three_relit(w: &Read<'_>) -> ConditionValue {
        let mask = w
            .query::<&Keeper>()
            .iter()
            .next()
            .map_or(0, |(_, k)| k.lanterns_relit);
        let count = mask.count_ones();
        ConditionValue::new(count >= 3, count.to_string())
    }
    let start = || {
        Start::new(
            &Args {
                moths: 200,
                seeded,
                ..Args::default()
            },
            0x1a17_3f13,
            Identity::default(),
        )
        .player(PlayerStart::new(
            Player(0),
            &["move", "ring", "right", "left", "up", "down"],
        ))
    };
    let pin = |world, emitted| {
        Expect::pin(Pin {
            world: Some(world),
            emitted: Some(emitted),
            state: None,
        })
    };
    vec![
        Scenario::new("no input ends early", start())
            .step(Step::wait(Condition::new("round ended", ended), 2_000))
            .expect(Expect::message(
                "final_score",
                1,
                JournalRange::SinceLastStep,
            ))
            .expect(pin(10_872_897_507_603_404_216, 9_616_219_349_347_642_065)),
        Scenario::new("keeper keeps three lanterns for 60 seconds", start())
            .step(Step::hold(Player(0), "left", 80))
            .step(Step::hold(Player(0), "down", 47))
            .step(Step::advance(30))
            .step(Step::hold(Player(0), "right", 80))
            .step(Step::hold(Player(0), "up", 87))
            .step(Step::advance(30))
            .step(Step::hold(Player(0), "right", 80))
            .step(Step::hold(Player(0), "down", 87))
            .step(Step::advance(30))
            .step(Step::advance(HZ as u64 * 60 - 551))
            .expect(Expect::world(Condition::new("three relit", three_relit)))
            .expect(pin(0x055b_e145_d62a_6e18, 0x2471_0d1d_fc21_727e)),
        Scenario::new("bell scatters", start())
            .step(Step::advance(300))
            .step(Step::press(Player(0), "ring"))
            .step(Step::advance(1))
            .expect(Expect::world(Condition::new(
                "moths scattered",
                bell_scattered,
            )))
            .expect(Expect::cue(
                "lantern.bell",
                None,
                1,
                JournalRange::SinceTicks(2),
            ))
            .expect(pin(13_323_115_773_416_069_446, 2_920_199_273_777_635_149)),
        Scenario::new("save and load mid-round", start())
            .step(Step::advance(240))
            .step(Step::save_load())
            .step(Step::advance(180))
            .expect(pin(5_062_851_572_176_349_539, 0)),
        Scenario::new("recorded capsule replays", start())
            .step(Step::hold(Player(0), "right", 90))
            .step(Step::rollback(30))
            .step(Step::advance(180))
            .step(Step::record_replay())
            .expect(pin(12_688_510_051_866_698_872, 0)),
        Scenario::new("architectures agree", start())
            .step(Step::advance(600))
            .expect(pin(8_146_823_965_224_538_505, 0)),
    ]
}

/// The game's identity (LLP 1183.000 F7), which its saves carry and a load checks:
/// the number of its logic, which changes when a change makes an older save mean
/// something else. It reads no simulation content. Its page and its window give
/// this one.
pub const IDENTITY: Identity = Identity {
    logic: 0x6c61_6e74_6501,
    content: 0,
};
impl WebGame for LanternField {
    fn renderer(generation: u32, lifetime: u64) -> Renderer {
        Renderer::for_post(Default::default(), generation, lifetime)
    }
    fn producers(renderer: &mut Renderer) {
        renderer.add(sprites());
        #[cfg(not(exact_post_seed_bloom))]
        renderer.add(exact_game_post::post!(Vignette));
        #[cfg(exact_post_seed_bloom)]
        renderer.add(exact_game_post::post!(Vignette, exact_game_post::Bloom));
        #[cfg(exact_post_seed)]
        renderer.inject(RenderFault::PostSkipped);
    }
    fn identity() -> Identity {
        IDENTITY
    }

    fn inspect(sim: &Sim) -> String {
        let w = sim.world();
        let round = w.resource::<Round>();
        let (mut moths, mut dark, mut lanterns) = (0usize, 0usize, 0usize);
        w.query::<&Moth>().for_each(|_| moths += 1);
        w.query::<&Lantern>().for_each(|lantern| {
            dark += usize::from(lantern.fuel == 0);
            lanterns += 1;
        });
        // As `format!` writes it, without the formatting machinery a delivery would
        // link only for this.
        let n = |n: usize| data::decimal(n as u64);
        data::text(&[
            "{\"tick\":",
            &data::decimal(sim.tick().0),
            ",\"score\":",
            &data::decimal(round.score_ticks / HZ as u64),
            ",\"left\":",
            &data::decimal(round.ticks_left.into()),
            ",\"moths\":",
            &n(moths),
            ",\"dark\":",
            &n(dark),
            ",\"lanterns\":",
            &n(lanterns),
            "}",
        ])
    }
}

exact_game_web::export!(LanternField);
