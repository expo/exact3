use exact_game_host::{
    Format, Frame, FrameAnswer, FrameClock, HostTime, Level, RenderScale, ViewFacts, World,
};
use exact_gpu_device::{Command, Size};

fn empty_frame() -> Frame {
    Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    }
}

fn draw(world: &mut exact_game_hosted::HostedWorld, step: u64) -> (FrameAnswer, Frame) {
    let period = 16_666_667u64;
    let mut frame = empty_frame();
    let ans = world
        .frame(
            FrameClock {
                began: HostTime(step * period),
                target: HostTime((step + 1) * period),
                period,
            },
            &mut frame,
        )
        .unwrap();
    (ans, frame)
}

#[test]
fn hosted_internal_render_scale_keeps_surface_extent_and_updates_without_size_notice() {
    let mut world = exact_game_drift::hosted(Default::default()).unwrap();
    let surface = ViewFacts {
        points: [390.0, 844.0],
        scale: 2.0,
        safe: [47.0, 0.0, 34.0, 0.0],
    };
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();

    assert_eq!(world.view(surface).unwrap(), [780, 1688]);
    assert_eq!(world.internal_pixels(), Some([780, 1688]));
    assert_eq!(world.render_scale(), RenderScale::Full);

    let (ans_full, frame) = draw(&mut world, 0);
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
    let (ans_med, scaled_frame) = draw(&mut world, 1);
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
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world.set_render_scale(RenderScale::Min);
    let returned = world.view(surface).unwrap();
    assert_eq!(returned, [800, 1200]);
    assert_eq!(world.internal_pixels(), Some([400, 600]));
}

#[test]
fn pressure_drives_shared_rate_cap_internal_render_scale_and_opt_in_hook() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let observed = Rc::new(RefCell::new(Vec::<(Level, Level, RenderScale)>::new()));
    let log = Rc::clone(&observed);
    let mut world = exact_game_drift::hosted(Default::default())
        .unwrap()
        .with_pressure_hook(move |mem, therm, scale| {
            log.borrow_mut().push((mem, therm, scale));
        });
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    let facts = ViewFacts {
        points: [400.0, 200.0],
        scale: 2.0,
        safe: [0.0; 4],
    };
    assert_eq!(world.view(facts).unwrap(), [800, 400]);

    world.pressure(Level::Nominal, Level::Serious);
    assert_eq!(world.render_scale(), RenderScale::Medium);
    let (ans, frame) = draw(&mut world, 0);
    assert_eq!(ans.max_hz.get(), 30);
    assert!(ans.picture.is_some());
    assert_eq!(world.internal_pixels(), Some([600, 300]));
    // Physical surface extent reported by view remains 800x400.
    assert_eq!(world.view(facts).unwrap(), [800, 400]);
    assert!(!frame.commands.is_empty());

    world.pressure(Level::Critical, Level::Critical);
    assert_eq!(world.render_scale(), RenderScale::Min);
    let (ans, _) = draw(&mut world, 1);
    assert_eq!(ans.max_hz.get(), 15);
    assert_eq!(world.internal_pixels(), Some([400, 200]));

    world.pressure(Level::Nominal, Level::Nominal);
    assert_eq!(world.render_scale(), RenderScale::Full);
    let (ans, _) = draw(&mut world, 2);
    assert_eq!(ans.max_hz.get(), 120);
    assert_eq!(world.internal_pixels(), Some([800, 400]));

    assert_eq!(
        *observed.borrow(),
        vec![
            (Level::Nominal, Level::Serious, RenderScale::Medium),
            (Level::Critical, Level::Critical, RenderScale::Min),
            (Level::Nominal, Level::Nominal, RenderScale::Full),
        ]
    );
}
