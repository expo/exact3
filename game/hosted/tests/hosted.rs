//! Integration and contract tests for `exact-game-hosted` (LLP 1187.000 E2,
//! LLP 1183.014 E2/E3/N14).
#![forbid(unsafe_code)]

use exact_game_core::{data, Game, Identity, Present, Read, Settings, Sim, Transform, ViewTick};
use exact_game_drift::{Args as DriftArgs, Body, Drift, PROPS, SEED as DRIFT_SEED};
use exact_game_hosted::{
    DeviceEvent, Event, Format, Frame, FrameClock, HostSpec, HostTime, HostedWorld, Input, Level,
    Made, Next, Pad, ReadingObserver, TickSample, ViewFacts, WallTime, MAX_RECORD_BYTES, VIEW_ID,
};
use exact_game_session::{Origin as GameOrigin, Session};
use exact_gpu_device::{
    Capabilities, Command, Device, Handle, PresentTarget, Presentation, Reply, ReplyBody,
    SubmissionId, Texture,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Drawn Drift game: identical to `exact_game_drift::drawn` via `Game::setup`.
struct DrawnDrift;

impl Game for DrawnDrift {
    type Args = DriftArgs;

    fn registration() -> exact_game_core::Registration {
        Drift::registration()
    }

    fn setup(w: &mut exact_game_core::World, args: &DriftArgs) {
        Drift::setup(w, args);
        let mut bodies = Vec::new();
        w.query::<&Body>()
            .for_each_entity(|e, b| bodies.push((e, b.position)));
        for (entity, position) in bodies {
            w.insert(
                entity,
                Transform(exact_game_core::math::Pose {
                    translation: exact_game_core::math::Vec3::new(position.x, position.y, 0.0),
                    ..exact_game_core::math::Pose::IDENTITY
                }),
            );
        }
        let (places, behind) = PROPS;
        for [x, y] in places {
            w.spawn(Transform(exact_game_core::math::Pose {
                translation: exact_game_core::math::Vec3::new(x, y, behind),
                ..exact_game_core::math::Pose::IDENTITY
            }));
        }
    }

    fn tick(w: &mut exact_game_core::World, input: &exact_game_core::Input, args: &DriftArgs) {
        Drift::tick(w, input, args);
    }

    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        Drift::present(w, p, settings);
    }

    fn view(w: &Read, v: &mut ViewTick) {
        Drift::view(w, v);
    }
}

fn drift_producers(r: &mut exact_game_render_core::Renderer) {
    r.add(exact_game_drift::sprites());
    r.add(exact_game_drift::meshes());
}

fn drift_origin() -> GameOrigin {
    GameOrigin::of::<DrawnDrift>(
        Identity::default(),
        data::encode(&DriftArgs::default()),
        DRIFT_SEED,
        drift_producers,
    )
}

fn empty_frame() -> Frame {
    Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    }
}

fn facts_320() -> ViewFacts {
    ViewFacts {
        points: [320.0, 240.0],
        scale: 1.0,
        safe: [0.0; 4],
    }
}

fn submit_and_wait(
    device: &mut exact_gpu_wgpu::WgpuDevice,
    submission: SubmissionId,
    frame: &Frame,
) -> Option<Vec<u8>> {
    let reads = frame
        .commands
        .iter()
        .any(|c| matches!(c, Command::ReadTexture { .. }));
    device.submit(submission, frame);
    let mut committed = false;
    for _ in 0..5000 {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } if reply.submission == submission => {
                    return Some(bytes);
                }
                ReplyBody::Refused(r) => {
                    panic!("device refused command {}: {}", r.command_index, r.reason);
                }
                ReplyBody::Fault { reason, .. } => panic!("device fault: {reason}"),
                ReplyBody::Committed if reply.submission == submission => committed = true,
                _ => {}
            }
        }
        if committed && !reads && !device.pending() {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("GPU submission {submission:?} timed out");
}

fn readback_texture(
    device: &mut exact_gpu_wgpu::WgpuDevice,
    submission: SubmissionId,
    texture: Handle<Texture>,
) -> Vec<u8> {
    let mut frame = empty_frame();
    frame
        .commands
        .push(Command::ReadTexture { texture, into: 1 });
    submit_and_wait(device, submission, &frame).expect("readback bytes")
}

#[test]
fn drift_first_frame_through_hosted_world_matches_session_reference() {
    let Ok(mut device) =
        pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
    else {
        eprintln!("no GPU adapter available; skipping GPU readback check");
        return;
    };

    // 1. Direct Session reference for DrawnDrift's first frame.
    let mut ref_session = Session::new(device.generation(), 1);
    ref_session.make(|| Ok(drift_origin())).unwrap();
    ref_session.devices(exact_game_drift::bindings()).unwrap();
    let ref_pixels = ref_session.attach(VIEW_ID, [320.0, 240.0], 1.0).unwrap();
    assert_eq!(ref_pixels, [320, 240]);
    ref_session.advance(1).unwrap();
    let (mut ref_frame, _) = ref_session.frame(VIEW_ID, 0.0).unwrap();
    if matches!(ref_frame.commands.last(), Some(Command::Present { .. })) {
        ref_frame.commands.pop();
    }
    submit_and_wait(&mut device, SubmissionId(1), &ref_frame);
    let ref_tex = match ref_session.target(VIEW_ID).unwrap() {
        PresentTarget::Surface { texture, .. } => texture,
        other => panic!("expected surface target, got {other:?}"),
    };
    let expected_rgba = readback_texture(&mut device, SubmissionId(2), ref_tex);
    assert!(
        expected_rgba.iter().any(|&b| b != 0),
        "reference drew pixels"
    );

    // 2. HostedWorld running DrawnDrift on a fresh device (LLP 1183.014 E3).
    let mut hosted_device =
        pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default())).unwrap();
    let samples: Rc<RefCell<Vec<TickSample>>> = Rc::new(RefCell::new(Vec::new()));
    let samples_cb = samples.clone();
    let mut spec = HostSpec::standalone(|_| Ok(drift_origin()), exact_game_drift::bindings());
    spec.observer = Some(ReadingObserver::new(vec![1], move |s| {
        samples_cb.borrow_mut().push(s);
    }));

    let Made::Ready { mut world, .. } = HostedWorld::open(spec, "{}", None, WallTime(100)).unwrap()
    else {
        panic!("expected Ready");
    };
    world
        .shaders(Format::Rgba8Unorm, hosted_device.generation(), &mut |_| {
            Ok(())
        })
        .unwrap();
    assert_eq!(world.view(facts_320()).unwrap(), [320, 240]);

    // First clock sample at t=0 establishes anchor; second at t=1/60 runs tick 1.
    let period = 16_666_666u64;
    let mut f0 = empty_frame();
    let a0 = world
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(0),
                period,
            },
            &mut f0,
        )
        .unwrap();
    assert!(a0.picture.is_some());
    submit_and_wait(&mut hosted_device, SubmissionId(1), &f0);

    let mut f1 = empty_frame();
    let a1 = world
        .frame(
            FrameClock {
                began: HostTime(period),
                target: HostTime(period),
                period,
            },
            &mut f1,
        )
        .unwrap();
    let hosted_tex = a1.picture.expect("frame 1 picture");
    submit_and_wait(&mut hosted_device, SubmissionId(2), &f1);

    let actual_rgba = readback_texture(&mut hosted_device, SubmissionId(3), hosted_tex);
    assert_eq!(
        actual_rgba, expected_rgba,
        "HostedWorld Drift frame 1 pixels must match direct Session reference byte-for-byte"
    );

    // Verify N14 observer recorded tick 1 with exact deterministic state hash.
    #[cfg(any(debug_assertions, exact_game_development))]
    {
        let recorded = samples.borrow();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].tick, 1);
        assert_eq!(recorded[0].hash, Some(ref_session.hash().unwrap()));
    }
}

#[test]
fn hosted_world_refuses_posts_and_controllers_when_disabled() {
    let spec = HostSpec::standalone(|_| Ok(drift_origin()), exact_game_drift::bindings());
    let Made::Ready { mut world, .. } = HostedWorld::open(spec, "{}", None, WallTime(10)).unwrap()
    else {
        panic!("expected Ready");
    };

    let post_err = world
        .admit(Input::Post {
            at: HostTime(1),
            text: "gust",
        })
        .unwrap_err();
    assert!(
        post_err.0.contains("refuses posted commands"),
        "{post_err:?}"
    );

    let pad_err = world
        .admit(Input::Device {
            at: HostTime(2),
            event: DeviceEvent::Pad(0, Pad::Left),
        })
        .unwrap_err();
    assert!(pad_err.0.contains("refuses controller"), "{pad_err:?}");
}

#[test]
fn hosted_world_save_restore_set_aside_and_posts() {
    let make_spec = |seen_away: Rc<RefCell<Vec<u64>>>| {
        let mut spec = HostSpec::standalone(|_| Ok(drift_origin()), exact_game_drift::bindings());
        spec.post_topic = Some("drift.post");
        spec.on_resume = Some(Box::new(move |_sim, away_ns| {
            seen_away.borrow_mut().push(away_ns);
            Ok(())
        }));
        spec.record = Some(Box::new(|sim: &Sim, _| {
            Ok((format!("{{\"tick\":{}}}", sim.tick().0), Vec::new()))
        }));
        spec
    };

    let away1 = Rc::new(RefCell::new(Vec::new()));
    let Made::Ready { mut world, .. } =
        HostedWorld::open(make_spec(away1.clone()), "{}", None, WallTime(1000)).unwrap()
    else {
        panic!("expected Ready");
    };
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .unwrap();
    world.view(facts_320()).unwrap();

    // Verify record writes once on mount and stays quiet when unchanged.
    let mut json = String::new();
    let r1 = world.record(&mut json).unwrap();
    assert_eq!(r1.sequence, Some(1));
    assert_eq!(json, "{\"tick\":0}");
    let r2 = world.record(&mut json).unwrap();
    assert_eq!(r2.sequence, None);

    // Queue a post before saving; save must preserve waiting posts in envelope (A14).
    world
        .admit(Input::Post {
            at: HostTime(1_000_000),
            text: "\u{1}origin:wake\u{1}hello",
        })
        .unwrap();
    let saved = world.save(WallTime(5_000)).unwrap();

    // Corrupt envelope must return Made::SetAside with fresh world ready.
    let away_bad = Rc::new(RefCell::new(Vec::new()));
    let bad = HostedWorld::open(
        make_spec(away_bad),
        "{}",
        Some(b"not-an-envelope"),
        WallTime(9_000),
    )
    .unwrap();
    assert!(matches!(bad, Made::SetAside { .. }));

    // Valid envelope restores queued post, accumulates wall absence, and emits fresh record.
    let away2 = Rc::new(RefCell::new(Vec::new()));
    let Made::Ready {
        mut world,
        occupancy,
    } = HostedWorld::open(
        make_spec(away2.clone()),
        "{}",
        Some(&saved),
        WallTime(15_000),
    )
    .unwrap()
    else {
        panic!("expected Ready on valid restore");
    };
    assert_eq!(
        occupancy.entries, 1,
        "waiting post must survive save/restore"
    );
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .unwrap();
    world.view(facts_320()).unwrap();

    let mut frame = empty_frame();
    let _ = world
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(0),
                period: 16_666_666,
            },
            &mut frame,
        )
        .unwrap();
    let mut frame2 = empty_frame();
    let _ = world
        .frame(
            FrameClock {
                began: HostTime(16_666_666),
                target: HostTime(16_666_666),
                period: 16_666_666,
            },
            &mut frame2,
        )
        .unwrap();
    assert_eq!(*away2.borrow(), vec![10_000]);

    let mut restored_json = String::new();
    let r3 = world.record(&mut restored_json).unwrap();
    assert_eq!(r3.sequence, Some(1));
    assert_eq!(restored_json, "{\"tick\":1}");
}

#[test]
fn hosted_world_pressure_lifecycle_and_recovery() {
    let spec = HostSpec::standalone(|_| Ok(drift_origin()), exact_game_drift::bindings());
    let Made::Ready { mut world, .. } = HostedWorld::open(spec, "{}", None, WallTime(0)).unwrap()
    else {
        panic!("expected Ready");
    };
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .unwrap();
    world.view(facts_320()).unwrap();

    // Pressure ladder.
    world.pressure(Level::Nominal, Level::Critical);
    let mut frame = empty_frame();
    let ans = world
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(0),
                period: 16_666_666,
            },
            &mut frame,
        )
        .unwrap();
    assert_eq!(ans.max_hz.get(), 30);

    // Hide stops submission and returns Rest.
    world.state(Event::Hide, WallTime(100)).unwrap();
    let mut hidden_frame = empty_frame();
    let hidden_ans = world
        .frame(
            FrameClock {
                began: HostTime(16_666_666),
                target: HostTime(16_666_666),
                period: 16_666_666,
            },
            &mut hidden_frame,
        )
        .unwrap();
    assert_eq!(hidden_ans.next, Next::Rest);
    assert!(hidden_ans.picture.is_none());

    // Show + device loss + recovery at generation 2.
    world.state(Event::Show, WallTime(200)).unwrap();
    world.state(Event::Lose, WallTime(250)).unwrap();
    world.state(Event::Recover, WallTime(300)).unwrap();
    world
        .shaders(Format::Rgba8Unorm, 2, &mut |_| Ok(()))
        .unwrap();
    world.replies(&[Reply {
        submission: SubmissionId(1),
        generation: 2,
        body: ReplyBody::Presentation(Presentation::PresentSkipped),
    }]);
    let mut rec_frame = empty_frame();
    let rec_ans = world
        .frame(
            FrameClock {
                began: HostTime(33_333_332),
                target: HostTime(33_333_332),
                period: 16_666_666,
            },
            &mut rec_frame,
        )
        .unwrap();
    assert!(rec_ans.picture.is_some());
    assert_eq!(rec_ans.picture.unwrap().generation, 2);
}

#[test]
fn hosted_world_refuses_oversized_record_atomically() {
    let mut spec = HostSpec::standalone(|_| Ok(drift_origin()), exact_game_drift::bindings());
    spec.record = Some(Box::new(|_, _| {
        Ok((
            format!("{{\"big\":\"{}\"}}", "x".repeat(MAX_RECORD_BYTES + 1)),
            Vec::new(),
        ))
    }));
    let Made::Ready { mut world, .. } = HostedWorld::open(spec, "{}", None, WallTime(0)).unwrap()
    else {
        panic!("expected Ready");
    };
    let mut out = String::from("{\"kept\":true}");
    let err = world.record(&mut out).unwrap_err();
    assert!(err.0.contains("record bound"), "{err:?}");
    assert_eq!(out, "{\"kept\":true}", "refusal must leave out intact");
}
