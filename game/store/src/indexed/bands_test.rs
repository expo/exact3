//! An arrival copies only index bands in which it has a key.
use super::Indexed;

fn arriving(n: u32, partition: fn(&u32) -> u64) -> u64 {
    let mut rows = Indexed::partitioned(partition);
    let initial: Vec<_> = (0..n).collect();
    let arrive = |rows: &mut Indexed<u32, u32>, keys: &[u32]| {
        rows.prepare();
        let mut slots = Vec::new();
        rows.locate_arrivals(keys.len(), keys.iter(), |k, slot, existed, _, _| {
            assert!(!existed);
            slots.push((slot, *k));
        });
        assert!(rows.get(keys.last().unwrap()).is_none());
        for (slot, k) in slots {
            rows.publish_insert(slot, k);
        }
        rows.publish();
        rows.settle();
        rows.take_replayed()
    };
    arrive(&mut rows, &initial);
    let arrivals: Vec<_> = (n..n + 32).collect();
    let replayed = arrive(&mut rows, &arrivals);
    assert!(rows
        .iter()
        .map(|(k, v)| (*k, *v))
        .eq((0..n + 32).map(|k| (k, k))));
    replayed
}

#[test]
fn dense_arrivals_leave_other_bands_in_place() {
    for n in [128, 1024] {
        let bound = 32;
        assert!(arriving(n, |_| 0) > bound, "one band passed the copy bound");
        assert!(
            arriving(n, |key| u64::from(key / 32)) <= bound,
            "{n} held keys copied untouched bands"
        );
    }
}

#[test]
fn an_abandoned_band_never_publishes_and_order_crosses_empty_bands() {
    let mut rows = Indexed::partitioned(|k: &u32| u64::from(k / 8));
    rows.insert(0, 10);
    rows.insert(32, 42);
    rows.prepare();
    rows.prepare_insert(16);
    assert_eq!(rows.lower_bound(&8), Some((&32, &42)));
    rows.settle();
    rows.prepare();
    let slot = rows.prepare_insert(24);
    rows.publish_insert(slot, 34);
    rows.publish();
    rows.settle();
    assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [0, 24, 32]);
    assert_eq!(rows.lower_bound(&16), Some((&24, &34)));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    SkipRetirement,
    SwapAbandoned,
}

fn compare_commits(fault: Fault) -> Result<(), &'static str> {
    use std::collections::BTreeMap;
    let mut index = Indexed::partitioned(|key: &u32| u64::from(key / 32));
    let mut reference = BTreeMap::new();
    let check = |index: &Indexed<u32, u32>, reference: &BTreeMap<_, _>, name| {
        if index.len() == reference.len()
            && index.iter().eq(reference.iter())
            && (0..=131).all(|key| index.lower_bound(&key) == reference.range(key..).next())
        {
            Ok(())
        } else {
            Err(name)
        }
    };

    for key in [2, 19, 130] {
        index.insert(key, key + 1);
        index.settle();
        reference.insert(key, key + 1);
        check(&index, &reference, "initial sparse insertion")?;
    }

    let arrivals: Vec<_> = (28..96).collect();
    let mut slots = Vec::new();
    index.prepare();
    index.locate_arrivals(
        arrivals.len(),
        arrivals.iter(),
        |key, slot, exists, _, _| {
            assert!(!exists);
            slots.push((slot, *key));
        },
    );
    let transient = index.prepare_remove(&53).unwrap();
    let distant = (fault != Fault::SkipRetirement).then(|| index.prepare_remove(&130).unwrap());
    for (slot, key) in slots {
        index.publish_insert(slot, key + 1);
        reference.insert(key, key + 1);
    }
    index.publish_remove(transient);
    if let Some(slot) = distant {
        index.publish_remove(slot);
    }
    reference.remove(&53);
    reference.remove(&130);
    index.publish();
    index.settle();
    check(&index, &reference, "boundary arrival and retirements")?;

    index.insert(97, 98);
    index.settle();
    reference.insert(97, 98);
    check(
        &index,
        &reference,
        "first sparse insertion after dense arrival",
    )?;

    index.prepare();
    index.prepare_remove(&2).unwrap();
    let abandoned = index.epoch;
    check(&index, &reference, "unpublished preparation")?;
    index.prepare();
    let slot = index.prepare_insert(101);
    index.publish_insert(slot, 102);
    if fault == Fault::SwapAbandoned {
        index.index.commit(abandoned);
    }
    index.publish();
    index.settle();
    reference.insert(101, 102);
    check(&index, &reference, "commit following abandonment")
}

#[test]
fn every_banded_commit_matches_individual_ordered_edits() {
    assert_eq!(compare_commits(Fault::None), Ok(()));
}

#[test]
fn the_ordered_reference_refuses_dropped_and_abandoned_edits() {
    assert_eq!(
        compare_commits(Fault::SkipRetirement),
        Err("boundary arrival and retirements")
    );
    assert_eq!(
        compare_commits(Fault::SwapAbandoned),
        Err("commit following abandonment")
    );
}
