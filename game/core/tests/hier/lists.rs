//! Lists (checks 3 to 5): random operations against a model: the order of children, refusals,
//! and despawns that leave no dangling link; the order a despawn drops in, and a
//! drop that panics in one.

use super::*;
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

/// `steps` random operations on a world of at most 64 entities, each held to the
/// model; every `every` steps, the lists under a save and a load, and the world
/// poses under a rebuild. An operation that panics fails the check.
fn random_operations(seed: Option<Seed>, steps: u32, every: u32) -> Check {
    let at = Cell::new(0);
    let run = AssertUnwindSafe(|| operations(seed, steps, every, &at));
    catch_unwind(run).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<String>().cloned().unwrap_or_default();
        Err(format!("step {}: an operation panicked: {text}", at.get()))
    })
}

fn operations(seed: Option<Seed>, steps: u32, every: u32, at: &Cell<u32>) -> Check {
    let mut sim = empty(seed)?;
    let (mut roll, mut model) = (Roll(0x5eed), Model::default());
    // What the run reached: reparents made, refusals of each kind, entities
    // despawned under another, and checks that found a world matrix.
    let (mut reparents, mut kinds, mut under, mut sheared) = (0, [0; 4], 0, 0);
    for step in 0..steps {
        at.set(step);
        let alive: Vec<Entity> = model.parent.keys().copied().collect();
        let pick = |roll: &mut Roll| alive.get(roll.below(alive.len().max(1))).copied();
        let when = format!("step {step}");
        match roll.below(10) {
            0 | 1 if alive.len() < 64 => {
                let p = a_pose(&mut roll);
                let e = sim.edit(|w| w.spawn((Transform(p), Node(step))));
                model.spawn(e);
            }
            2 => {
                let Some(e) = pick(&mut roll) else { continue };
                let order = model.despawn(e);
                under += order.len() - 1;
                ensure!(
                    sim.edit(|w| w.despawn(e)),
                    "{when}: despawning {e} found it dead"
                );
                let w = sim.world();
                for x in order {
                    ensure!(
                        !w.alive(x),
                        "{when}: {x}, under the despawned {e}, is alive"
                    );
                }
            }
            3 => {
                let Some(e) = pick(&mut roll) else { continue };
                let p = a_pose(&mut roll);
                sim.edit(|w| w.insert(e, Transform(p)));
            }
            4 => {
                let Some(e) = pick(&mut roll) else { continue };
                sim.edit(|w| w.teleport(e));
            }
            _ => {
                let (Some(child), parent) = (pick(&mut roll), pick(&mut roll)) else {
                    continue;
                };
                let parent = parent.filter(|_| roll.below(5) != 0);
                let keep = roll.below(2) == 0;
                let expected = model.refusal(child, parent);
                let found = sim.edit(|w| {
                    let found = match keep {
                        true => w.set_parent_keep_world(child, parent),
                        false => w.set_parent(child, parent),
                    };
                    // A cycle the engine accepted is undone before the step runs.
                    if found.is_ok() && expected.is_some() {
                        let _ = w.set_parent(child, None);
                    }
                    found
                });
                ensure!(
                    found.err() == expected,
                    "{when}: parenting {child} to {parent:?} gave {found:?}, not {expected:?}"
                );
                match expected {
                    None => {
                        reparents += 1;
                        model.set_parent(child, parent);
                    }
                    Some(ParentRefused::Dead(_)) => kinds[0] += 1,
                    Some(ParentRefused::ItsOwnParent(_)) => kinds[1] += 1,
                    Some(ParentRefused::Cycle { .. }) => kinds[2] += 1,
                    Some(_) => kinds[3] += 1,
                }
            }
        }
        lists_agree(&sim, &model, &when)?;
        if step % every == every - 1 {
            let loaded = Sim::load::<Empty>(&sim.save()).map_err(text)?;
            ensure!(
                loaded.hash() == sim.hash(),
                "{when}: a loaded save hashes otherwise"
            );
            lists_agree(&loaded, &model, &format!("{when}, loaded"))?;
            ensure!(
                poses(&loaded) == poses(&sim),
                "{when}: a loaded save has other world poses"
            );
            let mut rebuilt = sim.checkpoint().open();
            inject(&rebuilt, seed);
            rebuilt.rebuild_derived();
            ensure!(
                poses(&rebuilt) == poses(&sim),
                "{when}: rebuilt world poses differ from the continuous ones"
            );
            sheared += poses(&sim).iter().any(|(_, _, m)| m.is_some()) as u32;
        }
    }
    let checks = steps / every;
    ensure!(
        reparents >= steps / 10 && kinds[1..3].iter().all(|k| *k > 0) && under > 0,
        "the run made {reparents} reparents, refused {kinds:?} (dead, itself, cycle, other), \
         and despawned {under} entities under another"
    );
    ensure!(
        sheared * 2 >= checks,
        "{sheared} of {checks} checks found a world matrix"
    );
    Ok(())
}

#[test]
fn two_thousand_random_operations_keep_every_list_whole() {
    random_operations(None, 2_000, 100).unwrap();
}

#[test]
#[ignore = "the wide run, hourly"]
fn wide_ten_thousand_random_operations_keep_every_list_whole() {
    random_operations(None, 10_000, 500).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_detach_that_keeps_the_last_link_is_refused() {
    refused(
        random_operations(Some(Seed::Hier(HierFault::DetachKeepsLast)), 2_000, 500),
        "read from the last",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_despawn_that_leaves_children_is_refused() {
    refused(
        random_operations(
            Some(Seed::Hier(HierFault::DespawnLeavesChildren)),
            2_000,
            500,
        ),
        "is alive",
    );
}

/// The order of children is in the hash: two runs that attach in one order hash
/// alike, and one that attaches in another does not.
fn order_in_hash(seed: Option<Seed>) -> Check {
    let run = |swap: bool| -> Result<u64, String> {
        let mut sim = empty(seed)?;
        sim.edit(|w| {
            let p = w.spawn((Transform(Pose::IDENTITY), Node(0)));
            let a = w.spawn((Transform(Pose::IDENTITY), Node(1)));
            let b = w.spawn((Transform(Pose::IDENTITY), Node(2)));
            let (first, second) = if swap { (b, a) } else { (a, b) };
            w.set_parent(first, Some(p)).unwrap();
            w.set_parent(second, Some(p)).unwrap();
        });
        Ok(sim.hash())
    };
    ensure!(
        run(false)? == run(false)?,
        "two runs that attach alike hash otherwise"
    );
    ensure!(
        run(false)? != run(true)?,
        "the order children were attached is not in the hash"
    );
    Ok(())
}

#[test]
fn the_order_of_children_is_in_the_hash() {
    order_in_hash(None).unwrap();
}

/// What a refusal says, and that it changes nothing.
fn refusals(seed: Option<Seed>) -> Check {
    let mut sim = empty(seed)?;
    let poses = [Pose::IDENTITY; 3];
    let [a, b, c] = <[Entity; 3]>::try_from(sim.edit(|w| chain(w, &poses))).unwrap();
    let gone = sim.edit(|w| {
        let gone = w.spawn((Transform(Pose::IDENTITY), Node(9)));
        w.despawn(gone);
        gone
    });
    let before = sim.hash();
    let cases = [
        (
            a,
            Some(c),
            ParentRefused::Cycle {
                child: a,
                parent: c,
            },
            vec![a, c],
        ),
        (b, Some(b), ParentRefused::ItsOwnParent(b), vec![b]),
        (a, Some(gone), ParentRefused::Dead(gone), vec![gone]),
        (gone, Some(a), ParentRefused::Dead(gone), vec![gone]),
    ];
    for (child, parent, expected, named) in cases {
        for keep in [false, true] {
            let found = sim.edit(|w| {
                let found = match keep {
                    true => w.set_parent_keep_world(child, parent),
                    false => w.set_parent(child, parent),
                };
                if found.is_ok() {
                    let _ = w.set_parent(child, None);
                }
                found
            });
            let Err(found) = found else {
                return Err(format!("parenting {child} to {parent:?} was not refused"));
            };
            ensure!(
                found == expected,
                "parenting {child} to {parent:?} gave {found:?}"
            );
            let message = found.to_string();
            for e in &named {
                ensure!(
                    message.contains(&e.to_string()),
                    "{message:?} does not name {e}"
                );
            }
            ensure!(sim.hash() == before, "a refused call changed the world");
        }
    }
    Ok(())
}

#[test]
fn a_cycle_a_dead_entity_and_its_own_parent_are_refused_by_name() {
    refusals(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_set_parent_that_allows_a_cycle_is_refused() {
    refused(
        refusals(Some(Seed::Hier(HierFault::NoCycleCheck))),
        "was not refused",
    );
}

/// What a probe writes to, and when it panics: both owned by the test that made
/// the probes.
#[derive(Clone, Default)]
pub struct Log {
    dropped: Rc<RefCell<Vec<&'static str>>>,
    /// The probe whose next drop panics.
    panics: Rc<Cell<Option<&'static str>>>,
}

/// A row that writes its name into its log when it is dropped, and panics there
/// when its log says to.
#[derive(Clone)]
pub struct Probe {
    name: &'static str,
    log: Log,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.log.dropped.borrow_mut().push(self.name);
        let panics = self.log.panics.get() == Some(self.name);
        if panics {
            self.log.panics.set(None);
            panic!("the drop of {} panics", self.name);
        }
    }
}

impl Rebuild for Probe {
    const READS: &'static [u64] = &[Transform::ID];
    fn rebuild(_: &mut World, _: Cleared<'_>) {}
}

mod probed {
    use super::Probe;
    use exact_game_core::components;

    components! {
        derived: [Probe],
    }
}

struct Family;

impl Game for Family {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).list(probed::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

/// A family of six under `top`, and `aunt` beside it, each with a probe.
fn family(log: &Log) -> (Sim, Entity, Entity) {
    let mut sim = Sim::new::<Family>((), 1, Identity::default()).unwrap();
    let spawn = |w: &mut World, name, parent: Option<Entity>| {
        let log = log.clone();
        let e = w.spawn((Probe { name, log }, Node(0)));
        w.set_parent(e, parent).unwrap();
        e
    };
    let (top, aunt) = sim.edit(|w| {
        let top = spawn(w, "top", None);
        let a = spawn(w, "a", Some(top));
        spawn(w, "a1", Some(a));
        spawn(w, "a2", Some(a));
        let b = spawn(w, "b", Some(top));
        spawn(w, "b1", Some(b));
        let aunt = spawn(w, "aunt", None);
        (top, aunt)
    });
    (sim, top, aunt)
}

#[test]
fn a_despawn_takes_each_entity_after_its_descendants_the_last_attached_first() {
    let log = Log::default();
    let (mut sim, top, aunt) = family(&log);
    log.dropped.borrow_mut().clear();
    sim.edit(|w| w.despawn(top));
    assert_eq!(*log.dropped.borrow(), ["b1", "b", "a2", "a1", "a", "top"]);
    assert!(sim.world().alive(aunt));
    assert_eq!(sim.world().len(), 1);
}

/// Each entity's parent and children, in entity order.
fn links_of(sim: &Sim) -> Vec<(Entity, Option<Entity>, Vec<Entity>)> {
    let w = sim.world();
    let row = |e: Entity| (e, w.parent(e), w.children(e).collect());
    entities(sim).into_iter().map(row).collect()
}

#[test]
fn a_drop_that_panics_in_a_recursive_despawn_poisons_the_simulation() {
    let log = Log::default();
    let (mut sim, top, _) = family(&log);
    let checkpoint = sim.checkpoint();
    let (hash, links) = (sim.hash(), links_of(&sim));
    log.panics.set(Some("a1"));
    let unwound = catch_unwind(AssertUnwindSafe(|| sim.edit(|w| w.despawn(top))));
    assert!(unwound.is_err(), "the drop did not panic");
    let refused = catch_unwind(AssertUnwindSafe(|| sim.world().len()));
    let message = refused.expect_err("a poisoned simulation read its world");
    let message = message
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(message.contains("poisoned"), "refused with {message:?}");
    let opened = checkpoint.open();
    assert_eq!(opened.hash(), hash, "the checkpoint opens to another world");
    assert_eq!(
        links_of(&opened),
        links,
        "the checkpoint opens to other links"
    );
}
