use std::{path::Path, rc::Rc};

use exact_collection::Engine;
use exact_collection_api::{
    ApplyReply, Batch, Delta, Demand, Receipt, RecordEdit, Refusal, Resume,
};
use exact_store_api::{Durability, Store, StoreDirectory};
use exact_sync_api::{Availability, Edit, Intent, Session, Written};
use exact_sync_client::{notes, ReferenceClient};
use exact_sync_device::{CollectionPort, DevicePort};
use exact_sync_reference::{Limits as ServerLimits, Server};

use exact_sync_writer::{Answer, Partition, Posted, Reply, Work, Writer};

use super::{native, partition, root, Call, Observed, BINDING, INCARNATION};

struct DirectGrant<'a, S> {
    engine: Engine<'a, S>,
}

impl<S: Store> CollectionPort for DirectGrant<'_, S> {
    fn resume(&mut self) -> Result<Resume, Refusal> {
        self.engine.resume(BINDING.source)
    }

    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.engine
            .source_read_grant(BINDING.source, 1)
            .record(name)
    }

    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.engine
            .source_read_grant(BINDING.source, 1)
            .records(prefix, None, limit, visit)
    }

    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.engine.open_for(1, demand)
    }

    fn close_window(&mut self, lease: u64) -> Result<(), Refusal> {
        self.engine.close(lease)
    }

    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        self.engine
            .source_grant_for(BINDING.source, 1)
            .apply_with_local(batch, records, local)
    }
}

fn retained_reply(request: &[u8], retained: usize) -> Vec<u8> {
    let mut server = Server::start(INCARNATION, ServerLimits::V1, 0);
    server.register([1; 16]);
    for n in 0..retained {
        let key = format!("retained-{n}");
        server.other(&notes::operation(0, key.as_bytes(), Some(b"prior note")).unwrap());
    }
    server.request(request)
}

fn input() -> (Intent, Vec<Edit>) {
    (
        Intent::Add {
            key: b"new-note".to_vec(),
            title: b"new note".to_vec(),
        },
        vec![Edit {
            key: b"draft".to_vec(),
            value: Some(b"new note draft".to_vec()),
        }],
    )
}

fn through_writer(path: &Path, retained: usize) -> Vec<Call> {
    let observed = Rc::new(Observed::default());
    let directory = observed.directory(native());
    let mut writer = Writer::launch(directory, path, partition(1)).unwrap();
    writer.post(Posted {
        capability: (),
        work: Work::Certify,
    });
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Ready)
    ));
    let bytes = retained_reply(&writer.request().unwrap(), retained);
    writer.post(Posted {
        capability: (),
        work: Work::Install(bytes),
    });
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Installed(exact_sync_api::Installed::Installed)
    ));
    assert_eq!(writer.window().unwrap().len(), retained);
    observed.take_calls();

    let (intent, edits) = input();
    writer.post(Posted {
        capability: (),
        work: Work::Write { intent, edits },
    });
    let Some(Answer {
        capability: (),
        reply: Reply::Written(Written::Saved { .. }),
        ..
    }) = writer.step()
    else {
        panic!("one write step should save");
    };
    observed.take_calls()
}

fn open_direct<'a, S: Store>(
    handle: S,
    partition: Partition<'a>,
) -> Session<ReferenceClient, DevicePort<DirectGrant<'a, S>>> {
    let engine = Engine::new_with_local_collections(partition.catalog, handle).unwrap();
    let port = DevicePort::new(DirectGrant { engine }, partition.binding, partition.limits);
    Session::open(
        port,
        partition.incarnation,
        partition.installation,
        partition.limits,
    )
}

fn direct_session(path: &Path, retained: usize) -> Vec<Call> {
    let observed = Rc::new(Observed::default());
    let directory = observed.directory(native());
    let (handle, _) = directory.open_next(path).unwrap();
    let partition = partition(1);
    let mut session = open_direct(handle, partition);
    assert_eq!(session.certify(), Availability::Ready);
    let bytes = retained_reply(&session.request().unwrap(), retained);
    assert_eq!(
        session.install(&bytes),
        exact_sync_api::Installed::Installed
    );
    assert_eq!(session.window().unwrap().len(), retained);
    observed.take_calls();

    let (intent, edits) = input();
    assert!(matches!(
        session.write(&intent, &edits),
        Written::Saved { .. }
    ));
    observed.take_calls()
}

#[test]
fn native_write_store_cost_matches_a_direct_session() {
    let root = root();
    let expected = [
        Call::Get,
        Call::GetMany,
        Call::Range,
        Call::Commit(Durability::Strict),
    ];
    for retained in [1, 8] {
        let writer = through_writer(&root.path().join(format!("writer-{retained}")), retained);
        let direct = direct_session(&root.path().join(format!("direct-{retained}")), retained);
        assert_eq!(writer, direct, "retained rows {retained}");
        assert_eq!(writer, expected);
        println!("retained {retained}, writer {writer:?}, direct {direct:?}");
    }
}

#[test]
fn native_launch_only_commits_layout_and_reads_call_no_store_method() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    let launch = observed.take_calls();
    assert_eq!(launch.first(), Some(&Call::OpenNext));
    assert!(!launch[1..]
        .iter()
        .any(|call| matches!(call, Call::Open(_) | Call::OpenNext)));
    let commits = |calls: Vec<Call>| {
        calls
            .into_iter()
            .filter(|call| matches!(call, Call::Commit(_)))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        commits(launch),
        [Call::Commit(Durability::Strict)],
        "only the engine's first-launch layout commits",
    );

    let revision = writer.revision();
    assert_eq!(writer.window(), Some(vec![]));
    assert_eq!(writer.writes(), None);
    assert_eq!(writer.waiting(), None);
    assert_eq!(writer.request(), None);
    assert_eq!(writer.availability(), Availability::Opened);
    assert_eq!(writer.failure(), None);
    assert!(!writer.retired());
    assert_eq!(writer.stopped(), exact_sync_api::Stopped::No);
    assert_eq!(writer.held(), None);
    assert_eq!(writer.epoch(), 1);
    let handle = exact_sync_api::Handle {
        installation: [1; 16],
        number: 1,
    };
    assert_eq!(
        writer.poll(handle),
        Some(Err(exact_sync_api::CallError::Uncertified))
    );
    assert_eq!(writer.revision(), revision);
    assert!(observed.take_calls().is_empty());

    let (intent, edits) = input();
    writer.post(Posted {
        capability: (),
        work: Work::Write { intent, edits },
    });
    let answer = writer.step().unwrap();
    assert!(matches!(
        answer.reply,
        Reply::Written(Written::Unavailable(Availability::Opened))
    ));
    assert_eq!(writer.revision(), revision);
    assert!(observed.take_calls().is_empty());

    drop(writer);
    let reopened =
        Writer::<_, ()>::launch(observed.directory(native()), &path, partition(2)).unwrap();
    assert_eq!(reopened.availability(), Availability::Opened);
    assert_eq!(commits(observed.take_calls()), []);
}

#[test]
fn native_certify_store_cost_matches_a_direct_session() {
    let root = root();
    let writer_path = root.path().join("writer");
    let direct_path = root.path().join("direct");
    for candidate in [1, 2] {
        let observed = Rc::new(Observed::default());
        let mut writer = Writer::launch(
            observed.directory(native()),
            &writer_path,
            partition(candidate),
        )
        .unwrap();
        assert_eq!(writer.availability(), Availability::Opened);
        observed.take_calls();
        assert!(matches!(
            super::step(&mut writer, 1, Work::Certify),
            Reply::Certified(Availability::Ready)
        ));
        let writer_calls = observed.take_calls();

        let (store, _) = observed
            .directory(native())
            .open_next(&direct_path)
            .unwrap();
        if candidate == 2 {
            assert!(store.opened_durable());
        }
        let mut direct = open_direct(store, partition(candidate));
        assert_eq!(direct.availability(), Availability::Opened);
        observed.take_calls();
        assert_eq!(direct.certify(), Availability::Ready);
        let direct_calls = observed.take_calls();
        println!("certify launch {candidate}, writer {writer_calls:?}, direct {direct_calls:?}");
        assert_eq!(writer_calls, direct_calls);
        let strict = writer_calls
            .iter()
            .filter(|call| **call == Call::Commit(Durability::Strict))
            .count();
        assert_eq!(strict, usize::from(candidate == 1));
        if candidate == 2 {
            assert!(writer_calls.is_empty());
        }
    }
}

#[test]
fn a_second_handle_at_the_same_epoch_can_invalidate_a_held_answer() {
    use exact_sync_writer::Held;

    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    assert!(matches!(
        super::step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));

    let (intent, edits) = input();
    observed
        .lose_commit
        .set(Some(super::LostCommit { applied: false }));
    observed.fail_open.set(true);
    writer.post(Posted {
        capability: 1,
        work: Work::Write { intent, edits },
    });
    assert!(writer.step().is_none());
    let Some(Held::Write { handle, key }) = writer.held() else {
        panic!("the writer should keep the lost write");
    };

    // The store takes this handle for the original writer returning.
    let store = native().open(&path, writer.epoch()).unwrap();
    let mut second = open_direct(store, partition(1));
    assert_eq!(second.certify(), Availability::Ready);
    let other = Intent::Add {
        key: b"new-note".to_vec(),
        title: b"another note".to_vec(),
    };
    assert_eq!(
        second.write(&other, &[]),
        Written::Saved {
            handle,
            key: key.clone()
        }
    );
    drop(second);

    let answer = writer
        .recover()
        .expect("the writer sees the same saved number");
    assert_eq!(answer.capability, 1);
    assert!(
        matches!(answer.reply, Reply::Written(Written::Saved { handle: saved, key: issued }) if saved == handle && issued == key)
    );
    assert_eq!(
        writer.window().unwrap()[0].row,
        notes::row(b"another note", b"")
    );
}
