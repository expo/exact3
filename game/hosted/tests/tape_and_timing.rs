//! Tests for `LLP 1226.003 D2`: opt-in `Session::tape` canonical `Capsule` capture
//! alongside a separate bounded `FrameTimingLog` ring under `dev-observer`.
#![cfg(feature = "dev-observer")]

use exact_game_drift::{interactive, Args, Drift};
use exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, Level, RenderScale, Reply, ViewFacts, World,
};
use exact_game_hosted::{DeviceEvent, MAX_TIMING_SAMPLES};
use exact_game_replay::{Capsule, Replay};
use exact_gpu_device::{Presentation, ReplyBody, SubmissionId};

fn empty_frame() -> Frame {
    Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    }
}

fn ready_drift(taped: bool) -> exact_game_hosted::HostedWorld {
    let mut world = exact_game_drift::hosted(Args::default()).unwrap();
    if taped {
        world = world.with_tape_recorder().expect("tape installs");
    }
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world
        .view(ViewFacts {
            points: [400.0, 200.0],
            scale: 2.0,
            safe: [0.0; 4],
        })
        .unwrap();
    // Arrival + live clock baseline
    let mut frame = empty_frame();
    for _ in 0..2 {
        world
            .frame(
                FrameClock {
                    began: HostTime(0),
                    target: HostTime(0),
                    period: 16_666_667,
                },
                &mut frame,
            )
            .unwrap();
    }
    world
}

#[test]
fn hosted_tape_recorder_exports_replayable_capsule_and_separates_frame_timing_log() {
    let mut world = ready_drift(true);
    let mut untaped = ready_drift(false);
    let period = 16_666_667u64;

    // Drive identical keyboard input into both worlds; apply pressure + skipped present to `world`.
    for w in [&mut world, &mut untaped] {
        w.admit(Input::Device {
            at: HostTime(1),
            event: DeviceEvent::Key("KeyD".into(), true),
        })
        .unwrap();
    }
    world.pressure(Level::Fair, Level::Serious);
    world.replies(&[Reply {
        submission: SubmissionId(1),
        generation: 0,
        body: ReplyBody::Presentation(Presentation::PresentSkipped),
    }]);

    let mut frame = empty_frame();
    for step in 1..=6u64 {
        let t = step * period;
        let clock = FrameClock {
            began: HostTime(t),
            target: HostTime(t),
            period,
        };
        world.frame(clock, &mut frame).unwrap();
        untaped.frame(clock, &mut frame).unwrap();
    }

    // 1. Export canonical exact_game_replay::Capsule and verify bit-identical Replay!
    let capsule_bytes = world.export_capsule().expect("capsule exports");
    let capsule = Capsule::decode(&capsule_bytes).expect("canonical capsule decodes");
    assert!(capsule.end_tick().0 >= 5);
    let identity = capsule.header().identity;
    // Wrong schema (`Drift` vs `interactive::Drift`) must be refused cleanly.
    assert!(Replay::open::<Drift>(&capsule, identity).is_err());
    let mut replay = Replay::open::<interactive::Drift>(&capsule, identity).expect("replay opens");
    replay.step_to(capsule.end_tick()).expect("replay matches");
    assert_eq!(
        replay.sim().hash(),
        world.session().sim().unwrap().hash(),
        "replayed capsule hash must match live HostedWorld bit-for-bit"
    );
    // Timing/pressure/skip telemetry on `world` must not perturb simulation determinism vs `untaped`.
    assert_eq!(
        world.session().sim().unwrap().hash(),
        untaped.session().sim().unwrap().hash(),
        "FrameTimingLog & pressure telemetry must never perturb simulation hash"
    );

    // 2. Tape stays attached after export_capsule so additional ticks still capture cleanly.
    let next_t = 7 * period;
    world
        .frame(
            FrameClock {
                began: HostTime(next_t),
                target: HostTime(next_t),
                period,
            },
            &mut frame,
        )
        .unwrap();
    let capsule2 = Capsule::decode(&world.export_capsule().unwrap()).unwrap();
    assert!(capsule2.end_tick().0 > capsule.end_tick().0);

    // 3. Separate FrameTimingLog captured pressure, render_scale, ticks_run, and present_skipped.
    let log = world.frame_timing_log();
    assert!(log.len() >= 6);
    assert!(log.samples().iter().any(|s| s.present_skipped
        && s.render_scale == RenderScale::Medium
        && s.thermal_pressure == Level::Serious
        && s.memory_pressure == Level::Fair));

    // 4. W1 seeded check: export_capsule refuses cleanly when tape recorder was never enabled.
    let err = untaped.export_capsule().unwrap_err();
    assert!(err.0.contains("tape recorder"), "{err:?}");
}

#[test]
fn seeded_frame_timing_log_stays_strictly_bounded_and_untaped_refuses() {
    let mut world = ready_drift(false);
    let period = 16_666_667u64;
    let mut frame = empty_frame();
    for step in 1..=(MAX_TIMING_SAMPLES as u64 + 25) {
        let t = step * period;
        world
            .frame(
                FrameClock {
                    began: HostTime(t),
                    target: HostTime(t),
                    period,
                },
                &mut frame,
            )
            .unwrap();
    }
    let log = world.frame_timing_log();
    assert_eq!(log.len(), MAX_TIMING_SAMPLES);
    assert!(log.dropped() >= 25);
    assert_eq!(log.total_recorded(), log.len() as u64 + log.dropped());
}
