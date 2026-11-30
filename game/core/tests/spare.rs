//! A present after one spawn or one despawn costs what that change asks, however
//! many looks are held (LLP 1183 §8, LLP 1177.010 W10). The look store, its
//! instances and each scope group's users are indexes prepared on a spare and
//! published by a swap; the spare replays the batch it missed in the present that
//! made it, so a later present that adds or removes one row replays one row.
//!
//! The law, stated before the run, at 1,000, 8,000 and 64,000 held looks: a present
//! after one spawn, or one despawn, replays at most 4 index entries (its row and
//! its scope's one user, each at most twice); one after a batch of `r` added or
//! removed rows replays at most `3 r + 4` (rows, users and instances). The same
//! after a removal that shrinks the store to an eighth, which copies the spare.

use exact_game_core::*;

/// An entity's number.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Id(pub u32);

/// A value every entity's scope reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Offset(pub u32);

/// How many instances the world scope declares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Instances(pub u32);

/// What a scope draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade(pub u32);

components! {
    saved: [Id],
    looks: [Shade],
    resources: [Offset, Instances],
}

/// Entities spawned between presents, each with a look, and a world scope with
/// one instance for each.
struct Held;

impl Game for Held {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Offset(0));
        w.insert_resource(Instances(0));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Id>(w, |_, id, out| {
            let offset = w.resource::<Offset>().0;
            out.look(Shade(id.0 + offset));
        });
        p.global(|out| {
            let n = out.resource::<Instances>(w).0;
            for i in 0..n {
                out.instance(&i).look(Shade(i));
            }
        });
    }
}

/// Index entries a present replayed, and what it reported.
#[cfg(debug_assertions)]
fn replayed(sim: &mut Sim, change: impl FnOnce(&mut World)) -> (u64, PresentReport) {
    sim.edit(change);
    sim.reset_counters();
    let report = sim.present(&Settings::default());
    (sim.present_work().replayed, report)
}

#[cfg(debug_assertions)]
fn law(seed: Option<PresentFault>) -> Result<(), String> {
    if !Counters::COUNTED {
        return Ok(());
    }
    for n in [1_000u32, 8_000, 64_000] {
        let mut sim = Sim::new::<Held>((), 1, Identity::default()).unwrap();
        seed.into_iter().for_each(|s| sim.inject_present(s));
        let batch = |r: u64, (got, report): (u64, PresentReport), what: &str| {
            let rows = report.added + report.removed;
            if rows < r || got > 3 * rows + 4 {
                return Err(format!(
                    "{n} held, {what}: {got} replayed for {rows} rows; the law is at most {}",
                    3 * rows + 4
                ));
            }
            Ok(())
        };
        let one = |(got, _): (u64, PresentReport), what: &str| {
            if got > 4 {
                return Err(format!(
                    "{n} held, {what}: {got} replayed; the law is at most 4"
                ));
            }
            Ok(())
        };
        let mut spawned = Vec::new();
        let r = replayed(&mut sim, |w| {
            spawned = (0..n).map(|i| w.spawn(Id(i))).collect();
            w.resource_mut::<Instances>().0 = n;
        });
        batch(2 * u64::from(n), r, "the batch")?;
        one(replayed(&mut sim, |_| {}), "at rest")?;
        let mut e = None;
        one(
            replayed(&mut sim, |w| e = Some(w.spawn(Id(n)))),
            "one spawn",
        )?;
        one(
            replayed(&mut sim, |w| _ = w.despawn(e.unwrap())),
            "one despawn",
        )?;
        let gone = u64::from(n - n / 8);
        let r = replayed(&mut sim, |w| {
            for &e in &spawned[(n / 8) as usize..] {
                w.despawn(e);
            }
            w.resource_mut::<Instances>().0 = n / 8;
        });
        batch(2 * gone, r, "a removal to an eighth")?;
        one(
            replayed(&mut sim, |w| _ = w.spawn(Id(n))),
            "one spawn after the removal",
        )?;
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn a_present_after_one_spawn_or_despawn_replays_what_it_changed() {
    law(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_spare_that_replays_at_its_next_edit_is_refused() {
    let found = law(Some(PresentFault::SpareAtNextEdit)).expect_err("the law passed the seed");
    // The next spawn edits one partial look band and the dependency index.
    let delayed = 1_000 + 1_000 % 256;
    assert!(
        found.contains(&format!("1000 held, one spawn: {delayed} replayed"))
            && found.contains("replayed; the law"),
        "refused, but not by the spawn after the batch: {found}"
    );
}

/// One spawn's present and one despawn's, in microseconds, at each size once the
/// batch has left the change log's two-present window: the first pair, which a
/// spare left behind would pay for, then the median of eight more. A measurement,
/// not a check. Run in release:
/// `cargo test --release -p exact-game-core --test spare -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn measure() {
    for n in [1_000u32, 8_000, 64_000] {
        let mut sim = Sim::new::<Held>((), 1, Identity::default()).unwrap();
        sim.edit(|w| {
            for i in 0..n {
                w.spawn(Id(i));
            }
            w.resource_mut::<Instances>().0 = n;
        });
        for _ in 0..3 {
            sim.present(&Settings::default());
        }
        let timed = |sim: &mut Sim, change: &mut dyn FnMut(&mut World)| {
            sim.edit(change);
            let t = std::time::Instant::now();
            sim.present(&Settings::default());
            t.elapsed().as_secs_f64() * 1e6
        };
        let (mut spawn, mut despawn) = (Vec::new(), Vec::new());
        for _ in 0..9 {
            let mut e = None;
            spawn.push(timed(&mut sim, &mut |w| e = Some(w.spawn(Id(n)))));
            despawn.push(timed(&mut sim, &mut |w| _ = w.despawn(e.unwrap())));
        }
        let (first, then) = ((spawn[0], despawn[0]), (&mut spawn[1..], &mut despawn[1..]));
        then.0.sort_by(f64::total_cmp);
        then.1.sort_by(f64::total_cmp);
        println!(
            "{n} held: first spawn {:.1} µs, despawn {:.1} µs; then {:.1} and {:.1} µs",
            first.0, first.1, then.0[4], then.1[4]
        );
    }
}
