use std::{cell::RefCell, path::Path, rc::Rc};

use exact_collection::Engine;
use exact_collection_api::Value;
use exact_store_api::{Refusal, StoreDirectory};
use exact_sync_api::{
    Availability, Dismissed, Edit, Edited, Handle, Installed, Poll, Start, ViewRow, Write, Written,
};
use exact_sync_client::notes;
use exact_sync_reference::{Limits, Server};
use exact_sync_writer::{Held, Posted, Reply, Work, Writer};

use super::{
    native, partition, road::add, root, step, Call, LostCommit, Observed, BINDING, CATALOG,
    INCARNATION,
};

pub fn draft(value: &[u8]) -> Edit {
    Edit {
        key: b"draft".to_vec(),
        value: Some(value.to_vec()),
    }
}

pub fn stored_draft(engine: &Engine<'_, impl exact_store_api::Store>) -> Option<Vec<Value>> {
    engine
        .lookup(
            BINDING.drafts.collection,
            &[Value::Bytes(b"draft".to_vec())],
        )
        .unwrap()
        .map(|row| row.fields)
}

fn certify<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>) {
    assert!(matches!(
        step(writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
}

fn post<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>, capability: usize, work: Work) {
    writer.post(Posted { capability, work });
}

fn write(title: &[u8], edits: Vec<Edit>) -> Work {
    Work::Write {
        intent: add(title),
        edits,
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Write,
    Dismiss,
    Edit,
    Install,
}

struct Expected {
    held: Held,
    reply: Reply,
    window: Vec<ViewRow>,
    writes: Vec<Write>,
    draft: Option<Vec<u8>>,
    position: u64,
}

fn prepare<D: StoreDirectory>(
    writer: &mut Writer<'_, D, usize>,
    kind: Kind,
    applied: bool,
) -> (Work, Expected) {
    let handle = Handle {
        installation: [1; 16],
        number: 1,
    };
    let mut expected = Expected {
        held: Held::Edit,
        reply: Reply::Edited(Edited::Edited),
        window: vec![],
        writes: vec![],
        draft: None,
        position: 0,
    };
    let work = match kind {
        Kind::Write => {
            let (operation, key) = notes::encode_saved(&add(b"new")).unwrap();
            expected.held = Held::Write {
                handle,
                key: key.clone(),
            };
            expected.reply = Reply::Written(if applied {
                expected.writes.push(Write {
                    handle,
                    refused: None,
                    operation,
                });
                expected.window.push(ViewRow {
                    key: key.clone().unwrap(),
                    row: notes::row(b"new", b""),
                    pending: true,
                });
                expected.draft = Some(b"new".to_vec());
                Written::Saved { handle, key }
            } else {
                Written::NotApplied
            });
            write(b"new", vec![draft(b"new")])
        }
        Kind::Dismiss => {
            let too_long = [b'x'; 65];
            let mut server = Server::start(INCARNATION, Limits::V1, 0);
            server.register(handle.installation);
            keep_refusal(writer, &mut server, handle, &too_long);
            expected.position = 1;
            expected.held = Held::Dismiss;
            expected.reply = Reply::Dismissed(if applied {
                Dismissed::Dismissed
            } else {
                let (operation, _) = notes::encode_saved(&add(&too_long)).unwrap();
                expected.writes.push(Write {
                    handle,
                    refused: Some(1),
                    operation,
                });
                Dismissed::NotApplied
            });
            expected.draft = Some(if applied { b"new" } else { b"old" }.to_vec());
            Work::Dismiss {
                handle,
                edits: vec![draft(b"new")],
            }
        }
        Kind::Edit => {
            expected.draft = Some(b"new".to_vec());
            Work::Edit(vec![draft(b"new")])
        }
        Kind::Install => {
            let mut server = Server::start(INCARNATION, Limits::V1, 0);
            server.register(handle.installation);
            server.other(&notes::operation(0, b"remote", Some(b"new")).unwrap());
            expected.held = Held::Install;
            expected.reply = Reply::Installed(Installed::Reopened);
            if applied {
                expected.window.push(ViewRow {
                    key: b"remote".to_vec(),
                    row: notes::row(b"new", b""),
                    pending: false,
                });
                expected.position = 1;
            }
            Work::Install(server.request(&writer.request().unwrap()))
        }
    };
    (work, expected)
}

fn keep_refusal<D: StoreDirectory>(
    writer: &mut Writer<'_, D, usize>,
    server: &mut Server,
    handle: Handle,
    title: &[u8],
) {
    assert!(
        matches!(step(writer, 1, write(title, vec![draft(b"old")])), Reply::Written(Written::Saved { handle: saved, .. }) if saved == handle)
    );
    let bytes = server.request(&writer.request().unwrap());
    assert!(matches!(
        step(writer, 2, Work::Install(bytes)),
        Reply::Installed(Installed::Installed)
    ));
    assert_eq!(writer.poll(handle), Some(Ok(Poll::Refused(1))));
}

fn image_after_close(path: &Path, epoch: u64, expected: Expected) {
    let mut reopened = Writer::launch(native(), path, partition(2)).unwrap();
    assert_eq!(reopened.window(), Some(expected.window));
    certify(&mut reopened);
    assert_eq!(reopened.writes(), Some(expected.writes));
    assert_eq!(reopened.epoch(), epoch + 1);
    drop(reopened);

    let store = native().open(path, epoch + 1).unwrap();
    let engine = Engine::new_with_local_collections(&CATALOG, store).unwrap();
    assert_eq!(
        stored_draft(&engine),
        expected
            .draft
            .map(|value| vec![Value::Bytes(b"draft".to_vec()), Value::Bytes(value)])
    );
    let tokens = engine.resume(BINDING.source).unwrap().tokens;
    let position = if tokens.is_empty() {
        0
    } else {
        u64::from_be_bytes(tokens.try_into().unwrap())
    };
    assert_eq!(position, expected.position);
}

mod native_lost_calls_answer_once_from_the_store {
    macro_rules! cases {
        ($module:ident, $kind:ident) => {
            mod $module {
                use super::super::{check_native_lost_call, Kind};

                #[test]
                fn absent_at_call() {
                    check_native_lost_call(Kind::$kind, false, false);
                }

                #[test]
                fn absent_at_recovery() {
                    check_native_lost_call(Kind::$kind, false, true);
                }

                #[test]
                fn applied_at_call() {
                    check_native_lost_call(Kind::$kind, true, false);
                }

                #[test]
                fn applied_at_recovery() {
                    check_native_lost_call(Kind::$kind, true, true);
                }
            }
        };
    }

    cases!(write, Write);
    cases!(dismiss, Dismiss);
    cases!(edit, Edit);
    cases!(install, Install);
}

fn check_native_lost_call(kind: Kind, applied: bool, defer: bool) {
    println!("{kind:?}, applied={applied}, defer={defer}");
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    certify(&mut writer);
    let (work, expected) = prepare(&mut writer, kind, applied);
    observed.take_calls();
    observed.lose_commit.set(Some(LostCommit { applied }));
    observed.fail_open.set(defer);
    post(&mut writer, 3, work);
    let stepped = writer.step();
    let calls = observed.take_calls();
    let commits = calls
        .iter()
        .filter(|call| matches!(call, Call::Commit(_)))
        .count();
    let wanted = if matches!(kind, Kind::Edit) && !defer {
        2
    } else {
        1
    };
    assert_eq!(commits, wanted, "only edits can replay, once");
    assert!(calls.contains(&Call::Open(writer.epoch())));
    let answer = if defer {
        assert!(
            stepped.is_none(),
            "a call with unknown outcome keeps its capability"
        );
        assert_eq!(writer.held(), Some(expected.held.clone()));
        assert_eq!(writer.availability(), Availability::Unsettled);
        assert!(writer.failure().is_some());
        assert!(writer.step().is_none());
        assert_eq!(observed.take_calls(), []);
        writer.recover()
    } else {
        stepped
    }
    .expect("the successful round must answer");
    assert_eq!(answer.capability, 3);
    match (answer.reply, &expected.reply) {
        (Reply::Written(answer), Reply::Written(expected)) => {
            assert_eq!(&answer, expected)
        }
        (Reply::Dismissed(answer), Reply::Dismissed(expected)) => {
            assert_eq!(&answer, expected)
        }
        (Reply::Edited(answer), Reply::Edited(expected)) => {
            assert_eq!(&answer, expected)
        }
        (Reply::Installed(answer), Reply::Installed(expected)) => {
            assert_eq!(&answer, expected)
        }
        (answer, expected) => panic!("expected {expected:?}, got {answer:?}"),
    }
    assert!(
        writer.recover().is_none(),
        "a capability is answered exactly once"
    );
    assert_eq!(writer.held(), None);
    assert_eq!(writer.availability(), Availability::Ready);
    assert_eq!(writer.window().as_ref(), Some(&expected.window));
    assert_eq!(
        writer.writes().as_ref(),
        Some(&expected.writes),
        "recovery never posts the intent again"
    );
    assert!(writer.step().is_none());
    let epoch = writer.epoch();
    drop(writer);
    image_after_close(&path, epoch, expected);
}

#[test]
fn three_posts_wait_behind_the_held_capability() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_load_on_open.set(Some(Refusal::Full));
    post(&mut writer, 1, write(b"held", vec![]));
    assert!(writer.step().is_none());
    assert!(matches!(writer.held(), Some(Held::Write { .. })));
    assert!(matches!(
        writer.failure(),
        Some(exact_sync_api::Failure::Load(_))
    ));
    assert!(writer.owed(), "the live engine still owes a slice");
    observed.take_calls();
    assert!(writer.step().is_none());
    assert_eq!(
        observed.take_calls(),
        [],
        "an empty step leaves maintenance waiting too"
    );
    for capability in [2, 3, 4] {
        post(&mut writer, capability, write(b"queued", vec![]));
    }
    for _ in 0..3 {
        assert!(
            writer.step().is_none(),
            "queued work must wait for recovery"
        );
        assert_eq!(observed.take_calls(), []);
    }
    let recovered = writer.recover().unwrap();
    assert_eq!(
        recovered.capability, 1,
        "deliver to the site that lost its answer"
    );
    assert!(
        matches!(recovered.reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == 1)
    );
    for capability in [2, 3, 4] {
        let answer = writer.step().unwrap();
        assert_eq!(answer.capability, capability);
        assert!(
            matches!(answer.reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == capability as u64)
        );
    }
    assert_eq!(writer.waiting(), Some(4));
    assert!(writer.step().is_none());
}

#[test]
fn recovery_releases_its_window_and_answers_no_unheld_call() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    let (work, _) = prepare(&mut writer, Kind::Install, true);
    assert!(matches!(
        step(&mut writer, 1, work),
        Reply::Installed(Installed::Installed)
    ));
    let rows = writer.window();
    assert_eq!(rows.as_ref().unwrap().len(), 1);
    for _ in 0..2 {
        observed.take_calls();
        assert!(writer.recover().is_none());
        assert_eq!(writer.availability(), Availability::Ready);
        assert_eq!(writer.window(), rows);
        assert!(
            observed.take_calls().contains(&Call::Range),
            "recovery loaded its stored position"
        );
    }
}

#[test]
fn dropping_the_writer_drops_held_and_posted_capabilities() {
    struct Capability(usize, Rc<RefCell<Vec<usize>>>);
    impl Drop for Capability {
        fn drop(&mut self) {
            self.1.borrow_mut().push(self.0);
        }
    }
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let drops = Rc::new(RefCell::new(Vec::new()));
    let mut writer = Writer::launch(observed.directory(native()), &path, partition(1)).unwrap();
    writer.post(Posted {
        capability: Capability(0, Rc::clone(&drops)),
        work: Work::Certify,
    });
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Ready)
    ));
    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    writer.post(Posted {
        capability: Capability(1, Rc::clone(&drops)),
        work: write(b"held", vec![]),
    });
    assert!(writer.step().is_none());
    writer.post(Posted {
        capability: Capability(2, Rc::clone(&drops)),
        work: write(b"queued", vec![]),
    });
    assert_eq!(*drops.borrow(), [0]);
    observed.take_calls();
    drop(writer);
    drops.borrow_mut().sort_unstable();
    assert_eq!(*drops.borrow(), [0, 1, 2]);
    assert!(observed.take_calls().is_empty());
    let mut reopened = Writer::launch(native(), &path, partition(2)).unwrap();
    certify(&mut reopened);
    assert_eq!(reopened.waiting(), Some(1));
    assert_eq!(
        notes::row_parts(&reopened.window().unwrap()[0].row)
            .unwrap()
            .0,
        b"held"
    );
}

#[test]
fn kept_replace_remove_and_append_have_no_key() {
    use exact_sync_api::Intent;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    let Reply::Written(Written::Saved { key: Some(key), .. }) =
        step(&mut writer, 1, write(b"note", vec![]))
    else {
        panic!("the initial add should save");
    };
    for (number, intent) in [
        Intent::Replace {
            key: key.clone(),
            title: b"renamed".to_vec(),
        },
        Intent::Append {
            key: key.clone(),
            text: b"body".to_vec(),
        },
        Intent::Remove { key },
    ]
    .into_iter()
    .enumerate()
    {
        let capability = number + 2;
        let handle = Handle {
            installation: [1; 16],
            number: capability as u64,
        };
        observed.lose_commit.set(Some(LostCommit { applied: true }));
        observed.fail_open.set(true);
        post(
            &mut writer,
            capability,
            Work::Write {
                intent,
                edits: vec![],
            },
        );
        assert!(writer.step().is_none());
        assert_eq!(writer.held(), Some(Held::Write { handle, key: None }));
        let answer = writer.recover().expect("the stored write should settle");
        assert_eq!(answer.capability, capability);
        let Reply::Written(saved) = answer.reply else {
            panic!("expected a write reply");
        };
        assert_eq!(saved, Written::Saved { handle, key: None });
        assert!(writer.recover().is_none());
    }
}

#[test]
fn a_kept_edit_survives_a_refused_replay_commit() {
    use exact_collection_api::Refusal as CollectionRefusal;
    use exact_sync_api::{CallError, Failure};
    use exact_sync_device::Error;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    observed.fail_open.set(true);
    post(&mut writer, 1, Work::Edit(vec![draft(b"keep this edit")]));
    assert!(writer.step().is_none());
    assert_eq!(writer.held(), Some(Held::Edit));

    observed.take_calls();
    observed
        .refuse_commits
        .borrow_mut()
        .push_back(Refusal::Full);
    assert!(writer.recover().is_none());
    assert_eq!(writer.held(), Some(Held::Edit));
    assert_eq!(
        writer.failure(),
        Some(Failure::Commit(CallError::Store(Error::Collection(
            CollectionRefusal::Full,
        ))))
    );
    let calls = observed.take_calls();
    assert_eq!(calls.first(), Some(&Call::Open(writer.epoch())));
    assert_eq!(
        calls
            .iter()
            .filter(|call| matches!(call, Call::Commit(_)))
            .count(),
        1
    );

    let answer = writer.recover().expect("the next replay should settle");
    assert_eq!(answer.capability, 1);
    assert!(matches!(answer.reply, Reply::Edited(Edited::Edited)));
    assert_eq!(writer.held(), None);
    assert!(writer.recover().is_none());
}

#[test]
fn successive_lost_calls_each_keep_and_return_their_own_capability() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);

    let refused = Handle {
        installation: [1; 16],
        number: 1,
    };
    let mut server = Server::start(INCARNATION, Limits::V1, 0);
    server.register(refused.installation);
    keep_refusal(&mut writer, &mut server, refused, &[b'x'; 65]);
    let dismiss = Work::Dismiss {
        handle: refused,
        edits: vec![],
    };
    let hold_and_recover = |writer: &mut Writer<'_, _, _>, capability, work, expected| {
        observed.lose_commit.set(Some(LostCommit { applied: true }));
        observed.fail_open.set(true);
        post(writer, capability, work);
        assert!(
            writer.step().is_none(),
            "call {capability} should keep its answer"
        );
        assert_eq!(writer.held(), Some(expected));
        let answer = writer.recover().expect("the held call should settle");
        assert_eq!(answer.capability, capability);
        assert_eq!(writer.held(), None);
        assert!(writer.recover().is_none());
        answer.reply
    };
    let epoch = writer.epoch();
    for (number, title) in [(2, b"lost write 2"), (3, b"lost write 3")] {
        let handle = Handle {
            installation: [1; 16],
            number,
        };
        let key = Some(title.to_vec());
        let held = Held::Write {
            handle,
            key: key.clone(),
        };
        let reply = hold_and_recover(&mut writer, number as usize + 1, write(title, vec![]), held);
        let Reply::Written(answer) = reply else {
            panic!("expected a write reply")
        };
        assert_eq!(answer, Written::Saved { handle, key });
    }
    assert!(matches!(
        hold_and_recover(&mut writer, 5, dismiss, Held::Dismiss),
        Reply::Dismissed(Dismissed::Dismissed)
    ));
    assert!(matches!(
        hold_and_recover(
            &mut writer,
            6,
            Work::Edit(vec![draft(b"last draft")]),
            Held::Edit
        ),
        Reply::Edited(Edited::Edited)
    ));

    server.other(&notes::operation(0, b"remote", Some(b"installed")).unwrap());
    let bytes = server.request(&writer.request().unwrap());
    assert!(matches!(
        hold_and_recover(&mut writer, 7, Work::Install(bytes), Held::Install),
        Reply::Installed(Installed::Reopened)
    ));
    assert_eq!(writer.epoch(), epoch);
    assert!(writer
        .window()
        .unwrap()
        .iter()
        .any(|row| row.key == b"remote" && !row.pending));
}

#[test]
fn a_held_edit_tends_one_slice_per_recovery_round_after_a_busy_replay() {
    use exact_store_api::Durability;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    observed
        .lose_commit
        .set(Some(LostCommit { applied: false }));
    observed.fail_open.set(true);
    post(&mut writer, 1, Work::Edit(vec![draft(b"replayed")]));
    assert!(writer.step().is_none());
    assert_eq!(writer.held(), Some(Held::Edit));
    observed.take_calls();

    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), []);
    assert_eq!(writer.held(), Some(Held::Edit));

    observed
        .refuse_commits
        .borrow_mut()
        .push_back(Refusal::Busy);
    assert!(writer.recover().is_none());
    assert_eq!(writer.held(), Some(Held::Edit));
    let commit = Call::Commit(Durability::Strict);
    let work_calls = |calls: Vec<Call>| {
        calls
            .into_iter()
            .filter(|call| *call == Call::Maintain || *call == commit)
            .collect::<Vec<_>>()
    };
    assert_eq!(work_calls(observed.take_calls()), [commit]);

    observed
        .maintain_replies
        .replace(Some([true, false].into()));
    assert!(writer.owed());
    assert!(writer.step().is_none());
    assert!(
        observed.take_calls().is_empty(),
        "a held call blocks ordinary steps"
    );
    while writer.owed() {
        assert!(writer.recover().is_none());
        assert_eq!(work_calls(observed.take_calls()), [Call::Maintain]);
        assert_eq!(writer.held(), Some(Held::Edit));
    }
    let answer = writer.recover().expect("the serviced replay should settle");
    assert_eq!(answer.capability, 1);
    assert!(matches!(answer.reply, Reply::Edited(Edited::Edited)));
    assert_eq!(work_calls(observed.take_calls()), [commit]);
    assert!(writer.recover().is_none());
}

#[test]
fn a_lost_certification_answers_at_once_and_recovery_certifies() {
    use exact_sync_api::{CallError, Failure};

    for applied in [false, true] {
        let root = root();
        let observed = Rc::new(Observed::default());
        let mut writer = Writer::launch(
            observed.directory(native()),
            &root.path().join("notes"),
            partition(1),
        )
        .unwrap();
        observed.take_calls();
        observed.lose_commit.set(Some(LostCommit { applied }));
        let failure = Failure::Certify(CallError::Unknown {
            number: None,
            key: None,
        });
        let answer = step(&mut writer, 1, Work::Certify);
        assert!(
            matches!(answer, Reply::Certified(Availability::Failed(cause)) if *cause == failure)
        );
        assert_eq!(writer.failure(), Some(failure));
        assert_eq!(writer.held(), None);
        assert!(!observed
            .take_calls()
            .iter()
            .any(|call| matches!(call, Call::Open(_))));

        assert!(writer.recover().is_none());
        assert_eq!(
            observed.take_calls().first(),
            Some(&Call::Open(writer.epoch()))
        );
        assert_eq!(writer.availability(), Availability::Ready);
        assert_eq!(writer.failure(), None);
        assert_eq!(writer.held(), None);
    }
}

#[test]
fn writer_read_follows_the_window_through_hold_and_relaunch() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let launch = |candidate| {
        Writer::launch(observed.directory(native()), &path, partition(candidate)).unwrap()
    };
    let check = |writer: &Writer<'_, _, usize>, stage| {
        let window = writer.window();
        for start in [Start::Low, Start::At(b"remote"), Start::After(b"remote")] {
            for limit in [0, 1, usize::MAX] {
                let expected = window.as_ref().map(|rows| {
                    rows.iter()
                        .filter(|row| match start {
                            Start::Low => true,
                            Start::At(key) => row.key.as_slice() >= key,
                            Start::After(key) => row.key.as_slice() > key,
                        })
                        .take(limit)
                        .cloned()
                        .collect()
                });
                assert_eq!(
                    writer.read(start, limit),
                    expected,
                    "{stage}: {start:?}, limit {limit}"
                );
            }
        }
    };

    let mut writer = launch(1);
    assert_eq!(writer.availability(), Availability::Opened);
    check(&writer, "loaded");
    certify(&mut writer);
    check(&writer, "certified");
    let (work, _) = prepare(&mut writer, Kind::Install, true);
    assert!(matches!(
        step(&mut writer, 1, work),
        Reply::Installed(Installed::Installed)
    ));
    assert_eq!(writer.window().as_ref().unwrap()[0].key, b"remote");
    check(&writer, "installed");

    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    post(&mut writer, 2, write(b"new", vec![]));
    assert!(writer.step().is_none());
    assert!(matches!(writer.held(), Some(Held::Write { .. })));
    assert_eq!(writer.window(), None);
    check(&writer, "held");
    assert_eq!(writer.recover().unwrap().capability, 2);
    let recovered = writer.window();
    assert_eq!(recovered.as_ref().unwrap().len(), 2);
    check(&writer, "recovered");
    drop(writer);

    let writer = launch(2);
    assert_eq!(writer.availability(), Availability::Opened);
    assert_eq!(writer.window(), recovered);
    check(&writer, "relaunched");
}
