use super::*;
use exact_store_api::{Operation, StoreRead};
use exact_store_conformance::next::*;

type Observer = Box<dyn Fn(&str)>;

thread_local! {
    static OPEN_OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

pub(crate) fn observe_open(operation: &str) {
    OPEN_OBSERVER.with(|slot| {
        if let Some(observer) = slot.take() {
            observer(operation);
            slot.replace(Some(observer));
        }
    });
}

#[test]
fn next_writer_holds_the_lease_through_web_open() {
    let host = Rc::new(Driver::new(TestHost::default()));
    let path = Path::new("partition");
    host.close(host.open(path, 7).unwrap()).unwrap();
    let before = host.host.counts.get().total();
    let probes = Rc::new(RefCell::new(Vec::new()));
    let observed = probes.clone();
    let contender = Rc::downgrade(&host);
    OPEN_OBSERVER.with(|slot| {
        slot.replace(Some(Box::new(move |operation| {
            let contender = contender.upgrade().unwrap();
            let next = contender.inner.open_next(path).map(|(handle, epoch)| {
                contender.inner.close(handle).unwrap();
                epoch
            });
            let ordinary = contender.inner.open(path, 7).map(|handle| {
                contender.inner.close(handle).unwrap();
            });
            observed
                .borrow_mut()
                .push((operation.to_owned(), next, ordinary));
        })))
    });
    let first = host.inner.open_next(path);
    OPEN_OBSERVER.with(|slot| slot.take());
    let probes = probes.borrow();
    assert!(probes.iter().any(|(op, _, _)| op == "file operation"));
    for (op, next, ordinary) in probes.iter() {
        assert_eq!(
            (next, ordinary),
            (&Err(Refusal::Busy), &Err(Refusal::Busy)),
            "{op}"
        );
    }
    assert_eq!(
        probes
            .iter()
            .filter(|(op, _, _)| op == "file operation")
            .count() as u64,
        host.host.counts.get().total() - before
    );
    let (handle, epoch) = first.unwrap();
    assert_eq!(epoch, 8);
    assert_eq!(host.inner.open_next(path).err(), Some(Refusal::Busy));
    assert_eq!(host.inner.open(path, epoch).err(), Some(Refusal::Busy));
    host.close(handle).unwrap();
    let (handle, next) = host.inner.open_next(path).unwrap();
    assert_eq!(next, epoch + 1);
    host.close(handle).unwrap();
    println!(
        "web open_next held the lease at {} operations",
        probes.len()
    );
}

#[test]
fn open_next_read_refuses_manifests_from_before_a_returned_epoch() {
    let host = Driver::new(TestHost::default());
    for path in [Path::new(""), Path::new("partition")] {
        host.close(host.open(path, 1).unwrap()).unwrap();
        let saved = host.read_manifests(path).unwrap();
        assert_eq!(saved.epoch(), Some(1));
        let (handle, epoch) = host.inner.open_next(path).unwrap();
        assert_eq!(epoch, 2);
        host.close(handle).unwrap();

        let before = host.host.counts.get();
        let result = host.open_next_read(path, saved);
        assert_eq!(
            result.err().map(|failure| failure.refusal),
            Some(Refusal::Superseded {
                requested: 1,
                recorded: 2
            })
        );
        assert_eq!(host.host.counts.get(), before);
        let (handle, epoch) = host
            .open_next_read(path, host.read_manifests(path).unwrap())
            .unwrap();
        assert_eq!(epoch, 3);
        host.close(handle).unwrap();
    }
}

fn image(host: &Driver, path: &Path) -> BTreeMap<FileNumber, Vec<u8>> {
    let mut disk = host.host.dirs.borrow()[path].0.clone();
    disk.present()
        .into_iter()
        .map(|file| {
            let mut bytes = vec![0; disk.len(file).unwrap() as usize];
            disk.read(file, 0, &mut bytes).unwrap();
            (file, bytes)
        })
        .collect()
}

#[test]
fn checked_web_open_reads_before_any_write_and_commits_before_the_epoch() {
    check_initialization_order(Defect::None);
}

#[test]
#[should_panic(expected = "a full initialization keeps the prior epoch: Superseded")]
fn seeded_web_open_publishes_the_epoch_before_initialization() {
    check_initialization_order(Defect::PublishBeforeInitialization);
}

fn check_initialization_order(defect: Defect) {
    use exact_store_api::OpenDecision;

    let host = directory(TestHost::default(), defect);
    let path = Path::new("checked");
    let (mut store, epoch) = host.open_next(path).unwrap();
    write_row(&mut store);
    host.close(store).unwrap();
    let before = image(&host, path);
    let rejected = host
        .open_next_when(path, &mut |store| {
            assert_eq!(store.read(&[1]), Ok(Some(vec![7, 0, 9])));
            OpenDecision::Reject
        })
        .unwrap();
    assert!(rejected.is_none());
    assert_eq!(image(&host, path), before);

    let calls = Cell::new(0);
    let initialize = &mut |store: &dyn StoreRead| {
        calls.set(calls.get() + 1);
        assert_eq!(store.read(b"layout"), Ok(None));
        OpenDecision::Commit(Batch::new([Operation::Put(b"layout".to_vec(), vec![2])]).unwrap())
    };
    host.host.allowance.set(Some(0));
    assert_eq!(
        host.open_next_when(path, initialize).err(),
        Some(Refusal::Full)
    );
    assert_eq!(calls.get(), 1);
    host.host.allowance.set(None);
    let prior = host
        .open(path, epoch)
        .expect("a full initialization keeps the prior epoch");
    assert_eq!(prior.get(b"layout"), Ok(None));
    read_row(&prior);
    host.close(prior).unwrap();

    let (store, next) = host.open_next_when(path, initialize).unwrap().unwrap();
    assert_eq!(calls.get(), 2);
    assert_eq!(next, epoch + 1);
    assert_eq!(store.get(b"layout"), Ok(Some(vec![2])));
    read_row(&store);
    host.close(store).unwrap();
    assert_eq!(
        host.open(path, epoch).err(),
        Some(Refusal::Superseded {
            requested: epoch,
            recorded: next,
        })
    );
}

#[test]
fn next_writer_answers() {
    let host = Driver::new(TestHost::default());
    let fresh = Path::new("fresh");
    next_starts_at_one(&host, fresh);
    let fence = Path::new("fence");
    next_fences_lower_open(&host, fence, || image(&host, fence));
    let live = Path::new("live");
    next_is_exclusive(&host, live, || image(&host, live), false);
    next_follows_ordinary_open(&host, Path::new("epochs"));
    let max = Path::new("max");
    next_refuses_max(
        &host,
        max,
        || image(&host, max),
        Refusal::CannotRecover("the epoch cannot advance".into()),
    );
}

#[test]
fn next_writer_refuses_live_calls_before_file_access() {
    let host = Driver::new(TestHost::default());
    for path in [Path::new(""), Path::new("live")] {
        let (store, epoch) = host.open_next(path).unwrap();
        let before = host.host.counts.get();
        assert_eq!(host.inner.open_next(path).err(), Some(Refusal::Busy));
        for epoch in [0, epoch, epoch + 1] {
            assert_eq!(host.inner.open(path, epoch).err(), Some(Refusal::Busy));
        }
        assert_eq!(host.host.counts.get(), before);
        host.close(store).unwrap();

        let ordinary = host.open(path, epoch).unwrap();
        let before = host.host.counts.get();
        assert_eq!(host.inner.open_next(path).err(), Some(Refusal::Busy));
        assert_eq!(host.host.counts.get(), before);
        host.close(ordinary).unwrap();
    }
}

#[test]
fn next_writer_never_publishes_an_epoch_zero_reservation() {
    let host = Driver::new(TestHost::default());
    let path = Path::new("fresh");
    let disk = host.prepare(path);
    let trace = host.host.trace.clone();
    trace.replace(Some(Vec::new()));
    let (handle, epoch) = host.inner.open_next(path).unwrap();
    assert_eq!(epoch, 1);
    drop(handle);
    let mut stops = trace.replace(None).unwrap();
    stops.push(disk.crash());
    let mut checked = 0;
    for stop in stops {
        // A cut retaining only completed flushes must never read an epoch-zero manifest.
        let mut files = Files::from_image(stop.resolve("-").unwrap());
        if let Some((_, state)) = manifest::latest(&mut files, Defect::None).unwrap() {
            assert_eq!(state.epoch, 1);
            checked += 1;
        }
    }
    assert!(checked > 1);

    let split = Path::new("split");
    let (_, epoch) = two_call_next(&host, split, |_| {
        let mut files = host.prepare(split);
        let state = manifest::latest(&mut files, Defect::None)
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(state.epoch, 0);
    })
    .unwrap();
    assert_eq!(epoch, 1);
}

#[test]
fn next_writer_matches_the_raised_open_flush_count() {
    let count = |rows, next| {
        let host = Driver::new(TestHost::default());
        let path = Path::new("sync");
        let mut store = host.open(path, 7).unwrap();
        let batch = Batch::new((1..=rows).map(|key| Operation::Put(vec![key], vec![9]))).unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        host.close(store).unwrap();
        let before = host.host.counts.get().flushes;
        let store = if next {
            host.open_next(path).unwrap().0
        } else {
            host.open(path, 8).unwrap()
        };
        let flushes = host.host.counts.get().flushes - before;
        host.close(store).unwrap();
        flushes
    };
    for rows in [1, 8] {
        let raised = count(rows, false);
        let next = count(rows, true);
        assert!(raised > 0);
        assert_eq!(next, raised);
        println!("web, {rows} rows: raised {raised}, next {next}");
    }
}

#[test]
fn next_writer_resumes_the_epoch_one_reservation() {
    let path = Path::new("");
    let fresh = Driver::new(TestHost::default());
    let disk = fresh.prepare(path);
    let trace = fresh.host.trace.clone();
    trace.replace(Some(Vec::new()));
    let (handle, epoch) = fresh.inner.open_next(path).unwrap();
    assert_eq!(epoch, 1);
    drop(handle);

    let reservation = trace
        .replace(None)
        .unwrap()
        .into_iter()
        .find_map(|cut| {
            let image = cut.resolve("-").unwrap();
            let mut check = Files::from_image(image.clone());
            let (_, state) = manifest::latest(&mut check, Defect::None).unwrap()?;
            (state.epoch == 1 && state.log.is_none()).then_some(image)
        })
        .unwrap();
    let resumed = Driver::new(TestHost::with_disk(Files::from_image(reservation)));
    let trace = resumed.host.trace.clone();
    trace.replace(Some(Vec::new()));
    let (handle, epoch) = resumed.open_next(path).unwrap();
    assert_eq!(epoch, 2);
    drop(handle);

    let mut retained = 0;
    for cut in trace.replace(None).unwrap() {
        let image = cut.resolve("-").unwrap();
        let mut snapshot = Files::from_image(image.clone());
        let (_, state) = manifest::latest(&mut snapshot, Defect::None)
            .unwrap()
            .unwrap();
        let host = Driver::new(TestHost::with_disk(Files::from_image(image)));
        let store = host.open(path, state.epoch).unwrap();
        assert_eq!(store.get(&[1]).unwrap(), None);
        host.close(store).unwrap();
        retained += usize::from(state.epoch == 1 && snapshot.len(2).unwrap() > 0);
    }
    assert!(
        retained > 0,
        "the check must see a synced log before its manifest"
    );
    assert_eq!(
        manifest::latest(&mut disk.clone(), Defect::None)
            .unwrap()
            .unwrap()
            .1
            .epoch,
        1
    );
}

#[test]
fn checked_web_open_holds_the_lease_during_empty_admission() {
    use exact_store_api::OpenDecision;

    let host = Driver::new(TestHost::default());
    let path = Path::new("competing");
    let mut calls = 0;
    let opened = host
        .open_next_when(path, &mut |store| {
            calls += 1;
            assert_eq!(store.read(b"k"), Ok(None));
            assert_eq!(host.open_next(path).err(), Some(Refusal::Busy));
            OpenDecision::Reject
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert!(opened.is_none());
    let (store, epoch) = host.open_next(path).unwrap();
    assert_eq!(epoch, 1);
    assert_eq!(store.get(b"k"), Ok(None));
}

fn layout() -> Batch {
    Batch::new([Operation::Put(b"layout".to_vec(), vec![2])]).unwrap()
}

#[test]
fn first_checked_web_open_publishes_epoch_one_only_with_its_batch() {
    check_first_initialization_cuts(Defect::None);
}

#[test]
#[should_panic(expected = "a cut published epoch 0")]
fn seeded_first_checked_web_open_publishes_epoch_zero() {
    check_first_initialization_cuts(Defect::FirstPublishedBeforeInitialization);
}

/// Every cut of a first checked open holds no manifest, a reservation of epoch 1 or the
/// batch at epoch 1, and a checked open of it admits the batch or an empty store.
fn check_first_initialization_cuts(defect: Defect) {
    use exact_store_api::OpenDecision;

    let path = Path::new("");
    let host = directory(TestHost::default(), defect);
    let disk = host.prepare(path);
    let trace = host.host.trace.clone();
    trace.replace(Some(Vec::new()));
    let (store, epoch) = host
        .open_next_when(path, &mut |_| OpenDecision::Commit(layout()))
        .unwrap()
        .unwrap();
    assert_eq!(epoch, 1);
    drop(store);
    let mut stops = trace.replace(None).unwrap();
    stops.push(disk.crash());
    let mut images = BTreeMap::new();
    for stop in &stops {
        images.extend(stop.states(17, 64, 4).images);
    }
    let (mut absent, mut reserved, mut initialized) = (0, 0, 0);
    for image in images.into_keys() {
        let mut files = Files::from_image(image.clone());
        let latest = manifest::latest(&mut files, Defect::None).unwrap();
        if let Some((_, state)) = latest {
            assert_eq!(state.epoch, 1, "a cut published epoch {}", state.epoch);
        }
        let reopened = Driver::new(TestHost::with_disk(Files::from_image(image)));
        let mut found = None;
        let live = latest.is_some_and(|(_, state)| state.log.is_some());
        let (store, next) = reopened
            .open_next_when(path, &mut |store| {
                found = Some(store.read(b"layout").unwrap());
                // A manifest naming the live log is published only with the batch in it.
                assert!(
                    !live || matches!(found, Some(Some(_))),
                    "a live manifest was published without its batch"
                );
                match found {
                    Some(Some(_)) => OpenDecision::Accept,
                    _ => OpenDecision::Commit(layout()),
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!(store.get(b"layout"), Ok(Some(vec![2])));
        match (latest.is_some(), found.unwrap().is_some()) {
            (false, _) => absent += 1,
            (true, false) => reserved += 1,
            (true, true) => initialized += 1,
        }
        assert_eq!(next, if latest.is_some() { 2 } else { 1 });
        reopened.close(store).unwrap();
    }
    assert!(absent > 0 && initialized > 0, "{absent} {initialized}");
    println!(
        "first checked web open: {absent} absent, {reserved} reserved, {initialized} initialized"
    );
}

#[test]
#[should_panic(expected = "a live manifest was published without its batch")]
fn seeded_first_checked_web_open_publishes_its_live_manifest_before_its_batch() {
    check_first_initialization_cuts(Defect::LiveBeforeBatch);
}

/// A first checked open refused at each file call in turn: a refusal for space leaves no
/// image a reopen finds the batch in; once the manifest naming the batch may be published,
/// the refusal is of unknown outcome.
#[test]
fn a_first_checked_web_open_answers_full_only_while_its_batch_cannot_be_found() {
    use exact_store_api::OpenDecision;

    let path = Path::new("");
    let (mut full, mut unknown, mut images) = (0, 0, 0);
    for call in 1.. {
        let host = Driver::new(TestHost::default());
        let disk = host.prepare(path);
        disk.fail_at(call, FileRefusal::NoSpace);
        let opened = host.open_next_when(path, &mut |_| OpenDecision::Commit(layout()));
        match opened {
            Ok(Some((store, epoch))) => {
                assert_eq!((epoch, store.get(b"layout")), (1, Ok(Some(vec![2]))));
                break;
            }
            Err(Refusal::Full) => full += 1,
            Err(Refusal::HostFailure(reason)) => {
                assert!(reason.contains("out of space"), "call {call}: {reason}");
                unknown += 1;
                continue;
            }
            other => panic!("call {call}: {:?}", other.map(|_| ())),
        }
        for image in disk.crash().states(17, 64, 4).images.into_keys() {
            images += 1;
            let reopened = Driver::new(TestHost::with_disk(Files::from_image(image)));
            let mut found = None;
            reopened
                .open_next_when(path, &mut |store| {
                    found = Some(store.read(b"layout").unwrap());
                    OpenDecision::Reject
                })
                .unwrap();
            assert_ne!(
                found,
                Some(Some(vec![2])),
                "call {call}: a refusal for space left its batch to be found"
            );
        }
    }
    assert!(
        full > 0 && unknown > 0 && images > 0,
        "{full} {unknown} {images}"
    );
    println!("first checked web open refused: {full} full over {images} images, {unknown} unknown");
}

#[test]
fn full_first_checked_web_open_leaves_no_manifest() {
    check_full_first_initialization(Defect::None);
}

#[test]
#[should_panic(expected = "a refused first initialization left a manifest")]
fn seeded_full_first_checked_web_open_leaves_its_reservation() {
    check_full_first_initialization(Defect::FirstPublishedBeforeInitialization);
}

fn check_full_first_initialization(defect: Defect) {
    use exact_store_api::OpenDecision;

    let host = directory(TestHost::default(), defect);
    let path = Path::new("first");
    host.prepare(path);
    let before = image(&host, path);
    let calls = Cell::new(0);
    let initialize = &mut |store: &dyn StoreRead| {
        calls.set(calls.get() + 1);
        assert_eq!(store.read(b"layout"), Ok(None));
        OpenDecision::Commit(layout())
    };
    host.host.allowance.set(Some(0));
    assert_eq!(
        host.open_next_when(path, initialize).err(),
        Some(Refusal::Full)
    );
    assert_eq!(calls.get(), 1);
    host.host.allowance.set(None);
    let after = image(&host, path);
    let mut files = Files::from_image(
        after
            .iter()
            .map(|(&n, b)| (n, Rc::new(b.clone())))
            .collect(),
    );
    assert!(
        manifest::latest(&mut files, Defect::None)
            .unwrap()
            .is_none(),
        "a refused first initialization left a manifest"
    );
    assert_eq!(after, before);
    let (store, epoch) = host.open_next_when(path, initialize).unwrap().unwrap();
    assert_eq!((calls.get(), epoch), (2, 1));
    assert_eq!(store.get(b"layout"), Ok(Some(vec![2])));
}
