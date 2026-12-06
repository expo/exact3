use std::{fs, path::Path, rc::Rc};

use exact_store_api::{Refusal, StoreDirectory};
use exact_store_sqlite::SqliteDirectory;
use exact_sync_api::{Availability, Edit, Written};
use exact_sync_writer::{Reply, Work, Writer};

use super::{drive_active, native, partition, road::add, root, step, Call, Observed};

fn drain<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>, observed: &Observed) -> usize {
    for slices in 0..256 {
        assert!(writer.step().is_none());
        let calls = observed.take_calls();
        if calls.is_empty() {
            return slices;
        }
        assert_eq!(calls, [Call::Maintain], "one store slice per empty step");
    }
    panic!("maintenance did not come to rest");
}

fn bytes(path: &Path) -> u64 {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let metadata = entry.metadata().unwrap();
            if metadata.is_dir() {
                bytes(&entry.path())
            } else {
                metadata.len()
            }
        })
        .sum()
}

fn history<D: StoreDirectory>(
    directory: D,
    path: &Path,
    maintain: bool,
    draft_bytes: usize,
) -> (u64, usize) {
    let observed = Rc::new(Observed::default());
    let mut config = partition(1);
    config.limits.pending = 201;
    config.limits.kept = 201;
    let mut writer = Writer::launch(observed.directory(directory), path, config).unwrap();
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
    observed.take_calls();
    if maintain {
        drain(&mut writer, &observed);
    }
    let mut first_write_slices = 0;
    let mut busy_writes = 0;
    let mut most_busy_slices = 0;
    for number in 1..=200 {
        let work = Work::Write {
            intent: add(b"saved note"),
            edits: vec![Edit {
                key: b"draft".to_vec(),
                value: Some(vec![number as u8; draft_bytes]),
            }],
        };
        let reply = drive_active(&mut writer, number, work);
        assert!(
            matches!(reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == number as u64),
            "{path:?}, write {number}: {reply:?}, {} bytes",
            bytes(path)
        );
        let slices = slices_in_step(&observed);
        if slices > 0 {
            busy_writes += 1;
            most_busy_slices = most_busy_slices.max(slices);
        }
        if maintain {
            let slices = drain(&mut writer, &observed);
            if number == 1 {
                first_write_slices = slices;
            }
        }
    }
    assert_eq!(writer.waiting(), Some(200));
    let held_bytes = bytes(path);
    println!(
        "{}: {busy_writes} busy writes, maximum {most_busy_slices} slices after a busy commit",
        path.file_name().unwrap().to_string_lossy()
    );
    if !maintain {
        // Ask the live store to service its remaining debt after the history.
        observed
            .refuse_commits
            .borrow_mut()
            .push_back(Refusal::Busy);
        let reply = drive_active(&mut writer, 201, write());
        assert!(
            matches!(reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == 201),
            "the probe write must save: {reply:?}"
        );
        println!(
            "post-history busy probe: {} slices",
            slices_in_step(&observed)
        );
    }
    (held_bytes, first_write_slices)
}

fn slices_in_step(observed: &Observed) -> usize {
    observed
        .take_calls()
        .into_iter()
        .filter(|call| *call == Call::Maintain)
        .count()
}

fn maintenance_bounds_size<D: StoreDirectory>(directory: impl Fn() -> D, name: &str) {
    let root = root();
    let draft_bytes = 10 * 1024;
    let (tended, slices) = history(directory(), &root.path().join("tended"), true, draft_bytes);
    let (untended, _) = history(
        directory(),
        &root.path().join("untended"),
        false,
        draft_bytes,
    );
    println!("{name}: {slices} slice(s), {tended} vs {untended} bytes");
    assert!(tended < untended, "{name} maintenance must bound size");
}

#[test]
#[ignore = "200 strict writes on each native directory exceed a tenth of a processor second"]
fn hourly_native_maintenance_bounds_partition_size() {
    maintenance_bounds_size(native, "native");
}

// Give only this comparison room to grow beyond the regular WAL admission
// ceiling. The measured handles are reserved on both sides.
struct ReservedSqlite;

impl StoreDirectory for ReservedSqlite {
    type Handle = <SqliteDirectory as StoreDirectory>::Handle;

    fn open(&self, path: &Path, epoch: u64) -> Result<Self::Handle, exact_store_api::Refusal> {
        SqliteDirectory::open_exclusive(path, epoch)
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, u64), exact_store_api::Refusal> {
        let accept =
            &mut |_: &dyn exact_store_api::StoreRead| exact_store_api::OpenDecision::Accept;
        self.open_next_when(path, accept)
            .map(|opened| opened.expect("an accepting admission returns a handle"))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, u64)>, exact_store_api::Refusal> {
        SqliteDirectory::open_next_reserved_when(dir, admit)
    }

    fn close(&self, handle: Self::Handle) -> Result<(), exact_store_api::Refusal> {
        SqliteDirectory.close(handle)
    }

    fn destroy(&self, path: &Path) -> Result<(), exact_store_api::Refusal> {
        SqliteDirectory.destroy(path)
    }
}

#[test]
#[ignore = "200 strict writes on each reserved directory exceed a tenth of a processor second"]
fn hourly_sqlite_maintenance_bounds_partition_size() {
    maintenance_bounds_size(|| ReservedSqlite, "SQLite reserved");
}

#[test]
#[ignore = "two histories of 200 strict writes take eleven seconds of clock where a strict commit flushes"]
fn hourly_sqlite_default_untended_saves_200_writes() {
    let root = root();
    let (tended, slices) = history(SqliteDirectory, &root.path().join("sqlite-tended"), true, 1);
    println!("SQLite default tended: {slices} slice(s), {tended} bytes");
    let (untended, _) = history(
        SqliteDirectory,
        &root.path().join("sqlite-untended"),
        false,
        1,
    );
    println!("SQLite default untended: {untended} bytes");
}

#[test]
fn empty_step_pays_initial_debt_then_calls_no_store_method() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::<_, ()>::launch(
        observed.directory(SqliteDirectory),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    assert!(writer.owed());
    assert!(!observed.take_calls().is_empty());

    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(!writer.owed());
    for _ in 0..2 {
        assert!(writer.step().is_none());
        assert_eq!(observed.take_calls(), [], "the store owes no slice");
    }
}

fn write() -> Work {
    Work::Write {
        intent: add(b"saved note"),
        edits: vec![],
    }
}

#[test]
fn posted_write_leaves_the_slice_for_an_empty_step() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
    observed.take_calls();
    drain(&mut writer, &observed);

    assert!(matches!(
        step(&mut writer, 1, write()),
        Reply::Written(Written::Saved { .. })
    ));
    let posted = observed.take_calls();
    assert!(
        !posted.contains(&Call::Maintain),
        "only empty steps run a slice"
    );
    assert_eq!(
        posted
            .iter()
            .filter(|call| **call == Call::Commit(exact_store_api::Durability::Strict))
            .count(),
        1
    );
    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
}

#[test]
fn a_slice_leaves_all_reads_equal() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
    let Reply::Written(Written::Saved { handle, .. }) = step(&mut writer, 1, write()) else {
        panic!("the write should be saved");
    };
    let reads = |writer: &Writer<'_, _, _>| {
        (
            writer.window(),
            writer.writes(),
            writer.waiting(),
            writer.poll(handle),
            writer.request(),
            writer.availability(),
            writer.stopped(),
            writer.held(),
            writer.revision(),
            writer.epoch(),
            writer.failure(),
            writer.retired(),
        )
    };
    observed.take_calls();

    let before = reads(&writer);
    assert!(writer.step().is_none());
    assert_eq!(reads(&writer), before, "the slice leaves all reads equal");
    assert_eq!(observed.take_calls(), [Call::Maintain]);
}

#[test]
fn a_failed_slice_fences_the_engine_and_recovers_once() {
    for reopen_fails in [false, true] {
        let root = root();
        let observed = Rc::new(Observed::default());
        let mut writer = Writer::launch(
            observed.directory(native()),
            &root.path().join("notes"),
            partition(1),
        )
        .unwrap();
        assert!(matches!(
            step(&mut writer, 0, Work::Certify),
            Reply::Certified(Availability::Ready)
        ));
        observed.take_calls();
        observed.fail_maintain.set(true);
        observed.fail_open.set(reopen_fails);

        assert!(writer.step().is_none());
        let calls = observed.take_calls();
        assert_eq!(
            calls.get(..2),
            Some([Call::Maintain, Call::Open(writer.epoch())].as_slice()),
            "the slice must drop the engine before recovery"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Open(_)))
                .count(),
            1
        );
        if reopen_fails {
            assert!(matches!(writer.availability(), Availability::Failed(_)));
            assert!(writer.step().is_none());
            assert_eq!(
                observed.take_calls(),
                [],
                "empty steps leave retry pacing to the host"
            );
            assert!(writer.recover().is_none());
            assert_eq!(writer.availability(), Availability::Ready);
        } else {
            assert_eq!(writer.availability(), Availability::Ready);
        }

        observed.take_calls();
        let Reply::Written(Written::Saved { handle, key }) = step(&mut writer, 2, write()) else {
            panic!("the write after recovery should be saved");
        };
        assert_eq!(handle.installation, [1; 16]);
        assert_eq!(handle.number, 1);
        assert_eq!(writer.writes().unwrap()[0].handle, handle);
        assert_eq!(writer.window().unwrap()[0].key, key.unwrap());
        assert_eq!(writer.waiting(), Some(1));
        assert_eq!(
            observed
                .take_calls()
                .iter()
                .filter(|call| matches!(call, Call::Commit(_)))
                .count(),
            1
        );
    }
}

#[test]
fn a_refused_idle_slice_leaves_maintenance_owed() {
    use exact_store_api::Refusal;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::<_, ()>::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    observed.take_calls();
    observed.refuse_maintain.set(Some(Refusal::Full));
    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(writer.owed());
    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
}

#[test]
fn tending_reports_a_refused_idle_slice_until_one_succeeds() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::<_, ()>::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    observed.take_calls();

    assert_eq!(writer.tending(), None);
    observed.refuse_maintain.set(Some(Refusal::Full));
    assert!(writer.step().is_none());
    assert_eq!(writer.tending(), Some(Refusal::Full));
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(writer.owed());

    assert!(writer.step().is_none());
    assert_eq!(writer.tending(), None);
    assert_eq!(observed.take_calls(), [Call::Maintain]);
}

#[test]
fn tending_clears_when_an_idle_slice_drops_the_engine() {
    use exact_sync_api::Failure;
    use exact_sync_device::Error;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::<_, ()>::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    observed.take_calls();

    observed.refuse_maintain.set(Some(Refusal::Full));
    assert!(writer.step().is_none());
    assert_eq!(writer.tending(), Some(Refusal::Full));
    assert_eq!(observed.take_calls(), [Call::Maintain]);

    observed.fail_maintain.set(true);
    observed.fail_open.set(true);
    assert!(writer.step().is_none());
    assert_eq!(writer.tending(), None);
    assert_eq!(
        observed.take_calls(),
        [Call::Maintain, Call::Open(writer.epoch())]
    );
    assert_eq!(
        writer.failure(),
        Some(Failure::Load(Error::Collection(
            exact_collection_api::Refusal::HostFailure
        )))
    );
    assert!(!writer.owed());
}
