//! Grey box against the predecessor's own scenario (its `logic/tests/sim.rs`): W
//! held for 1,500 ms, which is 90 ticks at 60 a second, then released as E is
//! tapped. The predecessor's player ends that walk at `(0, 0.9, -5.3666644)`,
//! lights the beacon at tick 90, and sounds 11 footsteps. Each `seeded_` test is
//! a mutation the check beside it refuses.

mod support;

use exact_game_greybox::*;
use support::*;

/// Where the predecessor's player stands after 90 ticks of W.
const PREDECESSOR: [f32; 3] = [0.0, 0.9, -5.366_664_4];

/// The predecessor's law, written apart from the game in `f64`: the speed moves
/// toward the wish times 4 by 12 a second, toward rest by 20 with none, and the
/// position by the new speed a tick. Each tick's `z`, from a script of wishes
/// along `-z` (1 forward, -1 back, 0 none).
fn law(script: &[f64]) -> Vec<f64> {
    let (dt, mut v, mut z) = (1.0 / 60.0, 0.0f64, 0.0f64);
    script
        .iter()
        .map(|wish| {
            let target = -wish * 4.0;
            let rate = if *wish == 0.0 { 20.0 } else { 12.0 } * dt;
            let delta = target - v;
            v = if delta.abs() <= rate {
                target
            } else {
                v + rate * delta.signum()
            };
            z += v * dt;
            z
        })
        .collect()
}

/// The script of wishes: 60 ticks forward, 20 with none, 15 back and 10 with none,
/// all of it short of the beacon, which here is solid (the predecessor's is not).
fn script() -> Vec<f64> {
    let mut script = vec![1.0; 60];
    script.extend([0.0; 20]);
    script.extend([-1.0; 15]);
    script.extend([0.0; 10]);
    script
}

/// The largest distance along `z` between the field and the law over the script.
fn from_the_law(seeded: Seeded) -> f64 {
    let mut sim = field(Args {
        seeded,
        ..Args::default()
    });
    let mut last = None;
    let mut worst = 0.0f64;
    for (wish, want) in script().into_iter().zip(law(&script())) {
        if last != Some(wish) {
            axis(&mut sim, [0.0, wish as f32]);
            last = Some(wish);
        }
        sim.step(1);
        worst = worst.max((f64::from(position(&sim).z) - want).abs());
    }
    worst
}

#[test]
fn walking_follows_the_predecessors_law_at_every_tick() {
    let worst = from_the_law(Seeded::None);
    assert!(worst < 1e-4, "the walk is {worst} m from the law");
}

#[test]
fn seeded_a_stop_with_no_braking_is_refused() {
    let worst = from_the_law(Seeded::StopsAtOnce);
    assert!(
        worst > 0.1,
        "a stop with no braking is {worst} m from the law"
    );
}

#[test]
fn ninety_ticks_of_w_end_within_a_skin_of_the_predecessors_position() {
    let mut session = session(Args::default());
    key(&mut session, "KeyW", true);
    run(&mut session, 90);
    let at = read(&mut session, position);
    println!("GREYBOX position={at:?} predecessor={PREDECESSOR:?}");
    let skin = 0.02 * RADIUS;
    assert_eq!(at.x, PREDECESSOR[0]);
    assert!((at.z - PREDECESSOR[2]).abs() < 1e-5, "z is {}", at.z);
    // The walk keeps its skin from the ground; the predecessor stands on it.
    assert!(
        (at.y - (PREDECESSOR[1] + skin)).abs() < 1e-6,
        "y is {}",
        at.y
    );
}

/// The beacon lights on the predecessor's press: the tick W is released and E
/// pressed, 90.
#[test]
fn the_press_beside_the_beacon_lights_it_at_tick_ninety() {
    let mut session = session(Args::default());
    key(&mut session, "KeyW", true);
    run(&mut session, 90);
    assert_eq!(read(&mut session, lit), None);
    key(&mut session, "KeyW", false);
    key(&mut session, "KeyE", true);
    run(&mut session, 1);
    key(&mut session, "KeyE", false);
    run(&mut session, 1);
    assert_eq!(read(&mut session, lit), Some(90));
}

/// The keys make what the axis script makes: W or the up arrow forward, S and W
/// together nothing, and S released while W is held forward again.
#[test]
fn the_keys_make_the_inputs_the_bindings_say() {
    let walked = |keys: &[(&str, bool, u64)]| {
        let mut session = session(Args::default());
        for (code, down, ticks) in keys {
            key(&mut session, code, *down);
            run(&mut session, *ticks);
        }
        session.hash().unwrap()
    };
    let mut sim = field(Args::default());
    axis(&mut sim, [0.0, 1.0]);
    sim.step(30);
    let scripted = sim.hash();
    assert_eq!(walked(&[("KeyW", true, 30)]), scripted);
    assert_eq!(walked(&[("ArrowUp", true, 30)]), scripted);
    let mut sim = field(Args::default());
    sim.step(10);
    axis(&mut sim, [0.0, 1.0]);
    sim.step(20);
    let cancelled_then_forward = sim.hash();
    let keys = [("KeyW", true, 0), ("KeyS", true, 10), ("KeyS", false, 20)];
    assert_eq!(walked(&keys), cancelled_then_forward);
}

#[test]
fn eleven_footsteps_sound_in_the_walk_and_none_in_a_hop() {
    let mut sim = field(Args::default());
    axis(&mut sim, [0.0, 1.0]);
    sim.step(90);
    let steps = played(&mut sim);
    assert!(steps.iter().all(|(_, sound)| *sound == host::FOOTSTEP.0));
    assert_eq!(steps.len(), 11, "the predecessor sounds 11 in this walk");
    tap(&mut sim, "jump");
    sim.step(17);
    assert_eq!(played(&mut sim), vec![], "no footstep in the air");
}

/// The chime and its overtone sound at the beacon at the tick it is lit, and the
/// count the HUD reads is one.
#[test]
fn the_chime_sounds_and_the_count_publishes_at_the_press() {
    let mut sim = field(Args::default());
    axis(&mut sim, [0.0, 1.0]);
    sim.step(90);
    assert_eq!(published(&mut sim), Some(0));
    played(&mut sim);
    axis(&mut sim, [0.0, 0.0]);
    tap(&mut sim, "act");
    let chimes = vec![(90, host::CHIME.0), (90, host::OVERTONE.0)];
    let mut heard = played(&mut sim);
    heard.retain(|(_, sound)| *sound != host::FOOTSTEP.0);
    assert_eq!(heard, chimes);
    assert_eq!(published(&mut sim), Some(1));
}

#[test]
fn seeded_an_unpublished_count_is_refused() {
    let mut sim = field(Args {
        seeded: Seeded::CountUnpublished,
        ..Args::default()
    });
    assert_eq!(published(&mut sim), None);
}

/// A hop rises to its height above where it began and lands on the ground; a
/// press of jump in the air starts none.
fn hop(seeded: Seeded) -> (f32, u64) {
    let mut sim = field(Args {
        seeded,
        ..Args::default()
    });
    let ground = position(&sim).y;
    tap(&mut sim, "jump");
    let (mut top, mut landed) = (0.0f32, 0);
    for tick in 2..200 {
        if tick == 30 {
            tap(&mut sim, "jump");
        } else {
            sim.step(1);
        }
        top = top.max(position(&sim).y - ground);
        if landed == 0 && position(&sim).y == ground {
            landed = tick;
        }
    }
    (top, landed)
}

#[test]
fn a_hop_rises_to_its_height_and_lands() {
    let (top, landed) = hop(Seeded::None);
    assert!((top - JUMP).abs() < 0.02, "the hop rose {top} m");
    // sqrt(2 g h) up and as long down: 0.99 s, 59 or 60 ticks.
    assert!((59..=61).contains(&landed), "it landed at tick {landed}");
}

#[test]
fn seeded_a_hop_in_the_air_is_refused() {
    let (top, _) = hop(Seeded::JumpsInAir);
    assert!(top > JUMP + 0.5, "a second hop in the air rose to {top} m");
}

/// The beacon is not lit from where the player begins, six and a half metres
/// away; a press there lights it only where reach is not checked.
fn press_far_away(seeded: Seeded) -> Option<u64> {
    let mut sim = field(Args {
        seeded,
        ..Args::default()
    });
    tap(&mut sim, "act");
    lit(&sim)
}

#[test]
fn a_press_far_from_the_beacon_lights_nothing() {
    assert_eq!(press_far_away(Seeded::None), None);
}

#[test]
fn seeded_a_beacon_lit_from_anywhere_is_refused() {
    assert_eq!(press_far_away(Seeded::LightsFromAnywhere), Some(0));
}

/// A field at rest writes nothing: the walk leaves a standing player's
/// transform alone, so a tick with no input changes no saved row.
#[cfg(debug_assertions)]
#[test]
fn a_field_at_rest_writes_nothing() {
    let mut sim = field(Args::default());
    sim.step(2);
    sim.reset_counters();
    sim.step(10);
    let counters = sim.counters();
    assert_eq!(counters.rows_written(), 0, "{counters:?}");
}
