//! Presentation boundary regressions (LLP 1183.000 F1).
use exact_game_core::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn ordered_look_recognizes_its_channel_among_arbitrary_instance_keys() {
    let owner = |key: &[u8]| Owner::Instance {
        scope: (0, 0),
        key: key.into(),
    };
    let bytes = b"\x03\0\0\0hud\xff\xff\xff\xff";
    assert_eq!(owner(bytes).ordered_ordinal("hud"), Some(u32::MAX));
    assert_eq!(owner(bytes).ordered_ordinal("map"), None);
    for n in 0..bytes.len() {
        assert_eq!(owner(&bytes[..n]).ordered_ordinal("hud"), None);
    }
    for i in -8_i32..0 {
        assert_eq!(owner(&i.to_le_bytes()).ordered_ordinal("hud"), None);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct A;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct B;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Value(u32);
#[derive(Clone, Copy, Default, Data)]
struct Amount(u32);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen(u32);
components! { saved: [A, B, Value], resources: [Amount], looks: [Seen], }
fn entity(index: u32) -> Entity {
    Entity {
        index,
        generation: 0,
    }
}
struct Outside<const ROUTE: u8>;
impl<const R: u8> Game for Outside<R> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Amount(0));
        w.spawn((A, Value(0)));
        w.spawn(());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        match R {
            0 => {
                let value = w.resource::<Amount>();
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(value.0));
                });
            }
            1 => {
                let value = w.require::<Value>(entity(0));
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(value.0));
                });
            }
            2 => {
                let pages = w.pages::<Value>();
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(pages.page(0).unwrap().get(0).unwrap().0));
                });
            }
            3 => {
                let mut children = w.children(entity(0));
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(children.by_ref().count() as u32));
                });
            }
            4 => {
                let mut query = w.query::<&Value>();
                let mut rows = query.iter();
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(rows.by_ref().map(|(_, v)| v.0).sum()));
                });
            }
            5 => {
                let value = w.resource::<Amount>().0;
                p.each::<A>(w, |_, _, out| {
                    out.look(Seen(value));
                });
            }
            _ => {
                p.each::<A>(w, |_, _, out| {
                    if w.resource::<Amount>().0 != 0 {
                        out.look(Seen(1));
                    }
                });
            }
        }
    }
}
fn outside<const R: u8>(fault: Option<PresentFault>) -> bool {
    let mut sim = Sim::new::<Outside<R>>((), 1, Identity::default()).unwrap();
    #[cfg(debug_assertions)]
    if let Some(f) = fault {
        sim.inject_present(f);
    }
    let _ = fault;
    sim.present(&Settings::default());
    sim.edit(|w| match R {
        0 | 5 | 6 => w.resource_mut::<Amount>().0 = 1,
        3 => {
            w.set_parent(entity(1), Some(entity(0))).unwrap();
        }
        _ => w.require_mut::<Value>(entity(0)).0 = 1,
    });
    sim.present(&Settings::default());
    sim.looks().get::<Seen>(entity(0)) == Some(&Seen(1))
}
#[test]
fn guards_iterators_and_copied_values_before_scopes_are_dependencies() {
    assert!(outside::<0>(None), "resource guard");
    assert!(outside::<1>(None), "component guard");
    assert!(outside::<2>(None), "pages");
    assert!(outside::<3>(None), "hierarchy iterator");
    assert!(outside::<4>(None), "query iterator");
    assert!(outside::<5>(None), "copied local");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_outside_reads_are_refused() {
    assert!(!outside::<0>(Some(PresentFault::MissResource)));
    assert!(!outside::<1>(Some(PresentFault::MissRow)));
    assert!(!outside::<2>(Some(PresentFault::MissColumn)));
    assert!(!outside::<3>(Some(PresentFault::MissColumn)));
    assert!(!outside::<4>(Some(PresentFault::MissColumn)));
    assert!(!outside::<5>(Some(PresentFault::MissResource)));
}
#[test]
fn a_branch_inside_each_removes_and_adds_its_looks() {
    let mut sim = Sim::new::<Outside<6>>((), 1, Identity::default()).unwrap();
    for n in [0, 1, 0, 1] {
        sim.edit(|w| w.resource_mut::<Amount>().0 = n);
        sim.present(&Settings::default());
        assert_eq!(sim.looks().len(), n as usize);
    }
}
struct Duplicates;
impl Game for Duplicates {
    type Args = ();
    fn registration() -> Registration {
        Outside::<0>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((A, B));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<A>(w, |_, _, out| {
            out.look(Seen(1));
        });
        p.each::<B>(w, |_, _, out| {
            out.look(Seen(2));
        });
    }
}
#[test]
fn two_scopes_cannot_declare_one_entity_look() {
    let mut sim = Sim::new::<Duplicates>((), 1, Identity::default()).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_err());
}
struct Panics<const CATCH: bool>;
impl<const C: bool> Game for Panics<C> {
    type Args = ();
    fn registration() -> Registration {
        Outside::<0>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        Outside::<0>::setup(w, &());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let mut run = || {
            p.each::<A>(w, |_, _, out| {
                assert_ne!(w.resource::<Amount>().0, 0, "scope interrupted");
                out.look(Seen(1));
            })
        };
        if C {
            let _ = catch_unwind(AssertUnwindSafe(run));
        } else {
            run();
        }
    }
}
fn panic_retry<const C: bool>() {
    let mut sim = Sim::new::<Panics<C>>((), 1, Identity::default()).unwrap();
    let _ = catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default())));
    sim.edit(|w| w.resource_mut::<Amount>().0 = 1);
    assert_eq!(sim.present(&Settings::default()).scopes_rerun, 1);
    assert_eq!(sim.looks().get::<Seen>(entity(0)), Some(&Seen(1)));
}
#[test]
fn a_caught_scope_panic_restarts_the_next_present() {
    panic_retry::<true>();
}
#[test]
fn an_escaping_scope_panic_restarts_the_next_present() {
    panic_retry::<false>();
}

#[cfg(debug_assertions)]
fn discovery_counts(seed: bool) {
    for n in [1_000, 8_000] {
        let mut sim = Sim::new::<Outside<1>>((), 1, Identity::default()).unwrap();
        sim.edit(|w| {
            for _ in 1..n {
                w.spawn(Value(0));
            }
        });
        sim.present(&Settings::default());
        if seed {
            sim.inject(Fault::ExcessMarkScan);
        }
        let since = sim.world().revision();
        sim.edit(|w| w.require_mut::<Value>(entity(0)).0 += 1);
        sim.reset_counters();
        assert_eq!(sim.world().marked::<Value>(since).count(), 1);
        let work = sim.counters();
        assert_eq!(work.mark_pages_probed(), ((n + 1u64).div_ceil(512)));
        assert_eq!(work.row_marks_probed(), 1);
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_caught_panic_seed_is_refused() {
    let mut sim = Sim::new::<Panics<true>>((), 1, Identity::default()).unwrap();
    sim.inject_present(PresentFault::CatchClearsAbort);
    sim.present(&Settings::default());
    sim.edit(|w| w.resource_mut::<Amount>().0 = 1);
    assert_ne!(sim.present(&Settings::default()).scopes_rerun, 1);
}
#[cfg(debug_assertions)]
struct Carried;
#[cfg(debug_assertions)]
impl Game for Carried {
    type Args = ();
    fn registration() -> Registration {
        Outside::<0>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        Outside::<0>::setup(w, &());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let carried = std::cell::Cell::new(0);
        p.global(|_| carried.set(w.resource::<Amount>().0));
        p.each::<A>(w, |_, _, out| {
            out.look(Seen(carried.get()));
        });
    }
}
#[cfg(debug_assertions)]
#[test]
fn the_game_setting_proves_every_present_and_refuses_a_carried_cell() {
    let mut sim = Sim::new::<Carried>((), 1, Identity::default()).unwrap();
    let settings = Settings {
        prove_present: true,
        ..Settings::default()
    };
    sim.present(&settings);
    sim.edit(|w| w.resource_mut::<Amount>().0 = 1);
    let refusal = catch_unwind(AssertUnwindSafe(|| sim.present(&settings))).unwrap_err();
    assert!(refusal.downcast_ref::<String>().unwrap().contains("Seen"));
}
#[cfg(debug_assertions)]
#[test]
fn repeated_outside_changes_report_the_read_and_its_fix() {
    let mut sim = Sim::new::<Outside<0>>((), 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    for _ in 0..2 {
        sim.step(1);
        sim.edit(|w| w.resource_mut::<Amount>().0 += 1);
        let report = sim.present(&Settings::default());
        assert!(report.outside_changed);
        assert!(report.outside_read.unwrap().0.ends_with("Amount"));
    }
    let warning = sim
        .warnings()
        .into_iter()
        .find(|w| w.kind == WarningKind::PresentOutside)
        .unwrap();
    assert!(warning
        .text
        .contains("read it inside the scopes that use it"));
}

#[test]
#[ignore = "release measurement of present-level proofs and mark discovery"]
fn proof_and_discovery_readings() {
    for n in [1_000u32, 64_000, 1_000_000] {
        let mut sim = Sim::new::<Outside<1>>((), 1, Identity::default()).unwrap();
        sim.edit(|w| {
            for _ in 1..n {
                w.spawn((A, Value(0)));
            }
        });
        sim.present(&Settings::default());
        let mut times = Vec::new();
        for _ in 0..100 {
            let since = sim.world().revision();
            sim.edit(|w| w.require_mut::<Value>(entity(0)).0 += 1);
            let now = std::time::Instant::now();
            assert_eq!(sim.world().marked::<Value>(since).count(), 1);
            times.push(now.elapsed().as_nanos());
        }
        times.sort_unstable();
        println!(
            "discovery N={n} median={}ns range={}..{}ns pages={} rows=512",
            times[50],
            times[0],
            times[99],
            (u64::from(n) + 1).div_ceil(512)
        );
        if n > 64_000 {
            continue;
        }
        let mut times = Vec::new();
        for _ in 0..30 {
            let now = std::time::Instant::now();
            sim.present_all(&Settings::default()).unwrap();
            times.push(now.elapsed().as_nanos());
        }
        times.sort_unstable();
        println!(
            "proof N={n} median={}ns range={}..{}ns",
            times[15], times[0], times[29]
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn discovery_counts_page_and_row_stamp_probes() {
    discovery_counts(false);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_excess_page_scan_is_refused() {
    assert!(catch_unwind(|| discovery_counts(true)).is_err());
}
#[cfg(debug_assertions)]
#[test]
fn unchanged_outside_reads_keep_rest_and_unread_transforms_constant() {
    for n in [8_000, 64_000] {
        let mut sim = Sim::new::<Outside<5>>((), 1, Identity::default()).unwrap();
        sim.edit(|w| {
            for _ in 1..n {
                w.spawn((A, Transform(math::Pose::IDENTITY)));
            }
        });
        sim.present(&Settings::default());
        for changed in [false, true] {
            if changed {
                sim.edit(|w| {
                    w.query::<&mut Transform>()
                        .for_each(|mut t| t.0.translation.x += 1.0)
                });
            }
            sim.reset_counters();
            let report = sim.present(&Settings::default());
            let work = sim.present_work();
            assert_eq!(report.scopes_rerun, 0);
            assert_eq!(sim.counters().look_rows_written(), 0);
            assert!(work.visited <= 16);
            assert_eq!(work.page_probes + work.row_probes + work.membership, 0);
            println!("outside rest N={n} transforms={changed}: {work:?}");
        }
    }
}

struct Conflicting<const INSTANCE: bool>;
impl<const I: bool> Game for Conflicting<I> {
    type Args = ();
    fn registration() -> Registration {
        Outside::<0>::registration()
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Amount(0));
        w.spawn((A, B, Value(0)));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<A>(w, |e, _, out| {
            let n = w.require::<Value>(e).0;
            if n != 2 {
                if I {
                    out.instance("same").look(Seen(n));
                } else {
                    out.look(Seen(n));
                }
            }
        });
        p.each::<B>(w, |_, _, out| {
            if w.resource::<Amount>().0 != 0 {
                if I {
                    out.instance("same").look(Seen(7));
                } else {
                    out.look(Seen(7));
                }
            }
        });
    }
}
fn duplicate<const I: bool>(full: bool, seed: bool, remove: bool) -> bool {
    let mut sim = Sim::new::<Conflicting<I>>((), 1, Identity::default()).unwrap();
    #[cfg(debug_assertions)]
    if seed {
        sim.inject_present(PresentFault::AllowDuplicate);
    }
    let _ = seed;
    sim.present(&Settings::default());
    sim.edit(|w| w.resource_mut::<Amount>().0 = 1);
    let result = catch_unwind(AssertUnwindSafe(|| {
        if full {
            sim.present_all(&Settings::default()).unwrap();
        } else {
            sim.present(&Settings::default());
        }
    }));
    if let Err(message) = result {
        let message = message.downcast_ref::<String>().unwrap();
        assert!(
            message.contains("declare it in one scope")
                && message.contains("Seen")
                && message.contains("scopes")
        );
        // The conflicting declaration never replaces the first scope's value.
        let value = if I {
            sim.looks().instances::<Seen>().next().unwrap().1
        } else {
            sim.looks().get::<Seen>(entity(0)).unwrap()
        };
        assert_eq!(value, &Seen(0));
        return true;
    }
    sim.edit(|w| w.require_mut::<Value>(entity(0)).0 = if remove { 2 } else { 1 });
    sim.present(&Settings::default());
    false
}
#[test]
fn duplicate_entity_and_instance_looks_are_refused_before_replacement_or_removal() {
    for full in [false, true] {
        for remove in [false, true] {
            assert!(duplicate::<false>(full, false, remove));
            assert!(duplicate::<true>(full, false, remove));
        }
    }
}
#[cfg(debug_assertions)]
#[test]
fn seeded_second_declarers_are_refused_by_the_same_acceptance() {
    for remove in [false, true] {
        assert!(!duplicate::<false>(false, true, remove));
        assert!(!duplicate::<true>(false, true, remove));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Other(u32);
mod additional {
    use super::*;
    components! { looks: [Other], }
}
struct MixedInstance;
impl Game for MixedInstance {
    type Args = ();
    fn registration() -> Registration {
        Outside::<0>::registration().list(additional::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((A, B));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<A>(w, |_, _, out| {
            out.instance("same").look(Seen(0));
        });
        p.each::<B>(w, |_, _, out| {
            out.instance("same").look(Other(0));
        });
    }
}
#[test]
fn an_instance_key_has_one_scope_even_with_different_look_types() {
    let mut sim = Sim::new::<MixedInstance>((), 1, Identity::default()).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| sim.present(&Settings::default()))).is_err());
}
