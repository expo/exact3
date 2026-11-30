#[path = "support/changed.rs"]
mod changed;
#[path = "support/faults.rs"]
mod faults;
#[path = "support/history.rs"]
mod history;
#[cfg(unix)]
#[path = "support/native.rs"]
mod native;
#[path = "support/session_handoff.rs"]
mod session_handoff;
#[path = "support/session_road.rs"]
mod session_road;
mod support;
#[path = "support/timings.rs"]
mod timings;

use std::{cell::Cell, collections::BTreeSet, rc::Rc};

use exact_collection_api::Refusal;
use exact_store_api::{MAX_BATCH_BYTES, MAX_KEY_BYTES};
use exact_store_memory::Directories;
use exact_sync_api::{Batch, CallError, Commit, Edit, Port, RowChanges, Stored};
use exact_sync_device::{CollectionPort, DevicePort, Error};
use exact_sync_search::store::{Fate, StoreFailure};

use changed::{Candidate, Change};
use support::*;

#[test]
fn generated_batches_equal_the_model() {
    check_generated_batches(None);
}

fn check_generated_batches(change: Option<Change>) {
    let mut admitted = 0;
    let mut applied = 0;
    let mut declined = [0; 9];
    for seed in 0..16 {
        let dirs = Directories::default();
        let trace = Rc::new(Trace::default());
        let mut collection = CollectionOn::new(memory(&dirs, 1));
        collection.trace = Some(trace.clone());
        let mut device = Candidate::new(collection, change);
        let mut model = Model::default();
        let mut known = BTreeSet::new();
        assert_eq!(device.load().unwrap(), model.load().unwrap());
        for step in 0..generated::STEPS {
            let before = model.port.contents().stored.clone();
            let batch = generated::batch(seed, step, &before);
            if let Err(reason) = before.admit(&batch, LIMITS) {
                declined[usize::from(reason.rule())] += 1;
                continue;
            }
            admitted += 1;
            known.extend(batch.device_only.iter().map(|edit| edit.key.clone()));
            trace.calls.borrow_mut().clear();
            let answer = device.commit(&batch);
            assert!(
                matches!(answer, Commit::Applied | Commit::Refused),
                "generated commit answer at seed {seed} step {step}: {answer:?}, {batch:?}"
            );
            assert_eq!(
                &*trace.calls.borrow(),
                &[Call::Apply],
                "generated collection calls at seed {seed} step {step}"
            );
            if batch.head.is_none() {
                assert_eq!(
                    trace.head_writes.get(),
                    0,
                    "generated unexpected head write at seed {seed} step {step}"
                );
            }
            assert_eq!(
                trace.strict.get(),
                batch.strict,
                "generated collection durability at seed {seed} step {step}"
            );
            applied += usize::from(answer == Commit::Applied);
            model.refuse.set(answer == Commit::Refused);
            assert_eq!(
                answer.map_test_error(),
                model.commit(&batch),
                "seed {seed} step {step}"
            );
            let mut observer = Candidate::new(CollectionOn::new(memory(&dirs, 1)), change);
            assert_eq!(
                observer.load(),
                Ok(model.load().unwrap()),
                "generated reopened form at seed {seed} step {step}"
            );
            assert_eq!(
                observer.into_inner().drafts(&known),
                model.port.contents().device_only,
                "generated draft rows at seed {seed} step {step}"
            );
        }
    }
    println!(
        "generated: admitted {admitted}, declined by rule {:?}",
        &declined[1..]
    );
    assert!(admitted >= 512);
    assert_eq!(applied, admitted, "compact, codec-valid inputs fit");
    assert!(declined[1..].iter().all(|count| *count >= 16));
}

#[test]
fn empty_positive_position_reopens() {
    check_empty_positive_position(None);
}

fn check_empty_positive_position(change: Option<Change>) {
    let dirs = Directories::default();
    let mut device = Candidate::new(CollectionOn::new(memory(&dirs, 1)), change);
    let mut model = Model::default();
    assert_eq!(device.load().unwrap(), model.load().unwrap());
    let batch = Batch {
        head: Some(head()),
        position: Some((0, 1)),
        ..Batch::default()
    };
    assert_eq!(device.commit(&batch), Commit::Applied);
    assert_eq!(model.commit(&batch), Commit::Applied);
    assert_eq!(
        support::device(memory(&dirs, 1)).load(),
        Ok(model.load().unwrap()),
        "reopen after an empty first advance"
    );
}

#[test]
fn pending_record_over_the_limit_refuses_load() {
    check_pending_record_limit(None);
}

fn check_pending_record_limit(change: Option<Change>) {
    let dirs = Directories::default();
    let mut collection = CollectionOn::new(memory(&dirs, 1));
    let names: Vec<[u8; 9]> = (1..=u64::from(LIMITS.pending) + 1)
        .map(|number| {
            let mut name = [1; 9];
            name[1..].copy_from_slice(&number.to_be_bytes());
            name
        })
        .collect();
    let head = exact_sync_api::encode_head(&head());
    let pending = exact_sync_api::encode_pending(&generated::operation(b"a", b"pending"));
    let mut records = vec![exact_collection_api::RecordEdit::Put {
        name: &[0],
        value: &head,
    }];
    records.extend(
        names
            .iter()
            .map(|name| exact_collection_api::RecordEdit::Put {
                name,
                value: &pending,
            }),
    );
    let batch = exact_collection_api::Batch {
        source: BINDING.source,
        seq: 1,
        state: exact_collection_api::SourceState::Keep,
        durability: exact_collection_api::Durability::Strict,
        deltas: vec![],
    };
    assert!(matches!(
        collection.apply_with_local(&batch, &records, &[]),
        exact_collection_api::ApplyReply::Accepted(_)
    ));
    assert_eq!(
        Candidate::new(collection, change).load(),
        Err(Error::EntryLimit),
        "pending record beyond the load limit"
    );
}

#[test]
fn port_requires_load_and_passes_on_collection_preconditions() {
    check_preconditions(None);
}

fn check_preconditions(change: Option<Change>) {
    let dirs = Directories::default();
    let mut collection = CollectionOn::new(memory(&dirs, 1));
    let trace = Rc::new(Trace::default());
    collection.trace = Some(trace.clone());
    let mut device = Candidate::new(collection, change);
    assert_eq!(
        device.commit(&Batch::default()),
        Commit::Failed(Error::LoadRequired),
        "commit before a successful load"
    );
    assert!(trace.calls.borrow().is_empty());
    let observer = memory(&dirs, 1);
    let before = snapshot(&observer);
    for (batch, error) in [
        (
            Batch {
                device_only: vec![Edit {
                    key: b"d".to_vec(),
                    value: Some(vec![1]),
                }],
                ..Batch::default()
            },
            Refusal::StrictRequired,
        ),
        (
            Batch {
                position: Some((1, 2)),
                ..Batch::default()
            },
            Refusal::StatePrecondition,
        ),
    ] {
        let loaded = device.load();
        assert_eq!(
            &*trace.calls.borrow(),
            &[
                Call::Resume,
                Call::Record,
                Call::Records(1, usize::from(LIMITS.pending) + 1),
                Call::Records(2, usize::from(LIMITS.pending) + 1),
            ],
            "collection calls loading position zero"
        );
        assert_eq!(loaded, Ok((Stored::default(), false)));
        trace.calls.borrow_mut().clear();
        assert_eq!(
            device.commit(&batch),
            Commit::Failed(Error::Collection(error.clone())),
            "collection precondition {error:?}"
        );
        assert_eq!(&*trace.calls.borrow(), &[Call::Apply]);
        assert_eq!(
            device.commit(&Batch::default()),
            Commit::Failed(Error::LoadRequired)
        );
        assert_eq!(&*trace.calls.borrow(), &[Call::Apply]);
        trace.calls.borrow_mut().clear();
    }
    assert_eq!(snapshot(&observer), before);
}

#[test]
fn every_commit_fate_matches_on_reopen() {
    check_commit_fates(None);
}

#[test]
fn busy_commit_keeps_the_port_loaded_and_the_same_batch_can_save() {
    let dirs = Directories::default();
    let control = Rc::new(Cell::new(Fate::Returned));
    let collection = CollectionOn::new(faults::FaultStore {
        store: memory(&dirs, 1),
        fate: control.clone(),
    });
    let mut device = DevicePort::new(collection, BINDING, LIMITS);
    let mut model = exact_sync_search::store::ModelPort::new(LIMITS, usize::MAX);
    assert_eq!(device.load().unwrap(), model.load().unwrap());
    let batch = Batch {
        strict: true,
        ..generated::batch(0, 3, &Stored::default())
    };
    control.set(Fate::Busy);
    model.choose_fate(Fate::Busy);
    assert_eq!(device.commit(&batch), Commit::Busy);
    assert_eq!(model.commit(&batch), Commit::Busy);
    assert_eq!(model.contents().stored, Stored::default());
    assert_eq!(device.commit(&batch), Commit::Applied);
    model.choose_fate(Fate::Returned);
    assert_eq!(model.commit(&batch), Commit::Applied);
    assert_eq!(device.load().unwrap(), model.load().unwrap());
}

fn check_commit_fates(change: Option<Change>) {
    for fate in [
        Fate::Returned,
        Fate::Failed,
        Fate::NotAppliedLost,
        Fate::AppliedLost,
    ] {
        let dirs = Directories::default();
        let control = Rc::new(Cell::new(Fate::Returned));
        let mut collection = CollectionOn::new(faults::FaultStore {
            store: memory(&dirs, 1),
            fate: control.clone(),
        });
        let trace = Rc::new(Trace::default());
        collection.trace = Some(trace.clone());
        let mut device = Candidate::new(collection, change);
        let mut model = Model::default();
        assert_eq!(device.load().unwrap(), model.load().unwrap());
        let first = Batch {
            strict: true,
            ..generated::batch(0, 3, &Stored::default())
        };
        assert_eq!(device.commit(&first), Commit::Applied);
        assert_eq!(model.commit(&first), Commit::Applied);
        let mut batch = Batch {
            strict: true,
            ..Batch::default()
        };
        batch
            .pending
            .insert(1, Some(generated::operation(b"a", b"pending")));
        batch.device_only.push(Edit {
            key: b"draft".to_vec(),
            value: Some(b"new".to_vec()),
        });
        control.set(fate);
        model.port.choose_fate(fate);
        let result = device.commit(&batch);
        let expected = match fate {
            Fate::Returned => Commit::Applied,
            Fate::Failed => Commit::Failed(Error::Collection(Refusal::Full)),
            Fate::Busy => unreachable!("busy does not need a reopen"),
            Fate::NotAppliedLost | Fate::AppliedLost => Commit::Unknown,
        };
        assert_eq!(result, expected, "commit fate {fate:?}");
        assert_eq!(result.map_test_error(), model.commit(&batch));
        if fate != Fate::Returned {
            // A whole replacement would use the retained confirmed keys to delete the old rows.
            let replace = Batch {
                position: Some((1, 2)),
                confirmed: RowChanges::Replace(Default::default()),
                ..Batch::default()
            };
            trace.calls.borrow_mut().clear();
            assert_eq!(
                device.commit(&replace),
                Commit::Failed(Error::LoadRequired),
                "whole replacement after {fate:?} without reload"
            );
            assert!(trace.calls.borrow().is_empty(), "fenced port touched store");
        }
        drop(device);
        let mut reopened = support::device(memory(&dirs, 2));
        assert_eq!(reopened.load().unwrap(), model.load().unwrap(), "{fate:?}");
        assert_eq!(
            reopened.into_inner().drafts(&[b"draft".to_vec()].into()),
            model.port.contents().device_only,
            "{fate:?}"
        );
    }
}

trait TestAnswer {
    fn map_test_error(self) -> Commit<StoreFailure>;
}

impl TestAnswer for Commit<Error> {
    fn map_test_error(self) -> Commit<StoreFailure> {
        match self {
            Commit::Applied => Commit::Applied,
            Commit::Refused => Commit::Refused,
            Commit::Busy => Commit::Busy,
            Commit::Unknown => Commit::Unknown,
            Commit::Failed(Error::Collection(Refusal::Full)) => {
                Commit::Failed(StoreFailure::Injected)
            }
            Commit::Failed(error) => panic!("unexpected store failure {error:?}"),
        }
    }
}

#[test]
fn maximum_device_value_and_one_over() {
    // One sequence entry and one namespaced primary row in a strict draft-only batch.
    assert_boundary(b"d".to_vec(), MAX_BATCH_BYTES - 142, false, None);
}

#[test]
fn longest_device_key_and_one_over() {
    // The order key reserves 19 namespace bytes, two cuts and the two-byte key terminator.
    assert_boundary(vec![b'd'; MAX_KEY_BYTES - 23], 1, true, None);
}

fn assert_boundary(key: Vec<u8>, value_len: usize, grow_key: bool, change: Option<Change>) {
    let dirs = Directories::default();
    let mut collection = CollectionOn::new(memory(&dirs, 1));
    let trace = Rc::new(Trace::default());
    collection.trace = Some(trace.clone());
    let mut owner = open(Candidate::new(collection, change));
    let model_port = Model::default();
    let refuse = model_port.refuse.clone();
    let mut model = open(model_port);
    assert_eq!(owner.certify().unwrap(), model.certify().unwrap());
    let edit = Edit {
        key,
        value: Some(vec![b'v'; value_len]),
    };
    assert_eq!(owner.edit(std::slice::from_ref(&edit)), Ok(()));
    assert_eq!(model.edit(std::slice::from_ref(&edit)), Ok(()));
    let before_form = owner.identity();
    let observer = memory(&dirs, 1);
    let before = snapshot(&observer);
    let mut too_big = edit.clone();
    if grow_key {
        too_big.key.push(b'd');
    } else {
        too_big.key[0] = b'e';
        too_big.value.as_mut().unwrap().push(b'v');
    }
    let result = owner.edit(std::slice::from_ref(&too_big));
    assert!(trace.refusal.get());
    assert_eq!(result, Err(CallError::TooLarge), "owner size/key refusal");
    refuse.set(true);
    assert_eq!(model.edit(&[too_big]), Err(CallError::TooLarge));
    assert_eq!(snapshot(&observer), before);
    assert_eq!(owner.identity(), before_form);
    assert_eq!(owner.identity(), model.identity());
    let next = Edit {
        key: b"next".to_vec(),
        value: Some(vec![1]),
    };
    assert_eq!(owner.edit(std::slice::from_ref(&next)), Ok(()));
    assert_eq!(model.edit(&[next]), Ok(()));
    let mut device = owner.into_port();
    let (stored, durable) = device.load().unwrap();
    assert_eq!(stored, model.into_port().load().unwrap().0);
    assert!(durable);
}

#[test]
fn malformed_row_refuses_commit_and_fails_load() {
    let dirs = Directories::default();
    let mut device = device(memory(&dirs, 1));
    device.load().unwrap();
    let observer = memory(&dirs, 1);
    let before = snapshot(&observer);
    let malformed = Batch {
        head: Some(head()),
        position: Some((0, 1)),
        confirmed: exact_sync_api::RowChanges::Replace(
            [(b"a".to_vec(), vec![0, 1, b'n', 0, 0, 0xff])].into(),
        ),
        ..Batch::default()
    };
    assert_eq!(device.commit(&malformed), Commit::Refused);
    assert_eq!(snapshot(&observer), before);
    let mut valid = generated::batch(0, 3, &Stored::default());
    valid.confirmed = exact_sync_api::RowChanges::Replace(
        [(
            b"a".to_vec(),
            exact_sync_client::notes::row(b"title", b"body"),
        )]
        .into(),
    );
    assert_eq!(device.commit(&valid), Commit::Applied);
    let mut collection = device.into_inner();
    let bad = exact_collection_api::Delta {
        collection: BINDING.notes.collection,
        edit: exact_collection_api::DeltaEdit::Put(exact_collection_api::Row {
            shape: BINDING.notes.shape,
            version: BINDING.notes.version,
            fields: vec![
                exact_collection_api::Value::Text("a".into()),
                exact_collection_api::Value::Text("x".repeat(65)),
                exact_collection_api::Value::Text("".into()),
            ],
        }),
    };
    assert!(matches!(
        collection.apply_with_local(
            &exact_collection_api::Batch {
                source: BINDING.source,
                seq: 2,
                state: exact_collection_api::SourceState::Keep,
                durability: exact_collection_api::Durability::Strict,
                deltas: vec![bad],
            },
            &[],
            &[]
        ),
        exact_collection_api::ApplyReply::Accepted(_)
    ));
    assert_eq!(
        DevicePort::new(collection, BINDING, LIMITS).load(),
        Err(Error::NotesRow)
    );
}

#[test]
fn certificate_follows_collection_resume_durability() {
    use exact_sync_api::{Availability, Installed, Session};
    use exact_sync_client::{notes::operation, ReferenceClient};

    for durable in [true, false] {
        let dirs = Rc::new(Directories::default().with_opened_durable(durable));
        let mut initial = open(memory_device(&dirs, 1));
        assert_eq!(initial.certify(), Ok(0));
        drop(initial);

        let trace = Rc::new(Trace::default());
        let mut collection = memory_collection(&dirs, 2);
        collection.trace = Some(trace.clone());
        let mut owner = open(DevicePort::new(collection, BINDING, LIMITS));
        trace.calls.borrow_mut().clear();
        assert_eq!(owner.certify(), Ok(0));
        assert_eq!(
            trace.calls.borrow().as_slice(),
            if durable { &[][..] } else { &[Call::Apply][..] },
            "certification after open reported durable={durable}"
        );
        if !durable {
            assert!(trace.strict.get());
        }

        let mut host = Session::<ReferenceClient, _>::open(
            owner.into_port(),
            INCARNATION,
            INSTALLATION,
            LIMITS,
        );
        assert_eq!(host.certify(), Availability::Ready);
        let mut server = server();
        assert_eq!(
            server.other(&operation(0, b"note", Some(b"one")).unwrap()),
            [1]
        );
        let reply = server.request(&host.request().unwrap());
        assert_eq!(host.install(&reply), Installed::Installed);
        assert!(!trace.strict.get(), "the install was relaxed");

        trace.calls.borrow_mut().clear();
        assert_eq!(host.recover(), Availability::Ready);
        let calls = trace.calls.borrow();
        assert_eq!(calls.iter().filter(|call| **call == Call::Apply).count(), 1);
        assert_eq!(calls.last(), Some(&Call::Apply));
        assert!(
            trace.strict.get(),
            "the relaxed suffix required a strict commit"
        );
    }
}

#[test]
fn superseded_device_load_refuses_without_changing_the_store() {
    let dirs = Rc::new(Directories::default());
    let mut first = memory_device(&dirs, 1);
    first.load().unwrap();
    let stale_grant = CollectionOn::new(memory(&dirs, 1));

    let mut second = open(memory_device(&dirs, 2));
    second.certify().unwrap();
    second
        .edit(&[Edit {
            key: b"draft".to_vec(),
            value: Some(vec![2]),
        }])
        .unwrap();
    drop(second);

    let observer = memory(&dirs, 2);
    let before = snapshot(&observer);
    // The collection engine still sees the new source through the stale handle.
    assert_eq!(
        stale_grant
            .engine
            .source_read_grant(BINDING.source, 0)
            .resume()
            .unwrap()
            .head,
        2
    );
    assert!(matches!(
        exact_store_api::StoreDirectory::open(&*dirs, std::path::Path::new("notes"), 1),
        Err(exact_store_api::Refusal::Superseded {
            requested: 1,
            recorded: 2
        })
    ));
    assert_eq!(first.load(), Err(Error::Collection(Refusal::LostAuthority)));
    assert_eq!(first.load(), Err(Error::Collection(Refusal::LostAuthority)));
    assert_eq!(snapshot(&observer), before);
}
