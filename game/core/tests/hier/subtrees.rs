//! Changed subtrees (check 8): their roots: each once, none under another, and every
//! change among them, so a consumer that reads them keeps an exact mirror.

use super::*;

fn changed_roots(seed: Option<Seed>) -> Check {
    let mut sim = forest(40)?;
    inject(&sim, seed);
    let all = entities(&sim);
    // A root and a leaf under it; a leaf alone; a child and, under it, a leaf.
    let since = sim.world().revision();
    plan(&mut sim, &[all[0], all[9], all[19], all[24]], false);
    sim.step(1);
    plan(&mut sim, &[all[25]], false);
    sim.step(1);
    let found = sim.world().changed_subtrees(since);
    let expected = [all[0], all[19], all[24]];
    ensure!(
        found == expected,
        "the changed subtrees' roots are {found:?}, not {expected:?}"
    );
    // A leaf moved in one tick and its root in the next: the root alone.
    let since = sim.world().revision();
    plan(&mut sim, &[all[39]], false);
    sim.step(1);
    plan(&mut sim, &[all[30]], false);
    sim.step(1);
    let found = sim.world().changed_subtrees(since);
    ensure!(found == [all[30]], "over two ticks the roots are {found:?}");
    let idle = sim.world().revision();
    sim.step(1);
    let found = sim.world().changed_subtrees(idle);
    ensure!(found.is_empty(), "an idle tick changed {found:?}");
    Ok(())
}

#[test]
fn changed_subtrees_yields_each_root_once_and_no_descendant() {
    changed_roots(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_changed_subtrees_that_yields_descendants_is_refused() {
    refused(
        changed_roots(Some(Seed::Hier(HierFault::SubtreesYieldDescendants))),
        "the changed subtrees' roots are",
    );
}

/// A pose taken off, and a group with no pose of its own moved under another.
fn every_change(seed: Option<Seed>) -> Check {
    let mut sim = empty(seed)?;
    let (alone, group, children, other) = sim.edit(|w| {
        let alone = w.spawn((Transform(Pose::IDENTITY), Node(0)));
        let group = w.spawn(Node(1));
        let children: Vec<Entity> = (0..3)
            .map(|i| {
                let c = w.spawn((
                    Transform(pose([i as f32, 0.0, 0.0], Quat::IDENTITY, [1.0; 3])),
                    Node(2),
                ));
                w.set_parent(c, Some(group)).unwrap();
                c
            })
            .collect();
        let other = w.spawn((
            Transform(pose([0.0, 5.0, 0.0], Quat::IDENTITY, [1.0; 3])),
            Node(3),
        ));
        (alone, group, children, other)
    });
    let since = sim.world().revision();
    sim.edit(|w| w.remove::<Transform>(alone));
    let found = sim.world().changed_subtrees(since);
    ensure!(
        found == [alone],
        "a pose taken off {alone} gives the changed subtrees {found:?}"
    );
    let since = sim.world().revision();
    sim.edit(|w| w.set_parent(group, Some(other)))
        .map_err(text)?;
    let found = sim.world().changed_subtrees(since);
    ensure!(
        found == [group],
        "moving {group}, with no pose, and its children {children:?} gives the changed \
         subtrees {found:?}"
    );
    Ok(())
}

#[test]
fn changed_subtrees_reports_a_pose_taken_off_and_a_group_with_no_pose() {
    every_change(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_changed_subtrees_read_from_the_poses_written_is_refused() {
    refused(
        every_change(Some(Seed::Hier(HierFault::SubtreesFromPoses))),
        "a pose taken off",
    );
}

/// What a consumer holds: each entity's world pose and matrix, as it last read it.
type Mirror = BTreeMap<Entity, (Pose, Option<[[f32; 4]; 4]>)>;

/// Brings a mirror up to the world from the changed subtrees after `since`. A
/// despawned entity is not reported: a consumer drops what it holds for a handle
/// that is no longer alive.
fn follow(sim: &Sim, since: Revision, mirror: &mut Mirror) {
    let w = sim.world();
    for root in w.changed_subtrees(since) {
        for e in std::iter::once(root).chain(w.descendants(root)) {
            match w.get::<WorldPose>(e) {
                Some(p) => mirror.insert(e, (p.0, w.get::<WorldMatrix>(e).map(|m| m.0))),
                None => mirror.remove(&e),
            };
        }
    }
    mirror.retain(|e, _| w.alive(*e));
}

fn mirrored(seed: Option<Seed>, steps: u32) -> Check {
    let mut sim = empty(seed)?;
    sim.hold_confirmation();
    let (mut roll, mut mirror) = (Roll(0x0b5e), Mirror::new());
    let mut checkpoint = sim.checkpoint();
    for step in 0..steps {
        let since = sim.world().revision();
        let alive = entities(&sim);
        let pick = |roll: &mut Roll| alive.get(roll.below(alive.len().max(1))).copied();
        match roll.below(12) {
            0 | 1 if alive.len() < 48 => {
                let posed = roll.below(4) != 0;
                let p = a_pose(&mut roll);
                sim.edit(|w| match posed {
                    true => w.spawn((Transform(p), Node(step))),
                    false => w.spawn(Node(step)),
                });
            }
            2 => {
                let Some(e) = pick(&mut roll) else { continue };
                sim.edit(|w| w.despawn(e));
            }
            3 => {
                let Some(e) = pick(&mut roll) else { continue };
                sim.edit(|w| w.remove::<Transform>(e));
            }
            4 | 5 => {
                let Some(e) = pick(&mut roll) else { continue };
                let p = a_pose(&mut roll);
                sim.edit(|w| w.insert(e, Transform(p)));
            }
            6 if step % 50 == 0 => sim.restore(&checkpoint).map_err(text)?,
            6 => checkpoint = sim.checkpoint(),
            7 => sim.rebuild_derived(),
            _ => {
                let (Some(child), parent) = (pick(&mut roll), pick(&mut roll)) else {
                    continue;
                };
                let parent = parent.filter(|_| roll.below(5) != 0);
                let keep = roll.below(2) == 0;
                sim.edit(|w| match keep {
                    true => drop(w.set_parent_keep_world(child, parent)),
                    false => drop(w.set_parent(child, parent)),
                });
            }
        }
        follow(&sim, since, &mut mirror);
        let w = sim.world();
        let mut world = Mirror::new();
        for e in entities(&sim) {
            if let Some(p) = w.get::<WorldPose>(e) {
                world.insert(e, (p.0, w.get::<WorldMatrix>(e).map(|m| m.0)));
            }
        }
        if mirror != world {
            let keys = mirror.keys().chain(world.keys());
            let unlike = keys.copied().find(|e| mirror.get(e) != world.get(e));
            let pose = |m: &Mirror| unlike.and_then(|e| m.get(&e)).map(|v| v.0);
            return Err(format!(
                "step {step}: the mirror differs from the world at {unlike:?}: {:?} in the \
                 mirror, {:?} in the world",
                pose(&mirror),
                pose(&world)
            ));
        }
    }
    Ok(())
}

#[test]
fn a_mirror_kept_from_the_changed_subtrees_is_exact_through_two_thousand_operations() {
    mirrored(None, 2_000).unwrap();
}

#[test]
#[ignore = "the wide run, hourly"]
fn wide_a_mirror_kept_from_the_changed_subtrees_is_exact_through_ten_thousand_operations() {
    mirrored(None, 10_000).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_mirror_kept_from_the_poses_written_is_refused() {
    refused(
        mirrored(Some(Seed::Hier(HierFault::SubtreesFromPoses)), 2_000),
        "the mirror differs from the world",
    );
}
