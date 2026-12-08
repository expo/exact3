//! Deterministic 300-frame hostless mobile lifecycle soak on `apple/world`
//! (`LLP 1226.004 D3`). Exercises the exact shared soak through `RenderedWorld`,
//! `AppleDeviceEvent`, `WorldSurface`, `Sides` (anchors + haptics), and
//! `exact-game-audio-player::Player`.

#[path = "support/mobile_soak.rs"]
mod soak;

use exact_apple_world::{AppleDeviceEvent, RenderedWorld, Sides, WorldAnchor, WorldSurface};
use exact_game_audio_player::BatchQueue;
use exact_game_core::PointerPhase;
use exact_game_host::{
    Event, Format, Frame, FrameClock, HostTime, Input, Level, Made, ViewFacts, WallTime, World,
    WorldHaptic,
};
use soak::{
    build_soak_hosted, map_admit, open_audio_player, run_300_frame_soak, soak_record_json,
    soak_world_anchors, AdmitOutcome, MobileHostDriver, PressureLog, SoakFaults, SoakState,
};
use std::sync::{Arc, Mutex};

struct ObservedSim {
    hash: u64,
    state: SoakState,
}

struct SoakAppleSurface {
    observed: Arc<Mutex<ObservedSim>>,
}

impl WorldSurface for SoakAppleSurface {
    fn command_topic(&self) -> &str {
        "burst"
    }

    fn record(&mut self, sim: &exact_game_core::Sim) -> Option<String> {
        let mut obs = self.observed.lock().unwrap();
        obs.hash = sim.hash();
        obs.state = *sim.world().resource::<SoakState>();
        Some(soak_record_json(sim))
    }

    fn anchors(&mut self, _sim: &exact_game_core::Sim, view_points: [f64; 2]) -> Vec<WorldAnchor> {
        soak_world_anchors(view_points)
    }

    fn take_haptics(&mut self, _sim: &exact_game_core::Sim) -> Vec<WorldHaptic> {
        Vec::new()
    }
}

struct AppleSoakDriver {
    world: Box<dyn World<AppleDeviceEvent>>,
    sides: Sides,
    record_buf: String,
    observed: Arc<Mutex<ObservedSim>>,
}

impl AppleSoakDriver {
    fn new() -> (
        Self,
        BatchQueue,
        exact_game_audio_player::Player,
        PressureLog,
    ) {
        let queue = BatchQueue::new(32);
        let pressure_log = Arc::new(Mutex::new(Vec::new()));
        let (hosted, bank) = build_soak_hosted(queue.clone(), Arc::clone(&pressure_log));
        let sides = Sides::new(Arc::new(|| {}));
        let observed = Arc::new(Mutex::new(ObservedSim {
            hash: 0,
            state: SoakState {
                x: 0.0,
                y: 0.0,
                actions: 0,
                touches: 0,
                posts: 0,
                ticks: 0,
            },
        }));
        let world = match RenderedWorld::from_hosted_with_surface(
            hosted,
            SoakAppleSurface {
                observed: Arc::clone(&observed),
            },
            sides.clone(),
            None,
            WallTime(0),
        )
        .expect("Apple RenderedWorld mounts")
        {
            Made::Ready { world, .. } | Made::SetAside { fresh: world, .. } => world,
        };
        let player = open_audio_player(&bank);
        (
            Self {
                world,
                sides,
                record_buf: String::new(),
                observed,
            },
            queue,
            player,
            pressure_log,
        )
    }
}

impl MobileHostDriver for AppleSoakDriver {
    fn bind_shaders(&mut self, format: Format, generation: u32) -> Result<(), String> {
        self.world
            .shaders(format, generation, &mut |_| Ok(()))
            .map_err(|r| r.0)
    }

    fn set_view(&mut self, facts: ViewFacts) -> Result<[u32; 2], String> {
        self.world.view(facts).map_err(|r| r.0)
    }

    fn internal_pixels(&self) -> Option<[u32; 2]> {
        None
    }

    fn send_key(&mut self, at: HostTime, code: &str, down: bool) -> Result<AdmitOutcome, String> {
        map_admit(self.world.admit(Input::Device {
            at,
            event: AppleDeviceEvent::Action {
                name: code.to_string(),
                down,
            },
        }))
    }

    fn send_touch(
        &mut self,
        at: HostTime,
        phase: PointerPhase,
        points: [f32; 2],
    ) -> Result<AdmitOutcome, String> {
        map_admit(self.world.admit(Input::Device {
            at,
            event: AppleDeviceEvent::Pointer {
                phase,
                at: [f64::from(points[0]), f64::from(points[1])],
            },
        }))
    }

    fn send_pad_button(&mut self, at: HostTime, down: bool) -> Result<AdmitOutcome, String> {
        map_admit(self.world.admit(Input::Device {
            at,
            event: AppleDeviceEvent::PadButton {
                pad: 0,
                button: 0,
                down,
            },
        }))
    }

    fn send_pad_axis_x(&mut self, at: HostTime, value: f32) -> Result<AdmitOutcome, String> {
        map_admit(self.world.admit(Input::Device {
            at,
            event: AppleDeviceEvent::PadAxis {
                pad: 0,
                axis: 0,
                value,
            },
        }))
    }

    fn send_post(&mut self, at: HostTime, text: &str) -> Result<AdmitOutcome, String> {
        map_admit(self.world.admit(Input::Post { at, text }))
    }

    fn send_state(&mut self, event: Event, at: WallTime) -> Result<(), String> {
        self.world.state(event, at).map_err(|r| r.0)
    }

    fn send_pressure(&mut self, memory: Level, thermal: Level) {
        self.world.pressure(memory, thermal);
    }

    fn step_frame(&mut self, clock: FrameClock, out: &mut Frame) -> Result<(), String> {
        self.world
            .frame(clock, out)
            .map(|_| ())
            .map_err(|f| f.why.0)
    }

    fn poll_record(&mut self) -> Result<Option<String>, String> {
        let ans = self.world.record(&mut self.record_buf).map_err(|r| r.0)?;
        if ans.sequence.is_some() && !self.record_buf.is_empty() {
            Ok(Some(self.record_buf.clone()))
        } else {
            Ok(None)
        }
    }

    fn poll_anchors(&mut self, view_points: [f64; 2]) -> Vec<WorldAnchor> {
        self.sides
            .anchors
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| soak_world_anchors(view_points))
    }

    fn drain_haptics(&mut self) -> Vec<WorldHaptic> {
        let mut q = self.sides.haptics.lock().unwrap();
        std::mem::take(&mut *q)
    }

    fn world_hash(&self) -> u64 {
        self.observed.lock().unwrap().hash
    }

    fn state_snapshot(&self) -> SoakState {
        self.observed.lock().unwrap().state
    }
}

#[test]
fn apple_300_frame_hostless_mobile_lifecycle_soak() {
    let (mut driver_a, queue_a, mut player_a, log_a) = AppleSoakDriver::new();
    let summary_a = run_300_frame_soak(
        &mut driver_a,
        &queue_a,
        &mut player_a,
        &log_a,
        SoakFaults::default(),
    )
    .expect("Apple 300-frame soak succeeds");

    let (mut driver_b, queue_b, mut player_b, log_b) = AppleSoakDriver::new();
    let summary_b = run_300_frame_soak(
        &mut driver_b,
        &queue_b,
        &mut player_b,
        &log_b,
        SoakFaults::default(),
    )
    .expect("repeated Apple 300-frame soak succeeds");

    assert_eq!(summary_a.final_hash, summary_b.final_hash);
    assert_eq!(summary_a.final_hash, soak::PINNED_SOAK_HASH);
    assert_eq!(summary_a.actions, 83);
    assert_eq!(summary_a.touches, 1);
    assert_eq!(summary_a.posts, 80);
    assert!(summary_a.haptics_drained >= 4);
    assert!(summary_a.audio_nonzero_samples > 0);
    assert_eq!(summary_a.generation_after_recover, 1);
    println!("APPLE SOAK SUMMARY: {summary_a:?}");
}

#[test]
fn seeded_apple_soak_faults_are_refused() {
    for (name, faults) in [
        (
            "reused GPU handle",
            SoakFaults {
                inject_reused_handle: true,
                ..Default::default()
            },
        ),
        (
            "skipped pressure RenderScale",
            SoakFaults {
                skip_pressure_render_scale: true,
                ..Default::default()
            },
        ),
        (
            "broken Lose/Recover rebind",
            SoakFaults {
                skip_recover_rebind: true,
                ..Default::default()
            },
        ),
        (
            "dropped backpressure post",
            SoakFaults {
                drop_on_backpressure_full: true,
                ..Default::default()
            },
        ),
    ] {
        let (mut driver, queue, mut player, log) = AppleSoakDriver::new();
        let err = run_300_frame_soak(&mut driver, &queue, &mut player, &log, faults)
            .expect_err(&format!("seeded fault '{name}' must be refused"));
        assert!(!err.is_empty(), "{name}: {err}");
    }
}
