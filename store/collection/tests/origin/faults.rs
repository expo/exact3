use super::{probe::*, *};
use exact_store_api::{Batch, Durability, Operation};

fn creation(seed: Seed, stop: Option<(usize, Stop)>) -> Result<Vec<Call>, String> {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), seed), APP, NAME).unwrap();
    if let Some((index, phase)) = stop {
        engine.store().stop_at(index, phase);
    }
    let opened = OriginPort::open(&mut engine, APP, NAME);
    let calls = engine.into_store().calls.into_inner();
    let reopened = store(&dirs);
    let catalog = reopened.get(CATALOG).unwrap().is_some();
    let head = reopened.get(&head_key(ID)).unwrap().is_some();
    if catalog != head {
        return Err("creation left the catalog and head in separate batches".into());
    }
    if opened.is_ok() && !catalog {
        return Err("open returned before strict creation committed".into());
    }
    if let Some((index, phase)) = stop {
        assert!(opened.is_err());
        assert_eq!(catalog, index == 2 && phase == Stop::After);
    }
    let mut engine = Engine::new_origin(&SCHEMA, reopened, APP, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut engine, APP, NAME),
        Ok(OriginHead::default())
    );
    assert!(engine.read(&Cut::Low, false, 1).unwrap().rows.is_empty());
    Ok(calls)
}

fn edit(seed: Seed, stop: Option<(usize, Stop)>) -> Result<Vec<Call>, String> {
    let dirs = Directories::default();
    let mut initial = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut initial, APP, NAME).unwrap();
    let mut expected = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    expected.open(APP, NAME).unwrap();
    let setup = input(
        1,
        zero,
        vec![Write::Add(row("c", "old")), Write::Add(row("d", "old"))],
    );
    assert_eq!(initial.edit(setup.clone()), expected.edit(setup));
    drop(initial);
    let old = expected.head().unwrap();
    let old_views = views(&expected);
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), seed), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(old));
    if let Some((index, phase)) = stop {
        engine.store().stop_at(index, phase);
    } else {
        engine.store().calls.borrow_mut().clear();
    }
    let input = input(
        2,
        old,
        vec![
            Write::Put(row("c", "changed")),
            Write::Remove(key("d")),
            Write::Add(row("b", "new")),
        ],
    );
    let committed = expected.edit(input.clone());
    let delivery = engine.edit(input);
    let calls = engine.into_store().calls.into_inner();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let recovered = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let new = expected.head().unwrap();
    if recovered != old && recovered != new {
        return Err(format!("unexpected head after cut: {recovered:?}"));
    }
    let recovered_views = views(&engine);
    if (recovered == old && recovered_views != old_views)
        || (recovered == new && recovered_views != views(&expected))
    {
        return Err("the reopened run differs from the state at its head".into());
    }
    if delivery == committed && recovered != new {
        return Err("a returned strict commit was lost".into());
    }
    match stop {
        Some((2, phase)) => {
            assert!(matches!(delivery, EditDelivery::Reconcile { .. }));
            assert_eq!(recovered, if phase == Stop::After { new } else { old });
        }
        Some(_) => {
            assert!(matches!(
                delivery,
                EditDelivery::Answer(EditReply::Refused { .. })
            ));
            assert_eq!(recovered, old);
        }
        None if matches!(seed, Seed::None) => assert_eq!(delivery, committed),
        None => {}
    }
    Ok(calls)
}

#[test]
fn every_origin_store_call_can_stop_before_and_after() {
    let create_calls = creation(Seed::None, None).unwrap();
    assert_eq!(
        create_calls,
        [
            Call::Gather(vec![
                CATALOG.into(),
                head_key(ID),
                exact_collection::layout::layout_key(ID)
            ]),
            Call::Seek(b"C\x01".to_vec(), 1),
            Call::Commit(Durability::Strict, 2),
        ]
    );
    let edit_calls = edit(Seed::None, None).unwrap();
    assert!(matches!(
        edit_calls.as_slice(),
        [Call::Get(key), Call::Gather(keys), Call::Commit(Durability::Strict, 7)]
        if key == &head_key(ID) && keys.len() == 6
    ));
    for phase in [Stop::Before, Stop::After] {
        for index in 0..create_calls.len() {
            let seen = creation(Seed::None, Some((index, phase))).unwrap();
            assert_eq!(seen, create_calls[..=index], "creation {index} {phase:?}");
        }
        for index in 0..edit_calls.len() {
            let seen = edit(Seed::None, Some((index, phase))).unwrap();
            assert_eq!(seen, edit_calls[..=index], "edit {index} {phase:?}");
        }
    }
    println!("6 creation stops, 6 edit stops, and a return-before-drop control for each");
}

#[test]
fn origin_seeds_refuse_divided_publication_and_missing_records() {
    let split = creation(Seed::SplitCreation, None).unwrap_err();
    assert_eq!(
        split,
        "creation left the catalog and head in separate batches"
    );
    println!("split creation: {split}");
    let split = edit(Seed::SplitEdit, None).unwrap_err();
    assert_eq!(split, "the reopened run differs from the state at its head");
    println!("split edit: {split}");
    for (name, seed, message) in [
        (
            "missing locator",
            Seed::MissingLocator,
            "ordered run differs",
        ),
        (
            "head omitted with rows",
            Seed::MissingPublishedHead,
            "head differs",
        ),
        (
            "absent remove without head advance",
            Seed::StaticAbsentRemove,
            "head differs",
        ),
    ] {
        let dirs = Directories::default();
        let error = journey(|| Probe::new(store(&dirs), seed)).unwrap_err();
        assert!(error.contains(message), "{name}: {error}");
        println!("{name}: {error}");
    }
}

fn reopen_after_lost_creation(phase: Stop) {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    engine.store().stop_at(2, phase);
    assert_eq!(
        OriginPort::open(&mut engine, APP, NAME),
        Err(OriginRefusal::Store(StoreWhy::ReopenStore))
    );
    assert_eq!(
        engine.store().calls.borrow().last(),
        Some(&Call::Commit(Durability::Strict, 2))
    );
    engine.store().calls.borrow_mut().clear();
    let retry = OriginPort::open(&mut engine, APP, NAME);
    assert_eq!(
        (retry, engine.store().calls.borrow().len()),
        (Err(OriginRefusal::RecoveryRequired), 0)
    );
    drop(engine);

    let mut reopened =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginHead::default();
    let head = head_key(ID);
    let installed = phase == Stop::After;
    assert_eq!(reopened.store().get(&head).unwrap().is_some(), installed);
    assert_eq!(reopened.store().get(CATALOG).unwrap().is_some(), installed);
    reopened.store().calls.borrow_mut().clear();
    assert_eq!(OriginPort::open(&mut reopened, APP, NAME), Ok(zero));
    let mut expected = vec![Call::Gather(vec![
        CATALOG.into(),
        head,
        exact_collection::layout::layout_key(ID),
    ])];
    if !installed {
        expected.extend([
            Call::Seek(b"C\x01".to_vec(), 1),
            Call::Commit(Durability::Strict, 2),
        ]);
    }
    assert_eq!(*reopened.store().calls.borrow(), expected);
    reopened.store().calls.borrow_mut().clear();
    let edit = input(1, zero, vec![Write::Add(row("b", "first"))]);
    let op = edit.op;
    let head = OriginHead {
        seq: 1,
        last_op: Some(op),
    };
    assert_eq!(
        reopened.edit(edit),
        EditDelivery::Answer(EditReply::Committed { op, head })
    );
    assert_eq!(
        reopened
            .store()
            .calls
            .borrow()
            .iter()
            .filter(|call| matches!(call, Call::Commit(..)))
            .count(),
        1
    );
}

#[test]
fn origin_reopen_after_applied_creation_requires_a_new_engine() {
    reopen_after_lost_creation(Stop::After);
}

#[test]
fn origin_reopen_after_unapplied_creation_requires_a_new_engine() {
    reopen_after_lost_creation(Stop::Before);
}

fn reopen_after_lost_edit(phase: Stop) {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let value = row("b", "first");
    let edit = input(1, zero, vec![Write::Add(value.clone())]);
    let op = edit.op;
    let (expected_head, expected_rows) = if phase == Stop::After {
        (
            OriginHead {
                seq: 1,
                last_op: Some(op),
            },
            vec![value],
        )
    } else {
        (zero, vec![])
    };
    engine.store().stop_at(2, phase);
    assert_eq!(engine.edit(edit), EditDelivery::Reconcile { op });
    assert_eq!(
        engine.store().calls.borrow().last(),
        Some(&Call::Commit(Durability::Strict, 3))
    );
    engine.store().calls.borrow_mut().clear();
    let retry = OriginPort::open(&mut engine, APP, NAME);
    let head = engine.head();
    let read = engine.read(&Cut::Low, false, 2);
    let next = input(2, expected_head, vec![Write::Add(row("c", "next"))]);
    let op = next.op;
    let delivery = engine.edit(next);
    let calls = engine.store().calls.borrow().len();
    let why = || OriginRefusal::RecoveryRequired;
    assert_eq!(
        (retry, head, delivery, read, calls),
        (Err(why()), Err(why()), refused(op, why()), Err(why()), 0)
    );
    drop(engine);

    let mut reopened = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut reopened, APP, NAME),
        Ok(expected_head)
    );
    let window = reopened.read(&Cut::Low, false, 2).unwrap();
    assert_eq!(window.head, expected_head);
    let rows: Vec<_> = window.rows.into_iter().map(|row| row.row).collect();
    assert_eq!(rows, expected_rows);
}

#[test]
fn origin_reopen_after_applied_edit_requires_a_new_engine() {
    reopen_after_lost_edit(Stop::After);
}

#[test]
fn origin_reopen_after_unapplied_edit_requires_a_new_engine() {
    reopen_after_lost_edit(Stop::Before);
}

#[test]
fn origin_reopen_after_failed_maintenance_requires_a_new_engine() {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    OriginPort::open(&mut engine, APP, NAME).unwrap();
    engine.store().stop_at(0, Stop::Before);
    assert_eq!(engine.maintain(), Err(Refusal::HostFailure));
    assert_eq!(*engine.store().calls.borrow(), [Call::Maintain]);
    assert_eq!(
        OriginPort::open(&mut engine, APP, NAME),
        Err(OriginRefusal::RecoveryRequired)
    );
    assert_eq!(*engine.store().calls.borrow(), [Call::Maintain]);
}

#[test]
fn origin_reopen_after_lose_reply_requires_a_new_engine() {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    OriginPort::open(&mut engine, APP, NAME).unwrap();
    engine.store().calls.borrow_mut().clear();
    engine.lose_reply();
    assert_eq!(
        OriginPort::open(&mut engine, APP, NAME),
        Err(OriginRefusal::RecoveryRequired)
    );
    assert!(engine.store().calls.borrow().is_empty());
}

#[test]
fn origin_reopen_on_a_healthy_engine_keeps_the_head_without_a_commit() {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let edit = input(1, zero, vec![Write::Add(row("b", "first"))]);
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = engine.edit(edit) else {
        panic!("the setup edit must commit");
    };
    engine.store().calls.borrow_mut().clear();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    assert_eq!(
        *engine.store().calls.borrow(),
        [Call::Gather(vec![
            CATALOG.into(),
            head_key(ID),
            exact_collection::layout::layout_key(ID),
        ])]
    );
}

#[test]
fn origin_reopen_after_damage_can_clear_the_block_when_metadata_is_restored() {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let mut raw = store(&dirs);
    let key = head_key(ID);
    let bytes = raw.get(&key).unwrap().unwrap();
    raw.commit(
        &Batch::new([Operation::Delete(key.clone())]).unwrap(),
        Durability::Strict,
    )
    .unwrap();
    let why = || OriginRefusal::Damaged;
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Err(why()));
    engine.store().calls.borrow_mut().clear();
    let edit = input(1, zero, vec![Write::Add(row("b", "first"))]);
    let op = edit.op;
    assert_eq!(engine.head(), Err(why()));
    assert_eq!(engine.edit(edit), refused(op, why()));
    assert_eq!(engine.read(&Cut::Low, false, 2), Err(why()));
    assert!(engine.store().calls.borrow().is_empty());

    raw.commit(
        &Batch::new([Operation::Put(key, bytes)]).unwrap(),
        Durability::Strict,
    )
    .unwrap();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(zero));
    assert_eq!(engine.head(), Ok(zero));
}
