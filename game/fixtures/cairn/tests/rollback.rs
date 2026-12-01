//! Rollback, saves and replay carry the physics: each equals the straight run hash
//! for hash, and the late input is one that changes the run.
mod hashes;
use exact_game_cairn::{Args, Cairn, CairnGame, Phase, IDENTITY};
use exact_game_core::*;
use exact_game_replay::{Recorder, Replay};
use hashes::*;

/// The table `examples/cairn_hashes.rs` prints and the wasm32 export returns: for each
/// depth the straight run at the late input's arrival, the rollback there and at
/// the end; then the straight run at the save, the load, and both at the end.
///
/// Support impulses turn the compound and the wedge about multiple axes from
/// the first tick. The straight run, rollback and load carry the bias balanced
/// by the resting normal impulses across each saved boundary.
pub const PINNED: [u64; 16] = [
    0xaef59fc8aa03dabc, // Straight arrival at 201 carries the rotated compound.
    0xaef59fc8aa03dabc, // Depth 1 corrects to the same contact state at 201.
    0xa4ab8dd1b6b3cbe6, // Depth 1 carries the changed collisions to tick 900.
    0x0b29908403589166, // Straight arrival at 204 carries the rotated compound.
    0x0b29908403589166, // Depth 4 corrects to the same contact state at 204.
    0xa4ab8dd1b6b3cbe6, // Depth 4 carries the changed collisions to tick 900.
    0x20b3273428564ed0, // Straight arrival at 208 carries the rotated compound.
    0x20b3273428564ed0, // Depth 8 corrects to the same contact state at 208.
    0xa4ab8dd1b6b3cbe6, // Depth 8 carries the changed collisions to tick 900.
    0xd093329d1b6adbb3, // Straight arrival at 215 carries the rotated compound.
    0xd093329d1b6adbb3, // Depth 15 corrects to the same contact state at 215.
    0xa4ab8dd1b6b3cbe6, // Depth 15 carries the changed collisions to tick 900.
    0x83b3b297c6d81eba, // The tick-250 save includes the changed support impulses.
    0x83b3b297c6d81eba, // The loaded boundary restores those impulses.
    0xa4ab8dd1b6b3cbe6, // The straight run reaches the changed final state.
    0xa4ab8dd1b6b3cbe6, // The load reproduces that final state.
];

/// One straight run, a rollback at each depth and a save loaded mid-run: each
/// continuation equals the straight run at every tick from the late input's arrival
/// and from the load, the late input changes the run, and the table is pinned.
#[test]
fn every_continuation_equals_the_straight_run_and_the_table_is_pinned() {
    let runs = runs(Args::default());
    let run = &runs.straight;
    for (depth, (after, _)) in DEPTHS.iter().zip(&runs.rollbacks) {
        let from = (LATE + depth - 1) as usize;
        assert_eq!(after.len(), run.len() - from, "depth {depth}");
        for (i, hash) in after.iter().enumerate() {
            assert_eq!(
                *hash,
                run[from + i],
                "depth {depth} at tick {}",
                from + i + 1
            );
        }
    }
    let from = (SAVED_AT - 1) as usize;
    assert_eq!(runs.loaded.len(), run.len() - from, "the load");
    for (i, hash) in runs.loaded.iter().enumerate() {
        assert_eq!(*hash, run[from + i], "the load at tick {}", from + i + 1);
    }
    let without = straight(Args::default(), END, Some(LATE));
    assert_ne!(
        without[END as usize - 1],
        run[END as usize - 1],
        "the late input changes the run"
    );
    let table = table_of(&runs);
    println!(
        "{}",
        table
            .iter()
            .map(|h| format!("{h:#018x}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(table, PINNED);
}

#[test]
fn a_recorded_run_replays_to_the_same_hash() {
    let mut live = start(Args::default());
    let mut recorder = Recorder::start(&live, 30).unwrap();
    while live.tick().0 < END {
        for e in inputs(live.tick().0) {
            live.input(e).unwrap();
        }
        live.step(1);
        recorder.observe(&live).unwrap();
    }
    let capsule = recorder.finish().unwrap();
    let mut replay = Replay::open::<CairnGame>(&capsule, IDENTITY).unwrap();
    replay.step_to(Tick(END)).unwrap();
    assert_eq!(replay.sim().hash(), live.hash());
    let run = *live.world().resource::<Cairn>();
    assert_eq!((run.phase, run.thrown), (Phase::Won, 2), "{run:?}");
}

/// The sight is derived, so no hash covers it: after a load, and after a rollback
/// that resimulates, it is the straight run's at the same tick, every tick the
/// run is played, and gone once the run ends.
fn sight(sim: &Sim) -> Option<Option<exact_game_core::math::Vec3>> {
    let w = sim.world();
    let yard = w.resource::<Cairn>().yard;
    w.get::<exact_game_cairn::Sight>(yard).map(|s| s.0)
}

#[test]
fn the_sight_after_a_load_and_a_rollback_is_the_straight_runs() {
    let mut live = start(Args::default());
    let mut seen = Vec::new();
    while live.tick().0 < END {
        for e in inputs(live.tick().0) {
            live.input(e).unwrap();
        }
        live.step(1);
        seen.push(sight(&live));
        if live.tick().0.is_multiple_of(50) {
            let loaded = Sim::load::<CairnGame>(&live.save()).unwrap();
            assert_eq!(sight(&loaded), sight(&live), "a load at {:?}", live.tick());
        }
    }
    assert!(seen[..LATE as usize]
        .iter()
        .all(|s| s.is_some_and(|s| s.is_some())));
    assert_eq!(
        seen[END as usize - 1],
        Some(None),
        "no sight once the run ends"
    );
    let mut driver = exact_game_replay::Rollback::with_window(start(Args::default()), 16);
    for tick in 0..END {
        let events = inputs(tick);
        let on_time = tick != LATE && !events.is_empty();
        let frame = exact_game_replay::Frame::Player {
            tick: Tick(tick),
            ordinal: 0,
            player: Player(0),
            events,
        };
        driver.advance(on_time.then_some(frame)).unwrap();
        if tick == LATE + 7 {
            let late = exact_game_replay::Frame::Player {
                tick: Tick(LATE),
                ordinal: 0,
                player: Player(0),
                events: inputs(LATE),
            };
            driver.receive(late).unwrap();
        }
        // Before the late input arrives the driver's run lacks it, and may differ.
        if !(LATE..LATE + 7).contains(&tick) {
            assert_eq!(
                sight(driver.sim()),
                seen[tick as usize],
                "tick {}",
                tick + 1
            );
        }
    }
}

/// Seed: a load that does not compute the sight again draws none where the live
/// run draws one.
#[test]
fn seeded_unrebuilt_sight_differs_after_a_load() {
    let args = Args {
        seeded: exact_game_cairn::Seeded::SightNotRebuilt,
        ..Args::default()
    };
    let mut live = start(args);
    live.step(50);
    let loaded = Sim::load::<CairnGame>(&live.save()).unwrap();
    assert!(
        sight(&live).is_some_and(|s| s.is_some()),
        "{:?}",
        sight(&live)
    );
    assert_ne!(sight(&loaded), sight(&live), "the load drew the sight");
}
