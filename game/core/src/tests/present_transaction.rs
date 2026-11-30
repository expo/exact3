//! A failed present leaves every renderer observable at the last complete present.
use crate::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct A;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct B;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Value(u32);
#[derive(Clone, Copy, Default, Data)]
struct Plan {
    phase: u32,
    failure: u8,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen(u32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Other(u32);
components! { saved: [A, B, Value], resources: [Plan], looks: [Seen, Other], }
fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}
struct Scene<const INSTANCE: bool, const REVERSE: bool>;
impl<const I: bool, const R: bool> Game for Scene<I, R> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Plan::default());
        for _ in 0..3 {
            w.spawn((A, B, Value(0)));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        scene::<I, R, false, false>(w, p, settings);
    }
}
fn scene<const I: bool, const R: bool, const OMIT: bool, const CATCH: bool>(
    w: &Read,
    p: &mut Present,
    _: &Settings,
) {
    let a = |p: &mut Present| {
        p.each::<A>(w, |e, _, out| {
            if OMIT {
                return;
            }
            let plan = *w.resource::<Plan>();
            if plan.phase == 0 || plan.failure != 0 {
                let value = Seen(w.require::<Value>(e).0);
                if I {
                    out.instance("key").look(value);
                } else {
                    out.look(value);
                }
            }
        });
    };
    let b = |p: &mut Present| {
        let mut run = || {
            p.each::<B>(w, |e, _, out| {
                let plan = *w.resource::<Plan>();
                if e.index == 1 && (plan.failure == 1 || plan.failure == 2) {
                    panic!("scope failure");
                }
                if plan.phase != 0 && (plan.failure == 0 || plan.failure == 3) {
                    let value = Seen(w.require::<Value>(e).0);
                    if I {
                        out.instance("key").look(value);
                    } else {
                        out.look(value);
                    }
                }
            })
        };
        if CATCH {
            let _ = catch_unwind(AssertUnwindSafe(run));
        } else {
            run();
        }
    };
    if R {
        b(p);
        a(p);
    } else {
        a(p);
        b(p);
    }
}
fn whole(sim: &mut Sim, full: bool) {
    let report = sim.present(&Settings {
        dark: full,
        ..Settings::default()
    });
    assert!(
        !report.outside_changed,
        "the incremental case remains incremental"
    );
}
fn atomic<const I: bool>(failure: u8, full: bool, fault: Option<PresentFault>) -> bool {
    let mut sim = Sim::new::<Scene<I, false>>((), 1, Identity::default()).unwrap();
    let mut clean = Sim::new::<Scene<I, false>>((), 1, Identity::default()).unwrap();
    for s in [&mut sim, &mut clean] {
        s.present(&Settings::default());
        s.edit(|w| {
            w.query::<&mut Value>().for_each(|mut v| v.0 = 1);
            w.teleport(entity(0));
        });
    }
    let before = sim.looks.clone();
    let pending = sim.world.breaks.borrow().clone();
    #[cfg(debug_assertions)]
    if let Some(fault) = fault {
        sim.inject_present(fault);
    }
    let _ = fault;
    sim.edit(|w| {
        *w.resource_mut::<Plan>() = Plan { phase: 1, failure };
    });
    if failure == 1 {
        sim.calls.present = scene::<I, false, false, true>;
    }
    let refused = catch_unwind(AssertUnwindSafe(|| whole(&mut sim, full)));
    let unchanged = sim.looks.first_unlike(&before).is_none()
        && *sim.world.breaks.borrow() == pending
        && sim.scopes.unfinished;
    if failure != 1 {
        assert!(refused.is_err());
    }
    sim.edit(|w| *w.resource_mut::<Plan>() = Plan::default());
    whole(&mut sim, full);
    whole(&mut clean, full);
    unchanged
        && sim.looks.first_unlike(&clean.looks).is_none()
        && sim.looks.breaks().contains(&entity(0))
}
#[test]
fn failed_presents_publish_nothing_before_retry() {
    for full in [false, true] {
        for failure in [1, 2, 3] {
            assert!(
                atomic::<false>(failure, full, None),
                "entity failure={failure} full={full}"
            );
            assert!(
                atomic::<true>(failure, full, None),
                "instance failure={failure} full={full}"
            );
        }
    }
}
fn handoff<const I: bool, const R: bool>(
    route: u8,
    full: bool,
    fault: Option<PresentFault>,
) -> bool {
    let mut sim = Sim::new::<Scene<I, R>>((), 1, Identity::default()).unwrap();
    if route == 2 {
        sim.edit(|w| {
            for i in 0..3 {
                w.remove::<B>(entity(i));
            }
        });
    }
    sim.present(&Settings::default());
    #[cfg(debug_assertions)]
    if let Some(fault) = fault {
        sim.inject_present(fault);
    }
    let _ = fault;
    sim.edit(|w| {
        *w.resource_mut::<Plan>() = Plan {
            phase: 1,
            failure: 0,
        };
        for i in 0..3 {
            match route {
                2 => {
                    w.remove::<A>(entity(i));
                    w.insert(entity(i), B);
                    w.require_mut::<Value>(entity(i)).0 = 1;
                }
                3 => {
                    w.despawn(entity(i));
                    let e = w.spawn((B, Value(1)));
                    assert_eq!(e.index, i);
                }
                _ => {
                    w.require_mut::<Value>(entity(i)).0 = 1;
                }
            }
        }
    });
    if route == 1 {
        sim.calls.present = scene::<I, R, true, false>;
    }
    if catch_unwind(AssertUnwindSafe(|| whole(&mut sim, full))).is_err() {
        return false;
    }
    let valid = if I {
        sim.looks.instances::<Seen>().count() == 3
            && sim.looks.instances::<Seen>().all(|(_, v)| *v == Seen(1))
    } else {
        (0..3).all(|i| {
            sim.looks.get::<Seen>(Entity {
                index: i,
                generation: u32::from(route == 3),
            }) == Some(&Seen(1))
        })
    };
    valid && sim.looks.len() == 3 && sim.present_all(&Settings::default()).is_ok()
}
#[test]
fn handoffs_use_the_completed_set_in_both_orders() {
    for full in [false, true] {
        for route in 0..4 {
            assert!(
                handoff::<false, false>(route, full, None),
                "entity A,B route={route} full={full}"
            );
            assert!(
                handoff::<false, true>(route, full, None),
                "entity B,A route={route} full={full}"
            );
            assert!(
                handoff::<true, false>(route, full, None),
                "instance A,B route={route} full={full}"
            );
            assert!(
                handoff::<true, true>(route, full, None),
                "instance B,A route={route} full={full}"
            );
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_early_publication_is_refused() {
    for full in [false, true] {
        for failure in [1, 2, 3] {
            assert!(!atomic::<false>(
                failure,
                full,
                Some(PresentFault::PublishEarly)
            ));
            assert!(!atomic::<true>(
                failure,
                full,
                Some(PresentFault::PublishEarly)
            ));
        }
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_early_judgment_is_refused() {
    for full in [false, true] {
        for route in 0..4 {
            // A reused entity has a new row key; its instance still tests the shared key.
            if route != 3 {
                assert!(!handoff::<false, true>(
                    route,
                    full,
                    Some(PresentFault::JudgeEarly)
                ));
            }
            assert!(!handoff::<true, true>(
                route,
                full,
                Some(PresentFault::JudgeEarly)
            ));
        }
    }
}

struct Conflict<const INSTANCE: bool, const MIXED: bool>;
impl<const I: bool, const M: bool> Game for Conflict<I, M> {
    type Args = ();
    fn registration() -> Registration {
        Scene::<I, false>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        Scene::<I, false>::setup(w, &());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<A>(w, |_, _, out| {
            if I {
                out.instance("key").look(Seen(0));
            } else {
                out.look(Seen(0));
            }
        });
        p.each::<B>(w, |e, _, out| {
            if w.require::<Value>(e).0 == 0 {
                return;
            }
            if I {
                if M {
                    out.instance("key").look(Other(1));
                } else {
                    out.instance("key").look(Seen(1));
                }
            } else {
                out.look(Seen(1));
            }
        });
    }
}
fn conflict<const I: bool, const M: bool>(full: bool, seed: bool) -> bool {
    let mut sim = Sim::new::<Conflict<I, M>>((), 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    let before = sim.looks.clone();
    sim.edit(|w| w.query::<&mut Value>().for_each(|mut v| v.0 = 1));
    #[cfg(debug_assertions)]
    if seed {
        sim.inject_present(PresentFault::AllowDuplicate);
    }
    let _ = seed;
    let result = catch_unwind(AssertUnwindSafe(|| whole(&mut sim, full)));
    if let Err(error) = result {
        let message = error.downcast_ref::<String>().unwrap();
        assert!(
            message.contains("scopes")
                && message.contains("owner")
                && message.contains("look")
                && message.contains("declare it in one scope")
        );
        return sim.looks.first_unlike(&before).is_none();
    }
    false
}
#[test]
fn running_and_sleeping_conflicts_are_refused_including_mixed_instance_types() {
    for full in [false, true] {
        assert!(conflict::<false, false>(full, false));
        assert!(conflict::<true, false>(full, false));
        assert!(conflict::<true, true>(full, false));
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_conflicts_follow_the_same_acceptance() {
    for full in [false, true] {
        assert!(!conflict::<false, false>(full, true));
        assert!(!conflict::<true, false>(full, true));
        assert!(!conflict::<true, true>(full, true));
    }
}

struct Depart;
impl Game for Depart {
    type Args = ();
    fn registration() -> Registration {
        Scene::<false, false>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((A, Value(0)));
        w.spawn((B, Value(0)));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<A>(w, |e, _, out| {
            if w.require::<Value>(e).0 == 0 {
                out.look(Seen(0));
            }
        });
        p.each::<B>(w, |e, _, out| {
            out.look(Seen(w.require::<Value>(e).0));
        });
    }
}
#[test]
fn deferred_removals_keep_the_declared_change_order() {
    let mut sim = Sim::new::<Depart>((), 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    let since = sim.looks.serial();
    sim.edit(|w| w.query::<&mut Value>().for_each(|mut v| v.0 = 1));
    sim.present(&Settings::default());
    let changes: Vec<_> = sim
        .looks
        .changes(since)
        .map(|c| (c.owner().clone(), c.change()))
        .collect();
    assert_eq!(
        changes,
        [
            (Owner::Entity(entity(0)), Change::Removed),
            (Owner::Entity(entity(1)), Change::Changed)
        ]
    );
    assert!(sim.present_all(&Settings::default()).is_ok());
}

#[cfg(debug_assertions)]
fn proof_storage(seed: bool) {
    let mut sim = Sim::new::<Scene<false, false>>((), 1, Identity::default()).unwrap();
    for n in [0, 1, 2] {
        sim.edit(|w| w.query::<&mut Value>().for_each(|mut v| v.0 = n));
        sim.present_all(&Settings::default()).unwrap();
    }
    sim.edit(|w| {
        w.remove::<A>(entity(1));
        w.remove::<B>(entity(1));
    });
    sim.present_all(&Settings::default()).unwrap();
    if seed {
        sim.inject_present(PresentFault::RepackProof);
    }
    for _ in 0..2 {
        sim.edit(|w| {
            w.spawn((A, B, Value(4)));
        });
        sim.present_all(&Settings::default()).unwrap();
    }
}
#[cfg(debug_assertions)]
#[test]
fn proof_preserves_storage_through_remove_reuse_and_insert() {
    proof_storage(false);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_proof_repacking_is_refused_before_execution() {
    assert!(catch_unwind(|| proof_storage(true)).is_err());
}

#[test]
fn restored_instance_ownership_refuses_a_second_scope_before_publication() {
    let mut sim = Sim::new::<Scene<true, false>>((), 1, Identity::default()).unwrap();
    sim.hold_confirmation();
    sim.present(&Settings::default());
    let first = sim.checkpoint();
    let transfer = |w: &mut World| {
        *w.resource_mut::<Plan>() = Plan {
            phase: 1,
            failure: 0,
        };
        w.query::<&mut Value>().for_each(|mut v| v.0 = 1);
    };
    sim.edit(transfer);
    whole(&mut sim, false);
    assert!(sim.looks.instances::<Seen>().all(|(_, v)| *v == Seen(1)));
    sim.restore(&first).unwrap();
    whole(&mut sim, false);
    assert_eq!(sim.looks.instances::<Seen>().count(), 3);
    assert!(sim.looks.instances::<Seen>().all(|(_, v)| *v == Seen(0)));
    let before = sim.looks.clone();
    sim.edit(|w| {
        *w.resource_mut::<Plan>() = Plan {
            phase: 1,
            failure: 3,
        }
    });
    let refusal = catch_unwind(AssertUnwindSafe(|| whole(&mut sim, false))).unwrap_err();
    assert!(refusal
        .downcast_ref::<String>()
        .unwrap()
        .contains("declare it in one scope"));
    assert!(sim.looks.first_unlike(&before).is_none());
    assert_eq!(sim.looks.serial(), before.serial());
    sim.edit(transfer);
    whole(&mut sim, false);
    assert_eq!(sim.looks.instances::<Seen>().count(), 3);
    assert!(sim.looks.instances::<Seen>().all(|(_, v)| *v == Seen(1)));
}
