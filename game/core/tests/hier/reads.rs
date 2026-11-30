//! What a tick reads (check 6): everything a tick can reach through its world is a
//! function of saved state, so after a save and a load, a rollback, a fork and a
//! rebuild it reads what a continuous run reads.
//!
//! The check is a game whose tick reads the world through every reading method of
//! `World`, for every entity, and saves what it read: a digest on each entity and
//! one for the world. Anything it reads that is not saved state moves the hash. Its
//! capability follows the hierarchy through the engine's door, and what it writes
//! is read with the rest ([`super::follow`]).

use super::follow::{Distance, Follow};
use super::*;
use exact_game_core::data::fnv1a;
use std::fmt::Write;

/// The script of a grove's ticks: spawns, despawns, moves, teleports and reparents
/// at random, by chance addressed by the tick, so a replay does the same.
pub const RANDOM: u8 = 0;
/// The script that takes the transform off a root that stays alive, then off a
/// parent whose child keeps its own, and then only reads.
pub const TAKEN_OFF: u8 = 1;
/// As [`TAKEN_OFF`], with a follower that writes what the world's history says
/// where the tick reads it: a seed.
pub const TAKEN_OFF_COUNTED: u8 = 2;

pub struct Grove;

impl Game for Grove {
    type Args = u8;
    fn registration() -> Registration {
        let follows = Some(super::follow::owned::list());
        Registration::new()
            .list(list())
            .capability(follows, Follow::made)
    }
    fn setup(w: &mut World, script: &u8) {
        w.insert_resource(Plan::default());
        w.insert_resource(SeenWorld(0));
        match *script {
            RANDOM => {
                let mut roll = Roll(7);
                for i in 0..40 {
                    let e = w.spawn((Transform(a_pose(&mut roll)), Node(i)));
                    if i % 4 != 0 {
                        let parent = w
                            .query::<&Node>()
                            .iter()
                            .nth(i as usize / 2)
                            .map(|(e, _)| e);
                        let _ = w.set_parent(e, parent);
                    }
                }
            }
            _ => {
                let step = pose([1.0, 0.0, 0.0], turn(Vec3::Z, 30.0), [1.0; 3]);
                let line = chain(w, &[step, step]);
                w.spawn((Transform(step), Node(2)));
                let leaf = w.spawn((Transform(step), Node(3)));
                w.set_parent(leaf, Some(line[1])).unwrap();
            }
        }
        witness(w, "setup");
    }
    fn tick(w: &mut World, _: &Input, script: &u8) {
        Follow::step(w, *script == TAKEN_OFF_COUNTED);
        let mut said = String::new();
        match *script {
            RANDOM => random(w, &mut said),
            _ => taken_off(w, &mut said),
        }
        witness(w, &said);
    }
}

fn random(w: &mut World, said: &mut String) {
    let mut roll = Roll(w.roll(w.tick().0, "grove"));
    for _ in 0..4 {
        let all: Vec<Entity> = w.query::<&Node>().iter().map(|(e, _)| e).collect();
        let pick = |roll: &mut Roll| all[roll.below(all.len())];
        let result = match roll.below(9) {
            0 if all.len() < 60 => {
                let e = w.spawn((Transform(a_pose(&mut roll)), Node(0)));
                format!("{e} {:?}", w.set_parent(e, Some(pick(&mut roll))))
            }
            1 if all.len() > 20 => format!("{}", w.despawn(pick(&mut roll))),
            2 => {
                w.teleport(pick(&mut roll));
                String::new()
            }
            3 => {
                let kept = w.set_parent_keep_world(pick(&mut roll), Some(pick(&mut roll)));
                format!("{kept:?}")
            }
            4 => format!("{:?}", w.set_parent(pick(&mut roll), None)),
            5 => format!("{:?}", w.set_parent(pick(&mut roll), Some(pick(&mut roll)))),
            6 => format!("{:?}", w.remove::<Transform>(pick(&mut roll))),
            7 => {
                let same = w.get_mut::<Transform>(pick(&mut roll)).map(|mut t| {
                    let kept = *t;
                    t.set_if_neq(kept)
                });
                format!("{same:?}")
            }
            _ => {
                let (e, p) = (pick(&mut roll), a_pose(&mut roll));
                w.insert(e, Transform(p));
                String::new()
            }
        };
        said.push_str(&result);
        said.push(';');
    }
}

fn taken_off(w: &mut World, said: &mut String) {
    let node = |w: &World, k: u32| {
        w.query::<&Node>()
            .iter()
            .find(|(_, n)| n.0 == k)
            .map(|r| r.0)
    };
    let (alone, parent, child) = (node(w, 2), node(w, 1), node(w, 3));
    match w.tick().0 {
        0 => *said = format!("{:?}", alone.map(|e| w.remove::<Transform>(e))),
        1 => {
            *said = format!("{:?}", parent.map(|e| w.remove::<Transform>(e)));
            if let Some(e) = child {
                w.require_mut::<Transform>(e).0.translation.x += 1.0;
            }
        }
        _ => {}
    }
}

/// Reads the world and saves a digest of what was read.
fn witness(w: &mut World, said: &str) {
    let (world, entities) = reading(w);
    for (e, line) in &entities {
        w.insert(*e, Seen(fnv1a(line.as_bytes())));
    }
    w.insert_resource(SeenWorld(fnv1a(format!("{said}\n{world}").as_bytes())));
}

/// What a tick can read of the world, as text, value for value: what every method
/// of `World` that reads returns, of the world and of each entity, over every
/// component a game can name, and what its capability shows a tick. No free
/// function of the crate is called: each that takes a world takes a key
/// ([`FREE_FUNCTIONS`]).
fn reading(w: &World) -> (String, Vec<(Entity, String)>) {
    let mut out = String::new();
    let follow = w.capability::<Follow>();
    let mut saved = data::Writer::new();
    follow.save(&mut saved);
    let _ = writeln!(
        out,
        "{} {:?}, saves {:?}",
        follow.name(),
        follow.checkpoint_cost(),
        saved.into_bytes()
    );
    let _ = writeln!(
        out,
        "tick {:?}, {} Hz, dt {:?}, {} alive, empty {}, roll {} {}, {:?} {:?}",
        w.tick(),
        w.hz(),
        w.dt(),
        w.len(),
        w.is_empty(),
        w.roll(7u64, "reading"),
        w.roll_n(7u64, "reading", 2),
        *w.resource::<Plan>(),
        *w.resource::<SeenWorld>(),
    );
    let mut rows = Vec::new();
    w.query::<(
        &Node,
        Option<&Transform>,
        Option<&WorldPose>,
        Option<&WorldMatrix>,
        Option<&Distance>,
    )>()
    .for_each_entity(|e, row| rows.push(format!("{e} {row:?}")));
    let posed = w.query::<&Node>().with::<WorldPose>().iter().count();
    let loose = w.query::<&Node>().without::<Transform>().iter().count();
    let _ = writeln!(
        out,
        "rows {rows:?}; posed {posed}, with no transform {loose}"
    );
    let all: Vec<Entity> = w.query::<&Node>().iter().map(|(e, _)| e).collect();
    let line = |e: Entity| {
        let node = *w.require::<Node>(e);
        let line = format!(
            "{e}: alive {}, {:?} {:?} {:?} {:?} {:?} {:?}, held {:?}, has {} {} {} {} {}, \
             held {:?}, parent {:?}, children {:?} {:?}, under {:?}",
            w.alive(e),
            node,
            w.get::<Transform>(e).map(|t| *t),
            w.get::<WorldPose>(e).map(|p| *p),
            w.get::<WorldMatrix>(e).map(|m| *m),
            w.get::<Seen>(e).map(|s| *s),
            w.get::<Distance>(e).map(|d| *d),
            w.get_mut::<Transform>(e).map(|t| *t),
            w.has::<Transform>(e),
            w.has::<WorldPose>(e),
            w.has::<WorldMatrix>(e),
            w.has::<Seen>(e),
            w.has::<Distance>(e),
            w.get_mut::<Seen>(e).map(|s| *s),
            w.parent(e),
            w.children(e).collect::<Vec<_>>(),
            w.children(e).rev().collect::<Vec<_>>(),
            w.descendants(e).collect::<Vec<_>>(),
        );
        (e, line)
    };
    (out, all.into_iter().map(line).collect())
}

/// The first line on which two readings differ.
fn first_unlike(a: &str, b: &str) -> String {
    let pair = a.lines().zip(b.lines()).find(|(x, y)| x != y);
    pair.map_or("their lengths".into(), |(x, y)| format!("{x}\n  is\n{y}"))
}

/// Reads a simulation as its next tick will, and its hash. The tick steps its
/// follower first: until then a distance is the pose of the tick before, which a
/// load does not keep.
fn read(sim: &mut Sim, script: u8) -> (String, u64) {
    let (world, entities) = sim.edit(|w| {
        Follow::step(w, script == TAKEN_OFF_COUNTED);
        reading(w)
    });
    let lines = entities.into_iter().map(|(_, line)| line);
    (
        lines.fold(world, |all, line| all + &line + "\n"),
        sim.hash(),
    )
}

/// A run from `from` on, compared at every tick with the continuous run.
fn agrees(sim: &mut Sim, script: u8, from: u64, expected: &[(String, u64)], what: &str) -> Check {
    let ticks = expected.len() as u64 - 1;
    for t in from..=ticks {
        let (found, hash) = read(sim, script);
        let (reading, kept) = &expected[t as usize];
        ensure!(
            found == *reading,
            "tick {t}: the world a tick reads differs after {what}: {}",
            first_unlike(reading, &found)
        );
        ensure!(hash == *kept, "tick {t}: the hash differs after {what}");
        if t < ticks {
            sim.step(1);
        }
    }
    Ok(())
}

/// A script's continuous run, read at every tick, against the same run from tick
/// `at` after a save and a load, a rollback and a fork, and against a run that
/// rebuilds every derived component before each tick.
fn tick_readable(script: u8, at: u64, ticks: u64, seed: Option<Seed>) -> Check {
    let start = || -> Result<Sim, String> {
        let sim = Sim::new::<Grove>(script, 3, Identity::default()).map_err(text)?;
        inject(&sim, seed);
        Ok(sim)
    };
    let mut continuous = start()?;
    let mut expected = Vec::new();
    for t in 0..=ticks {
        expected.push(read(&mut continuous, script));
        if t < ticks {
            continuous.step(1);
        }
    }
    let mut saved = start()?;
    saved.step(at);
    let mut loaded = Sim::load::<Grove>(&saved.save()).map_err(text)?;
    inject(&loaded, seed);
    agrees(&mut loaded, script, at, &expected, "a save and a load")?;

    let mut rolled = start()?;
    rolled.hold_confirmation();
    rolled.step(at);
    let checkpoint = rolled.checkpoint();
    rolled.step(ticks - at);
    rolled.restore(&checkpoint).map_err(text)?;
    agrees(&mut rolled, script, at, &expected, "a rollback")?;

    let mut parent = start()?;
    parent.step(at);
    let budget = ForkBudget { ticks, bytes: 0 };
    let mut fork = parent.fork(budget).map_err(text)?;
    agrees(&mut fork, script, at, &expected, "a fork")?;

    let mut rebuilt = start()?;
    for t in 0..=ticks {
        rebuilt.rebuild_derived();
        let (found, hash) = read(&mut rebuilt, script);
        let (reading, kept) = &expected[t as usize];
        ensure!(
            found == *reading && hash == *kept,
            "tick {t}: the world a tick reads differs after a rebuild: {}",
            first_unlike(reading, &found)
        );
        rebuilt.step(1);
    }
    Ok(())
}

#[test]
fn what_a_tick_reads_is_the_same_after_a_save_a_rollback_a_fork_and_a_rebuild() {
    tick_readable(RANDOM, 20, 60, None).unwrap();
    tick_readable(TAKEN_OFF, 2, 8, None).unwrap();
}

#[test]
#[ignore = "the wide run, hourly"]
fn wide_what_a_tick_reads_is_the_same_through_a_hundred_and_twenty_ticks() {
    tick_readable(RANDOM, 40, 120, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_pose_left_on_an_entity_whose_transform_was_taken_off_is_refused() {
    refused(
        tick_readable(
            TAKEN_OFF,
            2,
            8,
            Some(Seed::Hier(HierFault::PoseOutlivesTransform)),
        ),
        "tick 2: the world a tick reads differs after a save and a load",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_rebuild_that_ignores_parents_is_refused() {
    refused(
        tick_readable(RANDOM, 20, 60, Some(Seed::Hier(HierFault::RebuildFlat))),
        "the world a tick reads differs after a rebuild",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reparent_the_step_does_not_see_is_refused() {
    refused(
        tick_readable(
            RANDOM,
            20,
            60,
            Some(Seed::Hier(HierFault::ReparentUnmarked)),
        ),
        "the world a tick reads differs after",
    );
}

#[test]
fn seeded_a_capability_that_keeps_history_where_a_tick_reads_it_is_refused() {
    refused(
        tick_readable(TAKEN_OFF_COUNTED, 2, 8, None),
        "the world a tick reads differs after a save and a load",
    );
}

/// Every public free function of the core, and whether it takes a world. Each that
/// takes one takes an `EngineKey`, which a tick does not hold, so [`reading`]
/// calls none of them; the others read no world. The crates the core re-exports
/// (`data`, `math`, the store's types) do not depend on it, so no function of
/// theirs takes a world.
const FREE_FUNCTIONS: &[(&str, bool)] = &[
    ("authoring::describe", false),
    ("development::capsule_input", false),
    ("development::event", false),
    ("development::reserved", false),
    ("development::topic", false),
    ("development::topic_reserved", false),
    ("engine::get_mut", true),
    ("engine::insert", true),
    ("engine::marks", true),
    ("engine::remove", true),
    ("engine::resource_digest", true),
    ("first_difference", false),
    ("first_difference_shallow", false),
    ("first_order_dependence", false),
    ("list", false),
];

/// Each function at the top level of a source text: its name and its signature.
fn top_level(text: &str) -> Vec<(String, String)> {
    let functions = text.split("\npub fn ").skip(1);
    let signature = |rest: &str| rest.split(['{', ';']).next().unwrap_or("").to_string();
    let name = |sig: &str| {
        sig.split(['(', '<'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    };
    functions
        .map(|rest| (name(&signature(rest)), signature(rest)))
        .collect()
}

/// The crate's public free functions, by path, with their signatures, read from
/// its source: those at the top level of `lib.rs` and of each public module, and
/// those `lib.rs` re-exports from a private one. `list` is the function
/// `components!` writes for the core's own list.
fn public_free_functions(source: &dyn Fn(&str) -> String) -> Result<Vec<(String, String)>, String> {
    let lib = source("lib");
    let mut found = top_level(&lib);
    for line in lib.lines() {
        if let Some(module) = line
            .strip_prefix("pub mod ")
            .and_then(|m| m.strip_suffix(';'))
        {
            let named = top_level(&source(module)).into_iter();
            found.extend(named.map(|(name, sig)| (format!("{module}::{name}"), sig)));
        }
    }
    for statement in lib.split("\npub use ").skip(1) {
        let statement = statement.split(';').next().unwrap_or("");
        let Some((module, names)) = statement.split_once("::") else {
            continue;
        };
        if module.starts_with("exact_game_") {
            continue;
        }
        let names = names.trim_matches(|c: char| c == '{' || c == '}' || c.is_whitespace());
        let functions = names.split(',').map(str::trim);
        for name in functions.filter(|n| n.starts_with(|c: char| c.is_ascii_lowercase())) {
            let text = source(module);
            let defined = top_level(&text).into_iter().find(|(n, _)| n == name);
            match defined {
                Some(function) => found.push(function),
                None if name == "list" && text.contains("components! {") => {
                    found.push(("list".into(), "list() -> &'static List".into()))
                }
                None => return Err(format!("`{module}::{name}` is re-exported and not found")),
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The list is the crate's public free functions, and each that takes a world
/// takes a key.
fn free_functions_are_listed(source: &dyn Fn(&str) -> String) -> Check {
    let found = public_free_functions(source)?;
    let named: Vec<(&str, bool)> = found
        .iter()
        .map(|(name, sig)| (name.as_str(), sig.contains("World")))
        .collect();
    ensure!(
        named == FREE_FUNCTIONS,
        "the crate's public free functions are {named:?}, and the list a tick's reading \
         is checked against is {FREE_FUNCTIONS:?}"
    );
    for (name, sig) in &found {
        ensure!(
            !sig.contains("World") || sig.contains("EngineKey"),
            "`{name}` takes a world and no key: {sig}"
        );
    }
    Ok(())
}

fn core_source(file: &str) -> String {
    let path = format!("{}/src/{file}.rs", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn every_free_function_of_the_crate_that_takes_a_world_takes_a_key() {
    free_functions_are_listed(&core_source).unwrap();
}

#[test]
fn seeded_a_free_function_that_reads_a_world_with_no_key_is_refused() {
    let peeking = |file: &str| match file {
        "engine" => core_source(file) + "\npub fn peek(w: &World) -> Revision {\n}\n",
        _ => core_source(file),
    };
    refused(
        free_functions_are_listed(&peeking),
        "the crate's public free functions are",
    );
    let keyless = |file: &str| match file {
        "engine" => core_source(file).replace("_key: &EngineKey", "_key: ()"),
        _ => core_source(file),
    };
    refused(
        free_functions_are_listed(&keyless),
        "`engine::marks` takes a world and no key",
    );
}

/// An entity detached from its parent keeps its own world pose, the last
/// composition, until the pose step runs: until then its `WorldPose` is that
/// former composed pose, not its transform, and the step makes it the transform
/// (LLP 1183 §2, "A tick reads two generations").
#[test]
fn a_root_detached_since_the_last_step_reads_its_former_composed_pose_until_the_step() {
    let mut sim = empty(None).unwrap();
    sim.edit(|w| {
        let at = |x: f32| Transform(pose([x, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]));
        let parent = w.spawn((at(10.0), Node(0)));
        let child = w.spawn((at(1.0), Node(1)));
        w.set_parent(child, Some(parent)).unwrap();
        w.propagate();
        let x = |w: &World| w.require::<WorldPose>(child).0.translation.x;
        assert_eq!(x(w), 11.0);
        w.set_parent(child, None).unwrap();
        w.require_mut::<Transform>(child).0.translation.x = 2.0;
        assert_eq!(x(w), 11.0, "the former composition, until the step");
        w.propagate();
        assert_eq!(x(w), 2.0, "the transform, after it");
    });
}

/// A root's world pose is its transform's bits as written, a not-a-number's
/// payload among them, while the world runs; a save writes every not-a-number
/// as the one quiet NaN, so after a save and a load the root reads that
/// (LLP 1183 §2, "A root's world pose is its transform's bits as written").
#[test]
fn a_saved_root_reads_every_not_a_number_as_the_one_quiet_nan() {
    let mut sim = empty(None).unwrap();
    let payload = f32::from_bits(0x7fc0_0001);
    let mut root = None;
    sim.edit(|w| {
        let e = w.spawn((
            Transform(pose([payload, 0.0, 0.0], Quat::IDENTITY, [1.0; 3])),
            Node(0),
        ));
        root = Some(e);
    });
    sim.step(1);
    let root = root.unwrap();
    let bits = |sim: &Sim| {
        sim.world()
            .require::<WorldPose>(root)
            .0
            .translation
            .x
            .to_bits()
    };
    assert_eq!(bits(&sim), 0x7fc0_0001, "the live root keeps the payload");
    let loaded = Sim::load::<Empty>(&sim.save()).unwrap();
    assert_eq!(
        bits(&loaded),
        0x7fc0_0000,
        "a save writes the one quiet NaN"
    );
}
