use super::{probe::*, *};
use exact_collection::storage::{order_key, primary_key, PrimaryRecord};
use exact_store_api::{Batch, Durability, Operation};

enum Damage {
    ZeroStamp,
    FutureStamp,
    LaterGeneration,
    MissingLocator,
    MissingPrimary,
}

fn rejects(damage: Damage, read: bool) {
    let dirs = Directories::default();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    let value = row("b", "before damage");
    let at = COLLECTION.position(&value).unwrap();
    let primary = primary_key(&COLLECTION, &at.key).unwrap();
    let locator = order_key(&COLLECTION, &at, 0).unwrap();
    let EditDelivery::Answer(EditReply::Committed { head, .. }) =
        engine.edit(input(1, zero, vec![Write::Put(value)]))
    else {
        panic!("fixture edit must commit");
    };
    let mut raw = engine.into_store();
    let mut record = PrimaryRecord::decode(&raw.get(&primary).unwrap().unwrap(), None).unwrap();
    let changed = match damage {
        Damage::MissingLocator => Operation::Delete(locator),
        Damage::MissingPrimary => Operation::Delete(primary),
        bounds => {
            match bounds {
                Damage::ZeroStamp => record.stamp = 0,
                Damage::FutureStamp => record.stamp = head.seq + 1,
                Damage::LaterGeneration => record.generation = 1,
                Damage::MissingLocator | Damage::MissingPrimary => unreachable!(),
            }
            Operation::Put(primary, record.encode(None).unwrap())
        }
    };
    raw.commit(&Batch::new([changed]).unwrap(), Durability::Strict)
        .unwrap();
    let before = snapshot(&raw);
    let mut engine = Engine::new_origin(&SCHEMA, Probe::new(raw, Seed::None), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    engine.store().calls.borrow_mut().clear();
    if read {
        assert_eq!(
            engine.read(&Cut::Low, false, 1),
            Err(OriginRefusal::Damaged)
        );
    } else {
        let edit = input(2, head, vec![Write::Put(row("b", "must not commit"))]);
        let op = edit.op;
        assert_eq!(engine.edit(edit), refused(op, OriginRefusal::Damaged));
    }
    assert_eq!(engine.head(), Err(OriginRefusal::Damaged));
    assert!(!engine
        .store()
        .calls
        .borrow()
        .iter()
        .any(|call| matches!(call, Call::Commit(..))));
    assert_eq!(snapshot(&store(&dirs)), before);
}

#[test]
fn origin_refuses_zero_stamp() {
    rejects(Damage::ZeroStamp, true);
    rejects(Damage::ZeroStamp, false);
}

#[test]
fn origin_read_refuses_a_future_stamp() {
    rejects(Damage::FutureStamp, true);
}

#[test]
fn origin_edit_refuses_a_future_stamp() {
    rejects(Damage::FutureStamp, false);
}

#[test]
fn origin_refuses_later_generation() {
    rejects(Damage::LaterGeneration, true);
    rejects(Damage::LaterGeneration, false);
}

#[test]
fn origin_read_refuses_missing_locator() {
    rejects(Damage::MissingLocator, true);
}

#[test]
fn origin_edit_refuses_missing_locator() {
    rejects(Damage::MissingLocator, false);
}

#[test]
fn origin_read_refuses_missing_primary() {
    rejects(Damage::MissingPrimary, true);
}

#[test]
fn origin_edit_refuses_missing_primary() {
    rejects(Damage::MissingPrimary, false);
}

#[test]
fn origin_cuts_use_order_then_primary_ties() {
    let dirs = Directories::default();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let mut interim = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    let head = OriginPort::open(&mut engine, APP, NAME).unwrap();
    assert_eq!(interim.open(APP, NAME), Ok(head));
    let edit = input(
        1,
        head,
        ["a", "b", "b\0", "c"]
            .map(|id| Write::Put(row(id, id)))
            .to_vec(),
    );
    assert_eq!(engine.edit(edit.clone()), interim.edit(edit));
    for order in ["", "b", "b\0", "z"] {
        for primary in ["a", "b", "b\0", "z"] {
            let position = Position {
                order: key(order),
                key: key(primary),
            };
            for cut in [Cut::Before(position.clone()), Cut::After(position)] {
                for reverse in [false, true] {
                    assert_eq!(
                        engine.read(&cut, reverse, 2),
                        interim.read(&cut, reverse, 2),
                        "{cut:?} reverse {reverse}"
                    );
                }
            }
        }
    }
}

#[test]
fn origin_repeated_puts_charge_only_the_final_batch() {
    use exact_store_api::MAX_BATCH_BYTES;
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    engine.store().calls.borrow_mut().clear();
    let title = "x".repeat(MAX_BATCH_BYTES - 1024);
    let mut writes = vec![Write::Put(row("b", &title)); 7];
    writes.push(Write::Put(row("b", &format!("last{title}"))));
    let edit = input(1, zero, writes);
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = engine.edit(edit) else {
        panic!("one final row must fit the encoded batch");
    };
    assert!(matches!(
        engine.store().calls.borrow().as_slice(),
        [Call::Get(_), Call::Gather(keys), Call::Commit(Durability::Strict, 3)] if keys.len() == 2
    ));
    let window = engine.read(&Cut::Low, false, 2).unwrap();
    assert_eq!(window.head, head);
    assert_eq!(window.rows.len(), 1);
    assert!(window.rows[0].row == row("b", &format!("last{title}")));
}

#[test]
fn origin_stages_final_key_outcomes_and_refuses_at_statement_index() {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    engine.store().calls.borrow_mut().clear();
    let edit = input(
        1,
        zero,
        vec![
            Write::Put(row("a", "first")),
            Write::Remove(key("a")),
            Write::Add(row("a", "final")),
            Write::Put(row("b", "cancelled")),
            Write::Remove(key("b")),
        ],
    );
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = engine.edit(edit) else {
        panic!("put, remove, add must commit the final row");
    };
    assert!(matches!(
        engine.store().calls.borrow().as_slice(),
        [Call::Get(_), Call::Gather(keys), Call::Commit(Durability::Strict, 3)] if keys.len() == 4
    ));
    let window = engine.read(&Cut::Low, false, 3).unwrap();
    assert_eq!(window.head, head);
    assert_eq!(window.rows.len(), 1);
    assert_eq!(window.rows[0].row, row("a", "final"));

    let before = snapshot(&store(&dirs));
    let edit = input(
        2,
        head,
        vec![
            Write::Put(row("b", "first")),
            Write::Remove(key("b")),
            Write::Add(row("b", "second")),
            Write::Add(row("b", "refused")),
        ],
    );
    let op = edit.op;
    assert_eq!(
        engine.edit(edit),
        refused(op, OriginRefusal::KeyPresent { index: 3 })
    );
    assert_eq!(snapshot(&store(&dirs)), before);
}
