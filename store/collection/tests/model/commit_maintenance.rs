use crate::{
    counted::{Counted, Counts},
    durable::{Fault, FaultStore},
    fixture::*,
};
use exact_collection::Engine;
use exact_collection_api::{ApplyReply, Batch, DeltaEdit, Durability, Refusal};
use exact_store_api::{Refusal as StoreRefusal, StoreDirectory, StoreKind};
use exact_store_memory::{Directories, Memory};
use std::path::Path;

type TestStore = Counted<FaultStore<Counted<Memory>>>;

fn idle_engine() -> Engine<'static, TestStore> {
    let dirs = Directories::default();
    let store = dirs.open(Path::new("commit-maintenance"), 1).unwrap();
    let mut engine =
        Engine::new(&SCHEMA, Counted::new(FaultStore::new(Counted::new(store)))).unwrap();
    while engine.maintain().unwrap() {}
    engine.store().take();
    engine.store().store_ref().inner().take();
    engine
}

fn refuse_commit(engine: &mut Engine<'_, TestStore>, error: StoreRefusal) -> Refusal {
    engine.store().store_ref().fault.set(Fault::Refuse(error));
    let ApplyReply::Refused(refusal) = engine.source_grant(0).apply(&batch(1, [])) else {
        panic!("expected a refused commit");
    };
    refusal
}

#[test]
fn busy_commit_owes_one_store_slice() {
    let mut engine = idle_engine();
    assert!(!engine.maintenance_owed());
    assert_eq!(
        refuse_commit(&mut engine, StoreRefusal::Busy),
        Refusal::Busy
    );
    assert_eq!(engine.store().take().commits, 1);
    assert!(engine.maintenance_owed());
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take().maintenance, 1);
    assert!(!engine.maintenance_owed());
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take().maintenance, 0);
}

#[test]
fn two_busy_commits_owe_one_drain_and_store_one_batch_on_retry() {
    let mut engine = idle_engine();
    let row = message("retried", 1.0);
    let input = batch(1, [delta(DeltaEdit::Put(row.clone()))]);
    for _ in 0..2 {
        engine.store().store_ref().fault.set(Fault::Busy);
        assert_eq!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Refused(Refusal::Busy)
        );
    }
    assert_eq!(engine.store().counts().commits, 2);
    assert_eq!(engine.store().store_ref().inner().counts().commits, 0);
    assert_eq!(engine.resume(CHAT).unwrap().head, 0);
    assert_eq!(engine.lookup(MESSAGES, &key("retried")).unwrap(), None);
    while engine.maintain().unwrap() {}
    let drain_calls = engine.store().counts().maintenance;
    assert!(matches!(
        engine.source_grant(0).apply(&input),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(
        engine.source_grant(0).apply(&input),
        ApplyReply::Repeated(1)
    );
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    assert_eq!(engine.lookup(MESSAGES, &key("retried")).unwrap(), Some(row));
    assert_eq!(engine.store().counts().commits, 3);
    assert_eq!(engine.store().store_ref().inner().counts().commits, 1);
    assert_eq!(drain_calls, 1);
}

#[test]
fn other_definite_commit_refusals_leave_maintenance_as_it_was() {
    for (error, refusal) in [
        (StoreRefusal::Full, Refusal::Full),
        (StoreRefusal::KeyOutOfBounds { bytes: 0 }, Refusal::WrongKey),
        (StoreRefusal::ReservedKey, Refusal::WrongKey),
        (StoreRefusal::BatchOutOfBounds, Refusal::IncompatibleStore),
        (
            StoreRefusal::Superseded {
                requested: 1,
                recorded: 2,
            },
            Refusal::LostAuthority,
        ),
        (StoreRefusal::NotAByteStore, Refusal::IncompatibleStore),
        (
            StoreRefusal::UnsupportedFormat { version: 20 },
            Refusal::IncompatibleStore,
        ),
        #[cfg(not(target_arch = "wasm32"))]
        (
            StoreRefusal::DifferentStoreKind {
                found: StoreKind::NumberedFiles,
            },
            Refusal::IncompatibleStore,
        ),
        (
            StoreRefusal::CannotRecover("damaged bytes".into()),
            Refusal::IncompatibleStore,
        ),
    ] {
        let mut engine = idle_engine();
        assert_eq!(refuse_commit(&mut engine, error.clone()), refusal);
        assert_eq!(engine.store().take().commits, 1);
        assert!(!engine.maintain().unwrap());
        assert_eq!(engine.store().take().maintenance, 0, "{error:?}");

        let mut engine = Engine::new(&SCHEMA, engine.into_store()).unwrap();
        engine.store().take();
        assert_eq!(refuse_commit(&mut engine, error.clone()), refusal);
        assert_eq!(engine.store().take().commits, 1);
        assert!(!engine.maintain().unwrap());
        assert_eq!(engine.store().take().maintenance, 1, "{error:?}");
    }
}

#[test]
fn host_failure_fences_maintenance_without_a_store_call() {
    let mut engine = idle_engine();
    assert_eq!(
        refuse_commit(
            &mut engine,
            StoreRefusal::HostFailure("write failed".into())
        ),
        Refusal::HostFailure
    );
    assert_eq!(engine.store().take().commits, 1);
    assert_eq!(engine.maintain(), Err(Refusal::LostAuthority));
    assert_eq!(engine.store().take(), Counts::default());
}

#[test]
fn successful_commit_store_calls_are_unchanged() {
    let mut engine = idle_engine();
    let input = batch(1, [delta(DeltaEdit::Put(message("plain", 1.0)))]);
    assert!(matches!(
        engine.source_grant(0).apply(&input),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(
        engine.store().take(),
        Counts {
            gets: 1,
            ranges: 1,
            seeks: 3,
            submitted: 3,
            order_submitted: 1,
            seek_bytes: 87,
            submitted_bytes: 231,
            commits: 1,
            strict_commits: 1,
            primary_seeks: 1,
            gathers: 1,
            ..Counts::default()
        }
    );
}

#[test]
fn busy_preparation_read_owes_no_store_slice() {
    let mut engine = idle_engine();
    engine
        .store()
        .store_ref()
        .read_refusal
        .set(Some(StoreRefusal::Busy));
    assert_eq!(
        engine.source_grant(0).apply(&batch(1, [])),
        ApplyReply::Refused(Refusal::Busy)
    );
    let calls = engine.store().take();
    assert_eq!((calls.gets, calls.commits), (1, 0));
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take(), Counts::default());
}

fn commit_after_busy(input: &Batch, busy: bool) -> [Counts; 2] {
    let mut engine = idle_engine();
    assert!(matches!(
        engine.source_grant(0).apply(&batch(1, [])),
        ApplyReply::Accepted(_)
    ));
    while engine.maintain().unwrap() {}
    assert!(engine.resume(CHAT).unwrap().durable);

    if busy {
        engine.store().store_ref().fault.set(Fault::Busy);
        engine.store().take();
        engine.store().store_ref().inner().take();
        assert_eq!(
            engine.source_grant(0).apply(input),
            ApplyReply::Refused(Refusal::Busy)
        );
        assert_eq!(engine.store().take().commits, 1);
        assert_eq!(engine.store().store_ref().inner().take().commits, 0);
        let resume = engine.resume(CHAT).unwrap();
        assert_eq!(resume.head, 1);
        assert!(!resume.durable);
        assert_eq!(engine.store().take().commits, 0);
        while engine.maintain().unwrap() {}
    }

    let next = Batch {
        durability: input.durability.clone(),
        ..batch(3, [])
    };
    [
        counted_commit(&mut engine, input),
        counted_commit(&mut engine, &next),
    ]
}

fn counted_commit(engine: &mut Engine<'_, TestStore>, input: &Batch) -> Counts {
    engine.store().take();
    engine.store().store_ref().inner().take();
    let ApplyReply::Accepted(ack) = engine.source_grant(0).apply(input) else {
        panic!("expected the successor to commit");
    };
    assert_eq!(ack.durability, input.durability);
    let calls = engine.store().take();
    let stored = engine.store().store_ref().inner().take();
    let strict = input.durability == Durability::Strict;
    for counts in [calls, stored] {
        assert_eq!(
            (counts.commits, counts.strict_commits, counts.barriers),
            (1, usize::from(strict), 0)
        );
    }
    assert_eq!(engine.resume(CHAT).unwrap().durable, strict);
    calls
}

#[test]
fn busy_retry_does_not_add_a_durability_barrier() {
    for durability in [Durability::Strict, Durability::Relaxed] {
        let input = Batch {
            durability,
            ..batch(2, [])
        };
        assert_eq!(
            commit_after_busy(&input, true),
            commit_after_busy(&input, false)
        );
    }
}
