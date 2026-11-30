use super::*;
use exact_store_api::Operation;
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
