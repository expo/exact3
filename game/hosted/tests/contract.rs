use exact_game_drift as drift;
use exact_game_host::*;
use exact_game_hosted::{DeviceEvent, HostedWorld, VIEW};
use exact_game_session::core::{data, PointerPhase, Sim, ViewId};
use exact_game_session::{At, Origin, Renderer, Session};
use exact_game_web_fixture as window;
use exact_gpu_device::{Command, Recorder, SubmissionId, Submissions};
use exact_gpu_device::{Device, Presentation, ReplyBody};

const PERIOD: u64 = 16_666_667;
const FACTS: ViewFacts = ViewFacts {
    points: [144., 128.],
    scale: 2.,
    safe: [0.; 4],
};

fn world() -> HostedWorld {
    drift::hosted(drift::Args::default()).unwrap()
}

fn clock(index: u64) -> FrameClock {
    FrameClock {
        began: HostTime(index * PERIOD),
        target: HostTime(index * PERIOD + PERIOD),
        period: PERIOD,
    }
}

fn draw(world: &mut dyn World<DeviceEvent>, index: u64) -> (FrameAnswer, Frame) {
    let mut frame = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let answer = world.frame(clock(index), &mut frame).unwrap();
    (answer, frame)
}

fn ready(world: &mut dyn World<DeviceEvent>, generation: u32) {
    world
        .shaders(Format::Rgba8Unorm, generation, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(world.view(FACTS).unwrap(), [288, 256]);
}

#[test]
fn first_picture_matches_the_existing_window_game() {
    let mut hosted = world();
    ready(&mut hosted, 7);
    let (answer, actual) = draw(&mut hosted, 0);
    assert_eq!(answer.picture.unwrap().generation, 7);

    fn producers(renderer: &mut Renderer) {
        renderer.add(drift::sprites());
        renderer.add(drift::meshes());
    }
    let mut direct = Session::new(7, 0);
    direct
        .make(|| {
            Ok(Origin::of::<window::Drift>(
                window::IDENTITY,
                data::encode(&window::Args::default()),
                drift::SEED,
                producers,
            ))
        })
        .unwrap();
    direct.attach(ViewId(0), FACTS.points, FACTS.scale).unwrap();
    let (mut expected, _) = direct.frame(ViewId(0), 0.).unwrap();
    assert!(matches!(
        expected.commands.pop(),
        Some(Command::Present { .. })
    ));
    assert!(actual.picture().is_none());
    assert_eq!(
        exact_gpu_device::encode(&actual),
        exact_gpu_device::encode(&expected)
    );
    assert!(actual
        .commands
        .iter()
        .any(|c| matches!(c, Command::Draw(..))));
}

#[test]
fn bgra8_mount_draws_valid_first_picture_and_survives_recovery() {
    let mut hosted = world();
    assert!(hosted
        .shaders(Format::Rgba16Float, 3, &mut |_| Ok(()))
        .is_err());
    hosted
        .shaders(Format::Bgra8Unorm, 3, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(hosted.view(FACTS).unwrap(), [288, 256]);
    let (answer, frame) = draw(&mut hosted, 0);
    assert_eq!(answer.picture.unwrap().generation, 3);
    assert!(frame.commands.iter().any(|c| matches!(
        c,
        Command::CreateTexture(handle, desc)
            if handle.generation == 3 && desc.format == Format::Bgra8Unorm
    )));
    let pipelines: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateRenderPipeline(_, desc) => Some(desc),
            _ => None,
        })
        .collect();
    assert!(!pipelines.is_empty());
    for desc in &pipelines {
        for target in &desc.targets {
            assert_eq!(target.format, Format::Bgra8Unorm);
        }
    }
    let mut device = Recorder::new(3, Default::default());
    Submissions::default().submit(&mut device, &frame);
    assert!(matches!(
        device.poll().as_slice(),
        [Reply {
            body: ReplyBody::Committed,
            ..
        }]
    ));

    // Device loss and recovery retain BGRA8 for rebuilt targets and pipelines.
    hosted.state(Event::Lose, WallTime(1)).unwrap();
    hosted.state(Event::Recover, WallTime(2)).unwrap();
    hosted
        .shaders(Format::Bgra8Unorm, 4, &mut |_| Ok(()))
        .unwrap();
    let (recovered, rebuilt) = draw(&mut hosted, 1);
    assert_eq!(recovered.picture.unwrap().generation, 4);
    assert!(rebuilt.commands.iter().any(|c| matches!(
        c,
        Command::CreateTexture(handle, desc)
            if handle.generation == 4 && desc.format == Format::Bgra8Unorm
    )));
    for desc in rebuilt.commands.iter().filter_map(|c| match c {
        Command::CreateRenderPipeline(_, desc) => Some(desc),
        _ => None,
    }) {
        for target in &desc.targets {
            assert_eq!(target.format, Format::Bgra8Unorm);
        }
    }
    let mut device4 = Recorder::new(4, Default::default());
    Submissions::default().submit(&mut device4, &rebuilt);
    assert!(matches!(
        device4.poll().as_slice(),
        [Reply {
            body: ReplyBody::Committed,
            ..
        }]
    ));
}

#[test]
fn hosted_drift_matches_window_drift_after_keyboard_and_pointer_inputs() {
    fn producers(renderer: &mut Renderer) {
        renderer.add(drift::sprites());
        renderer.add(drift::meshes());
    }
    let mut hosted = world();
    ready(&mut hosted, 0);
    draw(&mut hosted, 0);

    let mut direct = Session::new(0, 0);
    direct
        .make(|| {
            Ok(Origin::of::<window::Drift>(
                window::IDENTITY,
                data::encode(&window::Args::default()),
                drift::SEED,
                producers,
            ))
        })
        .unwrap();
    direct.devices(drift::bindings()).unwrap();
    direct.attach(ViewId(0), FACTS.points, FACTS.scale).unwrap();
    assert_eq!(
        hosted.session().sim().unwrap().hash(),
        direct.sim().unwrap().hash()
    );

    let mut untouched = world();
    ready(&mut untouched, 0);
    draw(&mut untouched, 0);

    let pointer = At {
        view: VIEW,
        phase: PointerPhase::Down,
        at: [42.5, 19.25],
        origin: [0.0, 0.0],
        ratio: 1.0,
    };
    hosted
        .admit(Input::Device {
            at: HostTime(PERIOD),
            event: DeviceEvent::Key("ArrowRight".into(), true),
        })
        .unwrap();
    hosted
        .admit(Input::Device {
            at: HostTime(PERIOD),
            event: DeviceEvent::Pointer(pointer),
        })
        .unwrap();
    direct
        .device(DeviceEvent::Key("ArrowRight".into(), true))
        .unwrap();
    direct.device(DeviceEvent::Pointer(pointer)).unwrap();

    for index in 1..=5 {
        draw(&mut hosted, index);
        draw(&mut untouched, index);
        direct.advance(1).unwrap();
    }
    let hosted_hash = hosted.session().sim().unwrap().hash();
    let direct_hash = direct.sim().unwrap().hash();
    let untouched_hash = untouched.session().sim().unwrap().hash();
    assert_eq!(hosted_hash, direct_hash);
    assert_ne!(hosted_hash, untouched_hash);

    // Cross-load a hosted save directly into window::Drift to confirm wire parity.
    let raw_save = hosted.session().sim().unwrap().save();
    let loaded = Sim::load::<window::Drift>(&raw_save).unwrap();
    assert_eq!(loaded.hash(), direct_hash);
}

fn recovery(skip_rebind: bool) -> Result<(), &'static str> {
    let mut world = world();
    ready(&mut world, 4);
    let old = draw(&mut world, 0).0.picture.unwrap();
    world.state(Event::Lose, WallTime(1)).unwrap();
    assert_eq!(draw(&mut world, 1).0.picture, None);
    assert!(world
        .shaders(Format::Rgba8Unorm, 5, &mut |_| Ok(()))
        .is_err());
    world.state(Event::Recover, WallTime(2)).unwrap();
    if !skip_rebind {
        world
            .shaders(Format::Rgba8Unorm, 5, &mut |_| Ok(()))
            .unwrap();
    }
    let mut frame = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let answer = world
        .frame(clock(2), &mut frame)
        .map_err(|_| "recovery did not bind the new generation")?;
    let picture = answer.picture.ok_or("recovery owed a picture")?;
    if picture.generation != old.generation + 1 {
        return Err("recovery did not bind the new generation");
    }
    let mut device = Recorder::new(5, Default::default());
    Submissions::default().submit(&mut device, &frame);
    let replies = device.poll();
    if !matches!(
        replies.as_slice(),
        [Reply {
            body: ReplyBody::Committed,
            ..
        }]
    ) {
        return Err("recovery used resources from the old generation");
    }
    Ok(())
}

#[test]
fn recovery_recreates_valid_resources() {
    assert_eq!(recovery(false), Ok(()));
}

#[test]
fn seeded_skips_recover_shader_rebind() {
    assert_eq!(
        recovery(true),
        Err("recovery did not bind the new generation")
    );
}

#[test]
fn queue_bounds_refuse_unsupported_inputs_without_charging() {
    let mut world = world();
    ready(&mut world, 0);
    let at = HostTime(0);
    assert!(world
        .admit(Input::Post { at, text: "gust" })
        .unwrap_err()
        .0
        .contains("post"));
    assert!(world
        .admit(Input::Device {
            at,
            event: DeviceEvent::Pad(
                3,
                exact_game_session::Pad::Axis(exact_game_session::GamepadAxis::LeftX, f32::NAN)
            )
        })
        .unwrap_err()
        .0
        .contains("gamepad"));
    for _ in 0..MAX_INPUTS {
        world
            .admit(Input::Device {
                at,
                event: DeviceEvent::Key("Space".into(), true),
            })
            .unwrap();
    }
    assert!(world.admit(Input::Focus { at, focused: true }).is_err());
    world.admit(Input::Focus { at, focused: false }).unwrap();
    assert!(world.admit(Input::Focus { at, focused: false }).is_err());
    let first = draw(&mut world, 0).0;
    assert_eq!(first.occupancy.entries, MAX_INPUTS_WITH_LOSS);
    assert_eq!(first.inputs, Counts::default());
    let tick = draw(&mut world, 1).0;
    assert_eq!(tick.occupancy, Occupancy::default());
    assert_eq!(
        tick.inputs,
        Counts {
            admitted: MAX_INPUTS_WITH_LOSS,
            clamped: MAX_INPUTS_WITH_LOSS
        }
    );
}

fn restored_occupancy(seed: bool) -> Result<(), &'static str> {
    let mut writer = world();
    ready(&mut writer, 0);
    writer
        .admit(Input::Focus {
            at: HostTime(0),
            focused: false,
        })
        .unwrap();
    let saved = writer.save(WallTime(1)).unwrap();
    #[allow(unused_mut)]
    let mut candidate = world();
    #[cfg(all(debug_assertions, feature = "dev-observer"))]
    if seed {
        candidate.seed_restored_occupancy_fault();
    }
    #[cfg(not(all(debug_assertions, feature = "dev-observer")))]
    let _ = seed;
    let Made::Ready {
        mut world,
        occupancy,
    } = candidate.into_made(Some(&saved), WallTime(2)).unwrap()
    else {
        panic!("valid save set aside")
    };
    assert_eq!(occupancy.entries, 1);
    ready(world.as_mut(), 0);
    world
        .admit(Input::Focus {
            at: HostTime(PERIOD),
            focused: true,
        })
        .unwrap();
    assert_eq!(draw(world.as_mut(), 0).0.occupancy.entries, 2);
    let tick = draw(world.as_mut(), 1).0;
    if tick.occupancy != Occupancy::default() {
        return Err("restored input consumed capacity but owed no live stamp");
    }
    assert_eq!(
        tick.inputs,
        Counts {
            admitted: 1,
            clamped: 0
        }
    );
    Ok(())
}

#[test]
fn resumed_queue_reports_restored_capacity_and_live_stamps() {
    assert_eq!(restored_occupancy(false), Ok(()));
}

#[cfg(all(debug_assertions, feature = "dev-observer"))]
#[test]
fn seeded_wrong_occupancy_after_restore() {
    assert_eq!(
        restored_occupancy(true),
        Err("restored input consumed capacity but owed no live stamp")
    );
}

#[test]
fn absence_pressure_and_skipped_present() {
    let mut world = world();
    ready(&mut world, 3);
    let mut json = "unchanged".to_owned();
    assert_eq!(world.record(&mut json).unwrap().sequence, Some(1));
    assert_eq!(json, "{}");
    assert_eq!(world.record(&mut json).unwrap().sequence, None);
    assert!(draw(&mut world, 0).0.picture.is_some());
    world.state(Event::Hide, WallTime(8)).unwrap();
    world.state(Event::Interrupt, WallTime(10)).unwrap();
    world.state(Event::Show, WallTime(11)).unwrap();
    assert!(world.state(Event::Show, WallTime(12)).is_err());
    assert!(draw(&mut world, 50).1.commands.is_empty());
    world.state(Event::Restore, WallTime(20)).unwrap();
    assert_eq!(world.record(&mut json).unwrap().sequence, Some(2));
    world.pressure(Level::Nominal, Level::Serious);
    assert_eq!(draw(&mut world, 51).0.max_hz.get(), 30);
    assert_eq!(world.last_absence(), None);
    world.pressure(Level::Critical, Level::Fair);
    assert_eq!(draw(&mut world, 52).0.max_hz.get(), 15);
    assert_eq!(world.last_absence(), Some(12));
    world.replies(&[Reply {
        submission: SubmissionId(1),
        generation: 3,
        body: ReplyBody::Presentation(Presentation::PresentSkipped),
    }]);
    world.pressure(Level::Nominal, Level::Nominal);
    let repeated = draw(&mut world, 52).0;
    assert_eq!(repeated.max_hz.get(), 120);
    assert_eq!(repeated.inputs, Counts::default());
    assert!(repeated.picture.is_some());
}

#[cfg(all(any(target_os = "linux", target_os = "macos"), not(debug_assertions)))]
#[test]
fn shipping_artifact_omits_tick_instrumentation() {
    let mut world = world();
    #[cfg(feature = "dev-observer")]
    world.observe([1], |sample| {
        std::hint::black_box(sample);
    });
    ready(&mut world, 1);
    assert!(draw(&mut world, 0).0.picture.is_some());
    draw(&mut world, 1);
    let output = std::process::Command::new("nm")
        .arg("-C")
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());
    let symbols = std::str::from_utf8(&output.stdout).unwrap();
    let has = |name: &str| symbols.lines().any(|line| line.contains(name));
    assert_eq!(
        has("exact_game_hosted::observer::"),
        cfg!(feature = "dev-observer")
    );
    if !cfg!(feature = "dev-observer") {
        for timed in [
            "advance_timed",
            "advance_by_timed",
            "sync_timed",
            "taped_timed",
        ] {
            assert!(!has(timed), "the shipping artifact links {timed}");
        }
    }
}

#[test]
fn recovery_refuses_a_different_target_format() {
    let mut hosted = world();
    hosted
        .shaders(Format::Rgba8Unorm, 3, &mut |_| Ok(()))
        .unwrap();
    hosted.view(FACTS).unwrap();
    assert!(draw(&mut hosted, 0).0.picture.is_some());
    let mismatch = hosted
        .shaders(Format::Bgra8Unorm, 3, &mut |_| Ok(()))
        .unwrap_err();
    assert!(mismatch.0.contains("target format"), "{}", mismatch.0);
    hosted.state(Event::Lose, WallTime(1)).unwrap();
    hosted.state(Event::Recover, WallTime(2)).unwrap();
    let mismatch = hosted
        .shaders(Format::Bgra8Unorm, 4, &mut |_| Ok(()))
        .unwrap_err();
    assert!(mismatch.0.contains("target format"), "{}", mismatch.0);
    // The refusal changed nothing: the mount's own format binds generation 4.
    hosted
        .shaders(Format::Rgba8Unorm, 4, &mut |_| Ok(()))
        .unwrap();
    let (recovered, rebuilt) = draw(&mut hosted, 1);
    assert_eq!(recovered.picture.unwrap().generation, 4);
    assert!(rebuilt.commands.iter().any(|c| matches!(
        c,
        Command::CreateTexture(handle, desc)
            if handle.generation == 4 && desc.format == Format::Rgba8Unorm
    )));
    assert!(!rebuilt.commands.iter().any(|c| matches!(
        c,
        Command::CreateTexture(_, desc) if desc.format == Format::Bgra8Unorm
    )));
}

fn made() -> Session {
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(Origin::of::<window::Drift>(
                window::IDENTITY,
                data::encode(&window::Args::default()),
                drift::SEED,
                drift::interactive::producers,
            ))
        })
        .unwrap();
    session
}

fn textures(frame: &Frame) -> Vec<(u32, Format)> {
    frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateTexture(handle, desc) => Some((handle.generation, desc.format)),
            _ => None,
        })
        .collect()
}

#[test]
fn target_format_is_stated_before_a_view_and_rebuild_checks_it_first() {
    let mut session = made();
    session
        .attach(ViewId(0), FACTS.points, FACTS.scale)
        .unwrap();
    let late = session.set_target_format(Format::Bgra8Unorm).unwrap_err();
    assert!(late.contains("before a view attaches"), "{late}");
    session.set_target_format(Format::Rgba8Unorm).unwrap();
    let (first, _) = session.frame(ViewId(0), 0.).unwrap();
    assert!(textures(&first)
        .iter()
        .any(|&(generation, format)| (generation, format) == (0, Format::Rgba8Unorm)));
    assert!(!textures(&first)
        .iter()
        .any(|&(_, format)| format == Format::Bgra8Unorm));

    // An unsupported format is refused before the generation or format moves.
    let unsupported = session.rebuild_for(1, Format::Rgba16Float).unwrap_err();
    assert!(
        unsupported.contains("unsupported target format"),
        "{unsupported}"
    );
    session.rebuild_for(1, Format::Bgra8Unorm).unwrap();
    let (rebuilt, _) = session.frame(ViewId(0), 0.).unwrap();
    let rebuilt = textures(&rebuilt);
    assert!(rebuilt.contains(&(1, Format::Bgra8Unorm)));
    assert!(rebuilt
        .iter()
        .all(|&(generation, format)| generation == 1 && format != Format::Rgba16Float));
}

#[test]
fn out_of_range_travel_is_refused_at_admission_and_the_mount_goes_on() {
    let mut hosted = world();
    ready(&mut hosted, 0);
    draw(&mut hosted, 0);
    let beyond = (1u64 << 53) as f64 * 2.0;
    for delta in [
        [beyond, 0.],
        [0., -beyond],
        [f64::NAN, 0.],
        [f64::INFINITY, 0.],
    ] {
        for event in [DeviceEvent::Motion(delta), DeviceEvent::Wheel(delta)] {
            let refused = hosted
                .admit(Input::Device {
                    at: HostTime(PERIOD),
                    event,
                })
                .unwrap_err();
            assert!(refused.0.contains("device travel"), "{}", refused.0);
        }
    }
    hosted
        .admit(Input::Device {
            at: HostTime(PERIOD),
            event: DeviceEvent::Motion([(1u64 << 53) as f64, -1.5]),
        })
        .unwrap();
    for index in 1..=3 {
        let (answer, _) = draw(&mut hosted, index);
        assert_eq!(answer.occupancy, Occupancy::default());
    }
}

#[test]
fn seeded_swapped_shader_key_table_with_intact_manifest_is_refused_by_bundle_pin() {
    use exact_game_render_core::ShaderKeys;
    use exact_gpu_manifest::{sha256, shader_text_key};

    let mut renderer = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 0);
    renderer.record_selections().unwrap();
    drift::interactive::producers(&mut renderer);
    let table = renderer.shader_table(shader_text_key).unwrap();
    assert!(
        table.0.len() >= 2,
        "Drift must expose at least two shader selections to test row swapping"
    );

    let fake_manifest = b"FAKE_MANIFEST_PAYLOAD_INTACT";
    let mut good_bundle = table.encode();
    good_bundle.extend_from_slice(fake_manifest);
    let expected_digest = sha256(&good_bundle);
    let expected_hex: String = expected_digest.iter().map(|b| format!("{b:02x}")).collect();

    // Valid bundle with matching hex pin registers the intact manifest.
    let mut hosted = drift::hosted_with_bundle(drift::Args::default(), Some(&good_bundle))
        .unwrap()
        .with_bundle_sha256_hex(&expected_hex)
        .unwrap();
    let mut registered = Vec::new();
    hosted
        .shaders(Format::Rgba8Unorm, 0, &mut |manifest| {
            registered = manifest.to_vec();
            Ok(())
        })
        .unwrap();
    assert_eq!(registered, fake_manifest);

    // Seeded mutation: swap the row values of the first two EXGSKEY1 entries while
    // keeping the manifest suffix byte-identical and EXGSKEY1 framing valid.
    let mut swapped = ShaderKeys(table.0.clone());
    let keys: Vec<_> = swapped.0.keys().cloned().collect();
    let r0 = swapped.0[&keys[0]];
    let r1 = swapped.0[&keys[1]];
    assert_ne!(r0, r1);
    swapped.0.insert(keys[0].clone(), r1);
    swapped.0.insert(keys[1].clone(), r0);
    let mut tampered_bundle = swapped.encode();
    tampered_bundle.extend_from_slice(fake_manifest);

    let mut hosted_tampered =
        drift::hosted_with_bundle(drift::Args::default(), Some(&tampered_bundle))
            .unwrap()
            .with_bundle_sha256(expected_digest);
    let mut called_register = false;
    let err = hosted_tampered
        .shaders(Format::Rgba8Unorm, 0, &mut |_| {
            called_register = true;
            Ok(())
        })
        .unwrap_err();
    assert!(
        err.0.contains("shader bundle SHA-256 mismatch"),
        "unexpected refusal: {}",
        err.0
    );
    assert!(
        !called_register,
        "manifest registration must never run when full-bundle pin fails"
    );

    // Pinning with no bundle supplied must also fail closed.
    let mut hosted_missing = drift::hosted_with_bundle(drift::Args::default(), None)
        .unwrap()
        .with_bundle_sha256(expected_digest);
    let err = hosted_missing
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap_err();
    assert!(err.0.contains("no shader bundle was supplied"), "{}", err.0);

    // Invalid hex pin is refused at construction.
    let err = drift::hosted(drift::Args::default())
        .unwrap()
        .with_bundle_sha256_hex("not-a-sha256")
        .err()
        .expect("short hex must fail");
    assert!(err.0.contains("64-character hex"), "{}", err.0);
}
