//! The bridge's choices with no device (LLP 1183.014 N1, N6, N7): which game a
//! launch names, a pointer's points as the world reads them, and the shell's
//! facts as the interface states them. Each `seeded_` test is a failure the
//! check refuses.
#![cfg(target_os = "linux")]

use exact_android_shell::{Insets, RawViewFacts};
use exact_game_android::{chosen, host_facts, posted, AndroidEvent, Registered};
use exact_game_core::PointerPhase;
use exact_game_host::{HostTime, Refusal};
use exact_game_hosted::{DeviceEvent, VIEW};
use exact_game_mount::Posted;

const GAMES: &[Registered] = &[
    Registered {
        name: "drift",
        hosted: exact_game_drift::hosted_from_args,
        bundle_sha256: None,
        hosted_with_assets: None,
    },
    Registered {
        name: "greybox",
        hosted: exact_game_greybox::hosted_from_args,
        bundle_sha256: None,
        hosted_with_assets: None,
    },
];

type Choose = for<'a> fn(&'a [Registered], Option<&str>) -> Result<&'a Registered, Refusal>;

/// No name takes the first game, a name takes its game, and an unknown name is
/// refused naming it and the games there are.
fn check_choice(choose: Choose) -> Result<(), String> {
    let name = |game: Option<&str>| choose(GAMES, game).map(|game| game.name);
    if name(None) != Ok("drift") || name(Some("greybox")) != Ok("greybox") {
        return Err(format!(
            "chose {:?} and {:?}",
            name(None),
            name(Some("greybox"))
        ));
    }
    match name(Some("garden")) {
        Err(Refusal(why)) if why.contains("\"garden\"") && why.contains("greybox") => Ok(()),
        other => Err(format!("an unknown game was {other:?}")),
    }
}

#[test]
fn a_launch_takes_the_named_game_or_the_first_and_refuses_an_unknown_one() {
    check_choice(chosen).unwrap();
}

#[test]
fn seeded_a_launch_that_takes_the_first_game_for_an_unknown_name_is_refused() {
    let first: Choose = |games, _| Ok(&games[0]);
    let why = check_choice(first).unwrap_err();
    assert!(why.contains("chose") || why.contains("unknown"), "{why}");
}

/// A pointer reaches the world at the adapter's points: its host pixels over
/// its ratio, in the mounted view, from the view's corner.
fn check_pointer(translate: fn(AndroidEvent) -> Posted<DeviceEvent>) -> Result<(), String> {
    for points in [[0.0, 0.0], [12.5, 7.25], [540.0, 1170.5]] {
        let event = AndroidEvent::Pointer {
            at: HostTime(9),
            phase: PointerPhase::Down,
            points,
        };
        let Posted::Device {
            at: HostTime(9),
            event: DeviceEvent::Pointer(at),
        } = translate(event)
        else {
            return Err("the pointer did not keep its stamp".into());
        };
        let read = [0, 1].map(|i| (at.at[i] - at.origin[i]) / at.ratio);
        if at.view != VIEW || read != points.map(f64::from) || at.phase != PointerPhase::Down {
            return Err(format!("{points:?} reached the world at {read:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_pointer_reaches_the_world_at_the_adapters_points() {
    check_pointer(posted).unwrap();
}

#[test]
fn seeded_a_pointer_scaled_twice_by_the_density_is_refused() {
    let twice = |event| match posted(event) {
        Posted::Device {
            at,
            event: DeviceEvent::Pointer(mut pointer),
        } => {
            pointer.ratio = 2.0;
            Posted::Device {
                at,
                event: DeviceEvent::Pointer(pointer),
            }
        }
        other => other,
    };
    assert!(check_pointer(twice)
        .unwrap_err()
        .contains("reached the world"));
}

/// The shell's safe area, left, top, right, bottom, is the interface's top,
/// right, bottom, left, and the facts answer the holder's pixels.
fn check_facts(
    convert: fn(exact_android_shell::ViewFacts) -> exact_game_host::ViewFacts,
) -> Result<(), String> {
    let raw = RawViewFacts {
        width_px: 1080,
        height_px: 2340,
        density: 2.625,
        status: Insets([0, 63, 0, 0]),
        navigation: Insets([0, 0, 0, 42]),
        caption: Insets([0; 4]),
        cutout: Insets([21, 0, 0, 0]),
    };
    let facts = convert(raw.derive().unwrap());
    let expected = [63.0, 0.0, 42.0, 21.0].map(|px: f32| px / 2.625);
    if facts.safe != expected {
        return Err(format!("safe area {:?}, not {expected:?}", facts.safe));
    }
    match facts.pixels() {
        Ok([1080, 2340]) => Ok(()),
        other => Err(format!("the facts answer {other:?}")),
    }
}

#[test]
fn the_shells_facts_keep_each_side_of_the_safe_area() {
    check_facts(host_facts).unwrap();
}

#[test]
fn seeded_facts_that_keep_the_shells_side_order_are_refused() {
    let unordered = |facts: exact_android_shell::ViewFacts| exact_game_host::ViewFacts {
        safe: facts.safe_area,
        ..host_facts(facts)
    };
    assert!(check_facts(unordered).unwrap_err().contains("safe area"));
}
