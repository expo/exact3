//! Hostless deterministic verification of `DeviceEvent::Pad` (`GamepadLeftStick`
//! and `GamepadSouth`) through `exact-game-hosted::HostedWorld` (`LLP 1226.002 D3`).
use exact_game_core::{Player, Transform};
use exact_game_greybox::{hosted, Args, Walker};
use exact_game_hosted::exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, ViewFacts, World,
};
use exact_game_hosted::DeviceEvent;
use exact_game_session::{GamepadAxis, GamepadButton, Pad};

fn empty_frame() -> Frame {
    Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    }
}

fn ready_world() -> exact_game_hosted::HostedWorld {
    let mut world = hosted(Args::default()).expect("greybox hosts");
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world
        .view(ViewFacts {
            points: [640.0, 360.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .unwrap();
    let mut frame = empty_frame();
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
    world
}

fn step_ticks(world: &mut exact_game_hosted::HostedWorld, start_tick: u64, count: u64) {
    let period = 16_666_667u64;
    let mut frame = empty_frame();
    for i in 0..count {
        let t = (start_tick + i + 1) * period;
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
}

fn player_pose(world: &exact_game_hosted::HostedWorld) -> ([f32; 3], f32) {
    let sim = world.session().sim().unwrap();
    let read = sim.world();
    let mut found = None;
    read.query::<(&Transform, &Walker)>().for_each(|(t, w)| {
        found = Some((
            [t.0.translation.x, t.0.translation.y, t.0.translation.z],
            w.velocity.y,
        ));
    });
    found.expect("player entity exists")
}

#[test]
fn gamepad_left_stick_walks_and_south_jumps_through_hosted_world() {
    let mut world = ready_world();
    let (start_pos, _) = player_pose(&world);

    world
        .admit(Input::Device {
            at: HostTime(1),
            event: DeviceEvent::Pad(0, Pad::Joined(Player(0))),
        })
        .unwrap();
    world
        .admit(Input::Device {
            at: HostTime(2),
            event: DeviceEvent::Pad(0, Pad::Axis(GamepadAxis::LeftX, 1.0)),
        })
        .unwrap();
    step_ticks(&mut world, 0, 15);
    let (after_walk, _) = player_pose(&world);
    assert!(
        after_walk[0] > start_pos[0] + 0.3,
        "GamepadLeftStick X=+1.0 must walk player +X: start={start_pos:?} after={after_walk:?}"
    );

    let t_jump = 16 * 16_666_667u64;
    world
        .admit(Input::Device {
            at: HostTime(t_jump),
            event: DeviceEvent::Pad(0, Pad::Button(GamepadButton::South, true)),
        })
        .unwrap();
    step_ticks(&mut world, 15, 2);
    let (after_jump, vy) = player_pose(&world);
    assert!(
        after_jump[1] > start_pos[1] + 0.05 && vy > 0.0,
        "GamepadSouth must trigger jump: pos={after_jump:?} vy={vy}"
    );

    let t_leave = 18 * 16_666_667u64;
    world
        .admit(Input::Device {
            at: HostTime(t_leave),
            event: DeviceEvent::Pad(0, Pad::Left),
        })
        .unwrap();
    step_ticks(&mut world, 17, 30);
    let (settled_a, _) = player_pose(&world);
    step_ticks(&mut world, 47, 10);
    let (settled_b, _) = player_pose(&world);
    assert!(
        (settled_b[0] - settled_a[0]).abs() < 0.01,
        "Pad::Left must release LeftStick so player brakes to a halt: {settled_a:?} -> {settled_b:?}"
    );
}

#[test]
fn leaving_a_pad_keeps_another_source_down_until_focus_is_lost() {
    use exact_game_core::InputKind;
    let mut world = ready_world();
    let jump = DeviceEvent::Pad(7, Pad::Button(GamepadButton::South, true));
    let walk = DeviceEvent::Pad(7, Pad::Axis(GamepadAxis::LeftX, 1.0));
    let key = DeviceEvent::Key("Space".into(), true);
    let mut tick = 0;
    let mut send = |events: &[DeviceEvent]| {
        let at = HostTime(tick * 16_666_667 + 1);
        for event in events {
            let input = match event {
                DeviceEvent::Focus(focused) => Input::Focus {
                    at,
                    focused: *focused,
                },
                event => Input::Device {
                    at,
                    event: event.clone(),
                },
            };
            world.admit(input).unwrap();
        }
        step_ticks(&mut world, tick, 2);
        tick += 2;
        let held = world.session().sim().unwrap().holding();
        let jump = held
            .iter()
            .any(|e| matches!(&e.kind, InputKind::Pressed(n) if n == "jump"));
        let walk = held
            .iter()
            .any(|e| matches!(&e.kind, InputKind::Axis(n, v) if n == "move" && v[0] > 0.0));
        (jump, walk)
    };
    let leave = DeviceEvent::Pad(7, Pad::Left);
    assert_eq!(send(&[jump.clone(), walk.clone(), key]), (true, true));
    assert_eq!(send(&[leave.clone()]), (true, false));
    assert_eq!(send(&[jump.clone(), walk.clone()]), (true, true));
    assert_eq!(send(&[DeviceEvent::Focus(false)]), (false, false));
    assert_eq!(send(&[jump.clone(), walk, leave.clone()]), (false, false));
    assert_eq!(send(&[DeviceEvent::Focus(true), jump]), (true, false));
    assert_eq!(send(&[leave]), (false, false));
}

#[test]
fn non_finite_gamepad_axis_is_refused() {
    let mut world = ready_world();
    let err = world
        .admit(Input::Device {
            at: HostTime(1),
            event: DeviceEvent::Pad(0, Pad::Axis(GamepadAxis::LeftY, f32::INFINITY)),
        })
        .unwrap_err();
    assert!(err.0.contains("finite"), "{err:?}");
}
