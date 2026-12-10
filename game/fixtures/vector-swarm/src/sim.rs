//! Deterministic neon vector arena simulation for Vector Swarm (LLP 1239).
//!
//! Pure deterministic `exact-game-core::Game` with player ship, pulsing enemy swarm
//! drones, radial energy pulses, combo/wave scoring, pointer steering, and Contract
//! `postMessage` controls (`pulse`, `spawn`, `toggle_blur`, `reset`).
#![forbid(unsafe_code)]

use exact_game_2d::{Atlas, Sprite, Sprites};
use exact_game_core::math::{cos, sin, Pose, Vec2};
use exact_game_core::{
    components, Camera, Data, Game, Identity, Input, Lens, Player, Present, Read, Registration,
    Settings, Sim, Transform, ViewTick, World,
};
use exact_game_render_core::Renderer;

pub const IDENTITY: Identity = Identity {
    logic: 0x5645_4354_5357_4152,
    content: 1,
};
pub const SEED: u64 = 0x5357_4152_4D31;
pub const HZ: u32 = 60;
pub const MAX_DRONES: usize = 64;
pub const SAY_TOPIC: &str = "vector-swarm.say";

/// World-space half-extents of the neon arena (normalized to `[-1, 1]` clip space in GPU shaders).
pub const ARENA_RADIUS: f32 = 0.84;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Args {
    pub initial_drones: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Drone {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub kind: u32,
    pub alive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct ArenaState {
    pub player_x: f32,
    pub player_y: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub pulse_radius: f32,
    pub pulse_alpha: f32,
    pub wave: u32,
    pub score: u32,
    pub combo: u32,
    pub destroyed: u32,
    pub blur_enabled: bool,
    pub phase_ticks: u32,
}

impl Default for ArenaState {
    fn default() -> Self {
        Self {
            player_x: 0.0,
            player_y: 0.08,
            target_x: 0.0,
            target_y: 0.08,
            pulse_radius: 0.0,
            pulse_alpha: 0.0,
            wave: 1,
            score: 0,
            combo: 1,
            destroyed: 0,
            blur_enabled: true,
            phase_ticks: 0,
        }
    }
}

/// Minimal backdrop marker so `exact-game-render-core` clears the surface cleanly
/// before the compute-culled `DrawIndexedIndirect` + `exact-gpu-painter` Slice 2
/// overlay runs on the mounted picture texture.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct BackdropMarker;

components! {
    saved: [Drone, BackdropMarker],
    resources: [ArenaState],
}

pub struct VectorSwarm;

impl Game for VectorSwarm {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .hz(HZ)
            .list(list())
            .list(exact_game_2d::list())
    }

    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(ArenaState::default());
        w.spawn((BackdropMarker, Transform(Pose::IDENTITY)));
        let count = if args.initial_drones == 0 {
            24
        } else {
            args.initial_drones.min(MAX_DRONES as u32)
        };
        spawn_ring(w, count, 1, 0);
    }

    fn tick(w: &mut World, input: &Input, _args: &Args) {
        let mut pulse_now = false;
        let mut spawn_now = false;
        let mut toggle_blur = false;
        let mut reset_now = false;
        let mut pointer_target: Option<[f32; 2]> = None;

        for msg in input.messages() {
            if msg.topic == SAY_TOPIC {
                if let Ok(text) = msg.value::<String>() {
                    match text.trim() {
                        "pulse" => pulse_now = true,
                        "spawn" => spawn_now = true,
                        "toggle_blur" => toggle_blur = true,
                        "reset" => reset_now = true,
                        _ => {}
                    }
                }
            }
        }
        for ev in input.player(Player(0)).pointers() {
            let vw = (ev.view_size[0].max(1) as f32) / 64.0;
            let vh = (ev.view_size[1].max(1) as f32) / 64.0;
            let px = (ev.position[0] as f32) / 64.0;
            let py = (ev.position[1] as f32) / 64.0;
            let nx = ((px / vw) * 2.0 - 1.0).clamp(-0.72, 0.72);
            let ny = ((py / vh) * 2.0 - 1.0).clamp(-0.55, 0.72);
            pointer_target = Some([nx, ny]);
        }
        if reset_now {
            let entities: Vec<_> = w.query::<&Drone>().iter().map(|(e, _)| e).collect();
            for e in entities {
                w.despawn(e);
            }
            *w.resource_mut::<ArenaState>() = ArenaState::default();
            spawn_ring(w, 24, 1, 0);
            return;
        }

        let mut arena = *w.resource::<ArenaState>();
        arena.phase_ticks = arena.phase_ticks.wrapping_add(1);
        if toggle_blur {
            arena.blur_enabled = !arena.blur_enabled;
        }
        if let Some([tx, ty]) = pointer_target {
            arena.target_x = tx;
            arena.target_y = ty;
        } else {
            // Gentle deterministic figure-eight patrol when untouched so screenshots are vibrant.
            let t = arena.phase_ticks as f32 * 0.03;
            arena.target_x = 0.28 * sin(t);
            arena.target_y = 0.10 + 0.16 * sin(t * 2.0);
        }
        arena.player_x += (arena.target_x - arena.player_x) * 0.14;
        arena.player_y += (arena.target_y - arena.player_y) * 0.14;

        // Auto-pulse periodically for continuous visual feedback, plus instant pulse on command.
        if pulse_now || arena.phase_ticks % 90 == 30 {
            arena.pulse_radius = 0.06;
            arena.pulse_alpha = 1.0;
        }
        if arena.pulse_alpha > 0.0 {
            arena.pulse_radius += 0.028;
            arena.pulse_alpha = (arena.pulse_alpha - 0.032).max(0.0);
        }

        let dt = 1.0 / HZ as f32;
        let px = arena.player_x;
        let py = arena.player_y;
        let pulse_r = arena.pulse_radius;
        let pulse_active = arena.pulse_alpha > 0.18;

        let mut alive_count = 0u32;
        let mut hits_this_tick = 0u32;
        let updates: Vec<_> = w
            .query::<&Drone>()
            .iter()
            .map(|(e, d)| {
                let mut d = *d;
                if !d.alive {
                    return (e, d);
                }
                let dx = px - d.x;
                let dy = py - d.y;
                let dist_sq = dx * dx + dy * dy + 0.0025;
                let inv_dist = 1.0 / dist_sq.sqrt();
                // Tangential swirl + gentle attraction toward player.
                let swirl_x = -dy * inv_dist;
                let swirl_y = dx * inv_dist;
                let accel = 0.16 + 0.04 * (d.kind as f32);
                d.vx = (d.vx + (dx * inv_dist * 0.22 + swirl_x * accel) * dt) * 0.992;
                d.vy = (d.vy + (dy * inv_dist * 0.22 + swirl_y * accel) * dt) * 0.992;
                let speed = (d.vx * d.vx + d.vy * d.vy).sqrt();
                let max_speed = 0.55 + 0.08 * (d.kind as f32);
                if speed > max_speed {
                    let s = max_speed / speed;
                    d.vx *= s;
                    d.vy *= s;
                }
                d.x += d.vx * dt;
                d.y += d.vy * dt;
                // Keep drones inside arena boundary.
                let r = (d.x * d.x + d.y * d.y).sqrt();
                if r > ARENA_RADIUS {
                    let s = ARENA_RADIUS / r;
                    d.x *= s;
                    d.y *= s;
                    d.vx = -d.vx * 0.7;
                    d.vy = -d.vy * 0.7;
                }
                if pulse_active {
                    let dist = dist_sq.sqrt();
                    if (dist - pulse_r).abs() < 0.065 {
                        d.alive = false;
                        hits_this_tick += 1;
                    }
                }
                if d.alive {
                    alive_count += 1;
                }
                (e, d)
            })
            .collect();

        for (e, d) in updates {
            w.insert(e, d);
        }
        if hits_this_tick > 0 {
            arena.destroyed += hits_this_tick;
            arena.combo = (arena.combo + hits_this_tick).min(32);
            arena.score += hits_this_tick * 100 * arena.combo;
        }
        if spawn_now || alive_count < 10 {
            arena.wave += 1;
            let live_now = w.query::<&Drone>().iter().count();
            let room = MAX_DRONES.saturating_sub(live_now);
            if room < 12 {
                let dead: Vec<_> = w
                    .query::<&Drone>()
                    .iter()
                    .filter(|(_, d)| !d.alive)
                    .map(|(e, _)| e)
                    .collect();
                for e in dead {
                    w.despawn(e);
                }
            }
            let live_after = w.query::<&Drone>().iter().count();
            let to_spawn = MAX_DRONES.saturating_sub(live_after).min(16) as u32;
            if to_spawn > 0 {
                spawn_ring(w, to_spawn, arena.wave, arena.phase_ticks);
            }
        }
        *w.resource_mut::<ArenaState>() = arena;
    }

    fn present(read: &Read, out: &mut Present, _settings: &Settings) {
        // Dark deep-space backdrop sprite keeps `exact-game-2d` active and paints a crisp base.
        out.each::<BackdropMarker>(read, |_, _, dst| {
            dst.look(Sprite::cell(0, Vec2::new(20.0, 20.0)).tint([6, 9, 20, 255]));
        });
    }

    fn view(_read: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
    }
}

fn spawn_ring(w: &mut World, count: u32, wave: u32, phase: u32) {
    let tau = core::f32::consts::TAU;
    for i in 0..count {
        let angle =
            (i as f32 / count.max(1) as f32) * tau + (wave as f32) * 0.37 + (phase as f32) * 0.01;
        let ring_r = 0.42 + 0.34 * ((i % 4) as f32 / 3.0);
        let x = cos(angle) * ring_r;
        let y = sin(angle) * ring_r;
        let vx = -sin(angle) * 0.25;
        let vy = cos(angle) * 0.25;
        w.spawn((Drone {
            x,
            y,
            vx,
            vy,
            radius: 0.032 + 0.009 * ((i % 3) as f32),
            kind: (i + wave) % 3,
            alive: true,
        },));
    }
}

/// Register the minimal 2D backdrop producer on `renderer`.
pub fn producers(renderer: &mut Renderer) {
    let atlas = Atlas::new([4, 4], [1, 1], vec![255u8; 4 * 4 * 4]);
    let sprites = Sprites::new(atlas);
    renderer.add(sprites);
}

/// Collect active drones and arena state directly from a `Sim` snapshot.
pub fn snapshot_drones(sim: &Sim) -> (ArenaState, Vec<Drone>) {
    let arena = *sim.world().resource::<ArenaState>();
    let mut drones: Vec<Drone> = sim
        .world()
        .query::<&Drone>()
        .iter()
        .map(|(_, d)| *d)
        .collect();
    if drones.len() > MAX_DRONES {
        drones.truncate(MAX_DRONES);
    }
    (arena, drones)
}

/// Count currently alive drones in `sim`.
pub fn alive_drone_count(sim: &Sim) -> u32 {
    sim.world()
        .query::<&Drone>()
        .iter()
        .filter(|(_, d)| d.alive)
        .count() as u32
}

/// Parse a Contract `postMessage(text, "world")` command into a validated `Inbound` message.
pub fn parse_post(
    _origin: exact_game_host::Origin,
    body: &str,
) -> Result<exact_game_core::Inbound, exact_game_host::Refusal> {
    let cmd = body.trim();
    match cmd {
        "pulse" | "spawn" | "toggle_blur" | "reset" => Ok(exact_game_core::Inbound {
            topic: SAY_TOPIC.into(),
            payload: exact_game_core::data::encode(&cmd.to_string()),
        }),
        other => Err(exact_game_host::Refusal(format!(
            "unknown vector-swarm command {other:?}; use pulse, spawn, toggle_blur, or reset"
        ))),
    }
}

/// Keep `Vec2` imported cleanly for future pointer math helpers.
#[allow(dead_code)]
fn _clamp_vec2(v: Vec2, limit: f32) -> Vec2 {
    Vec2::new(v.x.clamp(-limit, limit), v.y.clamp(-limit, limit))
}
