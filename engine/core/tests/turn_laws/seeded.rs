//! Each turn law refuses the defect it guards, seeded in the core (LLP 1190 C5.1): generated
//! turns run on sessions whose repair is removed, and the law that guards it fails first,
//! on the clause the repair keeps.
use crate as engine;
#[path = "generator.rs"]
mod generator;

use crate::{
    layout_seam::{tests::MockDriver, LayoutDriver},
    splices::PendingSplices,
    CoreSession,
};
use alloc::{boxed::Box, string::String, vec::Vec};

/// The first failure of generated turns with `seed`: its law, step and what it found.
fn first(seed: fn(&mut CoreSession)) -> Option<(&'static str, usize, String)> {
    let prepare = |s: &mut CoreSession| {
        s.set_layout_factory(Some(|| {
            Box::new(MockDriver::default()) as Box<dyn LayoutDriver>
        }));
        seed(s);
    };
    let arm: fn(&mut CoreSession) = |s| s.seeds.refuse_binding_index = true;
    let found = (0..16).find_map(|k| generator::run(k, 120, &prepare, Some(arm)).err());
    found.map(|f| (f.law, f.step, f.detail))
}

/// The first failure of generated splice lists on a seeded coalescer, for each of 256 seeds.
fn splices(seed: fn(&mut PendingSplices)) -> Vec<(&'static str, String)> {
    let found = (0..256).filter_map(|k| generator::splices(k, 24, &seed).err());
    found.map(|f| (f.law, f.detail)).collect()
}

#[test]
fn each_turn_law_refuses_its_seeded_defect() {
    assert_eq!(first(|_| {}), None, "no law fails unseeded");
    use generator::Step::{Delete, Insert, Take};
    let mock = |s: &mut CoreSession| {
        s.set_layout_factory(Some(|| {
            Box::new(MockDriver::default()) as Box<dyn LayoutDriver>
        }))
    };
    let cancelled = generator::script(&[Insert(0), Delete(0), Take], &mock);
    assert!(cancelled.is_ok(), "edits that cancel leave nothing to take");
    type Seed = (&'static str, &'static str, fn(&mut CoreSession));
    let seeds: [Seed; 14] = [
        ("1190/binding-lifetime", "holders", |s| {
            s.seeds.keep_bindings = true
        }),
        ("1190/binding-lifetime", "holders", |s| {
            s.seeds.retain_once = true
        }),
        ("1190/binding-lifetime", "holders", |s| {
            s.seeds.release_first = true
        }),
        ("1190/binding-lifetime", "the index holds", |s| {
            s.seeds.keep_index = true
        }),
        ("1190/binding-lifetime", "Define(", |s| {
            s.seeds.bind_dead = true
        }),
        ("1190/binding-lifetime", "a new cell is", |s| {
            s.seeds.define_first = true
        }),
        ("1190/binding-lifetime", "RemoveRetain(", |s| {
            s.seeds.retain_staged = true
        }),
        ("1190/quiet-head", "every record and order as it was", |s| {
            s.seeds.advance_quiet = true
        }),
        ("1190/quiet-head", "every record and order as it was", |s| {
            s.seeds.splices_change = true
        }),
        ("1190/quiet-head", "what a host is shown", |s| {
            s.seeds.paint_blind = true
        }),
        ("1190/quiet-head", "Clip(", |s| s.seeds.clip_blind = true),
        ("1190/quiet-head", "at the head", |s| {
            s.seeds.take = crate::TakeSeed::Unwritten
        }),
        ("1190/quiet-head", "a take at head", |s| {
            s.seeds.take = crate::TakeSeed::Dropped
        }),
        ("1190/mount-container", "Mount(", |s| {
            s.seeds.any_mount = true
        }),
    ];
    for (law, clause, seed) in seeds {
        let found = first(seed);
        let met = found
            .as_ref()
            .is_some_and(|f| f.0 == law && f.2.contains(clause));
        assert!(met, "{law} {clause}: {found:?}");
    }
    // A list taken at its own head is refused on its first call and on the base it returns.
    let replays = splices(|p| p.replays = true);
    for clause in ["is taken", "taken again on its output"] {
        let met = replays
            .iter()
            .any(|f| f.0 == "1190/splice-replay" && f.1.contains(clause));
        assert!(met, "{clause}: {replays:?}");
    }
    // A refusal names its cause.
    let misnamed = splices(|p| p.misnames = true);
    assert!(misnamed
        .iter()
        .any(|f| f.1.contains("is refused InvalidPlan")));
}
