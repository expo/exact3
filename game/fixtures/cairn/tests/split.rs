//! The scripted run's state split in two, every tick: a digest of the physics rows
//! alone (each body's pose, velocity and flags, the manifolds, their impulses and
//! the touching set) and a digest of the rules' state (the `Cairn` resource and each
//! body's piece). A change to the physics shows in the first; a change to what the
//! rules count, with the same motion, only in the second.
//!
//! `CAIRN_SPLIT=<file>` writes one line a tick, `tick physics rules impacts rest hash`, so two
//! trees' runs can be compared line by line; `CAIRN_SPLIT_BODIES=<tick>` adds every
//! body's rows at that tick.
mod hashes;
use exact_game_cairn::{Args, Cairn, Piece};
use exact_game_core::data::{encode, Data};
use exact_game_core::*;
use exact_game_physics_3d as physics;
use hashes::*;

fn mix(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    *hash ^= bytes.len() as u64;
    *hash = hash.wrapping_mul(0x100_0000_01b3);
}

fn key(e: Entity) -> [u8; 8] {
    ((u64::from(e.index) << 32) | u64::from(e.generation)).to_le_bytes()
}

fn row<T: Data>(hash: &mut u64, value: &T) {
    mix(hash, &encode(value));
}

/// The digests of a world: physics rows, rules' state, published impacts, and the
/// physics' other saved resources (contacts, diagnostics, rebuild state).
pub fn split(w: &Read) -> [u64; 4] {
    let (mut physics, mut rules, mut impacts, mut rest) = (0xcbf2_9ce4_8422_2325u64, 0, 0, 0);
    w.query::<(&Transform, &physics::Velocity3D)>()
        .for_each_entity(|e, (pose, v)| {
            mix(&mut physics, &key(e));
            row(&mut physics, pose);
            row(&mut physics, v);
        });
    row(&mut physics, &*w.resource::<physics::ManifoldMetas3D>());
    row(&mut physics, &*w.resource::<physics::ManifoldImpulses3D>());
    row(&mut physics, &*w.resource::<physics::TouchingSet>());
    row(&mut rules, &*w.resource::<Cairn>());
    w.query::<(&Piece,)>().for_each_entity(|e, (piece,)| {
        mix(&mut rules, &key(e));
        row(&mut rules, piece);
    });
    row(&mut impacts, &*w.resource::<physics::Impacts>());
    row(&mut rest, &*w.resource::<physics::PublishedContacts>());
    row(&mut rest, &*w.resource::<physics::SolverDiagnostics>());
    row(&mut rest, &*w.resource::<physics::RebuildState>());
    row(&mut rest, &*w.resource::<physics::BaselineTouchingSet>());
    [physics, rules, impacts, rest]
}

/// Every body's rows, for a tick the two trees first differ at.
fn bodies(w: &Read) -> String {
    let mut out = String::new();
    w.query::<(&Transform, &physics::Velocity3D)>()
        .for_each_entity(|e, (pose, v)| {
            let t = pose.0.translation;
            let r = pose.0.rotation;
            out += &format!(
                "  body {:#x} p=({:?},{:?},{:?}) q=({:?},{:?},{:?},{:?}) v={:?}\n",
                (u64::from(e.index) << 32) | u64::from(e.generation),
                t.x,
                t.y,
                t.z,
                r.x,
                r.y,
                r.z,
                r.w,
                v
            );
        });
    let hex = |b: Vec<u8>| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    out += &format!(
        "  metas {}\n  impulses {}\n  touching {}\n  impacts {:?}\n",
        hex(encode(&*w.resource::<physics::ManifoldMetas3D>())),
        hex(encode(&*w.resource::<physics::ManifoldImpulses3D>())),
        hex(encode(&*w.resource::<physics::TouchingSet>())),
        *w.resource::<physics::Impacts>()
    );
    out
}

/// The straight run's digests after each tick through `end` under `args`, and its
/// world hash.
pub fn run(args: Args, end: u64) -> Vec<([u64; 4], u64)> {
    let mut sim = start(args);
    let at = std::env::var("CAIRN_SPLIT_BODIES")
        .ok()
        .and_then(|t| t.parse::<u64>().ok());
    let mut out = Vec::new();
    while sim.tick().0 < end {
        let tick = sim.tick().0;
        for e in inputs(tick) {
            sim.input(e).unwrap();
        }
        if at == Some(tick + 1) {
            eprintln!("before tick {}:\n{}", tick + 1, bodies(&sim.world()));
        }
        sim.step(1);
        if at == Some(tick + 1) {
            eprintln!("after tick {}:\n{}", tick + 1, bodies(&sim.world()));
        }
        out.push((split(&sim.world()), sim.hash()));
    }
    out
}

/// The physics digest covers the compound, wedge and ball motion through
/// the save and the end, including the angular response to resting support.
pub const PHYSICS: [(u64, u64); 2] = [
    (SAVED_AT, 0x33c1_e490_c740_f989), // The saved poses and manifolds carry the changed contact response.
    (END, 0x2603_9e3a_4a06_fb61), // The final digest includes motion after the changed impacts.
];

/// The physics digest is a function of the motion alone and is pinned; the
/// rules' digest is the game's own state.
#[test]
fn the_physics_and_the_rules_are_digested_apart() {
    let rows = run(Args::default(), END);
    if let Ok(path) = std::env::var("CAIRN_SPLIT") {
        let text: String = rows
            .iter()
            .enumerate()
            .map(|(i, ([p, r, m, o], h))| {
                format!("{} {p:016x} {r:016x} {m:016x} {o:016x} {h:016x}\n", i + 1)
            })
            .collect();
        std::fs::write(path, text).unwrap();
    }
    assert_eq!(rows.len(), END as usize);
    let read: Vec<_> = PHYSICS
        .iter()
        .map(|&(tick, _)| (tick, rows[tick as usize - 1].0[0]))
        .collect();
    println!("{read:#x?}");
    assert_eq!(read, PHYSICS);
}

/// Seed: balls thrown without the sweep move the physics, and the pin at the save
/// refuses it.
#[test]
fn seeded_unswept_balls_move_the_physics_digest() {
    let args = Args {
        seeded: exact_game_cairn::Seeded::Unswept,
        ..Args::default()
    };
    let rows = run(args, SAVED_AT);
    assert_ne!(rows[SAVED_AT as usize - 1].0[0], PHYSICS[0].1);
}

/// Seed: a plinth that ignores the stones wins the run at once. The rules' state
/// differs from the first tick, while the physics digest agrees until the first
/// throw the won run no longer makes.
#[test]
fn seeded_unwatched_plinth_moves_the_rules_before_the_physics() {
    let args = Args {
        seeded: exact_game_cairn::Seeded::PlinthUnwatched,
        ..Args::default()
    };
    let (rows, seeded) = (run(Args::default(), 60), run(args, 60));
    let first = |i: usize| (0..60).find(|&t| rows[t].0[i] != seeded[t].0[i]);
    assert_eq!(first(1), Some(0), "the rules' state differs at tick 1");
    let physics = first(0).expect("the won run throws nothing");
    assert!(
        physics >= 30,
        "the physics agrees before the throw: {physics}"
    );
}
