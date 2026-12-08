use exact_game_host::{Frame, FrameClock, HostTime, RenderScale, ViewFacts, World};
use exact_gpu_device::{Command, Size};

#[test]
fn hosted_internal_render_scale_keeps_surface_extent_and_updates_without_size_notice() {
    let mut world = exact_game_drift::hosted(Default::default()).unwrap();
    let surface = ViewFacts {
        points: [390.0, 844.0],
        scale: 2.0,
        safe: [47.0, 0.0, 34.0, 0.0],
    };
    world
        .shaders(exact_game_host::Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();

    assert_eq!(world.view(surface).unwrap(), [780, 1688]);
    assert_eq!(world.internal_pixels(), Some([780, 1688]));
    assert_eq!(world.render_scale(), RenderScale::Full);

    let mut frame = Frame::default();
    let clock = FrameClock {
        began: HostTime(0),
        target: HostTime(16_666_667),
        period: 16_666_667,
    };
    let ans_full = world.frame(clock, &mut frame).unwrap();
    let pic_full = ans_full.picture.expect("full picture");
    let full_tex_size = frame.commands.iter().find_map(|c| match c {
        Command::CreateTexture(h, desc) if *h == pic_full => Some(desc.size),
        _ => None,
    });
    assert_eq!(
        full_tex_size,
        Some(Size {
            width: 780,
            height: 1688
        })
    );

    world.set_render_scale(RenderScale::Full);
    assert_eq!(world.internal_pixels(), Some([780, 1688]));

    world.set_render_scale(RenderScale::Medium);
    let mut scaled_frame = Frame::default();
    let ans_med = world
        .frame(
            FrameClock {
                began: HostTime(16_666_667),
                target: HostTime(33_333_334),
                period: 16_666_667,
            },
            &mut scaled_frame,
        )
        .unwrap();
    let pic_med = ans_med.picture.expect("scaled picture");
    let med_tex_size = scaled_frame.commands.iter().find_map(|c| match c {
        Command::CreateTexture(h, desc) if *h == pic_med => Some(desc.size),
        _ => None,
    });
    assert_eq!(world.internal_pixels(), Some([585, 1266]));
    assert_eq!(
        med_tex_size,
        Some(Size {
            width: 585,
            height: 1266
        })
    );
    assert_eq!(world.view(surface).unwrap(), [780, 1688]);
    assert_eq!(world.view_facts(), Some(surface));
}

#[test]
fn seeded_render_scale_full_never_shrinks_and_min_strictly_reduces_internal_pixels() {
    let mut world = exact_game_drift::hosted(Default::default()).unwrap();
    let surface = ViewFacts {
        points: [400.0, 600.0],
        scale: 2.0,
        safe: [0.0; 4],
    };
    world
        .shaders(exact_game_host::Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world.set_render_scale(RenderScale::Min);
    let returned = world.view(surface).unwrap();
    assert_eq!(returned, [800, 1200]);
    assert_eq!(world.internal_pixels(), Some([400, 600]));
}
