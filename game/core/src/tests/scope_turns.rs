//! A call has one turn in a history; validation precedes publication.
use super::Run;
use super::*;
use crate::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Member(u32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown(u32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Other(u32);
#[derive(Clone, Debug, PartialEq)]
struct Ring(Track<f32>);
#[derive(Clone, Copy, Default, Data)]
struct Plan {
    calls: u32,
    skip: u32,
    mode: u32,
}
components! { saved: [Member], resources: [Plan], looks: [Shown, Other], tracks: [Ring(0)], }
struct Scene;
impl Game for Scene {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, calls: &u32) {
        w.insert_resource(Plan {
            calls: *calls,
            ..Plan::default()
        });
        for i in 0..*calls + 1 {
            w.spawn(Member(i));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let plan = *w.resource::<Plan>();
        if plan.mode == 4 {
            p.global(|out| {
                w.query::<&Member>().for_each_entity(|e, member| {
                    out.instance(&e.index).look(Shown(member.0));
                })
            });
            return;
        }
        for i in plan.skip..plan.calls {
            if plan.mode == 1 {
                p.global(|_| {});
            } else if plan.mode == 2 {
                p.each::<Member>(w, |_, _, _| {});
            } else {
                one(w, p, i);
            }
        }
        assert_ne!(plan.mode, 3, "abort before publication");
    }
}
fn one(w: &Read, p: &mut Present, i: u32) {
    p.global(|out| {
        let value = w.require::<Member>(entity(i)).0;
        out.instance(&i).look(Shown(value)).look(Ring(Track {
            value: 0.0,
            target: 1.0,
            start: Tick(0),
            phase: Phase::ZERO,
            ticks: 100 + value,
            curve: Curve::Linear,
        }));
        out.instance(&i).look(Other(value));
    });
}
fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}
fn new(calls: u32) -> Sim {
    let mut sim = Sim::new::<Scene>(calls, 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    sim
}
fn refused(mode: u32, calls: u32, skip: u32, seed: u8) -> bool {
    let mut sim = new(3);
    #[cfg(debug_assertions)]
    {
        sim.scopes.sequence_seed = seed;
    }
    let _ = seed;
    sim.edit(|w| {
        *w.resource_mut::<Plan>() = Plan { calls, skip, mode };
        w.require_mut::<Member>(entity(1)).0 = 900;
        w.teleport(entity(1));
    });
    let before = sim.looks().clone();
    let breaks = sim.world.breaks.borrow().clone();
    let until = sim.looks_until();
    let result = catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default())));
    let Some(error) = result.err() else {
        return false;
    };
    let message = error
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| error.downcast_ref::<&str>().copied())
        .unwrap();
    if !message.contains("scope sequence differs") {
        return false;
    }
    for fix in [
        "call every scope in every present, in one order",
        "put the condition inside the scope",
        "for a scope per entity use `each`",
    ] {
        assert!(message.contains(fix), "{message}");
    }
    assert!(message.contains("scope_turns.rs"), "{message}");
    let atomic = sim.looks().first_unlike(&before).is_none()
        && *sim.world.breaks.borrow() == breaks
        && sim.looks_until() == until;
    if !atomic {
        return false;
    }
    sim.edit(|w| {
        *w.resource_mut::<Plan>() = Plan {
            calls: 3,
            ..Plan::default()
        }
    });
    assert_eq!(sim.present(&Settings::default()).scopes_rerun, 3);
    assert_eq!(sim.looks_until(), Some(Tick(1000)));
    assert!(sim.looks().breaks().contains(&entity(1)));
    atomic
}
#[test]
fn a_skipped_helper_call_refuses_before_looks_breaks_or_deadlines_publish() {
    assert!(refused(0, 3, 1, 0));
}
#[test]
fn extra_calls_and_component_changes_are_refused() {
    assert!(refused(0, 4, 0, 0));
    assert!(refused(2, 3, 0, 0));
}
#[cfg(debug_assertions)]
#[test]
fn another_place_at_the_same_turn_is_refused() {
    assert!(refused(1, 3, 0, 0));
}
#[test]
fn a_hundred_presents_keep_independent_rows_and_memos() {
    let mut sim = new(3);
    let mut values = [0, 1, 2];
    for n in 0..100 {
        let i = n % 3;
        values[i] += 1;
        sim.edit(|w| w.require_mut::<Member>(entity(i as u32)).0 = values[i]);
        assert_eq!(sim.present(&Settings::default()).scopes_rerun, 1);
        let mut actual: Vec<_> = sim.looks().instances::<Shown>().map(|(_, v)| v.0).collect();
        actual.sort();
        let mut expected = values;
        expected.sort();
        assert_eq!(actual, expected);
        assert_eq!(sim.present(&Settings::default()).scopes_rerun, 0);
    }
}
#[test]
fn restore_load_open_and_fork_start_the_sequence_again() {
    let mut sim = new(3);
    let saved = sim.save();
    let checkpoint = sim.checkpoint();
    sim.restore(&checkpoint).unwrap();
    let mut loaded = Sim::load::<Scene>(&saved).unwrap();
    let mut opened = checkpoint.open();
    let mut forked = sim
        .fork(ForkBudget {
            ticks: 1,
            bytes: u64::MAX,
        })
        .unwrap();
    for s in [&mut sim, &mut loaded, &mut opened, &mut forked] {
        assert_eq!(s.present(&Settings::default()).scopes_rerun, 3);
        assert_eq!(s.present(&Settings::default()).scopes_rerun, 0);
    }
}

#[cfg(debug_assertions)]
fn group_law(seed: bool) -> bool {
    let mut holds = true;
    for n in [1_000, 8_000] {
        let mut sim = new(n);
        if seed {
            sim.scopes.sequence_seed = 1;
        }
        let before = sim.scopes.group_steps.get();
        assert_eq!(sim.present(&Settings::default()).scopes_rerun, 0);
        let steps = sim.scopes.group_steps.get() - before;
        eprintln!("{n} resting calls, seed {seed}: {steps} probes, bound {n}");
        holds &= steps <= u64::from(n);
    }
    holds
}
#[cfg(debug_assertions)]
fn declaration_law(seed: bool) -> bool {
    let mut holds = true;
    for n in [1_000, 8_000] {
        let mut sim = Sim::new::<Scene>(n - 1, 1, Identity::default()).unwrap();
        sim.edit(|w| w.resource_mut::<Plan>().mode = 4);
        sim.present(&Settings::default());
        sim.scopes.staging[0].declaration_seed = u8::from(seed);
        let before = sim.scopes.staging[0].declaration_steps;
        sim.edit(|w| w.query::<&mut Member>().for_each(|mut m| m.0 += 1));
        sim.present(&Settings::default());
        let steps = sim.scopes.staging[0].declaration_steps - before;
        eprintln!(
            "{n} declarations, seed {seed}: {steps} probes, bound {}",
            n * 32
        );
        holds &= steps <= u64::from(n) * 32;
    }
    holds
}
#[test]
fn repeated_and_reordered_declarations_replace_only_their_own_key() {
    assert!(declarations(0));
}
fn declarations(_seed: u8) -> bool {
    let mut run = Run::new((0, 0));
    #[cfg(debug_assertions)]
    {
        run.declaration_seed = _seed;
    }
    let mut holds = true;
    for (round, n) in [3u32, 83, 84, 83, 3].into_iter().enumerate() {
        run.used = 0;
        run.index = Declarations::default();
        for i in (0..n).map(|i| (i + round as u32) % n) {
            run.instance(&i).look(Shown(i));
        }
        for i in (0..n).rev() {
            run.instance(&i).look(Shown(i + 10));
        }
        holds &= run.used == n as usize && run.index.0.is_some() == (n > 83);
        for (i, row) in run.rows[..run.used].iter().enumerate() {
            let i = (i as u32 + round as u32) % n;
            let mut writer = data::Writer::new();
            i.write(&mut writer);
            holds &= matches!(&row.0.0, Owner::Instance {key, ..} if &**key == writer.as_bytes())
                && row.1.as_any().downcast_ref::<Shown>() == Some(&Shown(i + 10));
        }
    }
    holds
}
#[test]
fn a_restore_can_begin_a_different_sequence() {
    let mut sim = new(3);
    let checkpoint = sim.checkpoint();
    sim.restore(&checkpoint).unwrap();
    sim.edit(|w| w.resource_mut::<Plan>().calls = 2);
    assert_eq!(sim.present(&Settings::default()).scopes_rerun, 2);
    assert_eq!(sim.present(&Settings::default()).scopes_rerun, 0);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_preserved_sequence_after_restore_is_refused() {
    let mut sim = new(3);
    let checkpoint = sim.checkpoint();
    sim.restore(&checkpoint).unwrap();
    sim.scopes.stale = false;
    sim.edit(|w| w.resource_mut::<Plan>().calls = 2);
    assert!(catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_err());
}

#[cfg(debug_assertions)]
#[test]
fn seeded_publication_before_sequence_validation_is_refused() {
    assert!(!refused(0, 2, 0, 3));
}
#[test]
fn an_empty_sequence_refuses_an_added_call() {
    let mut sim = new(0);
    sim.edit(|w| w.resource_mut::<Plan>().calls = 1);
    assert!(catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_err());
    assert!(sim.looks().is_empty());
}

#[cfg(debug_assertions)]
impl Run {
    pub(super) fn seed_instance(&mut self, at: usize) -> usize {
        if self.declaration_seed != 1 {
            return at;
        }
        self.rows
            .iter()
            .position(|(row, _, _)| {
                self.declaration_steps += 1;
                matches!(&row.0, Owner::Instance {scope, key}
                if scope.1 == self.scope.1 && &**key == self.writer.as_bytes())
            })
            .unwrap_or(self.rows.len())
    }
}

#[test]
fn an_unpublished_attempt_fixes_no_sequence() {
    assert!(retry(0));
}
fn retry(_seed: u8) -> bool {
    let mut holds = true;
    for mode in 0..3 {
        let mut sim = Sim::new::<Scene>(2, 1, Identity::default()).unwrap();
        #[cfg(debug_assertions)]
        {
            sim.scopes.sequence_seed = _seed;
        }
        sim.edit(|w| w.resource_mut::<Plan>().mode = 3);
        assert!(catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_err());
        assert!(sim.looks().is_empty());
        sim.edit(|w| {
            *w.resource_mut::<Plan>() = Plan {
                calls: 1,
                skip: 0,
                mode,
            }
        });
        holds &= catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_ok();
    }
    holds
}
#[cfg(debug_assertions)]
fn small_declarations(seed: u8) -> bool {
    let mut sim = new(20_000);
    let mut holds = true;
    for (turn, rerun) in [true, false, true].into_iter().enumerate() {
        for run in sim.scopes.staging.iter_mut() {
            run.declaration_seed = seed;
        }
        if rerun {
            sim.edit(|w| w.query::<&mut Member>().for_each(|mut m| m.0 += 1));
        }
        assert_eq!(
            sim.present(&Settings::default()).scopes_rerun,
            if rerun { 20_000 } else { 0 }
        );
        assert_eq!(sim.looks().len(), 60_000);
        let mut bytes = 0;
        let mut allocations = 0;
        let mut builds = 0;
        for run in sim.scopes.staging.iter() {
            builds += run.index_builds;
            if let Some(index) = &run.index.0 {
                let storage = index.retained_storage();
                bytes += std::mem::size_of_val(&**index) + storage.0;
                allocations += 1 + storage.1;
            }
        }
        eprintln!("small scopes seed={seed} rerun={rerun}: bytes={bytes} allocations={allocations} builds={builds}");
        holds &= bytes == 0 && allocations == 0 && builds == 0;
        if seed != 0 && turn == 2 {
            let total = prepare_tests::staged_bytes(&sim.scopes);
            for run in sim.scopes.staging.iter_mut() {
                run.index = Declarations::default();
            }
            assert_eq!(total - prepare_tests::staged_bytes(&sim.scopes), bytes);
        }
    }
    holds
}
#[cfg(debug_assertions)]
#[test]
fn scope_laws_hold_at_both_sizes() {
    assert!(group_law(false));
    assert!(declaration_law(false));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_scope_failures_are_refused() {
    assert!(!group_law(true));
    assert!(!declaration_law(true));
    assert!(!retry(4));
    assert!(!declarations(3));
    for (mode, calls, skip) in [(0, 3, 1), (0, 4, 0), (1, 3, 0), (2, 3, 0)] {
        assert!(!refused(mode, calls, skip, 2));
    }
}

/// Twenty thousand scopes of three looks, rerun whole, and the seed that gives each
/// an index: nineteen seconds each in a development build, so the hourly check runs
/// this and the gate's unit skips it.
#[cfg(debug_assertions)]
#[test]
fn twenty_thousand_small_scopes_allocate_nothing() {
    assert!(small_declarations(0));
    assert!(!small_declarations(2));
}
