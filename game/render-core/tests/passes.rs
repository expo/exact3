//! What a schedule and a pipeline carry, drawn on this machine's GPU: a depth pass
//! from another camera into a texture that a colour pass reads, a pipeline that
//! blends beside one that does not, and poses a producer holds. Each `seeded_`
//! test is a failure a check must refuse. Where the machine has no adapter, each
//! test reports itself not run, by name.
#![cfg(not(target_arch = "wasm32"))]

use crate::common;

use common::device::*;
use common::yard::*;
use common::*;
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_render_core::*;
use exact_gpu_device::{Capabilities, Command, Format, Frame, SampleCount};

fn settings() -> Settings {
    Settings::default()
}

fn at(x: f32, y: f32, z: f32, scale: [f32; 2]) -> Pose {
    Pose {
        translation: Vec3::new(x, y, z),
        scale: Vec3::new(scale[0], scale[1], 1.0),
        ..Pose::IDENTITY
    }
}

/// A renderer of the yard's producers.
fn renderer(fault: Option<RenderFault>) -> Renderer {
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(Grounds::default());
    renderer.add(Blockers::default());
    renderer.add(Panes::default());
    renderer.add(Strips::default());
    renderer.add(exact_game_drift::meshes());
    inject(&mut renderer, fault);
    renderer
}

/// The pixels of a rectangle of the yard, given by its centre and its size in
/// units, shrunk (or grown, below zero) by `margin` pixels at each edge.
fn inside(centre: [f32; 2], size: [f32; 2], margin: f32) -> impl Fn(usize) -> bool {
    let [left, top] = yard_pixel(centre[0] - size[0] * 0.5, centre[1] + size[1] * 0.5);
    let [right, bottom] = yard_pixel(centre[0] + size[0] * 0.5, centre[1] - size[1] * 0.5);
    move |at: usize| {
        let (x, y) = ((at % 256) as f32 + 0.5, (at / 256) as f32 + 0.5);
        x >= left + margin && x < right - margin && y >= top + margin && y < bottom - margin
    }
}

// A depth pass from another camera into a texture, then a colour pass that reads it.

/// How far the second camera leans from straight down, about the y axis.
const LEAN: f32 = core::f32::consts::FRAC_PI_4;
/// The blocker: its centre, how high it stands over the ground, and its size.
const BLOCKER: ([f32; 2], f32, [f32; 2]) = ([3.0, 1.0], 2.0, [4.0, 3.0]);

fn a_colour_pass_reads_a_depth_pass(test: &str, fault: Option<RenderFault>) -> Check {
    let Some(mut device) = open(test) else {
        return Ok(());
    };
    attach(&mut device, 0, [256, 256])?;
    let (mut sim, mut view) = (yard(), view(256, 256));
    // A ground that fills the view, and a blocker two units over it.
    prop(&mut sim, 0, [0; 4], at(0.0, 0.0, 0.0, [16.0, 16.0]));
    let ([x, y], height, size) = BLOCKER;
    prop(&mut sim, 1, [0; 4], at(x, y, height, size));
    let mut renderer = renderer(fault);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());

    // The schedule: depth alone, from a camera that leans a quarter turn's half
    // toward +x, into a texture; then the view's colour pass, which reads it.
    let lean = Pose {
        rotation: Quat::from_axis_angle(Vec3::Y, LEAN),
        ..Pose::IDENTITY
    };
    let second = Camera::new(lean, Lens::orthographic(16.0));
    let shade = PassTarget::Depth("shade", [256, 256]);
    let schedule = [
        ScheduledPass::depth_only()
            .camera(*ViewMath::of(&second, [256, 256]).matrix())
            .target(shade),
        ScheduledPass::color().reads(&["shade"]),
    ];
    let report = renderer.report(&sim, &view, 1.0);
    ensure!(
        report.totals.draws == 1
            && report.seen.len() == 1
            && report.seen[0].placed.rect == [0.0, 0.0, 256.0, 256.0],
        "shadow report does not cover the pictured ground"
    );
    let scheduled = renderer.report_scheduled(&sim, &view, 1.0, &schedule);
    let before = renderer.counters();
    let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &schedule);
    ensure!(
        scheduled.totals.draws == 2
            && renderer.counters().draws - before.draws == scheduled.totals.draws,
        "shadow report counts different draws than the picture"
    );
    let read = draw(&mut device, frame, 0)?;

    // By hand. The second camera looks along (-sin, 0, -cos) of its lean, so the
    // ground point that the blocker stands between it and the camera is the
    // blocker's, moved against that direction's x by the blocker's height times
    // the lean's tangent: two units toward -x. A plane parallel to the ground
    // keeps its shape. The view shows 16 pixels a unit, the origin at its centre.
    let shift = height * LEAN.tan();
    let footprint = [x - shift, y];
    let counts = count(&read);
    let (dark, lit) = (counts.get(&SHADED).copied(), counts.get(&LIT).copied());
    eprintln!("PIXELS: {dark:?} shaded, {lit:?} lit, of {}", read.len());
    ensure!(
        counts.keys().all(|colour| [SHADED, LIT].contains(colour)),
        "the ground is drawn in other colours than lit and shaded: {counts:?}"
    );
    // The tolerance, stated before the run: a pixel is what the footprint says
    // unless it is within two pixels of the footprint's edge. The depth texture
    // has 16 texels a unit across the second camera's view, which the lean
    // spreads to 1.4 pixels of ground each.
    let (within, beyond) = (inside(footprint, size, 2.0), inside(footprint, size, -2.0));
    for (at, pixel) in read.iter().enumerate() {
        let (x, y) = (at % 256, at / 256);
        ensure!(
            !within(at) || *pixel == SHADED,
            "the pixel at {x}, {y} is inside the blocker's footprint and is lit"
        );
        ensure!(
            beyond(at) || *pixel == LIT,
            "the pixel at {x}, {y} is outside the blocker's footprint and is shaded"
        );
    }
    let area = (size[0] * 16.0 * size[1] * 16.0) as i64;
    let edge = 2 * 2 * ((size[0] + size[1]) * 16.0) as i64;
    let dark = dark.unwrap_or(0);
    ensure!(
        (dark - area).abs() <= edge,
        "{dark} pixels are shaded, and the footprint is {area} within {edge}"
    );
    Ok(())
}

#[test]
fn a_ground_is_shaded_where_a_depth_pass_from_another_camera_saw_a_blocker() {
    let test = "a_ground_is_shaded_where_a_depth_pass_from_another_camera_saw_a_blocker";
    a_colour_pass_reads_a_depth_pass(test, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_depth_pass_drawn_from_the_views_camera_is_refused() {
    let test = "seeded_a_depth_pass_drawn_from_the_views_camera_is_refused";
    if open(test).is_none() {
        return;
    }
    refused(
        a_colour_pass_reads_a_depth_pass(test, Some(RenderFault::PassFromViewCamera)),
        "is outside the blocker's footprint and is shaded",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_depth_only_pipeline_that_writes_no_depth_is_refused() {
    let test = "seeded_a_depth_only_pipeline_that_writes_no_depth_is_refused";
    if open(test).is_none() {
        return;
    }
    refused(
        a_colour_pass_reads_a_depth_pass(test, Some(RenderFault::DepthOnlyDry)),
        "is inside the blocker's footprint and is lit",
    );
}

/// The mesh's depth-only pipeline writes depth: the fixture's prop, drawn into
/// the same depth pass, shades the ground behind each of its three parts, and is
/// drawn itself in the colour pass where it stands.
fn a_mesh_is_drawn_into_a_depth_pass(test: &str, fault: Option<RenderFault>) -> Check {
    let Some(mut device) = open(test) else {
        return Ok(());
    };
    attach(&mut device, 0, [256, 256])?;
    let (mut sim, mut view) = (yard(), view(256, 256));
    prop(&mut sim, 0, [0; 4], at(0.0, 0.0, 0.0, [16.0, 16.0]));
    // The prop stands at (3, 1), two units over the ground.
    prop(&mut sim, 4, [0; 4], at(3.0, 1.0, 2.0, [1.0, 1.0]));
    let mut renderer = renderer(fault);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    let lean = Pose {
        rotation: Quat::from_axis_angle(Vec3::Y, LEAN),
        ..Pose::IDENTITY
    };
    let second = Camera::new(lean, Lens::orthographic(16.0));
    let schedule = [
        ScheduledPass::depth_only()
            .camera(*ViewMath::of(&second, [256, 256]).matrix())
            .target(PassTarget::Depth("shade", [256, 256])),
        ScheduledPass::color().reads(&["shade"]),
    ];
    let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &schedule);
    let read = draw(&mut device, frame, 0)?;
    let pixel = |x: f32, y: f32| {
        let [x, y] = yard_pixel(x, y);
        read[y as usize * 256 + x as usize]
    };
    // By hand. Each part's shade is the part moved two units toward -x. The base
    // is 3 by 1.5 about the prop; the second part a unit square about (-1, 1.25)
    // from it; the third 0.5 by 1.5 about (1.25, 1.5) from it. Each point below
    // is in a part's shade and not under the prop itself.
    let [base, left, right] = exact_game_drift::PARTS.map(|part| part.3);
    let wanted = [
        ("the base's shade", pixel(0.0, 1.0), SHADED),
        ("the second part's shade", pixel(0.0, 2.25), SHADED),
        ("the third part's shade", pixel(2.25, 3.0), SHADED),
        ("the ground past every shade", pixel(-3.0, -3.0), LIT),
        ("the ground between two shades", pixel(1.0, 2.25), LIT),
        ("the prop's base", pixel(3.0, 1.0), base),
        ("the prop's second part", pixel(2.0, 2.25), left),
        ("the prop's third part", pixel(4.25, 2.5), right),
    ];
    for (what, found, colour) in wanted {
        ensure!(found == colour, "{what} is {found:?}, not {colour:?}");
    }
    Ok(())
}

#[test]
fn a_mesh_shades_the_ground_through_its_depth_only_pipeline() {
    let test = "a_mesh_shades_the_ground_through_its_depth_only_pipeline";
    a_mesh_is_drawn_into_a_depth_pass(test, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_mesh_whose_depth_only_pipeline_writes_no_depth_is_refused() {
    let test = "seeded_a_mesh_whose_depth_only_pipeline_writes_no_depth_is_refused";
    if open(test).is_none() {
        return;
    }
    refused(
        a_mesh_is_drawn_into_a_depth_pass(test, Some(RenderFault::DepthOnlyDry)),
        "the base's shade is [204, 204, 204, 255]",
    );
}

// Blend is part of a pipeline's description.

fn a_blended_pane_covers_by_its_alpha(test: &str, fault: Option<RenderFault>) -> Check {
    let Some(mut device) = open(test) else {
        return Ok(());
    };
    attach(&mut device, 0, [256, 256])?;
    let (mut sim, mut view) = (yard(), view(256, 256));
    // A red pane four units square at the origin, and a blue one of alpha 128,
    // nearer, over its right half and two units past it.
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 128]);
    prop(&mut sim, 2, blue, at(2.0, 0.0, 1.0, [4.0, 4.0]));
    prop(&mut sim, 2, red, at(0.0, 0.0, 0.0, [4.0, 4.0]));
    let mut renderer = renderer(fault);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    let frame = renderer.frame(&sim, &view, 1.0, target(0, 1));
    // The opaque pane is drawn first, through one pipeline; the blended one
    // after it, through another.
    let pipelines = |command: &&exact_gpu_device::Command| {
        matches!(command, exact_gpu_device::Command::SetPipeline(_))
    };
    ensure!(
        frame.commands.iter().filter(pipelines).count() == 2,
        "the two panes are not drawn through two pipelines"
    );
    let read = draw(&mut device, frame, 0)?;
    let pixel = |x: f32, y: f32| {
        let [x, y] = yard_pixel(x, y);
        read[y as usize * 256 + x as usize]
    };
    // By hand: over red, blue covers by 128 / 255; over the cleared target it
    // covers black. The tolerance: two of 255 in each channel.
    let near = |pixel: [u8; 4], want: [u8; 4]| {
        (0..4).all(|c| (pixel[c] as i32 - want[c] as i32).abs() <= 2)
    };
    let (alone, over, past) = (pixel(-1.0, 0.5), pixel(1.0, 0.5), pixel(3.0, 0.5));
    ensure!(alone == red, "the opaque pane alone is {alone:?}");
    ensure!(
        near(over, [127, 0, 128, 255]),
        "where the blended pane is over the opaque one, the pixel is {over:?}"
    );
    ensure!(
        near(past, [0, 0, 128, 255]),
        "where the blended pane is over nothing, the pixel is {past:?}"
    );
    Ok(())
}

#[test]
fn a_pane_of_half_alpha_is_mixed_with_what_is_behind_it() {
    let test = "a_pane_of_half_alpha_is_mixed_with_what_is_behind_it";
    a_blended_pane_covers_by_its_alpha(test, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_blended_pipeline_that_replaces_what_is_there_is_refused() {
    let test = "seeded_a_blended_pipeline_that_replaces_what_is_there_is_refused";
    if open(test).is_none() {
        return;
    }
    refused(
        a_blended_pane_covers_by_its_alpha(test, Some(RenderFault::BlendIgnored)),
        "where the blended pane is over the opaque one, the pixel is [0, 0, 255, 128]",
    );
}

// Poses a producer owns.

fn a_strip_bends_between_two_ticks(test: &str, fault: Option<RenderFault>) -> Check {
    let (mut sim, mut view) = (yard(), view(256, 256));
    // A strip that stands at (1, -3), straight at one tick and bent a quarter
    // turn at the next.
    let [x, y] = [1.0, -3.0];
    let strip = prop(&mut sim, 3, [0; 4], at(x, y, 0.0, [1.0, 1.0]));
    let mut renderer = renderer(fault);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    sim.edit(|w| w.require_mut::<Prop>(strip).degrees = 90.0);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());

    // By hand. The upper segment hangs on a bone at the joint, two units up,
    // turned by the bend: half way between the ticks it is turned an eighth. A
    // point 1.75 units along it is at the joint plus that length turned.
    let along = |degrees: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        [x - 1.75 * sin, y + 2.0 + 1.75 * cos]
    };
    let report = renderer.report(&sim, &view, 0.5);
    let seen = of(&report, strip)[0];
    ensure!(
        seen.record.poses.map(PoseRange::len) == Some(2) && seen.record.pose == strip.index,
        "the strip's record is {:?}",
        seen.record
    );
    // The upper segment's far corners are the leftmost and the topmost points of
    // the strip.
    let (sin, cos) = 45f32.to_radians().sin_cos();
    let corner = yard_pixel(x - 0.25 * cos - 2.0 * sin, y + 2.0 + 0.25 * sin + 2.0 * cos);
    let [left, top, _, _] = seen.placed.rect;
    ensure!(
        (left - corner[0]).abs() < 1e-3 && (top - corner[1]).abs() < 1e-3,
        "half way through its bend the strip is reported from {left}, {top}, not {corner:?}"
    );

    let Some(mut device) = open(test) else {
        return Ok(());
    };
    attach(&mut device, 0, [256, 256])?;
    for (phase, degrees) in [(0.5, 45.0), (1.0, 90.0), (0.0, 0.0)] {
        let frame = renderer.frame(&sim, &view, phase, target(0, 1));
        let read = draw(&mut device, frame, 0)?;
        let pixel = |[x, y]: [f32; 2]| {
            let [x, y] = yard_pixel(x, y);
            read[y as usize * 256 + x as usize]
        };
        for other in [0.0, 45.0, 90.0] {
            let (found, here) = (pixel(along(other)), other == degrees);
            ensure!(
                (found == STRIP) == here,
                "at phase {phase} the pixel where a strip bent {other} degrees reaches is \
                 {found:?}"
            );
        }
        // The lower segment hangs on the first bone, which is never written.
        let low = pixel([x, y + 1.0]);
        ensure!(
            low == STRIP,
            "at phase {phase} the lower segment is {low:?}"
        );
    }
    Ok(())
}

#[test]
fn a_strip_of_two_bones_is_drawn_between_its_last_two_ticks() {
    let test = "a_strip_of_two_bones_is_drawn_between_its_last_two_ticks";
    a_strip_bends_between_two_ticks(test, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_producers_pose_written_into_both_generations_is_refused() {
    let test = "seeded_a_producers_pose_written_into_both_generations_is_refused";
    refused(
        a_strip_bends_between_two_ticks(test, Some(RenderFault::OwnPosesSnap)),
        "half way through its bend the strip is reported from",
    );
}

/// A run of poses is the lowest that fits, and a freed run is taken again.
#[test]
fn a_strip_that_is_removed_frees_its_bones_for_the_next() {
    let (mut sim, mut view) = (yard(), view(256, 256));
    let strips: Vec<Entity> = (0..3)
        .map(|i| prop(&mut sim, 3, [0; 4], at(i as f32, 0.0, 0.0, [1.0, 1.0])))
        .collect();
    let mut renderer = renderer(None);
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    let bones = |renderer: &Renderer, sim: &Sim, view: &View, entity: Entity| {
        let report = renderer.report(sim, view, 1.0);
        of(&report, entity)[0].record.poses.map(PoseRange::slot)
    };
    let first = 0x8000_0000;
    let held: Vec<_> = strips
        .iter()
        .map(|strip| bones(&renderer, &sim, &view, *strip))
        .collect();
    assert_eq!(held, [Some(first), Some(first + 2), Some(first + 4)]);
    // The middle strip goes; a new one takes its two slots.
    sim.edit(|w| w.despawn(strips[1]));
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    let next = prop(&mut sim, 3, [0; 4], at(5.0, 0.0, 0.0, [1.0, 1.0]));
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings());
    assert_eq!(bones(&renderer, &sim, &view, next), Some(first + 2));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_report_binding_validation_is_refused() {
    let failed = std::panic::catch_unwind(|| {
        a_colour_pass_reads_a_depth_pass(
            "seeded_report_binding",
            Some(RenderFault::ReportFixedSchedule),
        )
    });
    let panic = failed.expect_err("report accepted the binding-validation seed");
    let text = panic.downcast_ref::<String>().unwrap();
    assert!(text.contains("ScheduledPass::reads"), "{text}");
}

#[test]
fn the_first_pipeline_fixes_the_default_format() {
    let (mut sim, mut view) = (stage(1), view(40, 30));
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(exact_game_drift::sprites());
    renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    let frame = renderer.frame(&sim, &view, 1.0, target(0, 1));
    assert!(frame.commands.iter().any(|command| {
        matches!(command, Command::CreateRenderPipeline(_, desc)
            if desc.targets[0].format == Format::Rgba8Unorm)
    }));
    renderer.set_target_format(Format::Bgra8Unorm).unwrap_err();
    renderer.rebuild(2);
    renderer.set_target_format(Format::Bgra8Unorm).unwrap_err();
    assert_eq!(renderer.target_format(), Format::Rgba8Unorm);
    // The format changes only with a new generation; a refusal changes nothing.
    renderer.rebuild_for(3, Format::Rgba16Float).unwrap_err();
    renderer.rebuild_for(2, Format::Bgra8Unorm).unwrap_err();
    renderer.set_target_format(Format::Bgra8Unorm).unwrap_err();
    assert_eq!(renderer.target_format(), Format::Rgba8Unorm);
    renderer.rebuild_for(3, Format::Bgra8Unorm).unwrap();
    let frame = renderer.frame(&sim, &view, 1.0, target(0, 3));
    assert!(frame.commands.iter().any(|command| {
        matches!(command, Command::CreateRenderPipeline(_, desc)
            if desc.targets[0].format == Format::Bgra8Unorm)
    }));
    renderer.rebuild_for(3, Format::Rgba8Unorm).unwrap_err();
    renderer.set_target_format(Format::Rgba8Unorm).unwrap_err();
    assert_eq!(renderer.target_format(), Format::Bgra8Unorm);
}

fn pixel_draws(frame: &Frame) -> Vec<(usize, &'static str)> {
    let mut pipeline = None;
    let mut draws = Vec::new();
    for (at, command) in frame.commands.iter().enumerate() {
        match command {
            Command::BeginRenderPass(_) | Command::EndRenderPass => pipeline = None,
            Command::SetPipeline(handle) => {
                pipeline = frame.commands.iter().find_map(|command| match command {
                    Command::CreateRenderPipeline(created, desc) if created == handle => {
                        match exact_gpu_device::arena(frame, desc.vertex_entry).unwrap() {
                            b"vertex" => Some("clear"),
                            b"sprite_vertex" => Some("sprite"),
                            _ => None,
                        }
                    }
                    _ => None,
                });
            }
            Command::Draw(vertices, instances)
                if vertices.start < vertices.end && instances.start < instances.end =>
            {
                if let Some(pipeline) = pipeline {
                    draws.push((at, pipeline));
                }
            }
            _ => {}
        }
    }
    draws
}

fn check_pixel_draws(frame: &Frame) -> Check {
    let draws = pixel_draws(frame);
    for pipeline in ["clear", "sprite"] {
        ensure!(
            draws.iter().any(|&(_, kind)| kind == pipeline),
            "missing {pipeline} draw"
        );
    }
    Ok(())
}

#[cfg(debug_assertions)]
fn check_warm_pixel_work(frame: &Frame) -> Check {
    let created: Vec<_> = frame
        .commands
        .iter()
        .filter_map(exact_gpu_device::create_key)
        .collect();
    ensure!(created.is_empty(), "warm pixel frame created {created:?}");
    Ok(())
}

#[test]
fn pixel_clear_and_sprites_draw_in_the_selected_format() {
    use exact_game_2d::PixelArt;
    use exact_gpu_device::validate;
    use exact_gpu_device::{ResourceTable, Size, SurfaceId};

    for (format, samples) in [
        (Format::Rgba8Unorm, SampleCount::One),
        (Format::Bgra8Unorm, SampleCount::One),
        (Format::Bgra8Unorm, SampleCount::Four),
    ] {
        let pixels = [40, 30];
        let (mut sim, mut view) = (stage(1), view(pixels[0], pixels[1]));
        let body = actor(&sim, 0);
        sim.edit(|world| world.require_mut::<Transform>(body).0.scale = Vec3::splat(32.0));
        let grid = PixelArt::new([16, 8]).integer_scale([9, 19, 29, 255]);
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.msaa(samples);
        renderer.set_target_format(format).unwrap();
        let other = if format == Format::Rgba8Unorm {
            Format::Bgra8Unorm
        } else {
            Format::Rgba8Unorm
        };
        let refusal = renderer.set_target_format(other).unwrap_err();
        assert!(refusal.contains(&format!("{format:?}, requested {other:?}")));
        renderer.add(exact_game_drift::sprites().pixel_art(grid.clone()));
        grid.attach(&mut renderer, view.id());
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());

        let mut table = ResourceTable::new(1, Capabilities::default());
        table.attach(SurfaceId(0));
        let mut setup = make_target(0, 1, pixels);
        let [Command::CreateTexture(_, desc)] = setup.commands.as_mut_slice() else {
            panic!("one target texture");
        };
        desc.format = format;
        table.commit(validate(&setup, &table).unwrap());
        let schedule = if samples == SampleCount::Four {
            &[
                ScheduledPass::color(),
                ScheduledPass::color().clear(None, true),
            ][..]
        } else {
            &SCHEDULE
        };
        let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), schedule);
        assert_eq!(
            frame.commands.iter().any(|command| matches!(command,
                Command::BeginRenderPass(pass) if pass.colors.iter().any(|color| color.resolve.is_some())
            )),
            samples == SampleCount::Four
        );
        check_pixel_draws(&frame).unwrap();
        if samples == SampleCount::Four {
            let second = frame
                .commands
                .iter()
                .position(|c| {
                    matches!(c,
                        Command::BeginRenderPass(pass) if pass.pass == 1
                            && pass.colors[0].load == exact_gpu_device::ColorLoad::Load
                            && pass.colors[0].resolve.is_none()
                    )
                })
                .expect("a second pass loads the resolved target");
            let second_draws_sprite = pixel_draws(&frame)
                .iter()
                .any(|&(at, kind)| at > second && kind == "sprite");
            assert!(second_draws_sprite);
            for pipeline in ["clear", "sprite"] {
                let mut missing = frame.clone();
                for (at, _) in pixel_draws(&frame)
                    .into_iter()
                    .filter(|&(_, kind)| kind == pipeline)
                    .rev()
                {
                    missing.commands.remove(at);
                }
                assert_eq!(
                    check_pixel_draws(&missing).unwrap_err(),
                    format!("missing {pipeline} draw")
                );
            }
            let mut wrong_samples = frame.clone();
            let mut changed = 0;
            for command in &mut wrong_samples.commands {
                if let Command::CreateRenderPipeline(_, desc) = command {
                    if exact_gpu_device::arena(&frame, desc.vertex_entry).unwrap() == b"vertex" {
                        desc.samples = SampleCount::One;
                        changed += 1;
                    }
                }
            }
            assert_eq!(changed, 1);
            let refusal = validate(&wrong_samples, &table).unwrap_err();
            assert!(
                refusal.reason.contains("pipeline attachment mismatch"),
                "{refusal:?}"
            );

            let mut wrong_sprite_samples = frame.clone();
            let mut changed = 0;
            for command in &mut wrong_sprite_samples.commands {
                if let Command::CreateRenderPipeline(_, desc) = command {
                    if desc.samples == SampleCount::One
                        && exact_gpu_device::arena(&frame, desc.vertex_entry).unwrap()
                            == b"sprite_vertex"
                    {
                        desc.samples = SampleCount::Four;
                        changed += 1;
                    }
                }
            }
            // Validate the real stream first, so an invalid schedule cannot
            // make the mutated pipeline look like the only refusal.
            validate(&frame, &table).unwrap();
            assert_eq!(changed, 1);
            let refusal = validate(&wrong_sprite_samples, &table).unwrap_err();
            assert!(
                refusal.reason.contains("pipeline attachment mismatch"),
                "{refusal:?}"
            );

            if let Some(mut gpu) = open("pixel_clear_and_sprites_draw_in_the_selected_format") {
                gpu.attach(
                    SurfaceId(0),
                    exact_gpu_device::Handle::new(0, 1),
                    Size {
                        width: pixels[0],
                        height: pixels[1],
                    },
                )
                .unwrap();
                submit(&mut gpu, &setup).unwrap();
                let picture = draw(&mut gpu, frame.clone(), 0).unwrap();
                let center = picture[(pixels[0] * (pixels[1] / 2) + pixels[0] / 2) as usize];
                assert_ne!(center, [0, 0, 0, 255], "the sprite covers the center");
            }
        }
        table.commit(validate(&frame, &table).unwrap());

        #[cfg(debug_assertions)]
        for frames in [8, 64] {
            let start = std::time::Instant::now();
            for at in 0..frames {
                let warm = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), schedule);
                check_warm_pixel_work(&warm).unwrap();
                if at == 0 && frames == 8 {
                    for kind in [
                        exact_gpu_device::Kind::ShaderModule,
                        exact_gpu_device::Kind::PipelineLayout,
                    ] {
                        let extra = frame
                            .commands
                            .iter()
                            .find(|command| {
                                exact_gpu_device::create_key(command)
                                    .is_some_and(|(created, _)| created == kind)
                            })
                            .unwrap();
                        let mut seeded = warm.clone();
                        seeded.commands.insert(0, extra.clone());
                        let why = check_warm_pixel_work(&seeded).unwrap_err();
                        assert!(why.contains(&format!("{kind:?}")), "{why}");
                    }
                }
                table.commit(validate(&warm, &table).unwrap());
            }
            eprintln!(
                "{format:?} {samples:?}, {frames} warm pixel frames: 0 device allocations, 0 pipeline rebuilds, {:?}",
                start.elapsed()
            );
        }

        if samples == SampleCount::Four {
            // The same renderer can clear both a multisampled scene and a
            // single-sample pass. The latter has no sprites in this schedule.
            sim = stage(0);
            renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
            let mut single = ScheduledPass::color();
            single.encoded_only = true;
            for (at, pass) in [single, ScheduledPass::color(), single]
                .into_iter()
                .enumerate()
            {
                let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &[pass]);
                table.commit(validate(&frame, &table).unwrap());
                let made: Vec<_> = frame
                    .commands
                    .iter()
                    .filter_map(|command| match command {
                        Command::CreateRenderPipeline(_, desc) => Some(desc.samples),
                        _ => None,
                    })
                    .collect();
                let expected: &[_] = if at == 0 { &[SampleCount::One] } else { &[] };
                assert_eq!(made, expected);
                let drew = frame
                    .commands
                    .iter()
                    .any(|c| matches!(c, Command::Draw(..)));
                assert!(drew);
            }
        }
    }
}

struct SteppedPost;
impl Producer for SteppedPost {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("post");
        r.post_steps::<false>();
        r.shader("@vertex fn v()->@builtin(position) vec4f{return vec4f(0);}@fragment fn f()->@location(0) vec4f{return vec4f(1);}");
        r.pipeline(Pipeline::new(Role::Color, "v", &[]).fragment("f"));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

#[test]
fn pixel_clear_caches_separate_pipelines_for_passes_with_and_without_depth() {
    use exact_game_2d::PixelArt;
    use exact_gpu_device::validate;
    use exact_gpu_device::{ResourceTable, SurfaceId};

    let pixels = [40, 30];
    let (mut sim, mut view) = (stage(0), view(pixels[0], pixels[1]));
    let grid = PixelArt::new([16, 8]).integer_scale([9, 19, 29, 255]);
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    renderer.add(exact_game_drift::sprites().pixel_art(grid.clone()));
    renderer.add(SteppedPost);
    grid.attach(&mut renderer, view.id());
    renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());

    let mut table = ResourceTable::new(1, Capabilities::default());
    table.attach(SurfaceId(0));
    table.commit(validate(&make_target(0, 1, pixels), &table).unwrap());
    let view_pass = ScheduledPass::color();
    let scene_pass = ScheduledPass::color()
        .named("post.scene")
        .target(PassTarget::Color("post.scene", pixels))
        .color_only();
    let warm = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &[view_pass]);
    table.commit(validate(&warm, &table).unwrap());
    let frame = renderer.frame_scheduled(
        &sim,
        &view,
        1.0,
        target(0, 1),
        &[scene_pass, view_pass.clear(None, true)],
    );
    assert!(frame.commands.iter().any(|c| matches!(c,
        Command::BeginRenderPass(pass) if pass.pass == 0 && pass.depth.is_none()
    )));
    let checked = validate(&frame, &table).unwrap();
    assert_eq!(pixel_draws(&frame).len(), 1);
    let seeded_pipeline = warm
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateRenderPipeline(handle, desc)
                if exact_gpu_device::arena(&warm, desc.vertex_entry).unwrap() == b"vertex" =>
            {
                Some(*handle)
            }
            _ => None,
        })
        .unwrap();
    let mut seeded = frame;
    let [at] = seeded
        .commands
        .iter()
        .enumerate()
        .filter_map(|(at, c)| matches!(c, Command::SetPipeline(_)).then_some(at))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    seeded.commands[at] = Command::SetPipeline(seeded_pipeline);
    let refusal = validate(&seeded, &table).unwrap_err();
    assert!(
        refusal.reason.contains("pipeline depth mismatch"),
        "{refusal:?}"
    );
    table.commit(checked);
}

#[test]
fn pixel_clear_mixed_sampling_preserves_near_depth_for_the_colour_load() {
    use exact_gpu_device::{DepthLoad, Scalar};

    let pixels = [32, 32];
    let (mut sim, mut view) = (yard(), view(pixels[0], pixels[1]));
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    prop(&mut sim, 2, red, at(0.0, 0.0, 2.0, [4.0, 4.0]));
    prop(&mut sim, 2, blue, at(32.0, 0.0, 1.0, [8.0, 8.0]));
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(Panes::default());
    renderer.msaa(SampleCount::Four);
    renderer.advance(&mut sim, &mut [&mut view], 0, &settings());
    let second = Camera::new(at(32.0, 0.0, 0.0, [1.0; 2]), Lens::orthographic(16.0));
    let schedule = [
        ScheduledPass::color(),
        ScheduledPass::color()
            .clear(None, false)
            .camera(*ViewMath::of(&second, pixels).matrix()),
    ];
    let mut frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &schedule);
    let depths: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::BeginRenderPass(pass) => pass.depth.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(depths.len(), 2);
    assert_eq!(depths[1].load, DepthLoad::Load);

    let Some(mut gpu) = open("pixel_clear_mixed_sampling_preserves_near_depth_for_the_colour_load")
    else {
        assert_eq!(depths[0].view, depths[1].view);
        assert_eq!(depths[0].store, exact_gpu_device::Store::Store);
        return;
    };
    attach(&mut gpu, 0, pixels).unwrap();
    let overlap = 16 * 32 + 16;
    let blue_only = 16 * 32 + 22;
    let image = draw(&mut gpu, frame, 0).unwrap();
    assert_eq!(image[blue_only], blue, "the second pane was drawn");
    assert_eq!(image[overlap], red, "the nearer pane owns the overlap");
    assert_eq!(depths[0].view, depths[1].view);
    assert_eq!(depths[0].store, exact_gpu_device::Store::Store);

    frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &schedule);
    let pass = frame
        .commands
        .iter_mut()
        .find_map(|command| match command {
            Command::BeginRenderPass(pass) if pass.pass == 1 => Some(pass),
            _ => None,
        })
        .unwrap();
    pass.depth.as_mut().unwrap().load = DepthLoad::Clear(Scalar::new(0.0));
    let seeded = draw(&mut gpu, frame, 0).unwrap();
    assert_eq!(seeded[blue_only], blue);
    assert_eq!(
        seeded[overlap], blue,
        "discarding the first depth exposes the farther pane"
    );
}

fn pixel_clear_offscreen(
    size: [u32; 2],
    stepped: bool,
    actors: u32,
    samples: SampleCount,
) -> (Renderer, Sim, View, [ScheduledPass; 1]) {
    use exact_game_2d::PixelArt;

    let pixels = [40, 30];
    let (mut sim, mut view) = (stage(actors), view(pixels[0], pixels[1]));
    let grid = PixelArt::new([16, 8]).integer_scale([9, 19, 29, 255]);
    let mut renderer = if stepped {
        Renderer::for_post(Capabilities::default(), 1, 1)
    } else {
        Renderer::new(Capabilities::default(), 1, 1)
    };
    renderer.add(exact_game_drift::sprites().pixel_art(grid.clone()));
    if stepped {
        renderer.add(SteppedPost);
    }
    renderer.msaa(samples);
    grid.attach(&mut renderer, view.id());
    renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    let scene = ScheduledPass::color()
        .named("post.scene")
        .target(PassTarget::Color("post.scene", size))
        .color_only();
    (renderer, sim, view, [scene])
}

#[test]
fn pixel_clear_report_and_draw_refuse_the_same_offscreen_viewport() {
    use std::panic;

    let (mut renderer, sim, view, valid) =
        pixel_clear_offscreen([20, 15], false, 0, SampleCount::Four);
    let [invalid] = valid.map(|pass| pass.target(PassTarget::Color("post.scene", [8, 4])));
    let frame = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &[invalid])
    }));
    let report = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        renderer.report_scheduled(&sim, &view, 1.0, &[invalid])
    }));
    let frame = frame.expect_err("drawing admitted an oversized viewport");
    let report = report.expect_err("reporting admitted an oversized viewport");
    let reason = frame.downcast_ref::<String>().unwrap();
    assert_eq!(report.downcast_ref::<String>(), Some(reason));
    assert!(
        reason.contains("8 by 4") && reason.contains("16 by 8"),
        "{reason}"
    );
    assert_eq!(
        renderer
            .report_scheduled(&sim, &view, 1.0, &valid)
            .totals
            .passes,
        1
    );
    check_offscreen_viewport(&renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &valid))
        .unwrap();
}

fn check_offscreen_viewport(frame: &Frame) -> Check {
    use exact_gpu_device::{Rect, Scalar};
    let scissor = Rect {
        x: 2,
        y: 3,
        width: 16,
        height: 8,
    };
    let scissors = frame.commands.iter().filter_map(|command| match command {
        Command::SetScissor(rect) => Some(rect),
        _ => None,
    });
    ensure!(
        scissors.eq([&scissor]),
        "the scissor does not fit the 20 by 15 scene at integer scale"
    );
    let viewports = frame.commands.iter().filter_map(|command| match command {
        Command::SetViewport(v) => Some([v.x, v.y, v.width, v.height].map(Scalar::value)),
        _ => None,
    });
    ensure!(
        viewports.eq([[2.0, 3.0, 16.0, 8.0]]),
        "the viewport does not fit the 20 by 15 scene at integer scale"
    );
    Ok(())
}

#[test]
fn pixel_clear_scissor_and_viewport_fit_the_offscreen_attachment() {
    use exact_gpu_device::validate;
    use exact_gpu_device::{Rect, ResourceTable, SurfaceId};

    let (mut renderer, sim, view, passes) =
        pixel_clear_offscreen([20, 15], true, 0, SampleCount::Four);
    let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
    check_offscreen_viewport(&frame).unwrap();
    let mut table = ResourceTable::new(1, Capabilities::default());
    table.attach(SurfaceId(0));
    table.commit(validate(&make_target(0, 1, [40, 30]), &table).unwrap());
    validate(&frame, &table).unwrap();
    if let Some(mut gpu) = open("pixel_clear_scissor_and_viewport_fit_the_offscreen_attachment") {
        attach(&mut gpu, 0, [40, 30]).unwrap();
        submit(&mut gpu, &frame).unwrap();
    }
    let mut seeded = frame;
    let command = seeded
        .commands
        .iter_mut()
        .find(|c| matches!(c, Command::SetScissor(..)))
        .unwrap();
    *command = Command::SetScissor(Rect {
        x: 4,
        y: 7,
        width: 32,
        height: 16,
    });
    assert_eq!(
        check_offscreen_viewport(&seeded).unwrap_err(),
        "the scissor does not fit the 20 by 15 scene at integer scale"
    );
}

fn check_color_only_depth(frame: &Frame) -> Check {
    let depths = frame
        .commands
        .iter()
        .filter(|command| {
            matches!(command,
                Command::CreateTexture(_, desc) if desc.format == Format::Depth32Float
            )
        })
        .count();
    ensure!(
        depths == 0,
        "a colour-only pass allocated {depths} depth textures"
    );
    Ok(())
}

#[test]
fn pixel_clear_multisampled_color_only_pass_allocates_no_depth() {
    use exact_gpu_device::validate;
    use exact_gpu_device::{ResourceTable, SurfaceId};

    for samples in [SampleCount::Four, SampleCount::One] {
        let (mut renderer, sim, view, passes) = pixel_clear_offscreen([20, 15], false, 1, samples);
        let mut table = ResourceTable::new(1, Capabilities::default());
        table.attach(SurfaceId(0));
        table.commit(validate(&make_target(0, 1, [40, 30]), &table).unwrap());
        let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
        check_color_only_depth(&frame).unwrap();
        assert_eq!(
            frame.commands.iter().find_map(|c| match c {
                Command::BeginRenderPass(pass) if pass.depth.is_none() =>
                    Some(pass.colors[0].resolve.is_some()),
                _ => None,
            }),
            Some(samples == SampleCount::Four)
        );
        check_pixel_draws(&frame).unwrap();
        let checked = validate(&frame, &table).unwrap();
        let mut seeded = frame;
        let attachment = seeded.commands.iter().position(|command| {
            matches!(command, Command::CreateTexture(_, desc) if desc.size.width == 20)
        }).expect("a texture for the offscreen pass");
        let Command::CreateTexture(_, desc) = &mut seeded.commands[attachment] else {
            unreachable!();
        };
        let format = std::mem::replace(&mut desc.format, Format::Depth32Float);
        assert_eq!(
            check_color_only_depth(&seeded).unwrap_err(),
            "a colour-only pass allocated 1 depth textures"
        );
        let Command::CreateTexture(_, desc) = &mut seeded.commands[attachment] else {
            unreachable!();
        };
        desc.format = format;
        let sprite = seeded
            .commands
            .iter()
            .position(|command| match command {
                Command::CreateRenderPipeline(_, desc) => {
                    desc.depth.is_none()
                        && exact_gpu_device::arena(&seeded, desc.vertex_entry).unwrap()
                            == b"sprite_vertex"
                }
                _ => false,
            })
            .expect("the depth-free sprite pipeline");
        let Command::CreateRenderPipeline(_, desc) = &mut seeded.commands[sprite] else {
            unreachable!();
        };
        desc.depth = Some(exact_gpu_device::DepthState {
            format: Format::Depth32Float,
            write: true,
            compare: exact_gpu_device::Compare::GreaterEqual,
            stencil: exact_gpu_device::StencilState::default(),
            bias_constant: 0,
            bias_slope: exact_gpu_device::Scalar::new(0.0),
        });
        let refusal = validate(&seeded, &table).unwrap_err();
        assert!(
            refusal.reason.contains("pipeline depth mismatch"),
            "{refusal:?}"
        );
        table.commit(checked);
        let warm = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
        #[cfg(debug_assertions)]
        check_warm_pixel_work(&warm).unwrap();
        validate(&warm, &table).unwrap();
    }
}

#[test]
fn pixel_clear_refuses_pipeline_format_before_preparing_uploads() {
    for stepped in [false, true] {
        let (mut renderer, sim, view, [scene]) =
            pixel_clear_offscreen([20, 15], stepped, 1, SampleCount::One);
        let valid = ScheduledPass::color()
            .named(scene.name)
            .target(scene.target);
        let incompatible = valid.target(PassTarget::Linear("post.scene", [20, 15]));
        let before = renderer.counters();
        let mut rejected = vec![incompatible];
        if stepped {
            rejected.push(valid.color_only());
        }
        for pass in rejected {
            let Err(refused) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &[pass])
            })) else {
                panic!("an incompatible sprite pipeline reached the pass");
            };
            let reason = refused.downcast_ref::<String>().unwrap();
            assert!(
                reason.contains("sprites") && reason.contains("wrong target"),
                "{reason}"
            );
        }
        assert_eq!(renderer.counters(), before);
        let (mut control, control_sim, control_view, _) =
            pixel_clear_offscreen([20, 15], stepped, 1, SampleCount::One);
        let expected =
            control.frame_scheduled(&control_sim, &control_view, 1.0, target(0, 1), &[valid]);
        let mut table = exact_gpu_device::ResourceTable::new(1, Capabilities::default());
        table.attach(exact_gpu_device::SurfaceId(0));
        table.commit(exact_gpu_device::validate(&make_target(0, 1, [40, 30]), &table).unwrap());
        let retry = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &[valid]);
        assert_eq!(renderer.counters(), control.counters());
        assert_eq!(retry.commands, expected.commands);
        assert_eq!(retry.bytes, expected.bytes);
        check_pixel_draws(&retry).unwrap();
        exact_gpu_device::validate(&retry, &table).unwrap();
    }
}

#[test]
fn pixel_clear_color_only_between_depth_passes_keeps_both_named_attachments() {
    use exact_gpu_device::{ColorLoad, DepthLoad, Store, TextureUsage};

    let pixels = [32, 32];
    let (mut sim, mut view) = (yard(), view(pixels[0], pixels[1]));
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    prop(&mut sim, 2, red, at(0.0, 0.0, 2.0, [4.0, 4.0]));
    prop(&mut sim, 2, blue, at(32.0, 0.0, 1.0, [8.0, 8.0]));
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    renderer.add(Panes::in_passes(&["near", "far"]));
    renderer.add(SteppedPost);
    renderer.msaa(SampleCount::Four);
    renderer.advance(&mut sim, &mut [&mut view], 0, &settings());
    let camera = Camera::new(at(32.0, 0.0, 0.0, [1.0; 2]), Lens::orthographic(16.0));
    let named = ScheduledPass::color().target(PassTarget::Color("retained", pixels));
    let passes = [
        named.named("near"),
        named.named("between").clear(None, false).color_only(),
        named
            .named("far")
            .clear(None, false)
            .camera(*ViewMath::of(&camera, pixels).matrix()),
    ];
    let mut frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
    let pass_desc: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::BeginRenderPass(pass) => Some(pass),
            _ => None,
        })
        .collect();
    let [near, between, far] = pass_desc[..] else {
        panic!("three passes")
    };
    assert_eq!(near.colors[0].view, between.colors[0].view);
    assert_eq!(near.colors[0].view, far.colors[0].view);
    assert_eq!(between.colors[0].load, ColorLoad::Load);
    assert!(between.depth.is_none());
    let (near_depth, far_depth) = (near.depth.as_ref().unwrap(), far.depth.as_ref().unwrap());
    assert_eq!(near_depth.view, far_depth.view);
    assert_eq!(near_depth.store, Store::Store);
    assert_eq!(far_depth.load, DepthLoad::Load);

    let Some(mut gpu) = open("pixel_clear_color_only_between_depth_passes") else {
        return;
    };
    attach(&mut gpu, 0, pixels).unwrap();
    let texture = frame
        .commands
        .iter_mut()
        .find_map(|command| match command {
            Command::CreateTexture(texture, desc) if desc.format == Format::Rgba8Unorm => {
                desc.usage = desc.usage | TextureUsage::COPY_SRC;
                Some(*texture)
            }
            _ => None,
        })
        .unwrap();
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture { texture, into: 1 },
    );
    let image = submit(&mut gpu, &frame).unwrap().unwrap();
    let at = |x: usize| &image[(16 * 32 + x) * 4..][..4];
    assert_eq!(at(22), blue, "the farther pane draws outside the overlap");
    assert_eq!(at(16), red, "the nearer pane owns the overlap");
}

#[test]
fn pixel_clear_named_depth_alias_occludes_the_colour_load() {
    use exact_gpu_device::{DepthLoad, Scalar};

    let size = [32, 32];
    let (mut sim, mut view) = (yard(), view(size[0], size[1]));
    let blue = [0, 0, 255, 255];
    prop(&mut sim, 1, [0; 4], at(32.0, 0.0, 2.0, [4.0, 4.0]));
    prop(&mut sim, 2, blue, at(0.0, 0.0, 1.0, [8.0, 8.0]));
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(Blockers::default());
    renderer.add(Panes::default());
    renderer.advance(&mut sim, &mut [&mut view], 0, &settings());
    let a = PassTarget::Depth("a", size);
    let b = PassTarget::Depth("b", size);
    let camera = Camera::new(at(32.0, 0.0, 0.0, [1.0; 2]), Lens::orthographic(16.0));
    let passes = [
        ScheduledPass::depth_only().target(a),
        ScheduledPass::depth_only()
            .target(b)
            .depth_from(a)
            .camera(*ViewMath::of(&camera, size).matrix()),
        ScheduledPass::color().depth_from(a),
    ];
    let frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
    let depths: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::BeginRenderPass(pass) => pass.depth.as_ref(),
            _ => None,
        })
        .collect();
    assert_eq!(depths.len(), 3);
    assert_eq!(depths[0].view, depths[1].view);
    assert_eq!(depths[0].view, depths[2].view);
    assert_eq!(depths[1].load, DepthLoad::Load);
    assert_eq!(depths[2].load, DepthLoad::Load);
    let Some(mut gpu) = open("pixel_clear_named_depth_alias_occludes_the_colour_load") else {
        return;
    };
    attach(&mut gpu, 0, size).unwrap();
    let check = |picture: &[[u8; 4]]| {
        assert_eq!(picture[16 * 32 + 22], blue);
        (picture[16 * 32 + 16] == [0, 0, 0, 255])
            .then_some(())
            .ok_or("the second depth pass did not occlude the pane")
    };
    check(&draw(&mut gpu, frame, 0).unwrap()).unwrap();

    let mut frame = renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes);
    let colour = frame
        .commands
        .iter_mut()
        .find_map(|command| match command {
            Command::BeginRenderPass(pass) if pass.pass == 2 => pass.depth.as_mut(),
            _ => None,
        })
        .unwrap();
    colour.load = DepthLoad::Clear(Scalar::new(0.0));
    assert_eq!(
        check(&draw(&mut gpu, frame, 0).unwrap()),
        Err("the second depth pass did not occlude the pane")
    );
}

#[derive(Default)]
struct LitWall(
    Option<([PipelineId; 3], GeometryId, GeometryId)>,
    bool,
    &'static str,
    [bool; 2],
);

impl Producer for LitWall {
    fn register(&mut self, r: &mut Registrar<'_>) {
        const FLAT: &[VertexFormat] = &[VertexFormat::Float32x2];
        r.name("post");
        r.look::<Ring>();
        r.post_steps::<true>();
        r.passes(&["post.depth", "post.scene", "post.copy"]);
        r.shader(
            [
                r#"
@group(2) @binding(0) var scene: texture_2d<f32>;
@vertex fn v(@location(0) p: vec2f) -> @builtin(position) vec4f {
    return vec4f(p, 0.75, 1.0);
}
@fragment fn red() -> @location(0) vec4f { "#,
                self.2,
                r#" return vec4f(1, 0, 0, 1); }
@fragment fn copy(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return textureLoad(scene, vec2i(p.xy), 0);
}
"#,
            ]
            .concat(),
        );
        let diagonal = [-0.75f32, -0.75, 0.85, -0.75, 0.01, 0.89];
        let wall = r.geometry(
            FLAT,
            diagonal.into_iter().flat_map(f32::to_le_bytes).collect(),
            None,
        );
        let screen = r.geometry(FLAT, quad(1.0), None);
        let face = |p: Pipeline, front| if front { p.cull_front() } else { p };
        let depth = r.pipeline(face(Pipeline::new(Role::DepthOnly, "v", FLAT), self.3[0]));
        let scene = r.pipeline(face(
            Pipeline::new(Role::Color, "v", FLAT)
                .fragment("red")
                .linear(),
            self.3[1],
        ));
        let copy = r.pipeline(
            Pipeline::new(Role::Color, "v", FLAT)
                .fragment("copy")
                .samples(0, "post.scene", Sampled::Color)
                .depth_write(false),
        );
        self.0 = Some(([depth, scene, copy], wall, screen));
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, ring) in changes.of::<Ring>() {
            if ring.is_some() {
                out.set(owner, 0, Draw::new(0));
            } else {
                out.remove(owner, 0);
            }
        }
    }
    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        let ([depth, scene, copy], wall, screen) = self.0.unwrap();
        let (pipeline, geometry) = match pass.name() {
            "post.depth" if self.1 => return,
            "post.depth" => (depth, wall),
            "post.scene" => (scene, wall),
            "post.copy" => (copy, screen),
            _ => unreachable!(),
        };
        pass.draw(Batch::new(pipeline, geometry));
    }
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn lit_wall(prepass: bool, alias: bool, samples: SampleCount) -> Frame {
    lit_wall_scheduled(samples, false, |scene, before, encoded| {
        let named = PassTarget::Depth("prepass.source", [64, 64]);
        let mut passes = vec![
            before,
            ScheduledPass::color().named("post.scene").target(scene),
            ScheduledPass::color()
                .named("post.copy")
                .reads(&["post.scene"]),
            encoded,
        ];
        if alias {
            passes[0] = before.depth_from(named);
            passes.insert(0, before.target(named));
        }
        if !prepass {
            passes.remove(0);
        }
        passes
    })
}

fn lit_wall_scheduled(
    samples: SampleCount,
    omit_prepass_wall: bool,
    schedule: impl FnOnce(PassTarget, ScheduledPass, ScheduledPass) -> Vec<ScheduledPass>,
) -> Frame {
    lit_wall_coverage(samples, omit_prepass_wall, "", [false; 2], schedule)
}

fn lit_wall_coverage(
    samples: SampleCount,
    omit_prepass_wall: bool,
    coverage: &'static str,
    front: [bool; 2],
    schedule: impl FnOnce(PassTarget, ScheduledPass, ScheduledPass) -> Vec<ScheduledPass>,
) -> Frame {
    use exact_game_2d::{Atlas, Sprites};
    let size = [64, 64];
    let (mut sim, mut view) = (stage(1), view(size[0], size[1]).lit());
    direct(&mut sim, 0, |actor| actor.lit = 1);
    let sprite = actor(&sim, 0);
    sim.edit(|world| {
        *world.require_mut::<Transform>(sprite) = Transform(at(0.0, 0.0, -4.0, [8.0; 2]))
    });
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    renderer.add(Sprites::new(Atlas::flat(2, 5, &[[0, 0, 255, 255]; 5])));
    renderer.add(LitWall(None, omit_prepass_wall, coverage, front));
    renderer.msaa(samples);
    renderer.advance(&mut sim, &mut [&mut view], 0, &settings());
    let scene = PassTarget::Linear("post.scene", size);
    let before = ScheduledPass::depth_only()
        .named("post.depth")
        .target(PassTarget::Depth("post.depth", size));
    let encoded = ScheduledPass::color()
        .named("post.encoded")
        .encoded_only()
        .clear(None, false)
        .depth_from(scene);
    let passes = schedule(scene, before, encoded);
    renderer.frame_scheduled(&sim, &view, 1.0, target(0, 1), &passes)
}

#[test]
fn pixel_clear_lit_scene_without_prepass_occludes_encoded_sprite() {
    use exact_gpu_device::{DepthLoad, Scalar, Store};
    let mut frame = lit_wall(false, false, SampleCount::Four);
    let mut passes = frame
        .commands
        .iter_mut()
        .filter_map(|command| match command {
            Command::BeginRenderPass(pass) => Some(pass),
            _ => None,
        });
    let scene = passes.next().unwrap();
    let encoded = passes.nth(1).unwrap();
    let (scene, encoded) = (
        scene.depth.as_ref().unwrap(),
        encoded.depth.as_mut().unwrap(),
    );
    assert_eq!(encoded.load, DepthLoad::Load);
    assert_eq!(encoded.view, scene.view);
    assert_eq!(scene.store, Store::Store);

    let render = |frame| {
        let mut gpu = open("pixel_clear_lit_scene_without_prepass")?;
        attach(&mut gpu, 0, [64, 64]).unwrap();
        Some(draw(&mut gpu, frame, 0).unwrap()[32 * 64 + 32])
    };
    let mut seeded = frame.clone();
    if let Some(pixel) = render(frame) {
        assert_eq!(pixel, [255, 0, 0, 255], "the wall occludes the sprite");
        let depth = seeded
            .commands
            .iter_mut()
            .rev()
            .find_map(|command| match command {
                Command::BeginRenderPass(pass) => pass.depth.as_mut(),
                _ => None,
            })
            .unwrap();
        depth.load = DepthLoad::Clear(Scalar::new(0.0));
        assert_eq!(
            render(seeded),
            Some([0, 0, 255, 255]),
            "cleared depth exposes the sprite"
        );
    }
}

#[test]
fn pixel_clear_lit_scene_with_prepass_antialiases_diagonal_edges() {
    let frame = lit_wall(true, false, SampleCount::Four);
    let passes: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::BeginRenderPass(pass) => Some(pass),
            _ => None,
        })
        .collect();
    assert!(
        passes[1].colors[0].resolve.is_some(),
        "the scene resolves multisampled color"
    );
    assert_eq!(
        passes[0].depth.as_ref().unwrap().view,
        passes[3].depth.as_ref().unwrap().view
    );
    let render = |frame| {
        let mut gpu = open("pixel_clear_lit_scene_with_prepass")?;
        attach(&mut gpu, 0, [64, 64]).unwrap();
        Some(draw(&mut gpu, frame, 0).unwrap())
    };
    let partial_red =
        |picture: &[[u8; 4]]| picture.iter().filter(|p| p[0] > 0 && p[0] < 255).count();
    if let Some(image) = render(frame) {
        assert!(
            partial_red(&image) > 30,
            "the diagonal contains partially covered pixels"
        );
        let single = render(lit_wall(true, false, SampleCount::One)).unwrap();
        assert_eq!(
            partial_red(&single),
            0,
            "a single sample loses partial coverage"
        );
    }
}

#[path = "passes/attachments.rs"]
mod attachments;
