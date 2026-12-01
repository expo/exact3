use super::*;
use crate::durable::{Fault, FaultStore};
use exact_store_api::Refusal as StoreError;

#[test]
fn owner_superseded_then_reopened_at_the_same_epoch() {
    let dirs = Directories::default();
    let mut original = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut original, APP, NAME).unwrap();
    let latest = dirs.open(Path::new(PATH), EPOCH + 1).unwrap();
    let edit = input(1, zero, vec![Write::Add(row("b", "loser"))]);
    let op = edit.op;
    assert_eq!(
        original.edit(edit),
        refused(op, OriginRefusal::Store(StoreWhy::OpenAsCurrentWriter))
    );
    drop(original);
    let mut owner = Engine::new_origin(&SCHEMA, latest, APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut owner, APP, NAME), Ok(zero));
    assert!(owner.read(&Cut::Low, false, 10).unwrap().rows.is_empty());
    let mut edit = input(1, zero, vec![Write::Add(row("b", "winner"))]);
    edit.op.epoch = EPOCH + 1;
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = owner.edit(edit) else {
        panic!("the current writer must commit")
    };
    drop(owner);
    let reopened = dirs.open(Path::new(PATH), EPOCH + 1).unwrap();
    let mut reopened = Engine::new_origin(&SCHEMA, reopened, APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut reopened, APP, NAME), Ok(head));
    assert_eq!(
        reopened.read(&Cut::Low, false, 10).unwrap().rows[0].row,
        row("b", "winner")
    );
}

#[test]
fn only_a_strict_return_answers_committed() {
    for applied in [false, true] {
        let dirs = Directories::default();
        let mut engine =
            Engine::new_origin(&SCHEMA, FaultStore::new(store(&dirs)), APP, NAME).unwrap();
        let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
        let edit = input(1, zero, vec![Write::Add(row("b", "first"))]);
        let op = edit.op;
        for (error, why) in [
            (StoreError::Busy, StoreWhy::RetryWhenAvailable),
            (StoreError::Full, StoreWhy::FreeSpaceAndRetry),
        ] {
            engine.store().fault.set(Fault::Refuse(error));
            assert_eq!(
                engine.edit(edit.clone()),
                refused(op, OriginRefusal::Store(why))
            );
            assert_eq!(engine.head(), Ok(zero));
            assert!(engine.read(&Cut::Low, false, 10).unwrap().rows.is_empty());
        }
        engine.store().fault.set(Fault::Unknown(applied));
        assert_eq!(engine.edit(edit.clone()), EditDelivery::Reconcile { op });
        assert_eq!(engine.head(), Err(OriginRefusal::RecoveryRequired));
        assert_eq!(
            engine.read(&Cut::Low, false, 10),
            Err(OriginRefusal::RecoveryRequired)
        );
        assert_eq!(
            engine.edit(edit),
            refused(op, OriginRefusal::RecoveryRequired)
        );
        let expected = if applied {
            OriginHead {
                seq: 1,
                last_op: Some(op),
            }
        } else {
            zero
        };
        assert_eq!(
            OriginPort::open(&mut engine, APP, NAME),
            Err(OriginRefusal::RecoveryRequired)
        );
        drop(engine);
        let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
        assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(expected));
        assert_eq!(
            engine.read(&Cut::Low, false, 10).unwrap().rows.len(),
            usize::from(applied)
        );
    }
}

#[test]
fn repost_fences_head_edit_and_read_until_open() {
    let dirs = Directories::default();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let edit = input(1, zero, vec![Write::Remove(key("absent"))]);
    let op = edit.op;
    let expected = OriginHead {
        seq: 1,
        last_op: Some(op),
    };
    assert_eq!(
        engine.edit(edit.clone()),
        EditDelivery::Answer(EditReply::Committed { op, head: expected })
    );
    let before = views(&engine);
    assert_eq!(
        engine.edit(edit.clone()),
        refused(op, OriginRefusal::Damaged)
    );
    assert_eq!(engine.head(), Err(OriginRefusal::Damaged));
    assert_eq!(
        engine.edit(edit.clone()),
        refused(op, OriginRefusal::Damaged)
    );
    assert_eq!(
        engine.read(&Cut::Low, false, 10),
        Err(OriginRefusal::Damaged)
    );
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(expected));
    assert_eq!(views(&engine), before);
    let edit = exact_collection_api::origin::Edit {
        expected_head: expected,
        ..edit
    };
    assert_eq!(engine.edit(edit), refused(op, OriginRefusal::Damaged));
}

#[test]
fn origin_refuses_source_authority_and_maintenance_targets() {
    use crate::counted::{Counted, Counts};
    let dirs = Directories::default();
    let binding = Source {
        id: 42,
        collections: &[ID],
    };
    let sourced = Descriptor {
        sources: &[binding],
        collections: &[COLLECTION],
    };
    assert!(matches!(
        Engine::new_origin(&sourced, store(&dirs), APP, NAME),
        Err(OriginRefusal::SourceAssigned)
    ));

    let mut engine = Engine::new_origin(&SCHEMA, Counted::new(store(&dirs)), APP, NAME).unwrap();
    OriginPort::open(&mut engine, APP, NAME).unwrap();
    engine.store().take();
    let span = Span {
        prefix: vec![],
        lo: Cut::Low,
        hi: Cut::High,
    };
    assert_eq!(
        engine.source_grant_for(42, 1).resume(),
        Err(Refusal::WrongSource)
    );
    assert_eq!(
        engine.source_grant_for(42, 1).begin_page(ID, span.clone()),
        Err(Refusal::WrongCollection)
    );
    let ticket = Ticket {
        grant: 1,
        collection: ID,
        source: 42,
        span: span.clone(),
        captured_seq: 0,
        nonce: 0,
    };
    for edit in [
        DeltaEdit::Put(row("a", "source")),
        DeltaEdit::Mark(Mark {
            span: span.clone(),
            coverage: Coverage::Hole,
        }),
        DeltaEdit::Replace(Page {
            ticket,
            served_position: None,
            rows: vec![],
        }),
    ] {
        let input = Batch {
            source: 42,
            seq: 1,
            state: SourceState::Keep,
            durability: Durability::Strict,
            deltas: vec![Delta {
                collection: ID,
                edit,
            }],
        };
        assert_eq!(
            engine.source_grant_for(42, 1).apply(&input),
            ApplyReply::Refused(Refusal::WrongSource)
        );
        assert!(engine.apply_local(&input.deltas).is_err());
    }
    assert_eq!(engine.mark_hole(ID, &span), Err(Refusal::WrongCollection));
    assert_eq!(engine.reclaim(), Err(Refusal::WrongCollection));
    assert_eq!(engine.store().take(), Counts::default());
}

#[test]
fn identical_put_and_absent_remove_have_recoverable_successors() {
    for applied in [false, true] {
        for remove in [false, true] {
            let dirs = Directories::default();
            let mut real =
                Engine::new_origin(&SCHEMA, FaultStore::new(store(&dirs)), APP, NAME).unwrap();
            let zero = OriginPort::open(&mut real, APP, NAME).unwrap();
            let value = row("b", "same");
            let EditDelivery::Answer(EditReply::Committed { head, .. }) =
                real.edit(input(1, zero, vec![Write::Add(value.clone())]))
            else {
                panic!("the control row must be committed");
            };
            let write = if remove {
                Write::Remove(key("absent"))
            } else {
                Write::Put(value.clone())
            };
            let edit = input(2, head, vec![write]);
            let op = edit.op;
            real.store().fault.set(Fault::Unknown(applied));
            assert_eq!(real.edit(edit), EditDelivery::Reconcile { op });
            assert_eq!(
                OriginPort::open(&mut real, APP, "other"),
                Err(OriginRefusal::RecoveryRequired)
            );
            assert_eq!(real.head(), Err(OriginRefusal::RecoveryRequired));
            drop(real);

            let mut real = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
            let recovered = if applied {
                OriginHead {
                    seq: 2,
                    last_op: Some(op),
                }
            } else {
                head
            };
            assert_eq!(OriginPort::open(&mut real, APP, NAME), Ok(recovered));
            let run = real.read(&Cut::Low, false, 5).unwrap();
            assert_eq!(run.head, recovered);
            assert_eq!(
                run.rows.into_iter().map(|row| row.row).collect::<Vec<_>>(),
                [value]
            );
        }
    }
}

#[test]
fn origin_refuses_source_side_reads_without_store_calls() {
    use super::probe::{Probe, Seed, Stop};
    let dirs = Directories::default();
    let mut initial = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut initial, APP, NAME).unwrap();
    let EditDelivery::Answer(EditReply::Committed { head, .. }) =
        initial.edit(input(1, zero, vec![Write::Put(row("b", "retained"))]))
    else {
        panic!("fixture edit must commit");
    };
    drop(initial);

    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let check = |engine: &Engine<'_, Probe<Memory>>, state: &str| {
        engine.store().calls.borrow_mut().clear();
        assert_eq!(
            (
                engine.lookup(ID, &key("b")),
                engine.coverage(ID, &[], &Cut::Low, false),
                engine.store().calls.borrow().len(),
            ),
            (
                Err(Refusal::WrongCollection),
                Err(Refusal::WrongCollection),
                0
            ),
            "{state}"
        );
    };
    check(&engine, "before open");
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    check(&engine, "open");

    let stale = input(2, zero, vec![Write::Remove(key("b"))]);
    let op = stale.op;
    assert_eq!(engine.edit(stale), refused(op, OriginRefusal::Damaged));
    check(&engine, "fenced by damage");
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));

    engine.store().stop_at(2, Stop::Before);
    let uncertain = input(3, head, vec![Write::Remove(key("b"))]);
    let op = uncertain.op;
    assert_eq!(engine.edit(uncertain), EditDelivery::Reconcile { op });
    assert_eq!(engine.head(), Err(OriginRefusal::RecoveryRequired));
    check(&engine, "fenced by uncertain commit");
}

#[test]
fn origin_store_refusals_give_the_next_action() {
    let dirs = Directories::default();
    let mut engine = Engine::new_origin(&SCHEMA, FaultStore::new(store(&dirs)), APP, NAME).unwrap();
    let head = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let before = snapshot(&store(&dirs));
    let edit = input(1, head, vec![Write::Put(row("b", "retry"))]);
    for (error, action, remedy) in [
        (
            StoreError::Full,
            StoreWhy::FreeSpaceAndRetry,
            "free store space and submit again",
        ),
        (
            StoreError::Busy,
            StoreWhy::RetryWhenAvailable,
            "retry after the store is available",
        ),
        (
            StoreError::BatchOutOfBounds,
            StoreWhy::ReduceBatch,
            "shorten the rows or submit fewer writes",
        ),
        (
            StoreError::KeyOutOfBounds { bytes: 0 },
            StoreWhy::CorrectKeySize,
            "correct the key size and submit again",
        ),
        (
            StoreError::ReservedKey,
            StoreWhy::UseApplicationKey,
            "choose a key outside the store's reserved prefix",
        ),
        (
            StoreError::Superseded {
                requested: 7,
                recorded: 8,
            },
            StoreWhy::OpenAsCurrentWriter,
            "open as the current writer",
        ),
        (
            StoreError::NotAByteStore,
            StoreWhy::UseByteStoreDirectory,
            "use a byte-store directory",
        ),
        (
            StoreError::UnsupportedFormat { version: 9 },
            StoreWhy::UseCompatibleBuild,
            "open with a compatible build",
        ),
        #[cfg(not(target_arch = "wasm32"))]
        (
            StoreError::DifferentStoreKind {
                found: exact_store_api::StoreKind::NumberedFiles,
            },
            StoreWhy::UseCompatibleBuild,
            "open with a compatible build",
        ),
        (
            StoreError::CannotRecover("broken store".into()),
            StoreWhy::RestoreIntactStore,
            "preserve the data and restore from an intact store",
        ),
    ] {
        engine.store().fault.set(Fault::Refuse(error.clone()));
        let delivery = engine.edit(edit.clone());
        let EditDelivery::Answer(EditReply::Refused { op, why }) = delivery else {
            panic!("{error:?} must refuse definitively: {delivery:?}");
        };
        assert_eq!(
            (op, why.clone()),
            (edit.op, OriginRefusal::Store(action)),
            "{error:?}"
        );
        assert_eq!(why.to_string(), remedy, "{error:?}");
        assert_eq!(snapshot(&store(&dirs)), before);
        assert_eq!(engine.head(), Ok(head));
    }
    engine.store().fault.set(Fault::ReadGet);
    let why = engine.head().unwrap_err();
    assert_eq!(why, OriginRefusal::Store(StoreWhy::ReopenStore));
    assert_eq!(
        why.to_string(),
        "resolve the I/O failure and reopen the store"
    );
    assert_eq!(snapshot(&store(&dirs)), before);
    let oversized = input(
        1,
        head,
        vec![Write::Put(row(
            "b",
            &"x".repeat(exact_store_api::MAX_BATCH_BYTES),
        ))],
    );
    assert_eq!(
        engine.edit(oversized),
        refused(edit.op, OriginRefusal::Store(StoreWhy::ReduceBatch))
    );
    assert_eq!(snapshot(&store(&dirs)), before);
    assert!(matches!(
        engine.edit(edit),
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
}
