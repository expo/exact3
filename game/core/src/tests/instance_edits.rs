//! Publication work for arriving and retained instance looks.
use crate::*;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Value(u64);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Changed(u64);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept;
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Force(u8);
components! { saved: [Value], resources: [Force], looks: [Changed, Kept], }
struct Instances;
impl Game for Instances {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, n: &u32) {
        w.insert_resource(Force(0));
        for _ in 0..*n {
            w.spawn(Value(0));
        }
    }
    fn tick(w: &mut World, _: &Input, _: &u32) {
        w.query::<&mut Value>().for_each(|mut v| v.0 += 1);
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.looks.repeat_instance_edits = w.resource::<Force>().0 == 1;
        p.looks.rejudge_retained = w.resource::<Force>().0 == 2;
        p.looks.rewrite_equal = w.resource::<Force>().0 == 3;
        p.each::<Value>(w, |_, value, out| {
            out.instance("piece").look(Changed(value.0)).look(Kept);
        });
    }
}
fn work(n: u32, seed: u8) -> PresentWork {
    let mut sim = Sim::new::<Instances>(n, 1, Identity::default()).unwrap();
    sim.present(&Settings::default());
    sim.edit(|w| w.insert_resource(Force(seed)));
    sim.step(1);
    sim.reset_counters();
    let report = sim.present(&Settings::default());
    let work = sim.present_work();
    assert_eq!((report.changed, report.kept), (n.into(), n.into()));
    for (owner, value) in sim.looks().instances::<Changed>() {
        assert_eq!(*value, Changed(1));
        assert_eq!(
            sim.looks().row::<Changed>(owner).unwrap().1,
            Some(&Changed(0))
        );
    }
    println!(
        "N={n} seed={seed}: replayed={} lookups={} judgments={}",
        work.replayed, work.lookups, work.judgments
    );
    work
}
#[test]
fn retained_instance_indexes_have_no_edits_at_eightfold_sizes() {
    for n in [32, 256] {
        assert_eq!(work(n, 0).replayed, 0);
    }
}
#[test]
fn seeded_repeated_ownership_edits_are_refused() {
    for n in [32, 256] {
        assert!(work(n, 1).replayed > 0);
    }
}
#[test]
fn validated_retained_keys_need_no_second_ownership_judgment() {
    for n in [32, 256] {
        assert_eq!(work(n, 0).judgments, 0);
    }
}
#[test]
fn seeded_repeated_retained_judgments_are_refused() {
    for n in [32, 256] {
        assert!(work(n, 2).judgments > 2 * u64::from(n));
    }
}

fn insertion_work(n: u32, mirror: bool) -> u64 {
    let mut sim = Sim::new::<Instances>(n, 1, Identity::default()).unwrap();
    sim.edit(|w| w.insert_resource(Force(u8::from(mirror))));
    let report = sim.present(&Settings::default());
    assert_eq!(report.added, 2 * u64::from(n));
    sim.present_work().replayed
}

#[test]
fn arriving_instances_index_each_row_once() {
    for n in [32, 256] {
        let bound = 2 * u64::from(n);
        assert_eq!(insertion_work(n, false), bound);
        assert!(insertion_work(n, true) > bound);
    }
}

#[test]
fn ordering_visits_no_key_of_a_scope_that_keeps_its_rows() {
    for n in [32, 256] {
        for repeat in [false, true] {
            let mut sim = Sim::new::<Instances>(n, 1, Identity::default()).unwrap();
            sim.present(&Settings::default());
            sim.edit(|w| w.insert_resource(Force(if repeat { 2 } else { 0 })));
            sim.step(1);
            sim.scopes.ordering_reads.set(0);
            sim.present(&Settings::default());
            let reads = sim.scopes.ordering_reads.get();
            assert_eq!(
                reads > 0,
                repeat,
                "{n} retained owners: {reads} ordering reads"
            );
        }
    }
}

fn arrival_lookup_law(sizes: [u32; 2], old_per_new: u32) {
    for n in sizes {
        for repeat in [false, true] {
            let mut sim = Sim::new::<Instances>(n * old_per_new, 1, Identity::default()).unwrap();
            sim.present(&Settings::default());
            sim.edit(|w| {
                for _ in 0..n {
                    w.spawn(Value(1));
                }
            });
            if repeat {
                sim.inject_present(PresentFault::SecondLookup);
            }
            sim.reset_counters();
            let report = sim.present(&Settings::default());
            assert_eq!(report.added, 2 * u64::from(n));
            let steps = sim.present_work().lookups;
            // Only the first band can contain older entities. Each band lookup
            // also descends the directory once to prepare its arrival.
            let arrivals = 2 * u64::from(n);
            let old = 2 * u64::from(n * old_per_new).min(255);
            let band_searches = 32 * (1 + u64::from(n).div_ceil(256));
            let bound = arrivals + old + band_searches;
            println!("n={n} repeat={repeat} lookups={steps} bound={bound}");
            assert_eq!(
                steps > bound,
                repeat,
                "{n} arriving instances: {steps} lookups for a bound of {bound}"
            );
        }
    }
}

#[test]
fn arriving_rows_are_resolved_in_the_index_merge() {
    arrival_lookup_law([64, 512], 1);
}

#[test]
fn growth_sized_arrivals_share_the_row_walk() {
    arrival_lookup_law([32, 256], 12);
    arrival_lookup_law([32, 256], 18);
}

#[test]
fn equal_retained_rows_cost_no_publication_write() {
    for rows in [32, 256] {
        for rewrite in [true, false] {
            let mut sim = Sim::new::<Instances>(rows / 2, 1, Identity::default()).unwrap();
            sim.present(&Settings::default());
            for changed in [0, rows / 8] {
                sim.edit(|w| {
                    w.insert_resource(Force(if rewrite { 3 } else { 4 }));
                    w.query::<&mut Value>().for_each_entity(|e, mut v| {
                        if e.index < changed {
                            v.0 += 1;
                        }
                    });
                });
                sim.reset_counters();
                let report = sim.present(&Settings::default());
                let counts = sim.counters();
                assert_eq!(counts.look_rows_written(), u64::from(rows));
                assert_eq!(report.changed, u64::from(changed));
                let writes = counts.look_rows_published();
                eprintln!("{rows} staged, {changed} changed, rewrite={rewrite}: {writes} writes");
                assert_eq!(writes == u64::from(changed), !rewrite);
            }
        }
    }
}
