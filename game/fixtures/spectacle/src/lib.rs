//! Exact3 Spectacle (LLP 1208): six interactive 3D showstopper scenes showcasing
//! pay-for-what-you-use atmosphere & Radiance Cascades GI, stylized physical ocean
//! water & buoyancy, deterministic pre-fractured destruction & 6-way blast plumes,
//! paged XPBD cloth, ropes & volume-preserving soft bodies, a cliff citadel
//! under a lit cumulus sky, and a walk through a beech wood in lit mist.

#![forbid(unsafe_code)]
// Avoid `f32::clamp` in production code so WASM builds pull zero float-formatting panic paths.
#![allow(clippy::manual_clamp)]

pub mod camera;
pub mod citadel_mesh;
pub mod hud;
pub mod scene_blast;
pub mod scene_citadel;
pub mod scene_dusk;
pub mod scene_harbor;
pub mod scene_soft;
pub mod scene_woods;
pub mod shapes;

use camera::{intersect_plane_y, look_pose, ray_hits_sphere, OrbitCamera, FOV_Y, NEAR_PLANE};
use exact_game_3d::Particles3D;
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog, RadianceCascades};
use exact_game_beechwood::finish::{Film, Lens as WoodsLens};
use exact_game_beechwood::grove::Grove;
use exact_game_core::data;
use exact_game_core::math::Vec3;
use exact_game_core::*;
use exact_game_destruction::{
    BlastPlumeRenderer, Destructible, DestructionState, ScorchDecalRenderer, ShockwaveDistort,
};
use exact_game_input::Bindings;
use exact_game_physics_3d::{initialize as init_physics, register as register_physics, Limits};
use exact_game_post::{AmbientOcclusion, Bloom, Post};
use exact_game_render_core::Renderer;
use exact_game_session::{Origin as GameOrigin, Unread};
use exact_game_soft::{register as register_soft, SoftRenderer, SoftWorld};
use exact_game_water::WaterRenderer;
use hud::{encode_hud_json, parse_command, Command, HudSnapshot, HUD_JSON, SAY};
use scene_blast::YardPiece;
use scene_citadel::CitadelFires;
use scene_dusk::SkyLantern;
use scene_harbor::{HarborProp, SplashBurst};
use scene_soft::PavilionSoft;

pub const IDENTITY: Identity = Identity {
    logic: 0x1208_0001,
    content: 1,
};

pub const SEED: u64 = 1208;
const DT: f32 = 1.0 / 60.0;
const DRAG_THRESHOLD_PX: f32 = 6.0;

/// The citadel's and the wood's indices, and the last scene's.
pub const CITADEL: u8 = 4;
pub const WOODS: u8 = 5;
pub const LAST_SCENE: u8 = WOODS;

/// Whether a scene's camera starts on its own path: the citadel's flight and
/// the wood's walk.
fn travels(scene: u8) -> bool {
    scene == CITADEL || scene == WOODS
}

/// Startup arguments allowing direct launch into any scene (`0..=LAST_SCENE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Args {
    pub scene: u8,
}

/// Complete saved interactive state across all six Spectacle scenes.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct State {
    pub scene: u8,
    pub total_ticks: u64,
    pub scene_ticks: u64,
    pub camera: OrbitCamera,
    pub hud_hidden: bool,
    pub tod_preset: u8,
    pub gi_on: bool,
    pub rays_on: bool,
    pub sea_preset: u8,
    pub sea_blend: f32,
    pub blast_intact: bool,
    pub blast_detonations: u32,
    pub gust_ticks: u16,
    pub jellies: u32,
    /// The citadel's camera follows its flight until a pointer takes over; the
    /// wood's eye walks the lane until it is stopped.
    pub flying: bool,
    pub flight_ticks: u32,
    /// How the wood's look is turned from the walk's heading: yaw, tilt.
    pub look: [f32; 2],
    /// The tick the wood's last gust began (zero for none), and where along
    /// the lane the eye stood.
    pub gust: u32,
    pub gust_at: f32,
    pub serial: u32,
    pub note_code: u8,
    pub note_ttl: u16,
    // Pointer orbit/tap tracking
    pub pointer_down: bool,
    pub pointer_last: [f32; 2],
    pub pointer_travel: f32,
    // Action edge latches (so held keys fire once per press)
    pub prev_scene_keys: [bool; 6],
    pub prev_act: bool,
    pub prev_secondary: bool,
    pub prev_reset: bool,
    pub prev_hud: bool,
}

impl Default for State {
    fn default() -> Self {
        Self::new(0)
    }
}

impl State {
    pub fn new(scene: u8) -> Self {
        let s = scene.min(LAST_SCENE);
        Self {
            scene: s,
            total_ticks: 0,
            scene_ticks: 0,
            camera: OrbitCamera::for_scene(s),
            hud_hidden: false,
            tod_preset: 0,
            gi_on: true,
            rays_on: true,
            sea_preset: 1,
            sea_blend: 1.0,
            blast_intact: true,
            blast_detonations: 0,
            gust_ticks: 0,
            jellies: 2,
            flying: travels(s),
            flight_ticks: 0,
            look: [0.0; 2],
            gust: 0,
            gust_at: 0.0,
            serial: 1,
            note_code: 0,
            note_ttl: 0,
            pointer_down: false,
            pointer_last: [0.0, 0.0],
            pointer_travel: 0.0,
            prev_scene_keys: [false; 6],
            prev_act: false,
            prev_secondary: false,
            prev_reset: false,
            prev_hud: false,
        }
    }

    pub fn snapshot(&self) -> HudSnapshot {
        HudSnapshot {
            scene: self.scene,
            hud_hidden: self.hud_hidden,
            tod_preset: self.tod_preset,
            gi_on: self.gi_on,
            rays_on: self.rays_on,
            sea_preset: self.sea_preset,
            blast_intact: self.blast_intact,
            blast_detonations: self.blast_detonations,
            gusting: self.gust_ticks > 0,
            jellies: self.jellies,
            flying: self.flying,
            note_code: if self.note_ttl > 0 { self.note_code } else { 0 },
        }
    }

    fn set_note(&mut self, code: u8) {
        self.note_code = code;
        self.note_ttl = 150;
    }
}

components! {
    saved: [SkyLantern, HarborProp, SplashBurst, YardPiece],
    resources: [State, PavilionSoft, CitadelFires],
}

fn clear_scene_world(w: &mut World) {
    // Despawn all scene entities cleanly before rebuilding the next scene.
    let mut all: Vec<Entity> = Vec::new();
    w.query::<&Transform>().for_each_entity(|e, _| all.push(e));
    for e in all {
        if w.alive(e) {
            let _ = w.despawn(e);
        }
    }
    // Re-initialize physics, destruction, and soft worlds cleanly.
    init_physics(w, Some(Limits::sized(256, 512, 0)));
    w.insert_resource(DestructionState::with_max_debris(96));
    w.insert_resource(SoftWorld::new());
    w.insert_resource(PavilionSoft::default());
    w.insert_resource(CitadelFires::default());
}

fn load_scene(w: &mut World, scene: u8, note_code: u8) {
    let target_scene = scene.min(LAST_SCENE);
    clear_scene_world(w);
    {
        let mut st = w.resource_mut::<State>();
        st.scene = target_scene;
        st.scene_ticks = 0;
        st.camera = OrbitCamera::for_scene(target_scene);
        st.blast_intact = true;
        st.gust_ticks = 0;
        st.jellies = 2;
        st.flying = travels(target_scene);
        st.flight_ticks = 0;
        st.look = [0.0; 2];
        st.gust = 0;
        st.pointer_down = false;
        st.pointer_travel = 0.0;
        if note_code != 0 {
            st.set_note(note_code);
        } else {
            st.note_code = 0;
            st.note_ttl = 0;
        }
    }
    match target_scene {
        0 => scene_dusk::setup(w),
        1 => scene_harbor::setup(w),
        2 => scene_blast::setup(w),
        3 => scene_soft::setup(w),
        CITADEL => {
            let tick = w.resource::<State>().total_ticks;
            scene_citadel::setup(w, tick);
        }
        // The wood is a look alone: nothing in the world to set up.
        _ => {}
    }
}

/// Sends a gust through the wood's crowns from where the eye stands.
fn gust(w: &mut World) {
    let mut st = w.resource_mut::<State>();
    let (eye, _) = scene_woods::eye_and_target(st.flight_ticks, st.look);
    st.gust = (st.total_ticks as u32).max(1);
    st.gust_at = eye.z;
    st.set_note(19);
}

fn handle_primary_act(w: &mut World) {
    let (scene, total_ticks, serial) = {
        let mut st = w.resource_mut::<State>();
        st.serial = st.serial.wrapping_add(1);
        (st.scene, st.total_ticks, st.serial)
    };
    match scene {
        0 => {
            let offset_x = ((serial % 5) as f32 - 2.0) * 1.1;
            scene_dusk::launch_lantern(w, Vec3::new(offset_x, 1.35, -0.6), serial);
            w.resource_mut::<State>().set_note(1);
        }
        1 => {
            let offset_x = ((serial % 5) as f32 - 2.0) * 1.3;
            let offset_z = ((serial % 3) as f32 - 1.0) * 1.4 - 0.8;
            scene_harbor::drop_cargo(w, Vec3::new(offset_x, 4.2, offset_z), serial);
            w.resource_mut::<State>().set_note(7);
        }
        2 => {
            scene_blast::detonate_main_tower(w, total_ticks, serial);
            let mut st = w.resource_mut::<State>();
            st.blast_intact = false;
            st.blast_detonations = st.blast_detonations.saturating_add(1);
            st.camera.add_trauma(0.85);
            st.set_note(10);
        }
        3 => {
            scene_soft::trigger_wind_gust(w, total_ticks);
            let mut st = w.resource_mut::<State>();
            st.gust_ticks = 90;
            st.set_note(12);
        }
        CITADEL => {
            scene_citadel::kindle_next(w, serial, total_ticks);
            w.resource_mut::<State>().set_note(16);
        }
        _ => gust(w),
    }
}

fn handle_secondary_act(w: &mut World) {
    let (scene, serial) = {
        let mut st = w.resource_mut::<State>();
        st.serial = st.serial.wrapping_add(1);
        (st.scene, st.serial)
    };
    match scene {
        0 => {
            let mut st = w.resource_mut::<State>();
            st.tod_preset = (st.tod_preset + 1) % 4;
            st.set_note(6);
        }
        1 => {
            let mut st = w.resource_mut::<State>();
            st.sea_preset = (st.sea_preset + 1) % 3;
            st.set_note(8);
        }
        2 => {
            load_scene(w, 2, 11);
        }
        3 => {
            let ox = ((serial % 3) as f32 - 1.0) * 0.45;
            scene_soft::drop_new_jelly(w, Vec3::new(ox, 4.0, 0.3), serial);
            let mut st = w.resource_mut::<State>();
            st.jellies = (st.jellies + 1).min(6);
            st.set_note(14);
        }
        CITADEL => {
            let mut st = w.resource_mut::<State>();
            if st.flying {
                land_flight(&mut st);
                st.set_note(18);
            } else {
                st.flying = true;
                st.flight_ticks = 0;
                st.set_note(17);
            }
        }
        _ => {
            // The walk stops and goes on from where it stood.
            let mut st = w.resource_mut::<State>();
            st.flying = !st.flying;
            let code = if st.flying { 21 } else { 20 };
            st.set_note(code);
        }
    }
}

/// Hands the camera from the flight to an orbit about where it was looking.
fn land_flight(st: &mut State) {
    let (eye, target) = scene_citadel::flight(st.flight_ticks as f32 * DT);
    st.camera = OrbitCamera::looking(eye, target, st.camera.far);
    st.flying = false;
}

fn handle_tap_ray(w: &mut World, px: f32, py: f32, viewport: [f32; 2]) {
    let (scene, cam, total_ticks, serial) = {
        let mut st = w.resource_mut::<State>();
        st.serial = st.serial.wrapping_add(1);
        (st.scene, st.camera, st.total_ticks, st.serial)
    };
    let (origin, dir) = cam.screen_ray(px, py, viewport, total_ticks);

    match scene {
        0 => {
            let hit =
                intersect_plane_y(origin, dir, 1.2, 32.0).unwrap_or(Vec3::new(0.0, 1.4, -0.8));
            scene_dusk::launch_lantern(w, hit, serial);
            w.resource_mut::<State>().set_note(1);
        }
        1 => {
            let hit =
                intersect_plane_y(origin, dir, 0.0, 36.0).unwrap_or(Vec3::new(0.0, 0.0, -1.0));
            scene_harbor::drop_cargo(w, Vec3::new(hit.x, 4.2, hit.z), serial);
            w.resource_mut::<State>().set_note(7);
        }
        2 => {
            // Hit nearest intact structure or barrel along the ray, or fall back to ground plane!
            let mut best: Option<(f32, Vec3)> = None;
            w.query::<(&Transform, &Destructible)>()
                .for_each(|(tr, _)| {
                    if let Some(t) = ray_hits_sphere(origin, dir, tr.0.translation, 1.15) {
                        if best.is_none_or(|(bt, _)| t < bt) {
                            best = Some((t, tr.0.translation));
                        }
                    }
                });
            let hit = best
                .map(|(_, pos)| pos)
                .or_else(|| intersect_plane_y(origin, dir, 0.4, 42.0))
                .unwrap_or(Vec3::new(-1.5, 1.0, -1.5));
            scene_blast::trigger_blast(
                w,
                hit,
                5.4,
                122.0,
                total_ticks,
                4099u32.wrapping_add(serial.wrapping_mul(53)),
            );
            let mut st = w.resource_mut::<State>();
            st.blast_intact = false;
            st.blast_detonations = st.blast_detonations.saturating_add(1);
            st.camera.add_trauma(0.68);
            st.set_note(9);
        }
        CITADEL => {
            if scene_citadel::kindle_at_ray(w, origin, dir, total_ticks) {
                w.resource_mut::<State>().set_note(16);
            }
        }
        WOODS => gust(w),
        _ => {
            // Check upper banner/rope plane first (y = 3.2 m); if a banner/rope is plucked, ripple it!
            let upper =
                intersect_plane_y(origin, dir, 3.2, 26.0).unwrap_or(Vec3::new(0.0, 3.2, 0.0));
            if scene_soft::pluck_at(w, upper, dir) {
                w.resource_mut::<State>().set_note(13);
            } else {
                let floor_hit =
                    intersect_plane_y(origin, dir, 1.4, 26.0).unwrap_or(Vec3::new(0.0, 1.4, 0.3));
                scene_soft::drop_new_jelly(w, Vec3::new(floor_hit.x, 4.0, floor_hit.z), serial);
                let mut st = w.resource_mut::<State>();
                st.jellies = (st.jellies + 1).min(6);
                st.set_note(14);
            }
        }
    }
}

fn apply_command(w: &mut World, cmd: Command) {
    match cmd {
        Command::Scene(idx) => {
            load_scene(w, idx, 0);
        }
        Command::Act => handle_primary_act(w),
        Command::Secondary => handle_secondary_act(w),
        Command::TimeNext => {
            let mut st = w.resource_mut::<State>();
            st.tod_preset = (st.tod_preset + 1) % 4;
            st.set_note(6);
        }
        Command::ToggleGi => {
            let mut st = w.resource_mut::<State>();
            st.gi_on = !st.gi_on;
            let code = if st.gi_on { 2 } else { 3 };
            st.set_note(code);
        }
        Command::ToggleRays => {
            let mut st = w.resource_mut::<State>();
            st.rays_on = !st.rays_on;
            let code = if st.rays_on { 4 } else { 5 };
            st.set_note(code);
        }
        Command::SeaNext => {
            let mut st = w.resource_mut::<State>();
            st.sea_preset = (st.sea_preset + 1) % 3;
            st.set_note(8);
        }
        Command::Zoom(delta) => {
            w.resource_mut::<State>().camera.zoom(delta as f32 * 0.85);
        }
        Command::Reset => {
            let scene = w.resource::<State>().scene;
            let code = if scene == 2 { 11 } else { 15 };
            load_scene(w, scene, code);
        }
        Command::ToggleHud => {
            let mut st = w.resource_mut::<State>();
            st.hud_hidden = !st.hud_hidden;
        }
    }
}

/// Computes the plain JSON HUD string directly from a live [`Sim`] (used by iOS Metal host).
pub fn hud_json_from_sim(sim: &Sim) -> String {
    let st = *sim.world().resource::<State>();
    encode_hud_json(&st.snapshot())
}

/// Registers all GPU producers for the 5-scene Spectacle showcase (all opt-in by the app).
pub fn producers(r: &mut Renderer) {
    r.msaa(exact_game_render_core::SampleCount::Four);
    let (solids, _) = shapes::build_solids();
    r.add(solids);
    r.add(Particles3D::new());
    r.add(WaterRenderer::new());
    r.add(BlastPlumeRenderer::new());
    r.add(ScorchDecalRenderer::new());
    r.add(SoftRenderer::new());
    // The wood: its own sun cascades, fitted only while it is shown.
    r.add(Grove::new());
    r.add(
        Post::new()
            .lit()
            .effect::<AmbientOcclusion>()
            .effect::<Bloom>()
            .effect::<AtmosphericFog>()
            .effect::<RadianceCascades>()
            .effect::<ShockwaveDistort>()
            .effect::<WoodsLens>()
            .effect::<AgxToneMap>()
            .effect::<Film>(),
    );
    // Both Web and Apple Metal hosts attach the main 3D canvas as ViewId(0).
    r.light(ViewId(0));
}

/// Keyboard action bindings shared across Web and native Apple hosts.
pub fn bindings() -> Bindings {
    let mut b = Bindings::new();
    let _ = b.bind_action(Player(0), "scene0", "Digit1");
    let _ = b.bind_action(Player(0), "scene1", "Digit2");
    let _ = b.bind_action(Player(0), "scene2", "Digit3");
    let _ = b.bind_action(Player(0), "scene3", "Digit4");
    let _ = b.bind_action(Player(0), "scene4", "Digit5");
    let _ = b.bind_action(Player(0), "scene5", "Digit6");
    let _ = b.bind_action(Player(0), "act", "Space");
    let _ = b.bind_action(Player(0), "secondary", "KeyE");
    let _ = b.bind_action(Player(0), "reset", "KeyR");
    let _ = b.bind_action(Player(0), "toggle_hud", "KeyH");
    b
}

/// Native Apple Metal host specification for `exact-apple-world` per-app linking (P9).
pub fn hosted_spec() -> exact_game_hosted::HostSpec {
    let mut spec = exact_game_hosted::HostSpec::standalone(
        |_| {
            Ok(GameOrigin::of::<SpectacleGame>(
                IDENTITY,
                data::encode(&Args::default()),
                SEED,
                producers,
            ))
        },
        bindings(),
    );
    spec.post_topic = Some(SAY);
    spec.record = Some(Box::new(|sim: &Sim, _unread: Unread<'_>| {
        Ok((hud_json_from_sim(sim), Vec::new()))
    }));
    spec
}

/// The 6-scene interactive Spectacle showcase game.
pub struct SpectacleGame;

impl Game for SpectacleGame {
    type Args = Args;

    fn registration() -> Registration {
        let reg = Registration::new()
            .hz(60)
            .list(list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_3d::effects_list())
            .list(exact_game_3d::particles_list())
            .list(exact_game_post::list())
            .list(exact_game_post::ao_list())
            .list(exact_game_post::bloom_list())
            .list(exact_game_atmosphere::list())
            .list(exact_game_water::list())
            .list(exact_game_water_physics::list())
            .list(exact_game_destruction::list())
            .list(exact_game_beechwood::grove::list())
            .list(exact_game_beechwood::finish::list());
        let reg = register_physics(reg);
        register_soft(reg)
    }

    fn setup(w: &mut World, args: &Args) {
        let initial = args.scene.min(LAST_SCENE);
        w.insert_resource(State::new(initial));
        load_scene(w, initial, 0);
    }

    fn tick(w: &mut World, input: &Input, _args: &Args) {
        // 1. Drain Contract UI / Web bridge text messages on topic `SAY`.
        let mut cmds: Vec<Command> = Vec::new();
        for msg in input.messages() {
            if msg.topic == SAY {
                if let Ok(text) = msg.value::<String>() {
                    if let Some(cmd) = parse_command(&text) {
                        cmds.push(cmd);
                    }
                } else if let Ok(text) = core::str::from_utf8(&msg.payload) {
                    if let Some(cmd) = parse_command(text) {
                        cmds.push(cmd);
                    }
                }
            }
        }
        for cmd in cmds {
            apply_command(w, cmd);
        }

        // 2. Keyboard shortcuts (edge-triggered so held keys fire once).
        let p0 = input.player(Player(0));
        let keys_scene = [
            p0.pressed("scene0"),
            p0.pressed("scene1"),
            p0.pressed("scene2"),
            p0.pressed("scene3"),
            p0.pressed("scene4"),
            p0.pressed("scene5"),
        ];
        let key_act = p0.pressed("act");
        let key_sec = p0.pressed("secondary");
        let key_rst = p0.pressed("reset");
        let key_hud = p0.pressed("toggle_hud");

        let (prev_scenes, prev_act, prev_sec, prev_rst, prev_hud) = {
            let mut st = w.resource_mut::<State>();
            let prev = (
                st.prev_scene_keys,
                st.prev_act,
                st.prev_secondary,
                st.prev_reset,
                st.prev_hud,
            );
            st.prev_scene_keys = keys_scene;
            st.prev_act = key_act;
            st.prev_secondary = key_sec;
            st.prev_reset = key_rst;
            st.prev_hud = key_hud;
            prev
        };
        for i in 0..keys_scene.len() {
            if keys_scene[i] && !prev_scenes[i] {
                apply_command(w, Command::Scene(i as u8));
            }
        }
        if key_act && !prev_act {
            apply_command(w, Command::Act);
        }
        if key_sec && !prev_sec {
            apply_command(w, Command::Secondary);
        }
        if key_rst && !prev_rst {
            apply_command(w, Command::Reset);
        }
        if key_hud && !prev_hud {
            apply_command(w, Command::ToggleHud);
        }

        // 3. Unified touch & mouse pointer handling: drag >= 6 pt orbits, tap < 6 pt raycasts!
        let mut tap_at: Option<([f32; 2], [f32; 2])> = None;
        for ptr in p0.pointers() {
            let at = [ptr.position[0] as f32 / 64.0, ptr.position[1] as f32 / 64.0];
            let view_sz = [
                (ptr.view_size[0] as f32 / 64.0).max(1.0),
                (ptr.view_size[1] as f32 / 64.0).max(1.0),
            ];
            let mut st = w.resource_mut::<State>();
            match ptr.phase {
                PointerPhase::Down => {
                    // A finger takes the camera from the flight where it is;
                    // the wood's walk goes on under it.
                    if st.flying && st.scene == CITADEL {
                        land_flight(&mut st);
                    }
                    st.pointer_down = true;
                    st.pointer_last = at;
                    st.pointer_travel = 0.0;
                }
                PointerPhase::Move => {
                    if st.pointer_down {
                        let dx = at[0] - st.pointer_last[0];
                        let dy = at[1] - st.pointer_last[1];
                        st.pointer_last = at;
                        st.pointer_travel += exact_game_core::math::sqrt(dx * dx + dy * dy);
                        if st.pointer_travel >= DRAG_THRESHOLD_PX {
                            if st.scene == WOODS {
                                scene_woods::drag(&mut st.look, dx, dy);
                            } else {
                                st.camera.orbit(dx, dy);
                            }
                        }
                    }
                }
                PointerPhase::Up => {
                    if st.pointer_down && st.pointer_travel < DRAG_THRESHOLD_PX {
                        tap_at = Some((at, view_sz));
                    }
                    st.pointer_down = false;
                    st.pointer_travel = 0.0;
                }
                PointerPhase::Cancel => {
                    st.pointer_down = false;
                    st.pointer_travel = 0.0;
                }
            }
        }
        if let Some(([px, py], view_sz)) = tap_at {
            handle_tap_ray(w, px, py, view_sz);
        }

        // 4. Advance active scene simulation & smooth transitions.
        let (scene, total_ticks, scene_ticks, sea_blend) = {
            let mut st = w.resource_mut::<State>();
            st.total_ticks = st.total_ticks.wrapping_add(1);
            st.scene_ticks = st.scene_ticks.wrapping_add(1);
            st.camera.decay_trauma(DT);
            if st.note_ttl > 0 {
                st.note_ttl -= 1;
            }
            if st.gust_ticks > 0 {
                st.gust_ticks -= 1;
            }
            let target_sea = f32::from(st.sea_preset % 3);
            let diff = target_sea - st.sea_blend;
            if diff.abs() < 0.008 {
                st.sea_blend = target_sea;
            } else {
                st.sea_blend += diff * 0.045;
            }
            (st.scene, st.total_ticks, st.scene_ticks, st.sea_blend)
        };

        match scene {
            0 => scene_dusk::tick(w, DT),
            1 => scene_harbor::tick(w, sea_blend, scene_ticks, total_ticks, DT),
            2 => {
                let trauma = scene_blast::tick(w, scene_ticks, total_ticks);
                if trauma > 0.0 {
                    w.resource_mut::<State>().camera.add_trauma(trauma);
                }
            }
            3 => {
                scene_soft::tick(w, scene_ticks, DT);
                if scene_ticks == 30 {
                    let mut st = w.resource_mut::<State>();
                    st.jellies = (st.jellies + 1).min(6);
                }
            }
            _ => {
                let mut st = w.resource_mut::<State>();
                if st.flying {
                    st.flight_ticks = st.flight_ticks.wrapping_add(1);
                }
            }
        }
    }

    fn present(read: &Read, p: &mut Present, _settings: &Settings) {
        // Invariant scope sequence across all scenes (LLP 1183 incremental Present):
        // one global scope + fixed per-component entity scopes.
        p.global(|out| {
            let st = *out.resource::<State>(read);
            out.look(Publish::new(HUD_JSON, &encode_hud_json(&st.snapshot())));
            match st.scene {
                0 => scene_dusk::present_global(out, st.tod_preset, st.total_ticks),
                1 => scene_harbor::present_global(out, st.sea_blend, st.total_ticks),
                2 => scene_blast::present_global(read, out, st.total_ticks),
                3 => scene_soft::present_global(read, out),
                CITADEL => scene_citadel::present_global(read, out, st.total_ticks),
                _ => scene_woods::present_global(out, st.gust, st.gust_at),
            }
        });
        scene_dusk::present_entities(read, p);
        scene_harbor::present_entities(read, p);
        scene_blast::present_entities(read, p);
    }

    fn view(read: &Read, v: &mut ViewTick) {
        let st = *read.resource::<State>();
        let (pose, lens) = if st.scene == WOODS {
            let pose = scene_woods::pose(st.flight_ticks, st.look);
            (pose, scene_woods::lens())
        } else if st.scene == CITADEL && st.flying {
            let (eye, target) = scene_citadel::flight(st.flight_ticks as f32 * DT);
            (look_pose(eye, target), Lens::perspective(FOV_Y, NEAR_PLANE))
        } else {
            let pose = st.camera.pose(st.total_ticks);
            (pose, Lens::perspective(FOV_Y, NEAR_PLANE))
        };
        v.camera(Camera::new(pose, lens));
        match st.scene {
            0 => scene_dusk::post(v, st.tod_preset, st.gi_on, st.rays_on, st.total_ticks),
            1 => scene_harbor::post(v, st.sea_blend),
            2 => scene_blast::post(read, v, st.total_ticks),
            3 => scene_soft::post(v),
            CITADEL => scene_citadel::post(v, st.total_ticks),
            _ => scene_woods::post(v, st.total_ticks),
        }
    }
}

impl exact_game_web::WebGame for SpectacleGame {
    fn identity() -> Identity {
        IDENTITY
    }

    fn inspect(sim: &Sim) -> String {
        hud_json_from_sim(sim)
    }

    fn producers(r: &mut exact_game_web::Renderer) {
        producers(r);
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(SpectacleGame);
#[cfg(target_arch = "wasm32")]
exact_game_web::export_bridge!();
