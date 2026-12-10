//! ChronoBounce: deterministic ricochet chime puzzle game built on `exact3`.
//! Exercises core ECS/CoW storage, declarative `v1 -> v2` save migrations,
//! parallel aim foresight (`FrozenSnapshot`), `CarryEnvelope` rewind, modal
//! impact audio, Contract HUD, incremental autosaves, and baked native
//! `exact-gpu-painter` Slice 2 + `exact-game-os-text` rendering.
#![forbid(unsafe_code)]

pub mod overlay;

pub use overlay::{
    blur_selection, glyph_selection, painter_layout, painter_selection, ChronoOverlay,
    ChronoShaderKeys,
};

use exact_game_2d::{Atlas, Sprite, Sprites};
use exact_game_core::math::{sin_cos, Pose, Vec2, Vec3};
use exact_game_core::{
    components, data, Camera, Data, Game, Identity, Input, Lens, Present, Read, Registration,
    Settings, Sim, Tick, ViewTick, World,
};
use exact_game_render_core::{Place, Renderer};

/// Inbound command topic shared with `app.contract`'s `postMessage(cmd, "world")`.
pub const CMD_TOPIC: &str = "chronobounce.cmd";
/// CarryEnvelope kind tag for shards carried backward across a time rewind.
pub const SHARD_CARRY_TAG: u64 = 0x4342_5348;

pub const IDENTITY_V1: Identity = Identity {
    logic: 0xC800_0001,
    content: 1,
};

pub const IDENTITY_V2: Identity = Identity {
    logic: 0xC800_0002,
    content: 1,
};

pub const ARENA_HALF: f32 = 5.0;
pub const LAUNCH_SPEED: f32 = 12.0;
pub const BALL_RADIUS: f32 = 0.25;
pub const CHIME_RADIUS: f32 = 0.45;
pub const BUMPER_RADIUS: f32 = 0.55;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct ScoreV1 {
    pub points: u32,
    pub shots_left: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct ScoreV2 {
    pub points: u32,
    pub shots_left: u8,
    pub combo: u16,
    pub best_streak: u16,
    pub shards_carried: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Orb {
    pub pos: Vec2,
    pub vel: Vec2,
    pub active: bool,
    pub ticks_flying: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Chime {
    pub pos: Vec2,
    pub pitch_scale: f32,
    pub hit: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Bumper {
    pub pos: Vec2,
    pub bounce: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct AimState {
    pub angle_rad: f32,
    pub wall_hits: u32,
    pub bumper_hits: u32,
    pub chime_hits: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Args {
    pub shots: u8,
}

impl Args {
    pub const DEFAULT_SHOTS: u8 = 5;
}

components! {
    saved: [Orb, Chime, Bumper],
    resources: [AimState, Args],
}

pub mod v2_components {
    use super::*;
    components! {
        resources: [ScoreV2],
    }
}

/// Legacy v1 game used to produce authentic v1 save bytes for migration verification.
pub mod v1 {
    use super::*;
    components! {
        resources: [ScoreV1],
    }

    pub struct ChronoBounceV1;

    impl Game for ChronoBounceV1 {
        type Args = Args;

        fn registration() -> Registration {
            Registration::new().list(super::list()).list(list())
        }

        fn setup(w: &mut World, args: &Args) {
            let shots = if args.shots == 0 {
                Args::DEFAULT_SHOTS
            } else {
                args.shots
            };
            w.insert_resource(ScoreV1 {
                points: 150,
                shots_left: shots,
            });
            w.insert_resource(AimState::default());
            w.insert_resource(*args);
            spawn_arena(w);
        }

        fn tick(_w: &mut World, _input: &Input, _args: &Args) {}
    }
}

fn spawn_arena(w: &mut World) {
    w.spawn(Orb {
        pos: Vec2::new(0.0, -4.0),
        vel: Vec2::ZERO,
        active: false,
        ticks_flying: 0,
    });
    // Symmetric bumper diamond in mid-arena.
    for &(x, y, bounce) in &[
        (-1.8_f32, -0.5_f32, 1.08_f32),
        (1.8, -0.5, 1.08),
        (0.0, 1.2, 1.12),
    ] {
        w.spawn(Bumper {
            pos: Vec2::new(x, y),
            bounce,
        });
    }
    // Five numbered crystal chimes across the top arc.
    for &(x, y, scale) in &[
        (-3.2_f32, 2.8_f32, 0.70_f32),
        (-1.6, 3.4, 0.85),
        (0.0, 3.6, 1.00),
        (1.6, 3.4, 1.15),
        (3.2, 2.8, 1.30),
    ] {
        w.spawn(Chime {
            pos: Vec2::new(x, y),
            pitch_scale: scale,
            hit: false,
        });
    }
}

pub struct ChronoBounce;

impl Game for ChronoBounce {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(v2_components::list())
            .list(exact_game_render_core::list())
            .list(exact_game_2d::list())
            .continues_chain(
                IDENTITY_V2,
                vec![(
                    IDENTITY_V1,
                    IDENTITY_V2,
                    vec![data::migrate::<ScoreV1, ScoreV2>(|old| {
                        Some(ScoreV2 {
                            points: old.points,
                            shots_left: old.shots_left,
                            combo: 1,
                            best_streak: 1,
                            shards_carried: 0,
                        })
                    })],
                )],
            )
    }

    fn setup(w: &mut World, args: &Args) {
        let shots = if args.shots == 0 {
            Args::DEFAULT_SHOTS
        } else {
            args.shots
        };
        w.insert_resource(ScoreV2 {
            points: 0,
            shots_left: shots,
            combo: 0,
            best_streak: 0,
            shards_carried: 0,
        });
        w.insert_resource(AimState::default());
        w.insert_resource(*args);
        spawn_arena(w);
    }

    fn tick(w: &mut World, input: &Input, args: &Args) {
        let mut cmds: Vec<String> = Vec::new();
        let mut carried_shards: u16 = 0;
        for msg in input.messages() {
            if msg.topic == CMD_TOPIC {
                if let Ok(text) = data::decode::<String>(&msg.payload) {
                    cmds.push(text);
                } else if let Ok(env) =
                    data::decode::<exact_game_foresight::CarryEnvelope>(&msg.payload)
                {
                    if env.schema_tag == SHARD_CARRY_TAG {
                        if let Ok(shards) = env.unpack::<u16>(SHARD_CARRY_TAG) {
                            carried_shards = carried_shards.saturating_add(shards);
                        }
                    }
                }
            }
        }

        if carried_shards > 0 {
            let mut sc = w.resource_mut::<ScoreV2>();
            sc.shards_carried = sc.shards_carried.saturating_add(carried_shards);
            sc.points = sc.points.saturating_add(u32::from(carried_shards) * 50);
        }

        for cmd in &cmds {
            match cmd.as_str() {
                "aim_left" => {
                    let mut aim = w.resource_mut::<AimState>();
                    aim.angle_rad = (aim.angle_rad - 0.14).clamp(-1.15, 1.15);
                }
                "aim_right" => {
                    let mut aim = w.resource_mut::<AimState>();
                    aim.angle_rad = (aim.angle_rad + 0.14).clamp(-1.15, 1.15);
                }
                "fire" => {
                    let angle = w.resource::<AimState>().angle_rad;
                    let can_fire = w.resource::<ScoreV2>().shots_left > 0;
                    let mut launched = false;
                    if can_fire {
                        let (s, c) = sin_cos(angle);
                        for (_, mut orb) in w.query::<&mut Orb>().iter() {
                            if !orb.active {
                                orb.pos = Vec2::new(0.0, -4.0);
                                orb.vel = Vec2::new(s * LAUNCH_SPEED, c * LAUNCH_SPEED);
                                orb.active = true;
                                orb.ticks_flying = 0;
                                launched = true;
                            }
                        }
                    }
                    if launched {
                        let mut sc = w.resource_mut::<ScoreV2>();
                        sc.shots_left = sc.shots_left.saturating_sub(1);
                        sc.combo = 0;
                    }
                }
                "rewind" => {
                    let max_shots = if args.shots == 0 {
                        Args::DEFAULT_SHOTS
                    } else {
                        args.shots
                    };
                    for (_, mut orb) in w.query::<&mut Orb>().iter() {
                        orb.pos = Vec2::new(0.0, -4.0);
                        orb.vel = Vec2::ZERO;
                        orb.active = false;
                        orb.ticks_flying = 0;
                    }
                    let mut sc = w.resource_mut::<ScoreV2>();
                    if sc.shots_left < max_shots {
                        sc.shots_left = sc.shots_left.saturating_add(1);
                    }
                    sc.combo = 0;
                    sc.shards_carried = sc.shards_carried.saturating_add(1);
                    sc.points = sc.points.saturating_add(50);
                }
                "reset" => {
                    let shots = if args.shots == 0 {
                        Args::DEFAULT_SHOTS
                    } else {
                        args.shots
                    };
                    *w.resource_mut::<ScoreV2>() = ScoreV2 {
                        points: 0,
                        shots_left: shots,
                        combo: 0,
                        best_streak: 0,
                        shards_carried: 0,
                    };
                    *w.resource_mut::<AimState>() = AimState::default();
                    for (_, mut orb) in w.query::<&mut Orb>().iter() {
                        orb.pos = Vec2::new(0.0, -4.0);
                        orb.vel = Vec2::ZERO;
                        orb.active = false;
                        orb.ticks_flying = 0;
                    }
                    for (_, mut chime) in w.query::<&mut Chime>().iter() {
                        chime.hit = false;
                    }
                }
                _ => {}
            }
        }

        // Step active orb deterministically with wall, bumper, and chime collisions.
        let dt = w.dt();
        let bumpers: Vec<Bumper> = w.query::<&Bumper>().iter().map(|(_, b)| *b).collect();
        let mut wall_hits = 0u32;
        let mut bumper_hits = 0u32;
        let mut orb_pos_now = None;

        for (_, mut orb) in w.query::<&mut Orb>().iter() {
            if !orb.active {
                continue;
            }
            orb.ticks_flying = orb.ticks_flying.saturating_add(1);
            let step = orb.vel * dt;
            orb.pos += step;
            // Mild gravity pull downward for pleasing arc.
            orb.vel.y -= 2.4 * dt;

            let bound = ARENA_HALF - BALL_RADIUS;
            if orb.pos.x < -bound {
                orb.pos.x = -bound;
                orb.vel.x = orb.vel.x.abs() * 0.94;
                wall_hits += 1;
            } else if orb.pos.x > bound {
                orb.pos.x = bound;
                orb.vel.x = -orb.vel.x.abs() * 0.94;
                wall_hits += 1;
            }
            if orb.pos.y > bound {
                orb.pos.y = bound;
                orb.vel.y = -orb.vel.y.abs() * 0.94;
                wall_hits += 1;
            } else if orb.pos.y < -bound || orb.ticks_flying >= 240 {
                orb.active = false;
                orb.vel = Vec2::ZERO;
                orb.pos = Vec2::new(0.0, -4.0);
            }

            if orb.active {
                for b in &bumpers {
                    let delta = orb.pos - b.pos;
                    let dist_sq = delta.x * delta.x + delta.y * delta.y;
                    let min_dist = BALL_RADIUS + BUMPER_RADIUS;
                    if dist_sq < min_dist * min_dist && dist_sq > 1e-6 {
                        let inv = 1.0 / exact_game_core::math::sqrt(dist_sq);
                        let n = Vec2::new(delta.x * inv, delta.y * inv);
                        let vn = orb.vel.x * n.x + orb.vel.y * n.y;
                        if vn < 0.0 {
                            orb.vel = (orb.vel - n * (2.0 * vn)) * b.bounce;
                            orb.pos = b.pos + n * min_dist;
                            bumper_hits += 1;
                        }
                    }
                }
                orb_pos_now = Some(orb.pos);
            }
        }

        let mut chime_hits = 0u32;
        if let Some(pos) = orb_pos_now {
            let hit_r = BALL_RADIUS + CHIME_RADIUS;
            let hit_r2 = hit_r * hit_r;
            for (_, mut chime) in w.query::<&mut Chime>().iter() {
                if chime.hit {
                    continue;
                }
                let d = pos - chime.pos;
                if d.x * d.x + d.y * d.y <= hit_r2 {
                    chime.hit = true;
                    chime_hits += 1;
                }
            }
        }

        if wall_hits > 0 || bumper_hits > 0 || chime_hits > 0 {
            let mut aim = w.resource_mut::<AimState>();
            aim.wall_hits = aim.wall_hits.saturating_add(wall_hits);
            aim.bumper_hits = aim.bumper_hits.saturating_add(bumper_hits);
            aim.chime_hits = aim.chime_hits.saturating_add(chime_hits);
        }
        if chime_hits > 0 {
            let mut sc = w.resource_mut::<ScoreV2>();
            for _ in 0..chime_hits {
                sc.combo = sc.combo.saturating_add(1);
                if sc.combo > sc.best_streak {
                    sc.best_streak = sc.combo;
                }
                sc.points = sc.points.saturating_add(100 * u32::from(sc.combo));
            }
        }
    }

    fn present(_read: &Read, out: &mut Present, _settings: &Settings) {
        // Deep midnight backdrop sprite keeps `exact-game-2d` active and clears the surface
        // without adding any saved components or altering deterministic simulation state.
        out.global(|g| {
            g.instance("backdrop")
                .look(Place(Pose::IDENTITY))
                .look(Sprite::cell(0, Vec2::new(20.0, 20.0)).tint([7, 11, 24, 255]));
        });
    }

    fn view(_read: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
    }
}

/// Register the minimal `exact-game-2d` backdrop producer on `renderer`.
pub fn producers(renderer: &mut Renderer) {
    let atlas = Atlas::new([4, 4], [1, 1], vec![255u8; 4 * 4 * 4]);
    let sprites = Sprites::new(atlas);
    renderer.add(sprites);
}

/// Samples the active orb position as a 3D point for foresight trajectory ribbons.
pub fn sample_orb_pos(r: &exact_game_core::Read<'_>) -> Option<Vec3> {
    r.query::<&Orb>()
        .iter()
        .next()
        .map(|(_, o)| Vec3::new(o.pos.x, o.pos.y, 0.0))
}

fn write_json_str(out: &mut String, s: &str) {
    use std::fmt::Write as _;
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Formats live `exactSurface("world")` JSON matching `apps/chronobounce/app.contract`.
pub fn hud_json(sim: &Sim, note: &str) -> String {
    use std::fmt::Write as _;
    let r = sim.world();
    let sc = *r.resource::<ScoreV2>();
    let aim = *r.resource::<AimState>();
    let in_flight = r.query::<&Orb>().iter().any(|(_, o)| o.active);
    let remaining = r.query::<&Chime>().iter().filter(|(_, c)| !c.hit).count();
    let aim_deg = (aim.angle_rad * 57.295_78).round() as i32;
    let won = remaining == 0;
    let mut out = String::with_capacity(256);
    let _ = write!(
        out,
        "{{\"score\":{},\"combo\":{},\"bestStreak\":{},\"shotsLeft\":{},\"chimesRemaining\":{},\"aimDeg\":{},\"shardsCarried\":{},\"inFlight\":{},\"won\":{},\"note\":",
        sc.points,
        sc.combo,
        sc.best_streak,
        sc.shots_left,
        remaining,
        aim_deg,
        sc.shards_carried,
        in_flight,
        won,
    );
    write_json_str(&mut out, note);
    out.push('}');
    out
}

/// Default simulation seed for hosted ChronoBounce sessions.
pub const SEED: u64 = 0xC800_B00C;

/// Parse a Contract `postMessage(text, "world")` command into a ChronoBounce [`Inbound`] message.
pub fn parse_post(
    _origin: exact_game_host::Origin,
    body: &str,
) -> Result<exact_game_core::Inbound, exact_game_host::Refusal> {
    let cmd = body.trim();
    match cmd {
        "aim_left" | "aim_right" | "fire" | "rewind" | "reset" => Ok(exact_game_core::Inbound {
            topic: CMD_TOPIC.into(),
            payload: data::encode(&cmd.to_string()),
        }),
        other => Err(exact_game_host::Refusal(format!(
            "unknown chronobounce command {other:?}; use aim_left, aim_right, fire, rewind, or reset"
        ))),
    }
}

/// Construct a hosted ChronoBounce world with explicit negotiated GPU capabilities and
/// optional eager pipeline materialization for offline shader baking.
#[cfg(not(target_arch = "wasm32"))]
pub fn hosted_with_bundle_for(
    args: Args,
    bundle: Option<&[u8]>,
    capabilities: exact_gpu_device::Capabilities,
    eager_pipelines: bool,
) -> Result<exact_game_hosted::HostedWorld, exact_game_host::Refusal> {
    use exact_game_session::{Origin as SessionOrigin, Renderer as SessionRenderer, Session};

    let mut session = Session::new(0, 0);
    if bundle.is_some() {
        session
            .record_shader_selections()
            .map_err(exact_game_host::Refusal)?;
    }
    session
        .make_with(
            || {
                Ok(SessionOrigin::of::<ChronoBounce>(
                    IDENTITY_V2,
                    data::encode(&args),
                    SEED,
                    producers,
                ))
            },
            move |generation, lifetime| {
                let mut renderer = SessionRenderer::new(capabilities, generation, lifetime);
                if eager_pipelines {
                    renderer.materialize_pipelines();
                }
                renderer
            },
        )
        .map_err(|why| exact_game_host::Refusal(why.to_string()))?;

    let mut last_record = String::new();
    Ok(
        exact_game_hosted::HostedWorld::new(session, bundle.map(<[u8]>::to_vec))?
            .with_posts(parse_post)
            .with_frame_overlay(ChronoOverlay::new())
            .with_record(move |sim| {
                let next = hud_json(sim, "");
                if next != last_record {
                    last_record = next.clone();
                    Some(next)
                } else {
                    None
                }
            }),
    )
}

/// Platform-neutral Android/host world entry point (`exact-android-world-table`).
#[cfg(not(target_arch = "wasm32"))]
pub fn hosted_world(
    _args: &str,
    bundle: Option<&[u8]>,
) -> Result<exact_game_hosted::HostedWorld, exact_game_host::Refusal> {
    hosted_with_bundle_for(
        Args::default(),
        bundle,
        exact_gpu_device::Capabilities::BASE_INSTANCE,
        false,
    )
}

/// Capability-aware Android/host world entry point receiving live negotiated
/// Vulkan/Metal `Capabilities`.
#[cfg(not(target_arch = "wasm32"))]
pub fn hosted_world_with_assets(
    _args: &str,
    bundle: Option<&[u8]>,
    _assets: Option<&[u8]>,
    capabilities: exact_gpu_device::Capabilities,
) -> Result<exact_game_hosted::HostedWorld, exact_game_host::Refusal> {
    hosted_with_bundle_for(Args::default(), bundle, capabilities, false)
}

/// Entry point exported for `exact-apple-world`'s generated world table
/// (LLP 1225.001 D3): mounts [`ChronoBounce`] on [`exact_game_hosted::HostedWorld`]
/// with baked `exact-gpu-painter` Slice 2 + `exact-game-os-text` rendering and
/// bounded RFC 8259 JSON records matching `apps/chronobounce/app.contract`.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub fn apple_world(
    _args: &str,
    kept: Option<&[u8]>,
    at: exact_game_host::WallTime,
    sides: exact_apple_world::Sides,
) -> Result<exact_game_host::Made<exact_apple_world::AppleDeviceEvent>, exact_game_host::Refusal> {
    let hosted = hosted_with_bundle_for(Args::default(), sides.shaders, sides.capabilities, false)?;
    exact_apple_world::RenderedWorld::from_hosted(hosted, sides, kept, at)
}

/// Helper to dispatch a text command on `CMD_TOPIC`.
pub fn send_cmd(sim: &mut Sim, cmd: &str) -> Result<(), String> {
    sim.input(exact_game_core::InputEvent {
        at: sim.tick(),
        player: exact_game_core::Player(0),
        kind: exact_game_core::InputKind::Message(exact_game_core::Inbound {
            topic: CMD_TOPIC.into(),
            payload: data::encode(&cmd.to_string()),
        }),
    })
    .map_err(|e| format!("cmd refused: {e:?}"))
}

pub fn fire_tick_event(at: Tick, cmd: &str) -> exact_game_core::InputEvent {
    exact_game_core::InputEvent {
        at,
        player: exact_game_core::Player(0),
        kind: exact_game_core::InputKind::Message(exact_game_core::Inbound {
            topic: CMD_TOPIC.into(),
            payload: data::encode(&cmd.to_string()),
        }),
    }
}
