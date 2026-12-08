//! The product's readings path: ticks asked for in the game's `.ticks` file,
//! Drift made by `Registered::make` with the rings, frames past the tick ring's
//! wrap, and the `.readings` file written from the rings. Each [`Seed`] is a
//! failure the check refuses.

use super::*;
use crate::hosted::{host_facts, Registered};
use exact_android_shell::{Insets, RawViewFacts};
use exact_game_host::{Format, Frame, FrameClock, HostTime, Made, WallTime};

const PERIOD: u64 = 16_666_667;
const NAMED_TICK: u64 = 3;
/// Frames enough for Drift's 260th tick, past the 256 slots of the tick ring.
const FRAMES: u64 = 270;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    /// The world is made with no tick observer.
    NoObserver,
    /// The report keeps a hash only in the tick ring, which overwrote it.
    HashInTheRing,
}

fn read_through_the_product(seed: Seed) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!(
        "exact-game-android-readings-{seed:?}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("drift.ticks"), format!("{NAMED_TICK}\n")).unwrap();
    let readings = DevelopmentReadings::requested(&dir, "drift").map_err(|r| r.0)?;
    let game = Registered {
        name: "drift",
        hosted: exact_game_drift::hosted_from_args,
        bundle_sha256: None,
        hosted_with_assets: None,
    };
    let made = if seed == Seed::NoObserver {
        game.make(None, Some(readings.frames()), |_| {})("{}", None, WallTime(0))
    } else {
        game.make(None, Some(readings.frames()), readings.prepare())("{}", None, WallTime(0))
    };
    let Ok(Made::Ready { mut world, .. }) = made else {
        return Err("Drift was not made".into());
    };
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    let raw = RawViewFacts {
        width_px: 272,
        height_px: 272,
        density: 1.0,
        status: Insets([0; 4]),
        navigation: Insets([0; 4]),
        caption: Insets([0; 4]),
        cutout: Insets([0; 4]),
    };
    world.view(host_facts(raw.derive().unwrap())).unwrap();
    for index in 0..FRAMES {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let clock = FrameClock {
            began: HostTime(index * PERIOD),
            target: HostTime((index + 1) * PERIOD),
            period: PERIOD,
        };
        world.frame(clock, &mut frame).unwrap();
        world.record(&mut String::new()).unwrap();
    }
    if seed == Seed::HashInTheRing {
        let mut report = readings.report();
        report.hashes.clear();
        std::fs::write(dir.join("drift.readings"), report.text()).unwrap();
    } else {
        readings.write(&dir, "drift").map_err(|r| r.0)?;
    }
    let text = std::fs::read_to_string(dir.join("drift.readings")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    println!("{}", text.lines().last().unwrap_or(""));
    let ticks = readings.report().ticks;
    let wrapped = ticks.first().is_some_and(|t| t.tick_index > NAMED_TICK)
        && ticks.last().is_some_and(|t| t.tick_index >= 260);
    // A world with no observer reads no ticks at all.
    if !wrapped && seed != Seed::NoObserver {
        let span = ticks.first().zip(ticks.last());
        let span = span.map(|(a, b)| (a.tick_index, b.tick_index));
        return Err(format!("not as set up: the tick ring holds ticks {span:?}"));
    }
    let timed = text.lines().any(|line| {
        let fields: Vec<_> = line.split(' ').collect();
        fields[0] == "frame" && fields[2].parse::<u64>().is_ok_and(|ns| ns > 0)
    });
    let hashed = text.lines().any(|line| {
        let fields: Vec<_> = line.split(' ').collect();
        let hash = match fields[0] {
            "tick" => fields[3],
            "hash" => fields[2],
            _ => return false,
        };
        fields[1] == NAMED_TICK.to_string() && u64::from_str_radix(hash, 16).is_ok()
    });
    match (timed, hashed) {
        (true, true) => Ok(()),
        _ => Err(format!(
            "the report has a frame's time {timed} and tick {NAMED_TICK}'s hash {hashed}"
        )),
    }
}

#[test]
fn a_development_launch_reports_frame_times_and_the_named_ticks_hash() {
    read_through_the_product(Seed::None).unwrap();
}

#[test]
fn seeded_a_launch_whose_world_has_no_tick_observer_reports_no_hash() {
    let why = read_through_the_product(Seed::NoObserver).unwrap_err();
    assert!(
        why.contains("hash false"),
        "refused for another reason: {why}"
    );
}

#[test]
fn seeded_a_named_hash_kept_only_in_the_tick_ring_is_lost_at_its_wrap() {
    let why = read_through_the_product(Seed::HashInTheRing).unwrap_err();
    assert!(
        why.contains("hash false"),
        "refused for another reason: {why}"
    );
}

#[test]
fn a_request_past_the_bound_or_not_a_tick_is_refused() {
    assert!(DevelopmentReadings::new((0..=NAMED as u64).collect()).is_err());
    let dir = std::env::temp_dir().join(format!(
        "exact-game-android-readings-bad-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("drift.ticks"), "3 four").unwrap();
    let refused = DevelopmentReadings::requested(&dir, "drift").err();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(refused.is_some_and(|r| r.0.contains("\"four\"")));
}
