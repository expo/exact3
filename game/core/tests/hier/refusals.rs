//! Reading world poses while writing transforms (LLP 1183.005 P2). A root's
//! `WorldPose` is its `Transform`, so a read of `WorldPose` holds `Transform` too,
//! and each way of reading one while writing the other is refused. Each refusal
//! names the column read and the column held and gives a fix, and the fix, as a
//! game would write it, runs and writes what the refused code meant to.

use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Two trees of ten: roots 0 and 10; 1, 4 and 7 are children of 0.
fn world() -> (Sim, [Entity; 3]) {
    let mut sim = forest(20).unwrap();
    sim.step(1);
    let all = entities(&sim);
    (sim, [all[0], all[10], all[1]])
}

/// The panic of `edit` in a fresh world, or `None` when it ran. A panic out of
/// an edit poisons the simulation, so each runs in its own.
fn refusal(edit: impl FnOnce(&mut World, [Entity; 3])) -> Option<String> {
    let (mut sim, roots) = world();
    let caught = catch_unwind(AssertUnwindSafe(|| sim.edit(|w| edit(w, roots))));
    caught.err().map(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// Runs `edit` in a fresh world and returns each entity's transform after it.
fn after(edit: impl FnOnce(&mut World, [Entity; 3])) -> Vec<(Entity, Pose)> {
    let (mut sim, roots) = world();
    sim.edit(|w| edit(w, roots));
    let mut out = Vec::new();
    let w = sim.world();
    w.query::<&Transform>()
        .for_each_entity(|e, t| out.push((e, t.0)));
    out
}

/// Whether a refusal names both columns, this file's line for each site, and
/// says each phrase; never the advice for two queries where there is one.
fn says(found: &Option<String>, phrases: &[&str], one_query: bool) -> Check {
    let Some(m) = found else {
        return Err("it ran".into());
    };
    ensure!(
        m.contains("`WorldPose`") && m.contains("`Transform`"),
        "it names one column: {m}"
    );
    ensure!(m.contains("refusals.rs:"), "it names no site: {m}");
    for phrase in phrases {
        ensure!(m.contains(phrase), "it does not say {phrase:?}: {m}");
    }
    ensure!(
        !(one_query && m.contains("end the first")),
        "it asks one query to end before itself: {m}"
    );
    Ok(())
}

/// The world pose of `e` with its translation moved one along x.
fn nudged(w: &World, e: Entity) -> Pose {
    let mut p = w.require::<WorldPose>(e).0;
    p.translation.x += 1.0;
    p
}

#[test]
fn one_query_that_reads_world_poses_and_writes_transforms_is_refused() {
    let first = refusal(|w, _| {
        w.query::<(&WorldPose, &mut Transform)>()
            .for_each(|(pose, mut t)| t.0.translation = pose.0.translation);
    });
    let second = refusal(|w, _| {
        w.query::<(&mut Transform, &WorldPose)>()
            .for_each(|(mut t, pose)| t.0.translation = pose.0.translation);
    });
    for found in [&first, &second] {
        println!("one query: {found:?}");
        let phrases = [
            "reads `WorldPose` and writes `Transform`",
            "read `WorldPose` in a query of its own first",
        ];
        says(found, &phrases, true).unwrap();
    }
}

#[test]
fn a_world_pose_filter_on_a_query_that_writes_transforms_is_refused() {
    let found = refusal(|w, _| {
        w.query::<&mut Transform>()
            .with::<WorldPose>()
            .for_each(|mut t| t.0.translation.x += 1.0);
    });
    println!("a with filter: {found:?}");
    let phrases = [
        "a query that reads `WorldPose` and writes `Transform` is refused",
        "then write `Transform` in a second query that does not read `WorldPose`",
    ];
    says(&found, &phrases, true).unwrap();
}

#[test]
fn a_without_world_pose_filter_on_a_query_that_writes_transforms_is_told_it_writes_nothing() {
    let found = refusal(|w, _| {
        w.query::<&mut Transform>()
            .without::<WorldPose>()
            .for_each(|mut t| t.0.translation.x += 1.0);
    });
    println!("a without filter: {found:?}");
    let phrases = [
        "with `.without::<WorldPose>()` is refused",
        "it writes nothing, so remove the query",
    ];
    says(&found, &phrases, true).unwrap();
    assert!(!found.unwrap().contains("in a second query"));
}

#[test]
fn a_world_pose_read_in_a_loop_that_writes_transforms_is_refused() {
    let found = refusal(|w, [a, b, _]| {
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            if e == a {
                t.0.translation = w.require::<WorldPose>(b).0.translation;
            }
        });
    });
    println!("a read in a writing loop: {found:?}");
    let phrases = [
        "`WorldPose` of entity 10v0 cannot be read while `Transform` is written",
        "(the query at",
        "read `WorldPose` before that write begins",
    ];
    says(&found, &phrases, false).unwrap();
}

#[test]
fn a_childs_world_pose_read_in_a_loop_that_writes_transforms_is_refused() {
    let found = refusal(|w, [_, b, child]| {
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            if e == b {
                t.0.translation = w.require::<WorldPose>(child).0.translation;
            }
        });
    });
    println!("a child's world pose in a writing loop: {found:?}");
    let phrases = [
        "`WorldPose` of entity 1v0 cannot be read",
        "read `WorldPose` before that write begins",
    ];
    says(&found, &phrases, false).unwrap();
}

#[test]
fn a_held_world_pose_then_a_write_of_its_transform_is_refused() {
    let found = refusal(|w, [a, ..]| {
        let pose = w.require::<WorldPose>(a);
        w.require_mut::<Transform>(a).0.translation = pose.0.translation;
    });
    println!("a held read: {found:?}");
    let phrases = [
        "`Transform` of entity 0v0 cannot be written while `WorldPose` is read",
        "(the borrow at",
        "`WorldPose` falls back to `Transform`, so its read holds `Transform` too",
        "write after the read ends",
    ];
    says(&found, &phrases, false).unwrap();
}

#[test]
fn a_transform_written_in_a_loop_that_reads_world_poses_is_refused() {
    let found = refusal(|w, [a, b, _]| {
        w.query::<(&Node, &WorldPose)>().for_each_entity(|e, _| {
            if e == a {
                w.require_mut::<Transform>(b).0.translation.x += 1.0;
            }
        });
    });
    println!("a write in a reading loop: {found:?}");
    let phrases = [
        "`Transform` of entity 10v0 cannot be written while `WorldPose` is read",
        "(the query at",
        "write after the read ends",
    ];
    says(&found, &phrases, false).unwrap();
}

#[test]
fn two_queries_that_overlap_through_the_fallback_are_told_to_end_the_first() {
    let found = refusal(|w, _| {
        w.query::<(&mut Transform, &Node)>().for_each(|_| {
            w.query::<&WorldPose>().for_each(|_| {});
        });
    });
    println!("two queries: {found:?}");
    let phrases = [
        "meets another hold of `Transform`",
        "end the first before the second begins",
    ];
    says(&found, &phrases, false).unwrap();
    assert!(!found.unwrap().contains(".without::<"));
}

#[test]
fn a_dense_write_of_transforms_meeting_a_world_pose_query_is_told_to_end_the_first() {
    // The refused form and the advised one make the same edit: one along x on
    // every transform of a node.
    let nested = |filtered: bool| {
        refusal(move |w, _| {
            w.query::<(&mut Transform, &Node)>()
                .for_each_run(|_, (t, _)| {
                    match filtered {
                        true => w.query::<&WorldPose>().without::<Node>().for_each(|_| {}),
                        false => w.query::<&WorldPose>().for_each(|_| {}),
                    }
                    t.iter_mut().for_each(|t| t.0.translation.x += 1.0);
                });
        })
    };
    let phrases = [
        "meets another hold of `Transform`",
        "end the first before the second begins",
    ];
    for found in [nested(false), nested(true)] {
        println!("a dense write: {found:?}");
        says(&found, &phrases, false).unwrap();
        assert!(!found.unwrap().contains(".without::<"));
    }
    // The fix: the read query ended first, then the same dense write.
    let ended = after(|w, _| {
        w.query::<&WorldPose>().for_each(|_| {});
        w.query::<(&mut Transform, &Node)>()
            .for_each_run(|_, (t, _)| t.iter_mut().for_each(|t| t.0.translation.x += 1.0));
    });
    let meant = after(|w, _| {
        for e in entities_of(w) {
            if w.get::<Node>(e).is_some() {
                w.require_mut::<Transform>(e).0.translation.x += 1.0;
            }
        }
    });
    assert_eq!(ended, meant);
    assert_ne!(ended, after(|_, _| {}), "the edit writes");
}

/// A hierarchy read is of the links, a column of their own: a loop that writes
/// transforms, by runs or by rows, lends no page of it, so an entity's parent
/// and a root's children are read inside either.
#[test]
fn a_hierarchy_read_in_a_loop_that_writes_transforms_runs() {
    let (mut sim, [root, _, child]) = world();
    let mut seen = Vec::new();
    sim.edit(|w| {
        w.query::<(&mut Transform, &Node)>()
            .for_each_run(|_, (t, _)| {
                seen.push((w.parent(child), w.children(root).count()));
                t.iter_mut().for_each(|t| t.0.translation.x += 1.0);
            });
        w.query::<&mut Transform>().for_each(|mut t| {
            seen.push((w.parent(child), w.children(root).count()));
            t.0.translation.x += 1.0;
        });
    });
    assert!(seen.len() > 1, "both loops ran");
    assert!(seen.iter().all(|&found| found == (Some(root), 3)));
}

/// Each refusal's fix, written as a game would follow it, runs, and writes the
/// transforms the refused code meant to write.
#[test]
fn each_fix_the_refusals_give_runs_and_writes_what_was_meant() {
    // One query: the world poses in a query of their own first, then the write.
    let read_first = after(|w, _| {
        let mut poses = Vec::new();
        w.query::<&WorldPose>()
            .for_each_entity(|e, p| poses.push((e, p.0.translation)));
        let mut next = poses.into_iter();
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            let (at, translation) = next.next().unwrap();
            assert_eq!(at, e, "both queries walk entity order");
            t.0.translation = translation + Vec3::X;
        });
    });
    let meant = after(|w, _| {
        let all: Vec<Entity> = entities_of(w);
        for e in all {
            let to = w.require::<WorldPose>(e).0.translation + Vec3::X;
            w.require_mut::<Transform>(e).0.translation = to;
        }
    });
    assert_eq!(read_first, meant);
    // A filter on `WorldPose`, dropped: the same rows are written.
    let dropped = after(|w, _| {
        w.query::<&mut Transform>()
            .for_each(|mut t| t.0.translation.x += 1.0);
    });
    let each = after(|w, _| {
        for e in entities_of(w) {
            w.require_mut::<Transform>(e).0.translation.x += 1.0;
        }
    });
    assert_eq!(dropped, each);
    // A read in a writing loop, a root's or a child's: the value read first.
    for read in [1usize, 2] {
        let kept = after(|w, roots| {
            let from = w.require::<WorldPose>(roots[read]).0.translation;
            w.query::<&mut Transform>().for_each_entity(|e, mut t| {
                if e == roots[0] {
                    t.0.translation = from;
                }
            });
        });
        let meant = after(|w, roots| {
            let from = w.require::<WorldPose>(roots[read]).0.translation;
            w.require_mut::<Transform>(roots[0]).0.translation = from;
        });
        assert_eq!(kept, meant);
    }
    // A held read: the value copied out, the borrow ended, then the write.
    let copied = after(|w, [a, ..]| {
        let to = nudged(w, a);
        w.require_mut::<Transform>(a).0 = to;
    });
    let moved = |w: &mut World, a: Entity| {
        let mut t = w.require_mut::<Transform>(a);
        t.0.translation.x += 1.0;
    };
    assert_eq!(copied, after(|w, [a, ..]| moved(w, a)));
    // A write in a reading loop: what it needs kept, written after the loop.
    let later = after(|w, [a, b, _]| {
        let mut seen = false;
        w.query::<(&Node, &WorldPose)>()
            .for_each_entity(|e, _| seen |= e == a);
        if seen {
            w.require_mut::<Transform>(b).0.translation.x += 1.0;
        }
    });
    assert_eq!(later, after(|w, [_, b, _]| moved(w, b)));
}

fn entities_of(w: &World) -> Vec<Entity> {
    let mut all = Vec::new();
    w.query::<&Transform>().for_each_entity(|e, _| all.push(e));
    all
}

/// The check refuses the refusal this replaced, which named `Transform` twice,
/// one query twice, and a fix that does not apply to one query.
#[test]
fn seeded_the_refusal_that_named_neither_world_pose_nor_a_fix_is_refused() {
    let old = "`Transform` is read by the query at core/tests/hier/refusals.rs:1, and the \
               query at core/tests/hier/refusals.rs:1 can match the same entities: end the \
               first, or add `.without::<…>()` so the two cannot overlap";
    let phrases = ["reads `WorldPose` and writes `Transform`"];
    refused(says(&Some(old.into()), &phrases, true), "names one column");
    let named = old.replace("`Transform` is", "`Transform` for `WorldPose` is");
    refused(says(&Some(named), &phrases, true), "does not say");
    let both = format!("{old}; it reads `WorldPose` and writes `Transform`");
    refused(says(&Some(both), &phrases, true), "end before itself");
}
