//! Verifies Plant Life emits canonical `WorldHaptic` cues through `HostedWorld`
//! for both Apple and Android hosts, bounded at `MAX_PENDING_HAPTICS` (`LLP 1226.002 D3`).
use exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, ViewFacts, World, HAPTIC_IMPACT_LIGHT,
    HAPTIC_NOTIFY_WARNING, MAX_PENDING_HAPTICS,
};
use exact_game_plant_life::contract_hud;

fn ready_plant_life() -> exact_game_hosted::HostedWorld {
    let mut world = contract_hud::hosted_world("", None).expect("plant-life hosts");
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
    let mut frame = Frame {
        commands: vec![],
        bytes: vec![],
    };
    // Frame 0 uploads initial assets (arrival); frame 1 establishes the live clock baseline.
    for _ in 0..2 {
        world
            .frame(
                FrameClock {
                    began: HostTime(0),
                    target: HostTime(0),
                    period: 33_333_334,
                },
                &mut frame,
            )
            .unwrap();
    }
    world
}

#[test]
fn plant_life_buy_and_refusal_emit_canonical_haptics_and_respect_bound() {
    let mut world = ready_plant_life();
    let period = 33_333_334u64;
    let mut frame = Frame {
        commands: vec![],
        bytes: vec![],
    };

    world
        .admit(Input::Post {
            at: HostTime(1),
            text: "buy 0",
        })
        .unwrap();
    world
        .frame(
            FrameClock {
                began: HostTime(period),
                target: HostTime(period),
                period,
            },
            &mut frame,
        )
        .unwrap();
    let cues = world.take_haptics();
    assert!(
        cues.iter().any(|c| c.kind == HAPTIC_IMPACT_LIGHT),
        "expected HAPTIC_IMPACT_LIGHT on buy: {cues:?}"
    );
    assert!(world.take_haptics().is_empty(), "take_haptics drains FIFO");

    for i in 0..(MAX_PENDING_HAPTICS + 8) {
        let t = (2 + i as u64) * period;
        world
            .admit(Input::Post {
                at: HostTime(t - 1),
                text: "buy 0",
            })
            .unwrap();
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
    let burst = world.take_haptics();
    assert_eq!(burst.len(), MAX_PENDING_HAPTICS);
    assert!(
        burst.iter().any(|c| c.kind == HAPTIC_NOTIFY_WARNING),
        "expected warning haptic on out-of-coins buy: {burst:?}"
    );
}
