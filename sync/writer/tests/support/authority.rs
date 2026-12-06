use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use exact_collection_api::{
    Collection, Descriptor, Field, Projection, Refusal as CollectionRefusal,
};
use exact_store_api::{Durability, Epoch, Refusal as StoreRefusal, StoreDirectory};
use exact_store_file_host::NativeDirectory;
use exact_store_sqlite::SqliteDirectory;
use exact_sync_api::{
    Availability, CallError, Dismissed, Edited, Failure, Handle, Installed, Poll, Start, Written,
};
use exact_sync_client::notes;
use exact_sync_device::Error;
use exact_sync_reference::{Limits as ServerLimits, Server};
use exact_sync_writer::{Held, Partition, Posted, Refused, Reply, Work, Writer};

use super::{native, partition, root, step, Call, LostCommit, Observed};

fn image(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, at: &Path, entries: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap().to_path_buf();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                entries.insert(name, None);
                visit(root, &path, entries);
            } else {
                assert!(kind.is_file(), "unexpected directory entry {name:?}");
                entries.insert(name, Some(fs::read(path).unwrap()));
            }
        }
    }

    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

fn write(title: &[u8]) -> Work {
    Work::Write {
        intent: super::road::add(title),
        edits: vec![],
    }
}

fn certify<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>) {
    assert!(matches!(
        step(writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
}

fn one_writer<D: StoreDirectory>(directory: impl Fn() -> D) {
    let root = root();
    let path = root.path().join("notes");
    let mut first = Writer::launch(directory(), &path, partition(1)).unwrap();
    certify(&mut first);
    assert!(matches!(
        step(&mut first, 1, write(b"first")),
        Reply::Written(Written::Saved { .. })
    ));
    // The busy case preserves the parent image on these directories.
    let before = image(root.path());
    let second = Writer::<_, ()>::launch(directory(), &path, partition(2));
    assert!(matches!(second, Err(Refused::Store(StoreRefusal::Busy))));
    assert_eq!(image(root.path()), before, "busy launch changes no entry");
    let epoch = first.epoch();
    assert_eq!(epoch, 1);
    drop(first);

    let mut next = Writer::launch(directory(), &path, partition(2)).unwrap();
    assert_eq!(next.epoch(), epoch + 1, "a launch must advance the epoch");
    certify(&mut next);
    assert_eq!(next.writes().unwrap().len(), 1);
    assert_eq!(next.writes().unwrap()[0].handle.installation, [1; 16]);
}

#[test]
fn native_one_writer_keeps_the_parent_image() {
    one_writer(native);
}

#[test]
fn sqlite_one_writer_keeps_the_parent_image() {
    one_writer(|| SqliteDirectory);
}

#[test]
fn fenced_reopen_cannot_distinguish_a_live_lease_from_a_later_epoch() {
    let root = root();
    let path = root.path().join("notes");
    let directory = native();
    let (handle, epoch) = directory.open_next(&path).unwrap();
    assert!(matches!(
        directory.open(&path, epoch),
        Err(StoreRefusal::Busy)
    ));
    assert!(matches!(
        directory.open(&path, epoch - 1),
        Err(StoreRefusal::Busy)
    ));
    drop(handle);

    let (later, next) = directory.open_next(&path).unwrap();
    assert_eq!(next, epoch + 1);
    assert!(matches!(
        directory.open(&path, epoch),
        Err(StoreRefusal::Busy)
    ));
    drop(later);
    assert!(matches!(
        directory.open(&path, epoch),
        Err(StoreRefusal::Superseded { recorded, requested }) if recorded == next && requested == epoch
    ));
}

fn lost_authority() -> Availability<Error> {
    Availability::Failed(Failure::Load(Error::Collection(CollectionRefusal::LostAuthority)).into())
}

fn unavailable<D: StoreDirectory>(
    writer: &mut Writer<'_, D, usize>,
    handle: Handle,
    expected: Availability<Error>,
) {
    assert!(matches!(step(writer, 3, Work::Certify), Reply::Certified(state) if state == expected));
    assert!(
        matches!(step(writer, 4, write(b"too late")), Reply::Written(Written::Unavailable(state)) if state == expected)
    );
    assert!(matches!(
        step(writer, 5, Work::Dismiss { handle, edits: vec![] }),
        Reply::Dismissed(Dismissed::Unavailable(state)) if state == expected
    ));
    assert!(matches!(
        step(writer, 6, Work::Edit(vec![])),
        Reply::Edited(Edited::Unavailable(state)) if state == expected
    ));
    assert!(matches!(
        step(writer, 7, Work::Install(vec![0])),
        Reply::Installed(Installed::Unavailable(state)) if state == expected
    ));
    assert!(writer.recover().is_none());
    assert_eq!(writer.availability(), expected);
    assert_eq!(writer.window(), None);
    assert_eq!(writer.writes(), None);
    assert_eq!(writer.waiting(), None);
    assert_eq!(writer.poll(handle), None);
    assert_eq!(writer.request(), None);
    assert_eq!(writer.held(), None);
}

#[test]
fn superseded_resume_read_retires_the_writer() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Failed(_))
    ));
    let epoch = writer.epoch();
    observed
        .fail_load_on_open
        .set(Some(StoreRefusal::Superseded {
            requested: epoch,
            recorded: epoch + 1,
        }));
    observed.take_calls();
    assert!(writer.recover().is_none());
    let calls = observed.take_calls();
    assert!(calls.contains(&Call::Open(epoch)) && calls.contains(&Call::GetMany));
    assert_eq!(writer.availability(), lost_authority());
    assert!(
        writer.retired(),
        "a superseded resume read must retire the writer"
    );

    unavailable(
        &mut writer,
        Handle {
            installation: [1; 16],
            number: 1,
        },
        lost_authority(),
    );
    assert!(observed.take_calls().is_empty());
}

#[test]
fn native_superseded_writer_never_reenters() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut first = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    let failed = step(&mut first, 0, Work::Certify);
    assert!(
        matches!(failed, Reply::Certified(Availability::Failed(ref why))
        if matches!(why.as_ref(), Failure::Certify(CallError::Unknown { .. })))
    );
    let epoch = first.epoch();

    let mut later = Writer::launch(native(), &path, partition(2)).unwrap();
    assert_eq!(later.epoch(), epoch + 1);
    certify(&mut later);
    let Reply::Written(Written::Saved { handle, .. }) = step(&mut later, 1, write(b"later")) else {
        panic!("later writer should save");
    };
    let while_busy = image(root.path());
    observed.take_calls();
    for _ in 0..2 {
        let busy = Failure::Load(Error::Collection(CollectionRefusal::Busy));
        assert!(first.recover().is_none());
        assert_eq!(
            first.availability(),
            Availability::Failed(busy.clone().into()),
            "a live lease answers busy"
        );
        assert_eq!(first.failure(), Some(busy));
        assert!(!first.retired());
        assert_eq!(first.held(), None);
        assert_eq!(observed.take_calls(), [Call::Open(epoch)]);
    }
    assert_eq!(image(root.path()), while_busy);

    drop(later);
    assert!(first.recover().is_none());
    assert_eq!(
        first.availability(),
        lost_authority(),
        "the recorded epoch supersedes the writer"
    );
    assert_eq!(observed.take_calls(), [Call::Open(epoch)]);
    assert!(first.retired());
    let after_release = image(root.path());
    for _ in 0..2 {
        unavailable(&mut first, handle, lost_authority());
        assert!(first.retired());
        assert_eq!(
            observed.take_calls(),
            [],
            "latch the refusal without further opens"
        );
    }
    assert_eq!(image(root.path()), after_release);
    assert_eq!(first.epoch(), epoch);
}

#[test]
fn native_same_epoch_busy_reopen_settles_after_release() {
    lost_write_after_contention(false);
}

#[test]
fn native_refused_launch_leaves_the_held_epoch_recoverable() {
    lost_write_after_contention(true);
}

struct BeforeClaim<D, F> {
    inner: D,
    epoch: Epoch,
    while_held: F,
}

impl<D: StoreDirectory, F: FnMut()> StoreDirectory for BeforeClaim<D, RefCell<F>> {
    type Handle = D::Handle;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, StoreRefusal> {
        self.inner.open(path, epoch)
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), StoreRefusal> {
        let _holder = self.inner.open(path, self.epoch)?;
        (self.while_held.borrow_mut())();
        Err(StoreRefusal::NotAByteStore)
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, StoreRefusal> {
        self.inner.open_next_when(dir, admit)
    }

    fn close(&self, handle: Self::Handle) -> Result<(), StoreRefusal> {
        self.inner.close(handle)
    }

    fn destroy(&self, path: &Path) -> Result<(), StoreRefusal> {
        self.inner.destroy(path)
    }
}

fn lost_write_after_contention(refused_launch: bool) {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut writer);
    let title = b"answer lost";
    let epoch = writer.epoch();
    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    writer.post(Posted {
        capability: 1,
        work: write(title),
    });
    assert!(writer.step().is_none());
    assert_eq!(
        writer.failure(),
        Some(Failure::Load(Error::Collection(
            CollectionRefusal::HostFailure
        )))
    );
    let mut while_held = || {
        observed.take_calls();
        assert!(writer.recover().is_none());
        assert_eq!(writer.availability(), Availability::Unsettled);
        assert_eq!(
            writer.failure(),
            Some(Failure::Load(Error::Collection(CollectionRefusal::Busy)))
        );
        assert!(!writer.retired());
        assert!(matches!(writer.held(), Some(Held::Write { .. })));
        assert_eq!(observed.take_calls(), [Call::Open(epoch)]);
    };
    if refused_launch {
        // Pause the losing open between leasing the native directory and refusing it.
        let directory = BeforeClaim {
            inner: native(),
            epoch,
            while_held: RefCell::new(while_held),
        };
        let refused = Writer::<_, ()>::launch(directory, &path, partition(2));
        assert!(matches!(
            refused,
            Err(Refused::Store(StoreRefusal::NotAByteStore))
        ));
        let wrong_partition = NativeDirectory::new(8, Default::default());
        let refused = Writer::<_, ()>::launch(wrong_partition, &path, partition(2));
        assert!(matches!(
            refused,
            Err(Refused::Store(StoreRefusal::DifferentPartition))
        ));
    } else {
        let holder = native().open(&path, epoch).unwrap();
        while_held();
        drop(holder);
    }

    let answer = writer
        .recover()
        .expect("the same writer can settle the call");
    assert_eq!(answer.capability, 1);
    assert_eq!(writer.availability(), Availability::Ready);
    let handle = Handle {
        installation: [1; 16],
        number: 1,
    };
    let key = Some(title.to_vec());
    assert!(
        matches!(answer.reply, Reply::Written(Written::Saved { handle: saved, key: issued }) if saved == handle && issued == key)
    );
    assert_eq!(writer.held(), None);
    assert!(writer.recover().is_none());
    assert_eq!(writer.poll(handle), Some(Ok(Poll::Pending)));
    assert_eq!(writer.writes().unwrap().len(), 1);
    assert!(!observed
        .take_calls()
        .contains(&Call::Commit(Durability::Strict)));
}

#[test]
fn taken_over_writer_cannot_run_maintenance_or_write() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut first = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut first);
    observed.fail_maintain.set(true);
    observed.fail_open.set(true);
    assert!(first.step().is_none());
    assert!(matches!(first.availability(), Availability::Failed(_)));

    let mut later = Writer::launch(native(), &path, partition(2)).unwrap();
    certify(&mut later);
    let Reply::Written(Written::Saved { handle, .. }) = step(&mut later, 1, write(b"later")) else {
        panic!("later writer should save");
    };
    drop(later);
    let after_later = image(root.path());
    observed.take_calls();

    assert!(first.step().is_none());
    assert_eq!(
        observed.take_calls(),
        [],
        "an empty step cannot reopen or tend a taken directory"
    );
    assert!(first.recover().is_none());
    assert_eq!(first.availability(), lost_authority());
    assert_eq!(observed.take_calls(), [Call::Open(first.epoch())]);
    assert!(first.step().is_none());
    unavailable(&mut first, handle, lost_authority());
    assert_eq!(observed.take_calls(), []);
    assert_eq!(image(root.path()), after_later);
}

#[test]
fn native_lost_write_exposes_terminal_failure_and_later_outcome() {
    let root = root();
    let path = root.path().join("notes");
    // Certify a different installation before the writer that will lose the answer.
    let mut initial = Writer::launch(native(), &path, partition(1)).unwrap();
    certify(&mut initial);
    drop(initial);
    let observed = Rc::new(Observed::default());
    let mut first = Writer::launch(observed.directory(native()), &path, partition(2)).unwrap();
    certify(&mut first);
    let title = b"answer lost";
    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    first.post(Posted {
        capability: 1,
        work: write(title),
    });
    assert!(first.step().is_none());
    let handle = Handle {
        installation: [1; 16],
        number: 1,
    };
    let (operation, key) = notes::encode_saved(&super::road::add(title)).unwrap();
    let held = Held::Write {
        handle,
        key: key.clone(),
    };
    assert_eq!(first.held(), Some(held.clone()));
    assert!(!first.retired());

    let mut later = Writer::launch(native(), &path, partition(3)).unwrap();
    certify(&mut later);
    assert_eq!(later.poll(handle), Some(Ok(Poll::Pending)));
    let saved = later.writes().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].handle, handle);
    assert_eq!(saved[0].operation, operation);
    assert_eq!(later.window().unwrap()[0].key, key.unwrap());
    assert_eq!(later.held(), None);
    drop(later);
    let after_later = image(root.path());
    observed.take_calls();

    assert!(first.recover().is_none());
    assert_eq!(first.availability(), Availability::Unsettled);
    assert!(
        first.retired(),
        "the grant records permanent loss of its epoch"
    );
    assert_eq!(
        first.failure(),
        Some(Failure::Load(Error::Collection(
            CollectionRefusal::LostAuthority
        ))),
        "the session names the load that blocked settlement"
    );
    assert_eq!(observed.take_calls(), [Call::Open(first.epoch())]);
    first.post(Posted {
        capability: 2,
        work: write(b"queued"),
    });
    for _ in 0..2 {
        assert!(first.step().is_none());
        assert!(first.recover().is_none());
        assert_eq!(first.held(), Some(held.clone()));
        assert!(first.retired());
        assert!(!first.owed());
        assert_eq!(observed.take_calls(), []);
    }
    assert_eq!(image(root.path()), after_later);
}

#[test]
fn native_later_poll_reports_the_write_that_reused_the_number() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut first = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut first);
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    observed.fail_open.set(true);
    first.post(Posted {
        capability: 1,
        work: write(b"absent"),
    });
    assert!(first.step().is_none());
    let Some(Held::Write { handle, .. }) = first.held() else {
        panic!("the old writer keeps the write's handle");
    };

    let mut later = Writer::launch(native(), &path, partition(2)).unwrap();
    certify(&mut later);
    assert_eq!(later.poll(handle), Some(Ok(Poll::NotSaved)));
    assert!(matches!(
        step(&mut later, 2, write(b"later")),
        Reply::Written(Written::Saved { handle: issued, .. }) if issued == handle
    ));
    assert_eq!(
        later.poll(handle),
        Some(Ok(Poll::Pending)),
        "the later poll looks up the number even when another intent used it"
    );
    assert_eq!(
        notes::row_parts(&later.window().unwrap()[0].row).unwrap().0,
        b"later"
    );
    drop(later);
    let after_later = image(root.path());
    observed.take_calls();

    assert!(first.recover().is_none());
    assert_eq!(first.availability(), Availability::Unsettled);
    assert_eq!(observed.take_calls(), [Call::Open(first.epoch())]);
    assert!(first.retired());
    assert!(first.recover().is_none());
    assert!(first.step().is_none());
    assert!(observed.take_calls().is_empty());
    assert_eq!(image(root.path()), after_later);
}

#[test]
fn native_engine_reopen_failure_releases_the_lease_for_retry() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Failed(_))
    ));
    observed.fail_get.set(Some(StoreRefusal::NotAByteStore));
    assert!(writer.recover().is_none());
    assert!(matches!(writer.availability(), Availability::Failed(_)));
    assert_eq!(
        writer.failure(),
        Some(Failure::Load(Error::Collection(
            CollectionRefusal::HostFailure
        )))
    );
    assert_eq!(writer.writes(), None);
    assert!(writer.recover().is_none());
    assert_eq!(writer.availability(), Availability::Ready);
    assert_eq!(writer.epoch(), 1);
}

#[test]
fn native_binding_refusal_precedes_claiming_the_directory() {
    let root = root();
    let path = root.path().join("notes");
    let mut settings = partition(1);
    settings.binding.drafts = settings.binding.notes;
    let before = image(root.path());
    assert!(matches!(
        Writer::<_, ()>::launch(native(), &path, settings),
        Err(Refused::Binding)
    ));
    assert_eq!(image(root.path()), before);
}

const ASCENDING_KEY: Projection = Projection {
    field: 1,
    descending: false,
};
const ASCENDING_TITLE: Projection = Projection {
    field: 2,
    descending: false,
};

fn refuse_notes_binding(primary: &[u32], order: &[Projection]) {
    let root = root();
    let path = root.path().join("notes");
    let collections = [
        Collection {
            primary,
            order,
            ..super::CATALOG.collections[0]
        },
        Collection {
            ..super::CATALOG.collections[1]
        },
    ];
    let catalog = Descriptor {
        collections: &collections,
        ..super::CATALOG
    };
    let settings = Partition {
        catalog: &catalog,
        notes_name: "journal",
        ..partition(1)
    };
    match Writer::<_, ()>::launch(native(), &path, settings) {
        Ok(_) => panic!("writer launched with an unsupported Notes binding"),
        Err(error) if primary == [1] => {
            assert_eq!(error, Refused::Order("journal".into()));
        }
        Err(error) => assert_eq!(error, Refused::Binding),
    }
    assert!(!path.exists());
}

#[test]
fn native_notes_binding_refuses_no_order() {
    refuse_notes_binding(&[1], &[]);
}

#[test]
fn native_notes_binding_refuses_descending_key_order() {
    refuse_notes_binding(
        &[1],
        &[Projection {
            descending: true,
            ..ASCENDING_KEY
        }],
    );
}

#[test]
fn native_notes_binding_refuses_another_field_first() {
    let body = Projection {
        field: 3,
        descending: false,
    };
    refuse_notes_binding(&[1], &[ASCENDING_TITLE, body, ASCENDING_KEY]);
}

#[test]
fn native_notes_binding_refuses_another_field_after_the_key() {
    refuse_notes_binding(&[1], &[ASCENDING_KEY, ASCENDING_TITLE]);
}

#[test]
fn native_notes_binding_refuses_a_two_field_primary_key() {
    refuse_notes_binding(&[1, 2], &[ASCENDING_KEY]);
}

#[test]
fn native_notes_binding_launches_with_the_ascending_key() {
    let root = root();
    let writer =
        Writer::<_, ()>::launch(native(), &root.path().join("notes"), partition(1)).unwrap();
    assert_eq!(writer.availability(), Availability::Opened);
}

#[test]
fn native_notes_binding_requires_numbers_by_place() {
    let root = root();
    let existing = root.path().join("existing");
    let absent = root.path().join("absent");
    let mut writer = Writer::launch(native(), &existing, partition(1)).unwrap();
    certify(&mut writer);
    let mut server = Server::start(super::INCARNATION, ServerLimits::V1, 0);
    server.register([1; 16]);
    assert!(matches!(
        step(&mut writer, 1, write(b"kept")),
        Reply::Written(Written::Saved { .. })
    ));
    let reply = server.request(&writer.request().unwrap());
    assert!(matches!(
        step(&mut writer, 2, Work::Install(reply)),
        Reply::Installed(Installed::Installed)
    ));
    assert_eq!(writer.waiting(), Some(0));
    let rows = writer.window().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, b"kept");
    let epoch = writer.epoch();
    drop(writer);

    let before = image(root.path());
    let observed = Rc::new(Observed::default());
    for numbers in [[1, 7, 8], [0, 1, 2], [2, 1, 3]] {
        let notes = &super::CATALOG.collections[0];
        let fields: [_; 3] = std::array::from_fn(|place| Field {
            number: numbers[place],
            ..notes.fields[place]
        });
        let catalog = Descriptor {
            collections: &[
                Collection {
                    fields: &fields,
                    primary: &[numbers[0]],
                    order: &[Projection {
                        field: numbers[0],
                        ..ASCENDING_KEY
                    }],
                    ..*notes
                },
                Collection {
                    ..super::CATALOG.collections[1]
                },
            ],
            ..super::CATALOG
        };
        catalog.validate_with_local_collections().unwrap();
        let settings = Partition {
            catalog: &catalog,
            ..partition(2)
        };
        for path in [&absent, &existing] {
            let launch =
                Writer::<_, ()>::launch(observed.directory(native()), path, settings).map(|_| ());
            assert!(
                matches!(launch, Err(Refused::Binding)),
                "{numbers:?}: {launch:?}"
            );
            assert!(observed.take_calls().is_empty());
            assert_eq!(image(root.path()), before);
        }
    }

    let reopened = Writer::<_, ()>::launch(native(), &existing, partition(2)).unwrap();
    assert_eq!(reopened.epoch(), epoch + 1);
    assert_eq!(reopened.read(Start::Low, 1), Some(rows));
}

#[test]
fn native_wrong_peer_stops_requests_but_keeps_local_calls_available() {
    use exact_sync_api::{Stopped, Write};
    use exact_sync_reference::{Limits, Server};

    let root = root();
    let mut writer = Writer::launch(native(), &root.path().join("notes"), partition(1)).unwrap();
    certify(&mut writer);
    let ready = writer.revision();
    let mut server = Server::start(super::INCARNATION + 1, Limits::V1, 0);
    let reply = server.request(&writer.request().unwrap());
    assert!(matches!(
        step(&mut writer, 1, Work::Install(reply)),
        Reply::Installed(Installed::RefusedByServer(2))
    ));
    assert_eq!(writer.stopped(), Stopped::WrongPeer);
    assert_eq!(writer.request(), None);
    assert_eq!(writer.revision(), ready + 1);
    let saved = step(&mut writer, 2, write(b"local"));
    let Reply::Written(Written::Saved { handle, .. }) = saved else {
        panic!("local call should still save: {saved:?}");
    };
    assert_eq!(
        writer
            .writes()
            .unwrap()
            .iter()
            .map(|Write { handle, .. }| *handle)
            .collect::<Vec<_>>(),
        [handle]
    );
    assert_eq!(writer.stopped(), Stopped::WrongPeer);
    assert!(writer.request().is_none());
}

#[test]
fn nonsuperseded_open_refusals_leave_a_held_call_recoverable() {
    use exact_store_api::StoreKind;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    for (index, (refusal, cause)) in [
        (
            StoreRefusal::NotAByteStore,
            CollectionRefusal::IncompatibleStore,
        ),
        (
            StoreRefusal::UnsupportedFormat { version: 99 },
            CollectionRefusal::IncompatibleStore,
        ),
        #[cfg(not(target_arch = "wasm32"))]
        (
            StoreRefusal::DifferentStoreKind {
                found: StoreKind::NumberedFiles,
            },
            CollectionRefusal::IncompatibleStore,
        ),
        (
            StoreRefusal::CannotRecover("damaged".into()),
            CollectionRefusal::IncompatibleStore,
        ),
        (StoreRefusal::Full, CollectionRefusal::Full),
        (
            StoreRefusal::HostFailure("host refused open".into()),
            CollectionRefusal::HostFailure,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let capability = index + 1;
        let handle = Handle {
            installation: [1; 16],
            number: capability as u64,
        };
        observed.lose_commit.set(Some(LostCommit { applied: true }));
        observed.fail_open.set(true);
        writer.post(Posted {
            capability,
            work: write(b"held"),
        });
        assert!(writer.step().is_none());
        let held = writer.held();
        assert!(matches!(held, Some(Held::Write { handle: kept, .. }) if kept == handle));
        observed.take_calls();

        observed.refuse_open.set(Some(refusal.clone()));
        assert!(writer.recover().is_none());
        assert!(
            !writer.retired(),
            "{refusal:?} must leave the writer active"
        );
        assert_eq!(
            writer.failure(),
            Some(Failure::Load(Error::Collection(cause)))
        );
        assert_eq!(writer.held(), held);
        assert_eq!(observed.take_calls(), [Call::Open(writer.epoch())]);

        let answer = writer
            .recover()
            .expect("the next round should settle the call");
        assert_eq!(answer.capability, capability);
        assert!(
            matches!(answer.reply, Reply::Written(Written::Saved { handle: saved, .. }) if saved == handle)
        );
        assert_eq!(
            observed.take_calls().first(),
            Some(&Call::Open(writer.epoch()))
        );
        assert!(writer.recover().is_none());
    }
}

#[test]
fn retired_recovery_preserves_every_read_and_calls_nothing() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut writer);
    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    writer.post(Posted {
        capability: 1,
        work: write(b"held at retirement"),
    });
    assert!(writer.step().is_none());
    let later = Writer::<_, ()>::launch(native(), &path, partition(2)).unwrap();
    drop(later);
    assert!(writer.recover().is_none());
    assert!(writer.retired());
    assert!(matches!(writer.held(), Some(Held::Write { .. })));
    let reads = (
        writer.revision(),
        writer.failure(),
        writer.availability(),
        writer.held(),
    );
    observed.take_calls();

    for _ in 0..3 {
        assert!(writer.recover().is_none());
        assert_eq!(writer.revision(), reads.0);
        assert_eq!(writer.failure(), reads.1);
        assert_eq!(writer.availability(), reads.2);
        assert_eq!(writer.held(), reads.3);
        assert_eq!(observed.take_calls(), []);
    }
}

struct BeforeFirstHead(NativeDirectory);

impl StoreDirectory for BeforeFirstHead {
    type Handle = <NativeDirectory as StoreDirectory>::Handle;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, StoreRefusal> {
        self.0.open(path, epoch)
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), StoreRefusal> {
        use std::os::unix::fs::FileExt;

        // The native slots file starts with three 4 KiB roots. Reconstruct the cut
        // after the new root synced and before any head for it was written.
        const ROOT_BYTES: usize = 3 * 4096;
        let slots = self.0.active(path)?.join("0");
        let before = fs::read(&slots).unwrap();
        drop(self.0.open_next(path)?);
        let after = fs::read(&slots).unwrap();
        assert_ne!(before[..ROOT_BYTES], after[..ROOT_BYTES]);
        assert_ne!(before[ROOT_BYTES..], after[ROOT_BYTES..]);
        let file = fs::OpenOptions::new().write(true).open(&slots).unwrap();
        file.write_all_at(&before[ROOT_BYTES..], ROOT_BYTES as u64)
            .unwrap();
        file.sync_all().unwrap();
        Err(StoreRefusal::HostFailure("first head was refused".into()))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, StoreRefusal> {
        self.0.open_next_when(dir, admit)
    }

    fn close(&self, store: Self::Handle) -> Result<(), StoreRefusal> {
        self.0.close(store)
    }

    fn destroy(&self, path: &Path) -> Result<(), StoreRefusal> {
        self.0.destroy(path)
    }
}

#[test]
fn refused_launch_can_raise_the_epoch_without_changing_rows() {
    use exact_store_api::{Range, Store};
    use std::ops::Bound;

    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut writer);
    assert!(matches!(
        step(&mut writer, 1, write(b"kept row")),
        Reply::Written(Written::Saved { .. })
    ));
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    observed.fail_open.set(true);
    writer.post(Posted {
        capability: 2,
        work: write(b"unknown write"),
    });
    assert!(writer.step().is_none());
    let held = writer.held();
    assert!(matches!(held, Some(Held::Write { .. })));
    let epoch = writer.epoch();
    let rows = |epoch| {
        let handle = native().open(&path, epoch).unwrap();
        let mut rows = Vec::new();
        handle
            .range(
                Range {
                    lo: Bound::Unbounded,
                    hi: Bound::Unbounded,
                    limit: usize::MAX,
                    reverse: false,
                },
                &mut |key, value| {
                    rows.push((key.to_vec(), value.to_vec()));
                    true
                },
            )
            .unwrap();
        rows
    };
    let before = rows(epoch);
    assert!(!before.is_empty());

    let launched = Writer::<_, ()>::launch(BeforeFirstHead(native()), &path, partition(2));
    assert!(matches!(
        launched,
        Err(Refused::Store(StoreRefusal::HostFailure(_)))
    ));
    observed.take_calls();
    assert!(writer.recover().is_none());
    assert!(writer.retired());
    assert_eq!(writer.held(), held);
    assert_eq!(
        writer.failure(),
        Some(Failure::Load(Error::Collection(
            CollectionRefusal::LostAuthority
        )))
    );
    assert_eq!(observed.take_calls(), [Call::Open(epoch)]);
    assert_eq!(rows(epoch + 1), before);
}
