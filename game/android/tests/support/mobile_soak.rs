//! Shared 300-frame deterministic hostless mobile lifecycle soak (`LLP 1226.004 D3`).
//!
//! Included by both `apple/world/tests/mobile_soak.rs` and
//! `game/android/tests/mobile_soak.rs` so both mobile hosts execute the exact
//! same 5-phase lifecycle sequence and assert the exact same bit-identical
//! post-soak simulation world hash (`P11`, `P12`, `W1`).
#![allow(dead_code)]

use exact_game_2d::{Atlas, Shape, Sprites};
use exact_game_audio::{Audio, Envelope, Gain, Oscillator, SoundId, Source, Wave};
use exact_game_audio_player::{BatchQueue, Player as AudioPlayer};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{
    data, Camera, CueKind, Data, Game, Identity, Inbound, Input as SimInput, Lens, Player,
    PointerPhase, Present, Read, Registration, Settings, Sim, Transform, ViewTick,
    World as SimWorld,
};
use exact_game_host::{
    pressure_max_hz, Event, Format, Frame, FrameClock, HostTime, Level, Origin as HostOrigin,
    Refusal, RenderScale, ViewFacts, WallTime, WorldAnchor, WorldHaptic,
};
use exact_game_hosted::HostedWorld;
use exact_game_input::{AxisConfig, Bindings};
use exact_game_session::{Origin as SessionOrigin, Session};
use exact_game_sound::Sound;
use exact_gpu_device::{Command, Kind, TextureUsage};
use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};

pub const PERIOD_NS: u64 = 16_666_667;
pub const AUDIO_RATE: u32 = 48_000;
pub const SOAK_HZ: u32 = 60;
pub const SOAK_FRAMES: u64 = 300;
pub const SOAK_IDENTITY: Identity = Identity {
    logic: 0x1226_0004_0001,
    content: 1,
};
pub const SOAK_SEED: u64 = 0x50A4_1226;
/// Bit-identical final simulation world hash pinned across both `apple/world` and `game/android` (`LLP 1226.004 D3`).
pub const PINNED_SOAK_HASH: u64 = 4_994_773_014_310_968_089;
pub const CHIME: SoundId = SoundId::named("soak.chime");
pub type PressureLog = Arc<Mutex<Vec<(Level, Level, u32, RenderScale)>>>;
pub const SOAK_CUE: CueKind = CueKind::named("soak.cue");

/// Arguments for [`SoakGame`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct SoakArgs;

/// Deterministic simulation state tracked across all 300 mobile lifecycle frames.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct SoakState {
    pub x: f32,
    pub y: f32,
    pub actions: u32,
    pub touches: u32,
    pub posts: u32,
    pub ticks: u64,
}

/// Cue emitted when `SoakGame` performs an action (drives haptics + sound).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct SoakCue {
    pub seq: u32,
    pub kind: u8,
}

exact_game_core::components! {
    resources: [SoakState],
    cues: [SOAK_CUE],
}

pub struct SoakGame;

impl Game for SoakGame {
    type Args = SoakArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
    }

    fn setup(w: &mut SimWorld, _: &SoakArgs) {
        w.insert_resource(SoakState {
            x: 0.0,
            y: 0.0,
            actions: 0,
            touches: 0,
            posts: 0,
            ticks: 0,
        });
        w.spawn(Transform(Pose::IDENTITY));
    }

    fn tick(w: &mut SimWorld, input: &SimInput, _: &SoakArgs) {
        let p0 = input.player(Player(0));
        let stick = p0.axis("move");
        let pressed_act = p0.pressed("act");
        let pressed_jump = p0.pressed("jump");
        let pointer_down = p0.pointers().any(|p| p.phase == PointerPhase::Down);
        let burst_posts = input
            .messages()
            .iter()
            .filter(|m| m.topic == "burst")
            .count() as u32;

        let mut cue_kind: Option<u8> = None;
        let mut seq = 0u32;
        {
            let mut state = w.resource_mut::<SoakState>();
            state.ticks += 1;
            state.x += stick[0] * 0.25;
            state.y += stick[1] * 0.25;
            if pressed_act {
                state.actions += 1;
                state.x += 1.0;
                cue_kind = Some(1);
                seq = state.actions;
            }
            if pressed_jump {
                state.actions += 1;
                state.y += 1.0;
                cue_kind = Some(2);
                seq = state.actions;
            }
            if pointer_down {
                state.touches += 1;
                cue_kind = Some(1);
                seq = state.actions + state.touches;
            }
            if burst_posts > 0 {
                state.posts += burst_posts;
                state.actions += burst_posts;
            }
        }
        if let Some(kind) = cue_kind {
            w.cue(SOAK_CUE, None, SoakCue { seq, kind });
            exact_game_audio::play(w, CHIME).gain(Gain::new(0.55));
        }
    }

    fn present(w: &Read<'_>, p: &mut Present<'_>, _: &Settings) {
        let state = w.resource::<SoakState>();
        p.global(|out| {
            out.instance("avatar").look(Shape::circle(
                0.5 + (state.x.abs() % 0.25),
                [90, 200, 120, 255],
            ));
        });
    }

    fn view(_: &Read<'_>, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 10.0),
                ..Pose::IDENTITY
            },
            Lens::orthographic(8.0),
        ));
    }
}

pub fn soak_bindings() -> Bindings {
    let mut b = Bindings::new();
    let unit = AxisConfig::new(0.0, 1.0).expect("valid unit axis");
    b.bind_composite(Player(0), "move", ["KeyW", "KeyS", "KeyA", "KeyD"], unit)
        .expect("move keys");
    b.bind_axis(
        Player(0),
        "move",
        "GamepadLeftStick",
        AxisConfig::new(0.15, 1.0).expect("stick axis"),
    )
    .expect("stick binding");
    b.bind_action(Player(0), "act", "KeyE").expect("key act");
    b.bind_action(Player(0), "jump", "GamepadSouth")
        .expect("pad jump");
    b.validate().expect("bindings valid");
    b
}

pub fn soak_audio_bank() -> Audio {
    Audio::new().sound(
        "soak.chime",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
            seconds: 0.25,
            envelope: Envelope {
                attack: 0.002,
                decay: 0.04,
                sustain: 0.4,
                release: 0.03,
            },
        }),
    )
}

pub fn open_audio_player(bank: &Audio) -> AudioPlayer {
    let mut player = AudioPlayer::new(AUDIO_RATE, SOAK_HZ, 0, true);
    player.input = bank.encode();
    assert_eq!(player.open(), 0, "soak AudioPlayer opens sound bank");
    player.reserve(64, 1024);
    player
}

pub fn soak_record_json(sim: &Sim) -> String {
    let st = sim.world().resource::<SoakState>();
    format!(
        "{{\"ticks\":{},\"actions\":{},\"touches\":{},\"posts\":{}}}",
        st.ticks, st.actions, st.touches, st.posts
    )
}

/// Projects one canonical centered `WorldAnchor` whose screen position is invariant to
/// safe-area inset updates at a fixed viewport size (`LLP 1226.004 D3`).
pub fn soak_world_anchors(view_points: [f64; 2]) -> Vec<WorldAnchor> {
    vec![WorldAnchor {
        id: 1,
        screen_x: (view_points[0] * 0.5) as f32,
        screen_y: (view_points[1] * 0.5) as f32,
        depth: 0.5,
        visible: true,
    }]
}

pub fn parse_soak_post(_: HostOrigin, text: &str) -> Result<Inbound, Refusal> {
    if text == "burst" {
        Ok(Inbound {
            topic: "burst".into(),
            payload: data::encode(&1u32),
        })
    } else {
        Err(Refusal(format!("unknown soak post: {text}")))
    }
}

/// Builds a fresh `HostedWorld` configured with `SoakGame`, 2D sprites producer, HUD record
/// callback, haptic cue extractor, sound batch handoff queue, and pressure observer hook.
pub fn build_soak_hosted(queue: BatchQueue, pressure_log: PressureLog) -> (HostedWorld, Audio) {
    let bank = soak_audio_bank();
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(SessionOrigin::of::<SoakGame>(
                SOAK_IDENTITY,
                data::encode(&SoakArgs),
                SOAK_SEED,
                |renderer| {
                    let atlas = Atlas::flat(
                        1,
                        2,
                        &[
                            [120, 210, 255, 255],
                            [255, 210, 90, 255],
                            [90, 140, 210, 255],
                            [20, 24, 32, 255],
                        ],
                    );
                    renderer.add(Sprites::new(atlas).shapes());
                },
            ))
        })
        .expect("soak session makes");
    session.devices(soak_bindings()).expect("soak bindings");

    let haptic_reader = session.reader();
    let sound_reader = session.reader();
    let mut sound = Sound::new(&bank, sound_reader);
    sound.open(AUDIO_RATE);

    let world = HostedWorld::new(session, None)
        .expect("soak HostedWorld constructs")
        .with_posts(parse_soak_post)
        .with_record(|sim| Some(soak_record_json(sim)))
        .with_haptics(move |session| {
            let mut cues = Vec::new();
            let _ = session.take(&haptic_reader, &mut |_, unread| {
                for entry in unread.entries {
                    if let exact_game_session::Entry::Out {
                        out: exact_game_core::Outbound::Cue(raw),
                        ..
                    } = entry
                    {
                        if raw.key.kind == SOAK_CUE.id {
                            if let Ok(cue) = raw.value::<SoakCue>() {
                                cues.push(WorldHaptic::new(cue.kind, 0.7, 0.5));
                            }
                        }
                    }
                }
            });
            cues
        })
        .with_sound_sink(move |session| {
            let reader = sound.reader().clone();
            let _ = session.take(&reader, &mut |sim, unread| {
                sound.take(sim, unread);
                if !sound.output.is_empty() {
                    let _ = queue.try_push(sim.tick().0, &sound.output);
                }
            });
        })
        .with_pressure_hook(move |mem, therm, scale| {
            let max_hz = pressure_max_hz(mem, therm, NonZeroU32::new(120).unwrap()).get();
            pressure_log
                .lock()
                .unwrap()
                .push((mem, therm, max_hz, scale));
        });
    (world, bank)
}

fn kind_tag(kind: Kind) -> u8 {
    kind as u8
}

/// Tracks every GPU handle created/destroyed across frames and generations (`LLP 1226.004 D3`).
#[derive(Default)]
pub struct GpuHandleTracker {
    pub current_generation: u32,
    live: BTreeSet<(u8, u32, u32)>,
    retired: BTreeSet<(u8, u32, u32)>,
    pub total_creates: u64,
    pub total_destroys: u64,
    pub seen_generations: BTreeSet<u32>,
    pub last_render_target_px: Option<[u32; 2]>,
}

impl GpuHandleTracker {
    pub fn on_lose_and_recover(&mut self, new_generation: u32) -> Result<(), String> {
        if new_generation <= self.current_generation {
            return Err(format!(
                "recovery generation {new_generation} must advance past {}",
                self.current_generation
            ));
        }
        let stale: Vec<_> = self
            .live
            .iter()
            .copied()
            .filter(|&(_, _, g)| g < new_generation)
            .collect();
        for h in stale {
            self.live.remove(&h);
            self.retired.insert(h);
        }
        self.current_generation = new_generation;
        Ok(())
    }

    fn create(&mut self, kind: Kind, index: u32, generation: u32) -> Result<(), String> {
        if generation < self.current_generation {
            return Err(format!(
                "created handle ({kind:?}, {index}, gen={generation}) on retired generation < {}",
                self.current_generation
            ));
        }
        let key = (kind_tag(kind), index, generation);
        if self.retired.contains(&key) {
            return Err(format!("reused retired GPU handle {key:?}"));
        }
        if !self.live.insert(key) {
            return Err(format!("leaked/duplicate live GPU handle {key:?}"));
        }
        self.seen_generations.insert(generation);
        self.total_creates += 1;
        Ok(())
    }

    fn destroy(&mut self, kind: Kind, index: u32, generation: u32) -> Result<(), String> {
        let key = (kind_tag(kind), index, generation);
        if !self.live.remove(&key) {
            return Err(format!("destroyed unknown or retired GPU handle {key:?}"));
        }
        self.retired.insert(key);
        self.total_destroys += 1;
        Ok(())
    }

    pub fn check_frame(&mut self, frame: &Frame) -> Result<(), String> {
        for cmd in &frame.commands {
            match cmd {
                Command::CreateBuffer(h, _) => self.create(Kind::Buffer, h.index, h.generation)?,
                Command::CreateTexture(h, desc) => {
                    self.create(Kind::Texture, h.index, h.generation)?;
                    if desc.usage.contains(TextureUsage::RENDER_ATTACHMENT) {
                        self.last_render_target_px = Some([desc.size.width, desc.size.height]);
                    }
                }
                Command::CreateTextureView(h, _) => {
                    self.create(Kind::TextureView, h.index, h.generation)?
                }
                Command::CreateSampler(h, _) => {
                    self.create(Kind::Sampler, h.index, h.generation)?
                }
                Command::CreateShaderModule(h, _, _)
                | Command::CreateBakedShaderModule(h, _, _) => {
                    self.create(Kind::ShaderModule, h.index, h.generation)?
                }
                Command::CreateBindGroupLayout(h, _) => {
                    self.create(Kind::BindGroupLayout, h.index, h.generation)?
                }
                Command::CreatePipelineLayout(h, _) => {
                    self.create(Kind::PipelineLayout, h.index, h.generation)?
                }
                Command::CreateRenderPipeline(h, _) => {
                    self.create(Kind::RenderPipeline, h.index, h.generation)?
                }
                Command::CreateBindGroup(h, _, _) => {
                    self.create(Kind::BindGroup, h.index, h.generation)?
                }
                Command::Destroy(kind, h) => self.destroy(*kind, h.index, h.generation)?,
                _ => {}
            }
        }
        Ok(())
    }
}

/// Admission outcome returned by [`MobileHostDriver`] methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmitOutcome {
    Queued,
    Full,
}

pub fn map_admit(res: Result<(), Refusal>) -> Result<AdmitOutcome, String> {
    match res {
        Ok(()) => Ok(AdmitOutcome::Queued),
        Err(Refusal(why))
            if why.contains("full") || why.contains("capacity") || why.contains("room") =>
        {
            Ok(AdmitOutcome::Full)
        }
        Err(Refusal(why)) => Err(why),
    }
}

/// Seeded faults for W1 negative testing (`LLP 1226.004 D3`, `W1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoakFaults {
    pub inject_reused_handle: bool,
    pub skip_pressure_render_scale: bool,
    pub skip_recover_rebind: bool,
    pub drop_on_backpressure_full: bool,
}

/// Platform host seam exercised identically by `apple/world` and `game/android`.
pub trait MobileHostDriver {
    fn bind_shaders(&mut self, format: Format, generation: u32) -> Result<(), String>;
    fn set_view(&mut self, facts: ViewFacts) -> Result<[u32; 2], String>;
    fn internal_pixels(&self) -> Option<[u32; 2]>;
    fn send_key(&mut self, at: HostTime, code: &str, down: bool) -> Result<AdmitOutcome, String>;
    fn send_touch(
        &mut self,
        at: HostTime,
        phase: PointerPhase,
        points: [f32; 2],
    ) -> Result<AdmitOutcome, String>;
    fn send_pad_button(&mut self, at: HostTime, down: bool) -> Result<AdmitOutcome, String>;
    fn send_pad_axis_x(&mut self, at: HostTime, value: f32) -> Result<AdmitOutcome, String>;
    fn send_post(&mut self, at: HostTime, text: &str) -> Result<AdmitOutcome, String>;
    fn send_state(&mut self, event: Event, at: WallTime) -> Result<(), String>;
    fn send_pressure(&mut self, memory: Level, thermal: Level);
    fn step_frame(&mut self, clock: FrameClock, out: &mut Frame) -> Result<(), String>;
    fn poll_record(&mut self) -> Result<Option<String>, String>;
    fn poll_anchors(&mut self, view_points: [f64; 2]) -> Vec<WorldAnchor>;
    fn drain_haptics(&mut self) -> Vec<WorldHaptic>;
    fn world_hash(&self) -> u64;
    fn state_snapshot(&self) -> SoakState;
}

/// Summary returned by [`run_300_frame_soak`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoakSummary {
    pub final_hash: u64,
    pub state_ticks: u64,
    pub actions: u32,
    pub touches: u32,
    pub posts: u32,
    pub haptics_drained: usize,
    pub audio_nonzero_samples: usize,
    pub gpu_creates: u64,
    pub generation_after_recover: u32,
    pub backpressure_full_hits: u32,
}

/// Runs the exact canonical 300-frame mobile lifecycle soak against any [`MobileHostDriver`].
pub fn run_300_frame_soak<D: MobileHostDriver>(
    driver: &mut D,
    audio_queue: &BatchQueue,
    audio_player: &mut AudioPlayer,
    pressure_log: &PressureLog,
    faults: SoakFaults,
) -> Result<SoakSummary, String> {
    let base_view = ViewFacts {
        points: [390.0, 844.0],
        scale: 2.0,
        safe: [47.0, 0.0, 34.0, 0.0],
    };
    driver.bind_shaders(Format::Rgba8Unorm, 0)?;
    let px = driver.set_view(base_view)?;
    if px != [780, 1688] {
        return Err(format!("initial surface pixels mismatch: {px:?}"));
    }

    let mut tracker = GpuHandleTracker::default();
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    for warm in 0..2u64 {
        frame.commands.clear();
        frame.bytes.clear();
        driver.step_frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(0),
                period: PERIOD_NS,
            },
            &mut frame,
        )?;
        tracker.check_frame(&frame)?;
        if warm == 0 && faults.inject_reused_handle {
            tracker.check_frame(&frame)?;
        }
    }

    let mut haptics_drained = 0usize;
    let mut audio_nonzero_samples = 0usize;
    let mut pcm = Vec::new();
    let mut pending_burst: Vec<&'static str> = Vec::new();
    let mut records_seen = 0usize;
    let mut generation = 0u32;
    let mut backpressure_full_hits = 0u32;

    for step in 1..=SOAK_FRAMES {
        let now_ns = step * PERIOD_NS;
        let at = HostTime(now_ns);
        let wall = WallTime(1_700_000_000_000_000_000 + now_ns);

        // Phase 1 (frames 1..=60): nominal play with keyboard, touch, and DeviceEvent::Pad.
        if (1..=60).contains(&step) {
            match step {
                5 => assert_eq!(driver.send_key(at, "KeyE", true)?, AdmitOutcome::Queued),
                8 => assert_eq!(driver.send_key(at, "KeyE", false)?, AdmitOutcome::Queued),
                12 => assert_eq!(
                    driver.send_touch(at, PointerPhase::Down, [120.0, 200.0])?,
                    AdmitOutcome::Queued
                ),
                15 => assert_eq!(
                    driver.send_touch(at, PointerPhase::Move, [140.0, 210.0])?,
                    AdmitOutcome::Queued
                ),
                18 => assert_eq!(
                    driver.send_touch(at, PointerPhase::Up, [140.0, 210.0])?,
                    AdmitOutcome::Queued
                ),
                25 => {
                    assert_eq!(driver.send_pad_axis_x(at, 0.75)?, AdmitOutcome::Queued);
                    assert_eq!(driver.send_pad_button(at, true)?, AdmitOutcome::Queued);
                }
                30 => assert_eq!(driver.send_pad_button(at, false)?, AdmitOutcome::Queued),
                40 => {
                    assert_eq!(driver.send_pad_axis_x(at, 0.0)?, AdmitOutcome::Queued);
                    assert_eq!(driver.send_key(at, "KeyE", true)?, AdmitOutcome::Queued);
                }
                43 => assert_eq!(driver.send_key(at, "KeyE", false)?, AdmitOutcome::Queued),
                _ => {}
            }
        }

        // Phase 2 (frames 61..=120): mid-run resizes & safe-area inset updates preserving WorldAnchor.
        if (61..=120).contains(&step) {
            match step {
                65 => {
                    let safe_only = ViewFacts {
                        safe: [59.0, 0.0, 34.0, 0.0],
                        ..base_view
                    };
                    let before = driver.poll_anchors([390.0, 844.0]);
                    driver.set_view(safe_only)?;
                    let after = driver.poll_anchors([390.0, 844.0]);
                    if before != after || after.is_empty() {
                        return Err(format!(
                            "WorldAnchor shifted across safe-area-only update: {before:?} vs {after:?}"
                        ));
                    }
                }
                80 => {
                    let landscape = ViewFacts {
                        points: [844.0, 390.0],
                        scale: 2.0,
                        safe: [0.0, 47.0, 21.0, 47.0],
                    };
                    let px = driver.set_view(landscape)?;
                    if px != [1688, 780] {
                        return Err(format!("landscape resize mismatch: {px:?}"));
                    }
                }
                100 => {
                    driver.set_view(base_view)?;
                }
                _ => {}
            }
        }

        // Phase 3 (frames 121..=180): Nominal -> Fair -> Serious -> Critical pressure ramp.
        if !faults.skip_pressure_render_scale {
            match step {
                121 => driver.send_pressure(Level::Nominal, Level::Nominal),
                135 => driver.send_pressure(Level::Fair, Level::Fair),
                150 => driver.send_pressure(Level::Serious, Level::Serious),
                165 => driver.send_pressure(Level::Critical, Level::Critical),
                _ => {}
            }
        }

        // Phase 4 (frames 181..=220): Hide -> Lose -> Recover -> Show + sustained burst backpressure.
        match step {
            181 => driver.send_state(Event::Hide, wall)?,
            185 => driver.send_state(Event::Lose, wall)?,
            190 => {
                generation += 1;
                if !faults.skip_recover_rebind {
                    driver.send_state(Event::Recover, wall)?;
                    driver.bind_shaders(Format::Rgba8Unorm, generation)?;
                    driver.set_view(base_view)?;
                    tracker.on_lose_and_recover(generation)?;
                }
            }
            195 => {
                driver.send_state(Event::Show, wall)?;
                // Queue 40 rapid posts exceeding bounded queue capacity to exercise lossless retry.
                pending_burst.extend(std::iter::repeat_n("burst", 80));
            }
            _ => {}
        }

        // Phase 5 (frames 221..=300): restore Nominal pressure & full RenderScale.
        if step == 221 && !faults.skip_pressure_render_scale {
            driver.send_pressure(Level::Nominal, Level::Nominal);
        }

        // Retry queued burst posts honestly: never drop an un-admitted post unless fault-seeded.
        let mut idx = 0usize;
        while idx < pending_burst.len() {
            match driver.send_post(at, pending_burst[idx])? {
                AdmitOutcome::Queued => {
                    idx += 1;
                }
                AdmitOutcome::Full => {
                    backpressure_full_hits += 1;
                    if faults.drop_on_backpressure_full {
                        idx += 1;
                    } else {
                        break;
                    }
                }
            }
        }
        pending_burst.drain(..idx);

        // Execute the frame and validate GPU handle lifetimes & pressure scaling invariants.
        frame.commands.clear();
        frame.bytes.clear();
        driver.step_frame(
            FrameClock {
                began: at,
                target: at,
                period: PERIOD_NS,
            },
            &mut frame,
        )?;
        tracker.check_frame(&frame)?;

        if step == 65 {
            let after = driver.poll_anchors([390.0, 844.0]);
            if (after[0].screen_x - 195.0).abs() > 1e-3 || (after[0].screen_y - 422.0).abs() > 1e-3
            {
                return Err(format!(
                    "WorldAnchor shifted after safe-area-only frame: {:?}",
                    after[0]
                ));
            }
        }
        if step == 80 {
            let anchors = driver.poll_anchors([844.0, 390.0]);
            if (anchors[0].screen_x - 422.0).abs() > 1e-3
                || (anchors[0].screen_y - 195.0).abs() > 1e-3
            {
                return Err(format!("landscape anchor mismatch: {:?}", anchors[0]));
            }
        }
        if step == 170 {
            let expected_hz = pressure_max_hz(
                Level::Critical,
                Level::Critical,
                NonZeroU32::new(120).unwrap(),
            );
            if expected_hz.get() != 15 {
                return Err(format!("expected Critical max_hz 20, got {expected_hz}"));
            }
            let last_scale = pressure_log.lock().unwrap().last().map(|r| r.3);
            if last_scale != Some(RenderScale::Min) {
                return Err(format!(
                    "expected RenderScale::Min at Critical pressure, got {last_scale:?}"
                ));
            }
            let expected_internal = RenderScale::Min
                .scale_view_facts(base_view)
                .map_err(|r| r.0)?
                .1;
            if tracker.last_render_target_px != Some(expected_internal) {
                return Err(format!(
                    "GPU render target at Critical expected {expected_internal:?}, got {:?}",
                    tracker.last_render_target_px
                ));
            }
            if let Some(ipx) = driver.internal_pixels() {
                if ipx != expected_internal {
                    return Err(format!(
                        "internal pixels at Critical expected {expected_internal:?}, got {ipx:?}"
                    ));
                }
            }
        }
        if step == 230 {
            let last_scale = pressure_log.lock().unwrap().last().map(|r| r.3);
            if last_scale != Some(RenderScale::Full) {
                return Err(format!(
                    "expected RenderScale::Full after recovery to Nominal, got {last_scale:?}"
                ));
            }
            if tracker.last_render_target_px != Some([780, 1688]) {
                return Err(format!(
                    "GPU render target after Nominal recovery expected [780, 1688], got {:?}",
                    tracker.last_render_target_px
                ));
            }
        }

        if let Some(rec) = driver.poll_record()? {
            if !rec.starts_with('{') {
                return Err(format!("invalid HUD record: {rec}"));
            }
            records_seen += 1;
        }
        haptics_drained += driver.drain_haptics().len();

        let _ = audio_queue.drain_into(audio_player);
        audio_player.render_interleaved(256, &mut pcm);
        for &s in &pcm {
            if !s.is_finite() {
                return Err("non-finite audio PCM sample from Player".into());
            }
            if s.abs() > 1e-5 {
                audio_nonzero_samples += 1;
            }
        }
    }

    if !pending_burst.is_empty() {
        return Err(format!(
            "{} burst posts remained un-admitted after 300 frames",
            pending_burst.len()
        ));
    }
    if records_seen == 0 {
        return Err("expected HUD records during 300-frame soak".into());
    }
    let st = driver.state_snapshot();
    if st.posts != 80 {
        return Err(format!(
            "backpressure lost burst posts: expected 80, got {}",
            st.posts
        ));
    }
    if haptics_drained == 0 {
        return Err("expected drained WorldHaptic cues during 300-frame soak".into());
    }
    if audio_nonzero_samples == 0 {
        return Err("expected non-silent Player PCM from Sound batch handoff".into());
    }
    let log = pressure_log.lock().unwrap();
    if log.len() < 4 {
        return Err(format!(
            "expected >= 4 pressure ramp callbacks, observed {}",
            log.len()
        ));
    }
    if backpressure_full_hits == 0 {
        return Err("expected backpressure queue saturation (backpressure_full_hits > 0)".into());
    }
    if !tracker.seen_generations.contains(&1) {
        return Err("GPU handle tracker never observed recovered generation 1".into());
    }

    Ok(SoakSummary {
        final_hash: driver.world_hash(),
        state_ticks: st.ticks,
        actions: st.actions,
        touches: st.touches,
        posts: st.posts,
        haptics_drained,
        audio_nonzero_samples,
        gpu_creates: tracker.total_creates,
        generation_after_recover: tracker.current_generation,
        backpressure_full_hits,
    })
}
