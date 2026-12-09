//! Deterministic 300-frame hostless mobile lifecycle soak on `game/android`
//! (`LLP 1226.004 D3`). Exercises the exact shared soak through `exact-game-android`
//! (`AndroidInputAdapter`, `host_facts`, `posted`), `exact-android-shell` (`HapticInbox`,
//! `ShellInput`), `HostedWorld`, and `exact-game-audio-player::Player`, asserting the
//! exact same bit-identical post-soak simulation world hash as `apple/world`.

#[path = "support/mobile_soak.rs"]
mod soak;

use exact_android_shell::post::{HapticCue, HapticInbox};
use exact_android_shell::{
    Input as ShellInput, PadAxisSample, PadButtonSample, ViewFacts as ShellViewFacts,
};
use exact_game_android::{
    host_facts, posted, AndroidEvent, AndroidInputAdapter, AndroidKeyAction, AndroidMotionAction,
    AndroidMotionSample, AndroidTouchBatch,
};
use exact_game_audio_player::BatchQueue;
use exact_game_core::PointerPhase;
use exact_game_host::{
    Event, Format, Frame, FrameClock, HostTime, Input, Level, ViewFacts, WallTime, World,
    WorldAnchor, WorldHaptic,
};
use exact_game_hosted::HostedWorld;
use exact_game_mount::Posted;
use soak::{
    build_soak_hosted, map_admit, open_audio_player, run_300_frame_soak, soak_world_anchors,
    AdmitOutcome, MobileHostDriver, PressureLog, SoakFaults, SoakState,
};
use std::sync::{Arc, Mutex};

fn to_shell_haptic(h: WorldHaptic) -> HapticCue {
    HapticCue {
        kind: h.kind,
        intensity: h.intensity,
        sharpness: h.sharpness,
    }
}

fn from_shell_haptic(h: HapticCue) -> WorldHaptic {
    WorldHaptic::new(h.kind, h.intensity, h.sharpness)
}

fn android_keycode(code: &str) -> i32 {
    match code {
        "KeyE" => 33, // AKEYCODE_E
        "KeyD" => 32, // AKEYCODE_D
        _ => panic!("unsupported soak keycode {code}"),
    }
}

struct AndroidSoakDriver {
    world: HostedWorld,
    input: AndroidInputAdapter,
    haptics: HapticInbox,
    record_buf: String,
    density: f32,
}

impl AndroidSoakDriver {
    fn new() -> (
        Self,
        BatchQueue,
        exact_game_audio_player::Player,
        PressureLog,
    ) {
        let queue = BatchQueue::new(32);
        let pressure_log = Arc::new(Mutex::new(Vec::new()));
        let (mut hosted, bank) = build_soak_hosted(queue.clone(), Arc::clone(&pressure_log));
        let haptics = HapticInbox::new();
        let sink_inbox = haptics.clone();
        hosted.set_haptic_sink(move |cues| {
            let mapped: Vec<HapticCue> = cues.iter().copied().map(to_shell_haptic).collect();
            let _ = sink_inbox.push_batch(&mapped);
        });
        let player = open_audio_player(&bank);
        (
            Self {
                world: hosted,
                input: {
                    let mut a = AndroidInputAdapter::new(2.0);
                    a.set_resumed(true, HostTime(0), WallTime(0));
                    a.set_window_focused(true, HostTime(0), WallTime(0));
                    let _ = a.drain();
                    a
                },
                haptics,
                record_buf: String::new(),
                density: 2.0,
            },
            queue,
            player,
            pressure_log,
        )
    }

    fn forward_events(&mut self, events: Vec<AndroidEvent>) -> Result<AdmitOutcome, String> {
        let mut last = AdmitOutcome::Queued;
        for ev in events {
            if let Posted::Device { at, event } = posted(ev) {
                last = map_admit(self.world.admit(Input::Device { at, event }))?;
            }
        }
        Ok(last)
    }
}

impl MobileHostDriver for AndroidSoakDriver {
    fn bind_shaders(&mut self, format: Format, generation: u32) -> Result<(), String> {
        self.world
            .shaders(format, generation, &mut |_| Ok(()))
            .map_err(|r| r.0)
    }

    fn set_view(&mut self, facts: ViewFacts) -> Result<[u32; 2], String> {
        self.density = facts.scale;
        self.input.set_density(facts.scale);
        let shell_facts = ShellViewFacts {
            pixels: [
                (facts.points[0] * facts.scale).round() as u32,
                (facts.points[1] * facts.scale).round() as u32,
            ],
            density: facts.scale,
            points: facts.points,
            // ShellViewFacts::safe_area is [left, top, right, bottom]; ViewFacts::safe is [top, right, bottom, left].
            safe_area: [facts.safe[3], facts.safe[0], facts.safe[1], facts.safe[2]],
        };
        let converted = host_facts(shell_facts);
        self.world.view(converted).map_err(|r| r.0)
    }

    fn internal_pixels(&self) -> Option<[u32; 2]> {
        self.world.internal_pixels()
    }

    fn send_key(&mut self, at: HostTime, code: &str, down: bool) -> Result<AdmitOutcome, String> {
        self.input.on_key_event(
            android_keycode(code),
            if down {
                AndroidKeyAction::Down
            } else {
                AndroidKeyAction::Up
            },
            at.0,
        );
        let drained = self.input.drain();
        self.forward_events(drained)
    }

    fn send_touch(
        &mut self,
        at: HostTime,
        phase: PointerPhase,
        points: [f32; 2],
    ) -> Result<AdmitOutcome, String> {
        let action = match phase {
            PointerPhase::Down => AndroidMotionAction::Down,
            PointerPhase::Move => AndroidMotionAction::Move,
            PointerPhase::Up => AndroidMotionAction::Up,
            PointerPhase::Cancel => AndroidMotionAction::Cancel,
        };
        let batch = AndroidTouchBatch {
            action,
            timestamp_ns: at.0,
            history: Vec::new(),
            current: vec![AndroidMotionSample {
                pointer_id: 1,
                x_px: points[0] * self.density,
                y_px: points[1] * self.density,
                timestamp_ns: at.0,
            }],
        };
        self.input.on_touch_batch(&batch);
        let drained = self.input.drain();
        self.forward_events(drained)
    }

    fn send_pad_button(&mut self, at: HostTime, down: bool) -> Result<AdmitOutcome, String> {
        self.input
            .on_shell_input(ShellInput::PadButton(PadButtonSample {
                device: 0,
                button: 0, // GamepadSouth
                down,
                at_ns: at.0,
            }));
        let drained = self.input.drain();
        self.forward_events(drained)
    }

    fn send_pad_axis_x(&mut self, at: HostTime, value: f32) -> Result<AdmitOutcome, String> {
        self.input
            .on_shell_input(ShellInput::PadAxis(PadAxisSample {
                device: 0,
                axis: 0, // LeftX
                value,
                at_ns: at.0,
            }));
        let drained = self.input.drain();
        self.forward_events(drained)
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
        soak_world_anchors(view_points)
    }

    fn drain_haptics(&mut self) -> Vec<WorldHaptic> {
        let mut out = Vec::new();
        let _ = self.haptics.drain_into(&mut out, 64);
        out.into_iter().map(from_shell_haptic).collect()
    }

    fn world_hash(&self) -> u64 {
        self.world.session().sim().expect("soak sim").hash()
    }

    fn state_snapshot(&self) -> SoakState {
        *self
            .world
            .session()
            .sim()
            .expect("soak sim")
            .world()
            .resource::<SoakState>()
    }
}

#[test]
fn android_300_frame_hostless_mobile_lifecycle_soak() {
    let (mut driver_a, queue_a, mut player_a, log_a) = AndroidSoakDriver::new();
    let summary_a = run_300_frame_soak(
        &mut driver_a,
        &queue_a,
        &mut player_a,
        &log_a,
        SoakFaults::default(),
    )
    .expect("Android 300-frame soak succeeds");

    let (mut driver_b, queue_b, mut player_b, log_b) = AndroidSoakDriver::new();
    let summary_b = run_300_frame_soak(
        &mut driver_b,
        &queue_b,
        &mut player_b,
        &log_b,
        SoakFaults::default(),
    )
    .expect("repeated Android 300-frame soak succeeds");

    assert_eq!(summary_a.final_hash, summary_b.final_hash);
    assert_eq!(summary_a.final_hash, soak::PINNED_SOAK_HASH);
    assert_eq!(summary_a.actions, 83);
    assert_eq!(summary_a.touches, 1);
    assert_eq!(summary_a.posts, 80);
    assert!(summary_a.haptics_drained >= 4);
    assert!(summary_a.audio_nonzero_samples > 0);
    assert_eq!(summary_a.generation_after_recover, 1);
    println!("ANDROID SOAK SUMMARY: {summary_a:?}");
}

#[test]
fn seeded_android_soak_faults_are_refused() {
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
        let (mut driver, queue, mut player, log) = AndroidSoakDriver::new();
        let err = run_300_frame_soak(&mut driver, &queue, &mut player, &log, faults)
            .expect_err(&format!("seeded fault '{name}' must be refused"));
        assert!(!err.is_empty(), "{name}: {err}");
    }
}
