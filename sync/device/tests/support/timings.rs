use std::{cell::RefCell, rc::Rc, time::Instant};

use exact_store_api::{Batch as Bytes, Durability, Operation, Range, Refusal, Space, Store, Value};
use exact_store_memory::Directories;
use exact_sync_api::{Edit, Intent, Port, Write};
use exact_sync_client::notes::operation;
use exact_sync_device::DevicePort;
use exact_sync_reference::Server;

use crate::support::{
    device, memory, open, server, snapshot, Call, CollectionOn, Trace, BINDING, LIMITS,
};

const SAMPLES: usize = 1_000;

#[allow(dead_code)]
#[path = "../../../../store/collection/tests/model/counted.rs"]
mod byte_store;
use byte_store::{Counted, Counts};

struct Observed<S>(Rc<RefCell<Counted<S>>>);

impl<S: Store> Store for Observed<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.0.borrow().get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.0.borrow().get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.0.borrow().range(range, visit)
    }

    fn commit(&mut self, batch: &Bytes, durability: Durability) -> Result<(), Refusal> {
        self.0.borrow_mut().commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.0.borrow_mut().maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.0.borrow().space()
    }
}

fn key(index: usize) -> Vec<u8> {
    format!("{index:03}{}", "\0".repeat(125)).into_bytes()
}

fn fill(server: &mut Server, rows: usize) {
    for index in 0..rows {
        let key = key(index);
        assert_eq!(
            server.other(&operation(0, &key, Some(&[b't'; 64])).unwrap()),
            [1]
        );
        assert_eq!(
            server.other(&operation(3, &key, Some(&[b'b'; 256])).unwrap()),
            [1]
        );
    }
}

fn refused_intent() -> Intent {
    Intent::Replace {
        key: b"absent".to_vec(),
        title: b"missing".to_vec(),
    }
}

fn act_intent(index: usize) -> Intent {
    Intent::Replace {
        key: key(index),
        title: vec![b'n'; 64],
    }
}

fn fixture(rows: usize) -> (Bytes, Vec<u8>) {
    let dirs = Directories::default();
    let mut owner = open(device(memory(&dirs, 1)));
    owner.certify().unwrap();
    let mut server = server();
    fill(&mut server, rows);
    if rows > 0 {
        owner
            .install(&server.request(&owner.request().unwrap()))
            .unwrap();
    }
    for _ in 0..32 {
        owner.act(&refused_intent(), &[]).unwrap();
    }
    owner
        .install(&server.request(&owner.request().unwrap()))
        .unwrap();
    let reply = if rows == 0 {
        vec![]
    } else {
        assert_eq!(
            server.other(&operation(1, &key(0), Some(&[b'r'; 64])).unwrap()),
            [1]
        );
        server.request(&owner.request().unwrap())
    };
    for index in 1..=31 {
        owner.act(&act_intent(index), &[]).unwrap();
    }
    let mut port = owner.into_port();
    let (form, _) = port.load().unwrap();
    assert_eq!(form.confirmed.len(), rows);
    assert_eq!(form.pending.len(), 31);
    assert_eq!(form.kept.len(), 32);
    let store = port.into_inner().engine.into_store();
    (store_image(&store), reply)
}

fn store_image(store: &impl Store) -> Bytes {
    Bytes::new(
        snapshot(store)
            .into_iter()
            .map(|(key, value)| Operation::Put(key, value)),
    )
    .unwrap()
}

fn full_open_fixture(rows: usize) -> Bytes {
    let (image, _) = fixture(rows);
    let dirs = Directories::default();
    let mut store = memory(&dirs, 1);
    store.commit(&image, Durability::Strict).unwrap();
    let mut owner = open(device(store));
    owner.certify().unwrap();
    owner.act(&act_intent(32), &[]).unwrap();
    store_image(&owner.into_port().into_inner().engine.into_store())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Work {
    calls: usize,
    seeks: usize,
    entries_read: usize,
    entries_written: usize,
    commits: usize,
    bytes: usize,
}

fn observed<S>(trace: &Trace, counts: &RefCell<Counted<S>>) -> Work {
    let calls = trace.calls.borrow_mut().drain(..).count();
    let Counts {
        seeks,
        returned,
        submitted,
        submitted_bytes,
        commits,
        ..
    } = counts.borrow().take();
    Work {
        calls,
        seeks,
        entries_read: returned,
        entries_written: submitted,
        commits,
        bytes: submitted_bytes,
    }
}

fn assert_write(work: Work, seeks: usize, entries: usize) {
    assert_eq!(work.calls, 1, "one collection call");
    assert_eq!(work.commits, 1, "one byte-store commit");
    assert!(work.seeks <= seeks, "read budget {seeks}: {work:?}");
    assert!(
        work.entries_read <= entries,
        "entry budget {entries}: {work:?}"
    );
}

struct Sample {
    micros: [f64; 4],
    work: [Work; 4],
}

type ObservedPort<S> = DevicePort<CollectionOn<Observed<S>>>;

fn observed_port<S: Store>(
    mut store: S,
    image: &Bytes,
) -> (ObservedPort<S>, Rc<Trace>, Rc<RefCell<Counted<S>>>) {
    store.commit(image, Durability::Strict).unwrap();
    let counts = Rc::new(RefCell::new(Counted::new(store)));
    let trace = Rc::new(Trace::default());
    let mut collection = CollectionOn::new(Observed(counts.clone()));
    collection.trace = Some(trace.clone());
    let port = DevicePort::new(collection, BINDING, LIMITS);
    (port, trace, counts)
}

fn sample<S: Store>(
    store: S,
    image: &Bytes,
    reply: &[u8],
    rows: usize,
    draft_bytes: usize,
) -> Sample {
    let (port, trace, counts) = observed_port(store, image);
    let mut owner = open(port);
    owner.certify().unwrap();
    observed(&trace, &counts);
    let edits = [Edit {
        key: b"draft".to_vec(),
        value: Some(vec![b'x'; draft_bytes]),
    }];

    let start = Instant::now();
    owner.act(&act_intent(32), &edits).unwrap();
    let act = start.elapsed().as_secs_f64() * 1e6;
    let act_work = observed(&trace, &counts);
    assert_live_full_log(&owner.writes().unwrap());

    let start = Instant::now();
    owner.install(reply).unwrap();
    let install = start.elapsed().as_secs_f64() * 1e6;
    let install_work = observed(&trace, &counts);
    assert_live_full_log(&owner.writes().unwrap());

    let start = Instant::now();
    let view = owner.window().unwrap();
    let window = start.elapsed().as_secs_f64() * 1e6;
    let window_work = observed(&trace, &counts);
    assert_eq!(view.len(), rows);

    let port = owner.into_port();
    let start = Instant::now();
    let owner = open(port);
    let opened = start.elapsed().as_secs_f64() * 1e6;
    let open_work = observed(&trace, &counts);
    assert_eq!(owner.first_view().unwrap(), view);

    Sample {
        micros: [act, install, opened, window],
        work: [act_work, install_work, open_work, window_work],
    }
}

fn assert_live_full_log(writes: &[Write]) {
    assert_eq!(writes.len(), 64);
    assert_eq!(
        writes
            .iter()
            .filter(|write| write.refused.is_some())
            .count(),
        32
    );
}

fn assert_full_log(stored: &exact_sync_api::Stored) {
    assert_eq!(stored.pending.len(), 32);
    assert_eq!(stored.kept.len(), 32);
}

fn median(times: &mut [f64]) -> f64 {
    times.sort_unstable_by(f64::total_cmp);
    (times[(times.len() - 1) / 2] + times[times.len() / 2]) / 2.0
}

fn read(
    samples: impl Iterator<Item = Sample>,
    label: &str,
    rows: usize,
    draft: usize,
) -> [Work; 4] {
    let mut times: [Vec<f64>; 4] = Default::default();
    let mut previous = None;
    for sample in samples {
        if let Some(work) = previous {
            assert_eq!(work, sample.work, "{label}, {rows}, {draft}");
        }
        previous = Some(sample.work);
        for (times, time) in times.iter_mut().zip(sample.micros) {
            times.push(time);
        }
    }
    let work = previous.unwrap();
    let labels = ["act", "install", "open", "window"];
    for ((name, mut times), work) in labels.into_iter().zip(times).zip(work) {
        let count = times.len();
        println!(
            "{label} rows={rows} draft={draft} {name}: {:.3} us n={count} {work:?}",
            median(&mut times)
        );
    }
    work
}

#[test]
#[ignore = "measures release latency at one and 256 retained rows"]
fn version_one_memory_times() {
    for draft in [64, 4096] {
        let work = [1, 256].map(|rows| {
            let (image, reply) = fixture(rows);
            read(
                (0..SAMPLES).map(|_| {
                    let dirs = Directories::default();
                    sample(memory(&dirs, 1), &image, &reply, rows, draft)
                }),
                "memory",
                rows,
                draft,
            )
        });
        assert_eq!(work[0][0], work[1][0]);
        assert_eq!(work[0][1], work[1][1]);
    }
    for rows in [0, 8] {
        read_open("memory", rows, || memory(&Directories::default(), 1));
    }
}

#[cfg(unix)]
#[test]
#[ignore = "measures native file-store latency"]
fn version_one_native_times() {
    use exact_store_file_host::NativeDirectory;
    let native = NativeDirectory::new(7, Default::default());
    for draft in [64, 4096] {
        let work = [1, 256].map(|rows| {
            let (image, reply) = fixture(rows);
            read(
                (0..SAMPLES).map(|_| {
                    let dir = tempfile::tempdir().unwrap();
                    sample(
                        native.create(dir.path(), 7, 1).unwrap(),
                        &image,
                        &reply,
                        rows,
                        draft,
                    )
                }),
                "native",
                rows,
                draft,
            )
        });
        assert_eq!(work[0][0], work[1][0]);
        assert_eq!(work[0][1], work[1][1]);
    }
    for rows in [0, 8] {
        let image = full_open_fixture(rows);
        print_open(
            (0..SAMPLES).map(|_| {
                let dir = tempfile::tempdir().unwrap();
                let store = native.create(dir.path(), 7, 1).unwrap();
                sample_open(store, &image, rows)
            }),
            "native",
            rows,
        );
    }
}

fn read_open<S: Store>(label: &str, rows: usize, mut store: impl FnMut() -> S) {
    let image = full_open_fixture(rows);
    print_open(
        (0..SAMPLES).map(|_| sample_open(store(), &image, rows)),
        label,
        rows,
    );
}

fn sample_open<S: Store>(store: S, image: &Bytes, rows: usize) -> (f64, Work) {
    let (port, trace, counts) = observed_port(store, image);
    observed(&trace, &counts);
    let start = Instant::now();
    let owner = open(port);
    let time = start.elapsed().as_secs_f64() * 1e6;
    let work = observed(&trace, &counts);
    let (form, _) = owner.into_port().load().unwrap();
    assert_full_log(&form);
    assert_eq!(form.confirmed.len(), rows);
    (time, work)
}

fn print_open(samples: impl Iterator<Item = (f64, Work)>, label: &str, rows: usize) {
    let mut times = Vec::with_capacity(SAMPLES);
    let mut previous = None;
    for (time, work) in samples {
        assert_eq!(*previous.get_or_insert(work), work);
        times.push(time);
    }
    println!(
        "{label} rows={rows} open: {:.3} us n={SAMPLES} {:?}",
        median(&mut times),
        previous.unwrap()
    );
}

#[test]
fn store_work_is_bounded_at_different_retained_sizes() {
    let mut writes = None;
    for rows in [1, 8, 256] {
        let dirs = Directories::default();
        let (image, reply) = fixture(rows);
        let Sample {
            work: [act, install, open, window],
            ..
        } = sample(memory(&dirs, 1), &image, &reply, rows, 64);
        assert_write(act, 3, 1);
        assert_write(install, 6, 6);
        assert_eq!(act.entries_written, 5);
        assert_eq!(install.entries_written, 4);
        assert_eq!(*writes.get_or_insert((act, install)), (act, install));
        assert_eq!(open.calls, 6);
        assert!(open.seeks <= 16 + rows);
        assert!(open.entries_read <= 74 + 2 * rows);
        assert_eq!(
            window,
            Work {
                calls: 0,
                seeks: 0,
                entries_read: 0,
                entries_written: 0,
                commits: 0,
                bytes: 0
            }
        );
    }
}

#[test]
fn largest_version_one_reply_uses_one_store_batch() {
    let dirs = Directories::default();
    let counts = Rc::new(RefCell::new(Counted::new(memory(&dirs, 1))));
    let trace = Rc::new(Trace::default());
    let mut collection = CollectionOn::new(Observed(counts.clone()));
    collection.trace = Some(trace.clone());
    let mut owner = open(DevicePort::new(collection, BINDING, LIMITS));
    owner.certify().unwrap();
    let maximal_refusal = Intent::Replace {
        key: key(999),
        title: vec![b'x'; 4096],
    };
    for _ in 0..64 {
        owner.act(&maximal_refusal, &[]).unwrap();
    }
    let mut server = server();
    fill(&mut server, 256);
    let reply = server.request(&owner.request().unwrap());
    observed(&trace, &counts);
    owner.install(&reply).unwrap();
    assert_eq!(&*trace.calls.borrow(), &[Call::Apply]);
    assert_eq!(counts.borrow().counts().commits, 1);
    let actual = observed(&trace, &counts);
    let (form, _) = owner.into_port().load().unwrap();
    assert_eq!(form.confirmed.len(), 256);
    assert_eq!(form.kept.len(), 64);
    assert!(form.pending.is_empty());
    assert_eq!(reply.len(), 117_214);
    assert!(form.kept.values().all(|kept| kept.operation.len() == 4229));
    assert!(actual.bytes <= exact_store_api::MAX_BATCH_BYTES);
    println!("largest reply: {} wire bytes, {actual:?}", reply.len());
}

#[test]
#[ignore = "interleaves retained sizes and measures a save without work counters"]
fn interleaved_memory_save_times() {
    const SIZES: [usize; 5] = [1, 8, 32, 128, 256];
    let images = SIZES.map(|rows| fixture(rows).0);
    let mut times: [Vec<f64>; 5] = Default::default();
    let act = act_intent(32);
    let edits = [Edit {
        key: b"draft".to_vec(),
        value: Some(vec![b'x'; 64]),
    }];
    for sample in 0..SAMPLES {
        for offset in 0..SIZES.len() {
            let index = (sample + offset * 2) % SIZES.len();
            let dirs = Directories::default();
            let mut store = memory(&dirs, 1);
            store.commit(&images[index], Durability::Strict).unwrap();
            let mut owner = open(device(store));
            owner.certify().unwrap();
            let started = Instant::now();
            owner.act(&act, &edits).unwrap();
            times[index].push(started.elapsed().as_secs_f64() * 1e6);
        }
    }
    let medians = times.each_mut().map(|times| median(times));
    for (size, time) in SIZES.into_iter().zip(medians) {
        println!("memory unmetered, interleaved: rows={size} act={time:.3}us n={SAMPLES}");
    }
    let ratio = medians[4] / medians[0];
    println!("memory save median at 256 / 1 rows: {ratio:.3}");
    assert!(ratio <= 3.0, "save at 256 rows exceeds 3 times one row");
}
