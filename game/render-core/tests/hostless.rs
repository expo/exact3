//! The acceptance checks that need no GPU: a frame is a function of the drive, work
//! follows change, the two generations of a pose, look instances, two views, and
//! every shader validated. Each `seeded_` test is a failure a check must refuse.

use crate::common;

use common::*;
use exact_game_core::math::Vec3;
use exact_game_core::*;
use exact_game_drift::{drawn, Args, VIEW_WIDTH};
use exact_game_render_core::*;
use exact_gpu_device::encode;

fn settings() -> Settings {
    Settings::default()
}

/// The fixture as the pictures show it: 256 bodies, one in four moving.
fn drift() -> Sim {
    drawn(Args {
        bodies: 256,
        movers: 4,
        drifters: 2,
        ..Args::default()
    })
}

// 1. A frame is a function of the drive.

/// The encoded frame of the fixture after 60 ticks at phase 1, each tick drawn.
const PINNED: u64 = 0x62a7_00b2_1761_7dc2;

/// Drives the fixture `ticks` ticks, drawing each at two phases. Returns every
/// frame, encoded, having checked that a device accepts each.
fn drive(renderer: &mut Renderer, ticks: u64) -> Result<Vec<Vec<u8>>, String> {
    let (mut sim, mut view) = (drift(), view(256, 256));
    let mut host = Host::new(&[[256, 256]]);
    let mut frames = Vec::new();
    for _ in 0..ticks {
        renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
        for phase in [0.5, 1.0] {
            let frame = renderer.frame(&sim, &view, phase, target(0, 1));
            host.submit(&frame)?;
            frames.push(encode(&frame));
        }
    }
    Ok(frames)
}

fn a_frame_is_a_function_of_the_drive(fault: Option<RenderFault>) -> Check {
    let mut one = renderer(fault);
    let mut other = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 2);
    other.add(exact_game_drift::sprites());
    other.add(exact_game_drift::meshes());
    inject(&mut other, fault);
    let (a, b) = (drive(&mut one, 60)?, drive(&mut other, 60)?);
    for (n, (a, b)) in a.iter().zip(&b).enumerate() {
        ensure!(
            a == b,
            "two runs of one script encode different frames at tick {} phase {}",
            n / 2 + 1,
            [0.5, 1.0][n % 2]
        );
    }
    let last = a.last().ok_or("no frame")?;
    let first = &a[a.len() - 2];
    eprintln!(
        "ENCODED FRAME BYTES AT TICK 60: {} at phase 0.5, {} at phase 1",
        first.len(),
        last.len()
    );
    // Reconstruct the steady frame from before compact index bindings.
    let mut wide = exact_gpu_device::decode(last).unwrap();
    for command in &mut wide.commands {
        if let exact_gpu_device::Command::SetIndexBuffer(_, format, 0, size) = command {
            assert_eq!(*format, exact_gpu_device::IndexFormat::Uint16);
            *format = exact_gpu_device::IndexFormat::Uint32;
            *size *= 2;
        }
    }
    let mut previous = encode(&wide);
    ensure!(
        digest(&previous) == 0xcef3_79d6_01f7_dc53,
        "the wide index frame changed"
    );
    previous[4..8].copy_from_slice(&4u32.to_le_bytes());
    let end = previous.len() - 8;
    let checksum = digest(&previous[..end]);
    previous[end..].copy_from_slice(&checksum.to_le_bytes());
    ensure!(
        digest(&previous) == 0xef15_0329_07a9_d734,
        "version normalization changed the previous pin"
    );
    let last = digest(last);
    ensure!(
        last == PINNED,
        "the frame after 60 ticks digests to {last:#018x}, and {PINNED:#018x} is pinned"
    );
    Ok(())
}

#[test]
fn two_runs_of_one_script_encode_the_same_frames_and_the_last_is_pinned() {
    a_frame_is_a_function_of_the_drive(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_frame_that_holds_an_address_is_refused() {
    refused(
        a_frame_is_a_function_of_the_drive(Some(RenderFault::AddressInFrame)),
        "two runs of one script encode different frames at tick 1 phase 0.5",
    );
}

// 2. Work follows change.

/// How many actors move.
const K: u32 = 10;

fn work_follows_change(fault: Option<RenderFault>) -> Check {
    for n in [1_000u32, 64_000] {
        let (mut sim, mut view) = (stage(n), view(256, 256));
        // Ten walkers spread through the world, and ten lamps beside them.
        let (walker, lamp) = (|i: u32| i * (n / K), |i: u32| i * (n / K) + 1);
        for i in 0..K {
            direct(&mut sim, walker(i), |actor| {
                (actor.step, actor.until) = (Vec3::new(0.01, 0.0, 0.0), u64::MAX);
            });
        }
        let mut renderer = renderer(fault);
        let mut host = Host::new(&[[256, 256]]);
        let mut frame = |renderer: &mut Renderer, sim: &mut Sim, view: &mut View| {
            let frame = renderer.frame(sim, view, 1.0, target(0, 1));
            host.submit(&frame).map(|()| written(&frame))
        };
        renderer.advance(&mut sim, &mut [&mut view], 2, &settings());
        frame(&mut renderer, &mut sim, &mut view)?;
        let since = |renderer: &Renderer, before: RenderCounters| {
            let now = renderer.counters();
            (
                now.bytes_uploaded - before.bytes_uploaded,
                now.poses_written - before.poses_written,
                now.records_written - before.records_written,
            )
        };

        // The bounds, stated before the run. A pose is 40 bytes, a record 20 and
        // a sprite's payload 48; a pass's uniforms are 208.
        //
        // Movers: a sync marks each mover's pose once, in the generation it
        // writes, and nothing else; the frame after it writes that and the view.
        for _ in 0..3 {
            let before = renderer.counters();
            renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
            let (marked, poses, records) = since(&renderer, before);
            ensure!(
                marked <= 40 * K as u64 && poses == K as u64 && records == 0,
                "N = {n}: a sync of {K} movers marked {marked} bytes, wrote {poses} poses and \
                 {records} records"
            );
            let wrote = frame(&mut renderer, &mut sim, &mut view)?;
            ensure!(
                wrote <= 40 * K as u64 + GLOBALS,
                "N = {n}: the frame after {K} movers wrote {wrote} bytes"
            );
            eprintln!(
                "N = {n}: a sync of {K} movers marked {marked} bytes; its frame wrote {wrote}"
            );
        }

        // A look changed on K entities writes K records and their payloads, and
        // leaves the draw order alone.
        for i in 0..K {
            direct(&mut sim, lamp(i), |actor| actor.lit = 1);
        }
        let before = renderer.counters();
        renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
        let (marked, _, records) = since(&renderer, before);
        ensure!(
            records == K as u64 && marked <= (40 + 20 + 48) * K as u64,
            "N = {n}: a look changed on {K} entities wrote {records} records and marked \
             {marked} bytes"
        );
        let lit = renderer.report(&sim, &view, 1.0);
        let white = |i: u32| of(&lit, actor(&sim, lamp(i)))[0].placed.tint == WHITE;
        ensure!((0..K).all(white), "N = {n}: a lit lamp is not white");

        // Rest. The tick after the last move, each mover's pose is written once
        // more, so both generations agree; after that, nothing is.
        for i in 0..K {
            direct(&mut sim, walker(i), |actor| actor.until = 0);
        }
        let before = renderer.counters();
        renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
        let (marked, poses, _) = since(&renderer, before);
        ensure!(
            marked == 40 * K as u64 && poses == 0,
            "N = {n}: the tick after the last move marked {marked} bytes"
        );
        ensure!(
            renderer.wants_frame(&sim, &view),
            "N = {n}: no frame is wanted after a sync that changed poses"
        );
        frame(&mut renderer, &mut sim, &mut view)?;
        let before = renderer.counters();
        let presented = renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
        let (marked, poses, records) = since(&renderer, before);
        ensure!(
            presented.added + presented.changed + presented.removed == 0,
            "N = {n}: the world is not at rest"
        );
        ensure!(
            (marked, poses, records) == (0, 0, 0),
            "N = {n}: an advance in which nothing changed marked {marked} bytes"
        );
        ensure!(
            !renderer.wants_frame(&sim, &view),
            "N = {n}: a frame is wanted after an advance in which nothing changed"
        );
        let wrote = frame(&mut renderer, &mut sim, &mut view)?;
        ensure!(
            wrote == GLOBALS,
            "N = {n}: a frame of a world at rest wrote {wrote} bytes"
        );
    }
    Ok(())
}

#[test]
fn a_sync_uploads_what_moved_and_a_world_at_rest_uploads_nothing_at_two_sizes() {
    work_follows_change(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_sync_that_uploads_the_pose_buffer_whole_is_refused() {
    refused(
        work_follows_change(Some(RenderFault::UploadWhole)),
        "N = 1000: a sync of 10 movers marked 40000 bytes, wrote 1000 poses",
    );
}

// 3. Two generations.

/// The pixel a world point lands on in the stage's view: four pixels a unit, the
/// origin at the centre, y up.
fn pixel(x: f32, y: f32) -> [f32; 2] {
    [128.0 + 4.0 * x, 128.0 - 4.0 * y]
}

fn two_generations(fault: Option<RenderFault>) -> Check {
    let (mut sim, mut view) = (stage(4), view(256, 256));
    // Actor 0 walks a unit a tick through tick 3. Actor 1 is teleported at tick
    // 3. Actor 2 walks through tick 2 and stops. Actor 3 never moves.
    direct(&mut sim, 0, |a| (a.step, a.until) = (Vec3::X, 3));
    direct(&mut sim, 1, |a| {
        (a.jump, a.to) = (3, Vec3::new(10.0, 5.0, 0.0))
    });
    direct(&mut sim, 2, |a| (a.step, a.until) = (Vec3::Y, 2));
    let mut renderer = renderer(fault);
    for _ in 0..3 {
        renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    }
    let place = |index: u32, phase: f32| {
        let report = renderer.report(&sim, &view, phase);
        centre(of(&report, actor(&sim, index))[0])
    };
    ensure!(
        place(0, 0.5) == pixel(2.5, 0.0) && place(0, 1.0) == pixel(3.0, 0.0),
        "an actor that moved a unit in the last tick is drawn at {:?} at phase 0.5 and {:?} \
         at phase 1",
        place(0, 0.5),
        place(0, 1.0)
    );
    for phase in [0.0, 0.5, 1.0] {
        ensure!(
            place(1, phase) == pixel(10.0, 5.0),
            "a teleported actor is drawn at {:?} at phase {phase}",
            place(1, phase)
        );
        ensure!(
            place(2, phase) == pixel(2.0, 2.0),
            "an actor that moved the tick before and not in the last is drawn at {:?} at \
             phase {phase}",
            place(2, phase)
        );
        ensure!(
            place(3, phase) == pixel(3.0, 0.0),
            "an actor that never moved is drawn at {:?}",
            place(3, phase)
        );
    }

    // One advance of five ticks leaves what five advances of one do.
    let scripted = || {
        let mut sim = stage(6);
        direct(&mut sim, 0, |a| (a.step, a.until) = (Vec3::X, 7));
        direct(&mut sim, 1, |a| {
            (a.jump, a.to) = (5, Vec3::new(10.0, 5.0, 0.0))
        });
        direct(&mut sim, 2, |a| (a.step, a.until) = (Vec3::Y, 4));
        direct(&mut sim, 3, |a| (a.step, a.until) = (Vec3::ONE, 2));
        direct(&mut sim, 4, |a| {
            (a.jump, a.to) = (4, Vec3::new(-3.0, -3.0, 0.0))
        });
        sim
    };
    let (mut once, mut each) = (scripted(), scripted());
    let (mut one, mut five) = (common::renderer(fault), common::renderer(fault));
    let (mut a, mut b) = (common::view(256, 256), common::view(256, 256));
    one.advance(&mut once, &mut [&mut a], 0, &settings());
    five.advance(&mut each, &mut [&mut b], 0, &settings());
    one.advance(&mut once, &mut [&mut a], 5, &settings());
    for _ in 0..5 {
        five.advance(&mut each, &mut [&mut b], 1, &settings());
    }
    for phase in [0.0, 0.25, 0.5, 1.0] {
        let (once, each) = (one.report(&once, &a, phase), five.report(&each, &b, phase));
        ensure!(
            once.seen == each.seen && once.seen.len() == 6,
            "at phase {phase}, an advance of five ticks reports other places than five \
             advances of one"
        );
    }
    Ok(())
}

#[test]
fn a_pose_is_drawn_between_the_last_two_ticks_and_a_break_is_not() {
    two_generations(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_slot_that_keeps_a_stale_earlier_pose_is_refused() {
    refused(
        two_generations(Some(RenderFault::StalePose)),
        "an actor that moved the tick before and not in the last is drawn at [136.0, 122.0] at \
         phase 0.5",
    );
}

/// A camera is drawn between the last two ticks as a pose is, and a perspective
/// lens projects from its own place.
#[test]
fn a_camera_is_drawn_between_its_last_two_ticks_through_a_perspective_lens() {
    let mut sim = stage(4);
    let mut renderer = renderer(None);
    // The camera is ten units back and moves two units along x each tick.
    let dolly = Rect {
        x: 2.0,
        y: 10.0,
        width: 0.0,
        height: 0.0,
    };
    let mut view = view(256, 256).with_anchor("dolly", dolly);
    let mut host = Host::new(&[[256, 256]]);
    for _ in 0..2 {
        renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    }
    // Actor 3 is at x = 3 and the camera goes from x = 2 to x = 4. A quarter-turn
    // lens ten units back shows ten units either side: 12.8 pixels a unit.
    for (phase, x) in [(0.0, 140.8), (0.5, 128.0), (1.0, 115.2)] {
        let report = renderer.report(&sim, &view, phase);
        let seen = of(&report, actor(&sim, 3))[0];
        let [drawn, y] = centre(seen);
        assert!(
            (drawn - x).abs() < 1e-3 && (y - 128.0).abs() < 1e-3,
            "at phase {phase} the actor is drawn at {drawn}, {y}"
        );
        assert!(
            (seen.placed.depth - 0.01).abs() < 1e-6,
            "{}",
            seen.placed.depth
        );
        // Half a unit wide at 12.8 pixels a unit.
        let [left, _, right, _] = seen.placed.rect;
        assert!((right - left - 6.4).abs() < 1e-3, "{}", right - left);
    }
    // A frame before the later tick leaves the camera short of where it goes.
    let frame = renderer.frame(&sim, &view, 0.5, target(0, 1));
    host.submit(&frame).unwrap();
    assert!(renderer.wants_frame(&sim, &view));
    let frame = renderer.frame(&sim, &view, 1.0, target(0, 1));
    host.submit(&frame).unwrap();
    assert!(!renderer.wants_frame(&sim, &view));
}

// 6. A look instance is drawn and removed.

fn instances(report: &LookReport) -> Vec<&Seen> {
    let instance = |seen: &&Seen| matches!(seen.owner, Owner::Instance { .. });
    report.seen.iter().filter(instance).collect()
}

fn an_instance_is_drawn_and_removed(fault: Option<RenderFault>) -> Check {
    let (mut sim, mut view) = (stage(4), view(256, 256));
    let mut renderer = renderer(fault);
    let mut host = Host::new(&[[256, 256]]);
    let mut next = |sim: &mut Sim, renderer: &mut Renderer| {
        renderer.advance(sim, &mut [&mut view], 1, &settings());
        ensure!(
            renderer.wants_frame(sim, &view),
            "no frame is wanted after a tick that changed what is drawn"
        );
        host.submit(&renderer.frame(sim, &view, 1.0, target(0, 1)))?;
        ensure!(
            !renderer.wants_frame(sim, &view),
            "a frame is wanted again when the last one was drawn at phase 1"
        );
        Ok::<_, String>(renderer.report(sim, &view, 1.0))
    };
    next(&mut sim, &mut renderer)?;
    direct(&mut sim, 1, |actor| actor.halo = 1);
    let report = next(&mut sim, &mut renderer)?;
    for index in 0..4 {
        let drawn = centre(of(&report, actor(&sim, index))[0]);
        ensure!(
            drawn == pixel(index as f32, 0.0),
            "with an instance declared, actor {index} is drawn at {drawn:?}"
        );
    }
    let halo = match instances(&report)[..] {
        [halo] => halo.clone(),
        ref found => return Err(format!("{} instances are reported", found.len())),
    };
    // An instance's pose slot is of the second range, and its record follows
    // the four actors'.
    ensure!(
        centre(&halo) == pixel(1.0, 0.0) && halo.record.pose == 0x8000_0000,
        "the halo is drawn at {:?}, from pose slot {:#x}",
        centre(&halo),
        halo.record.pose
    );
    ensure!(
        halo.record.payload.map(PayloadId::index) == Some(4) && report.totals.records == 5,
        "the halo's payload is {:?} of {} records",
        halo.record.payload,
        report.totals.records
    );

    // The scope stops declaring it: it is gone that tick.
    direct(&mut sim, 1, |actor| actor.halo = 0);
    let before = renderer.counters().records_removed;
    let report = next(&mut sim, &mut renderer)?;
    ensure!(
        instances(&report).is_empty() && report.totals.records == 4,
        "an instance its scope no longer declares is still reported"
    );
    ensure!(
        renderer.counters().records_removed == before + 1,
        "removing an instance removed {} records",
        renderer.counters().records_removed - before
    );

    // Another instance takes the record and the pose slot it left.
    direct(&mut sim, 2, |actor| actor.halo = 1);
    let report = next(&mut sim, &mut renderer)?;
    let next = match instances(&report)[..] {
        [next] => next.clone(),
        ref found => return Err(format!("{} instances are reported", found.len())),
    };
    ensure!(
        next.record.pose == halo.record.pose
            && next.record.payload.map(PayloadId::index)
                == halo.record.payload.map(PayloadId::index)
            && next.record.payload != halo.record.payload,
        "a new instance took pose slot {:#x} and payload {:?}, not the ones left free",
        next.record.pose,
        next.record.payload
    );
    ensure!(
        centre(&next) == pixel(2.0, 0.0),
        "the new instance is drawn at {:?}",
        centre(&next)
    );
    Ok(())
}

#[test]
fn a_look_instance_is_reported_and_gone_the_tick_it_is_not_declared() {
    an_instance_is_drawn_and_removed(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_instance_that_takes_an_entitys_slot_is_refused() {
    refused(
        an_instance_is_drawn_and_removed(Some(RenderFault::InstanceTakesEntitySlot)),
        "with an instance declared, actor 0 is drawn at [132.0, 128.0]",
    );
}

// 7. Two views of one world.

const CYAN: [u8; 4] = [0, 255, 255, 255];

fn two_views(fault: Option<RenderFault>) -> Check {
    let mut sim = drift();
    let mut renderer = renderer(fault);
    // A square view, and a tall one at two pixels a point.
    let (mut square, tall_size) = (view(256, 256), [240, 400]);
    let mut tall = View::new(
        ViewId(1),
        Size {
            width: 120.0,
            height: 200.0,
        },
        2.0,
    );
    let mut host = Host::new(&[[256, 256], tall_size]);
    renderer.advance(&mut sim, &mut [&mut square, &mut tall], 3, &settings());

    for round in 0..2 {
        host.submit(&renderer.frame(&sim, &square, 1.0, target(0, 1)))?;
        host.submit(&renderer.frame(&sim, &tall, 1.0, target(1, 1)))?;
        let reports = [
            (renderer.report(&sim, &square, 1.0), [256.0, 256.0], CYAN),
            (renderer.report(&sim, &tall, 1.0), [240.0, 400.0], MAGENTA),
        ];
        for (report, [width, height], tint) in &reports {
            let overlay: Vec<&Seen> = report.seen.iter().filter(|seen| seen.overlay).collect();
            ensure!(
                overlay.len() == 1 && overlay[0].placed.tint == *tint,
                "round {round}: a view {width} wide reports {} overlay records",
                overlay.len()
            );
            let world = report.seen.iter().filter(|seen| !seen.overlay);
            ensure!(
                world
                    .clone()
                    .all(|seen| seen.placed.tint != CYAN && seen.placed.tint != MAGENTA)
                    && world.count() as u64 + 1 == report.totals.records,
                "round {round}: a view {width} wide reports a badge among the world's records"
            );
            // Each view draws the world from its own camera: the field's width
            // across the view, the origin at its centre.
            let scale = width / VIEW_WIDTH;
            let mut bodies = sim.world().query::<&exact_game_drift::Body>();
            for (entity, body) in bodies.iter().take(40) {
                let drawn = centre(of(report, entity)[0]);
                let expected = [
                    width * 0.5 + body.position.x * scale,
                    height * 0.5 - body.position.y * scale,
                ];
                let off = (drawn[0] - expected[0])
                    .abs()
                    .max((drawn[1] - expected[1]).abs());
                ensure!(
                    off < 1e-3,
                    "round {round}: a view {width} wide draws {entity} at {drawn:?}, not \
                     {expected:?}"
                );
            }
        }
        let (a, b) = (&reports[0].0, &reports[1].0);
        ensure!(
            a.totals.records == b.totals.records && a.seen.len() == b.seen.len(),
            "round {round}: two views of one world draw {} and {} records",
            a.totals.records,
            b.totals.records
        );
    }
    Ok(())
}

#[test]
fn two_views_draw_one_world_from_their_own_cameras_with_their_own_overlays() {
    two_views(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_overlay_that_reaches_the_other_view_is_refused() {
    refused(
        two_views(Some(RenderFault::OverlayOfEveryView)),
        "round 0: a view 256 wide reports 2 overlay records",
    );
}

// 10. Shaders validate hostless.

/// Validates every shader a renderer can assemble. A failure names the shader
/// and the line of its producer's text.
fn shaders_validate(renderer: &Renderer) -> Check {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let shaders = renderer.shaders();
    ensure!(!shaders.is_empty(), "the renderer assembles no shader");
    for shader in shaders {
        let named = |line: Option<u32>, what: String| {
            let line = shader.line(line.unwrap_or(0) as usize);
            format!("the shader `{}`, line {line}: {what}", shader.name)
        };
        let module = naga::front::wgsl::parse_str(&shader.text).map_err(|error| {
            let line = error.location(&shader.text).map(|at| at.line_number);
            named(line, error.message().to_owned())
        })?;
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
        validator.validate(&module).map_err(|error| {
            let line = error.location(&shader.text).map(|at| at.line_number);
            named(line, error.as_inner().to_string())
        })?;
    }
    Ok(())
}

/// A producer whose shader has an error on its third line.
struct Broken;

impl Producer for Broken {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("broken");
        r.shader("@vertex\nfn broken() -> @builtin(position) vec4f {\n    return nothing;\n}\n");
        r.pipeline(Pipeline::new(Role::DepthOnly, "broken", &[]));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

#[test]
fn every_shader_the_renderer_assembles_validates() {
    let mut renderer = renderer(None);
    renderer.add(Rings::default());
    assert_eq!(renderer.shaders().len(), 3);
    shaders_validate(&renderer).unwrap();
}

#[test]
fn seeded_a_shader_with_an_error_is_refused_by_name_and_line() {
    let mut renderer = renderer(None);
    renderer.add(Broken);
    refused(shaders_validate(&renderer), "the shader `broken`, line 3:");
}
