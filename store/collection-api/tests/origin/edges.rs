use super::*;
use exact_collection_api::{
    ApplyReply, Batch, Delta, DeltaEdit, DescriptorError, Durability, Record, Refusal, SourceState,
    Span, Ticket, ORDER_KEY_OVERHEAD,
};
use exact_store_api::{StoreDirectory, MAX_BATCH_BYTES, MAX_KEY_BYTES};
use std::path::Path;

fn operation(counter: u64) -> OperationId {
    OperationId { epoch: 7, counter }
}

fn after(counter: u64, seq: u64) -> OriginHead {
    OriginHead {
        seq,
        last_op: Some(operation(counter)),
    }
}

#[test]
fn origin_names_are_compared_even_when_their_ids_collide() {
    let first = "notes9235";
    let second = "notes94872";
    let id = 0xe440608b;
    assert_eq!(collection_id(APP, first), Ok(id));
    assert_eq!(collection_id(APP, second), Ok(id));
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(id)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, first).unwrap();
    assert_eq!(origin.open(APP, second), Err(OriginRefusal::Descriptor));
    assert_eq!(
        origin.open("another.app", first),
        Err(OriginRefusal::Descriptor)
    );
    assert_eq!(origin.head(), Err(OriginRefusal::NotOpen));
    assert_eq!(origin.open(APP, first), Ok(OriginHead::default()));
}

#[test]
fn origin_and_source_ports_refuse_crossed_authority() {
    const SOURCE: u32 = 42;
    const SOURCE_COLLECTION: u32 = 43;
    let catalog = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[SOURCE_COLLECTION],
        }],
        collections: &[collection(ID), collection(SOURCE_COLLECTION)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    let head = origin.open(APP, NAME).unwrap();
    assert!(matches!(
        catalog.bound(SOURCE, ID),
        Err(Invalid::Collection)
    ));
    assert!(matches!(catalog.bound(ID, ID), Err(Invalid::Source)));
    let batch = Batch {
        source: SOURCE,
        seq: 1,
        state: SourceState::Keep,
        durability: Durability::Strict,
        deltas: vec![Delta {
            collection: ID,
            edit: DeltaEdit::Put(row("a", "source")),
        }],
    };
    assert_eq!(batch.validate(&catalog), Err(Invalid::Collection));
    let ticket = Ticket {
        grant: 1,
        source: SOURCE,
        collection: ID,
        span: Span {
            prefix: vec![],
            lo: Cut::Low,
            hi: Cut::High,
        },
        captured_seq: 0,
        nonce: 1,
    };
    assert_eq!(ticket.validate(&catalog), Err(Invalid::Collection));
    let source_catalog = Descriptor {
        sources: catalog.sources,
        collections: &catalog.collections[1..],
    };
    let dirs = exact_store_memory::Directories::default();
    assert!(matches!(
        exact_collection::Engine::new(&catalog, dirs.open(Path::new("source-only"), 1).unwrap()),
        Err(DescriptorError::MissingOwner(ID))
    ));
    let mut store = exact_collection::Engine::new(
        &source_catalog,
        dirs.open(Path::new("origin-authority"), 1).unwrap(),
    )
    .unwrap();
    assert_eq!(
        store.source_read_grant(ID, 1).resume(),
        Err(Refusal::WrongSource)
    );
    let mut grant = store.source_grant_for(SOURCE, 1);
    assert_eq!(
        grant.begin_page(ID, ticket.span),
        Err(Refusal::WrongCollection)
    );
    assert_eq!(
        grant.apply(&batch),
        ApplyReply::Refused(Refusal::WrongCollection)
    );
    assert_eq!(grant.resume().unwrap().head, 0);

    let mut posted = edit(1, head, vec![Write::Put(row("a", "origin"))]);
    posted.collection = SOURCE_COLLECTION;
    assert_eq!(
        origin.edit(posted),
        refused(operation(1), OriginRefusal::NotOpen)
    );
    assert_eq!(origin.head(), Ok(head));
    assert!(origin.read(&Cut::Low, false, 8).unwrap().rows.is_empty());
}

pub(super) fn check_uncertain(
    origin: &mut impl OriginPort,
    outcome: Uncertain,
) -> Result<(), String> {
    let initial = origin.open(APP, NAME).unwrap();
    let input = edit(
        1,
        initial,
        vec![Write::Put(row("a", "one")), Write::Put(row("b", "two"))],
    );
    if origin.edit(input.clone()) != (EditDelivery::Reconcile { op: input.op }) {
        return Err("uncertain delivery".into());
    }
    use OriginRefusal::RecoveryRequired;
    if origin.head() != Err(RecoveryRequired)
        || origin.edit(edit(2, initial, vec![Write::Remove(key("a"))]))
            != refused(operation(2), RecoveryRequired)
        || origin.read(&Cut::Low, false, 8) != Err(RecoveryRequired)
        || origin.read(&Cut::High, true, 8) != Err(RecoveryRequired)
        || origin.open(APP, "wrong-name") != Err(OriginRefusal::Descriptor)
        || origin.head() != Err(RecoveryRequired)
    {
        return Err("uncertain fence".into());
    }
    let mut model = Model::default();
    if outcome == Uncertain::Applied {
        model.apply(input);
    }
    if origin.open(APP, NAME) != Ok(model.head) {
        return Err("uncertain recovery head".into());
    }
    if origin.read(&Cut::Low, false, 8)
        != Ok(OriginWindow {
            head: model.head,
            rows: model.run(),
        })
    {
        return Err("uncertain recovery rows".into());
    }
    compare_step(
        origin,
        &mut model,
        edit(2, origin.head().unwrap(), vec![Write::Remove(key("b"))]),
    )?;
    Ok(())
}

#[test]
fn origin_uncertainty_fences_both_branches_until_reopen() {
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    for outcome in [Uncertain::Applied, Uncertain::Unapplied] {
        let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
        origin.uncertain_next(outcome);
        check_uncertain(&mut origin, outcome).unwrap();
    }
}

#[test]
fn origin_reposting_a_committed_operation_is_damage_until_reopen() {
    use OriginRefusal::{Damaged, NotOpen};
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    let first = edit(
        1,
        OriginHead::default(),
        vec![Write::Add(row("a", "saved"))],
    );
    assert_eq!(origin.edit(first.clone()), refused(operation(1), NotOpen));
    assert_eq!(origin.read(&Cut::High, true, 1), Err(NotOpen));
    assert_eq!(origin.open(APP, NAME), Ok(OriginHead::default()));
    let committed_head = after(1, 1);
    assert_eq!(
        origin.edit(first.clone()),
        committed(operation(1), committed_head)
    );
    let saved = origin.read(&Cut::Low, false, 8).unwrap();
    assert_eq!(origin.edit(first), refused(operation(1), Damaged));
    assert_eq!(origin.head(), Err(Damaged));
    assert_eq!(
        origin.edit(edit(2, committed_head, vec![Write::Remove(key("a"))])),
        refused(operation(2), Damaged)
    );
    assert_eq!(origin.read(&Cut::Low, false, 8), Err(Damaged));
    assert_eq!(origin.read(&Cut::High, true, 8), Err(Damaged));
    assert_eq!(origin.open(APP, NAME), Ok(committed_head));
    assert_eq!(origin.read(&Cut::Low, false, 8), Ok(saved));
}

#[test]
fn origin_point_and_row_limits_are_atomic() {
    use OriginRefusal::{EditSize, InvalidWrite};
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    let empty = origin.open(APP, NAME).unwrap();
    assert_eq!(
        origin.edit(edit(1, empty, vec![])),
        refused(operation(1), EditSize(0))
    );
    let writes: Vec<_> = KEYS
        .iter()
        .map(|id| Write::Put(row(id, "at the limit")))
        .collect();
    assert_eq!(
        origin.edit(edit(2, empty, writes.clone())),
        committed(operation(2), after(2, 1))
    );
    let before = origin.read(&Cut::Low, false, 256).unwrap();
    assert_eq!(before.rows.len(), 8);

    let mut excess = writes;
    excess.push(Write::Put(row("extra", "one past the limit")));
    assert_eq!(
        origin.edit(edit(3, before.head, excess)),
        refused(operation(3), EditSize(9))
    );

    let mut extra_field = row("row", "body");
    extra_field.fields.push(Value::Text("extra".into()));
    // The position uses the Text key twice, two terminators, and two cut bytes.
    let width = (MAX_KEY_BYTES - ORDER_KEY_OVERHEAD - 2) / 2 - 2;
    let limit = "x".repeat(width);
    let long = "x".repeat(width + 1);
    for (point, reason) in [
        (Write::Add(extra_field), Invalid::Projection),
        (Write::Put(row(&long, "oversized key")), Invalid::Length),
        (Write::Remove(key(&long)), Invalid::Length),
        (
            Write::Put(row("row", &"x".repeat(MAX_BATCH_BYTES))),
            Invalid::Length,
        ),
    ] {
        let writes = vec![Write::Remove(key("a")), point];
        assert_eq!(
            origin.edit(edit(4, before.head, writes)),
            refused(operation(4), InvalidWrite { index: 1, reason }),
        );
        assert_eq!(origin.read(&Cut::Low, false, 256), Ok(before.clone()));
    }
    let writes = vec![Write::Put(row(&limit, "largest position"))];
    assert_eq!(
        origin.edit(edit(5, before.head, writes)),
        committed(operation(5), after(5, 2))
    );
    let last = origin.read(&Cut::High, true, 8).unwrap();
    assert_eq!(last.head, after(5, 2));
    assert!(last
        .rows
        .iter()
        .any(|entry| entry.at.identity.key == key(&limit)));
}

#[test]
fn origin_windows_seek_both_ways_at_the_whole_head() {
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    let mut model = Model::default();
    origin.open(APP, NAME).unwrap();
    let writes = KEYS
        .iter()
        .rev()
        .map(|id| Write::Add(row(id, "fixed")))
        .collect();
    compare_step(
        &mut origin,
        &mut model,
        edit(1, OriginHead::default(), writes),
    )
    .unwrap();
    let ordered = model.run();
    for (index, item) in ordered.iter().enumerate() {
        for width in 0..=ordered.len() {
            let from = Cut::After(item.at.position.clone());
            let end = ordered.len().min(index + 1 + width);
            let forward = origin.read(&from, false, width).unwrap();
            assert_eq!(forward.rows, ordered[index + 1..end]);
            assert_eq!(forward.head, model.head);

            let from = Cut::Before(item.at.position.clone());
            let backward = origin.read(&from, true, width).unwrap();
            assert_eq!(backward.rows, ordered[index.saturating_sub(width)..index]);
            assert_eq!(backward.head, model.head);
        }
    }
    let second = edit(2, model.head, vec![Write::Put(ordered[0].row.clone())]);
    compare_step(&mut origin, &mut model, second).unwrap();
    assert_eq!(
        origin.read(&Cut::High, true, 8).unwrap(),
        OriginWindow {
            head: after(2, 2),
            rows: ordered
        }
    );
}

#[test]
fn origin_refuses_a_repost_at_the_current_head() {
    use OriginRefusal::Damaged;
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let mut origin = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    let zero = origin.open(APP, NAME).unwrap();
    let first = edit(1, zero, vec![Write::Put(row("a", "first"))]);
    let one = after(1, 1);
    assert_eq!(origin.edit(first.clone()), committed(operation(1), one));
    let before = origin.read(&Cut::Low, false, 8).unwrap();

    let mut first = first;
    first.expected_head = one;
    assert_eq!(origin.edit(first.clone()), refused(operation(1), Damaged));
    assert_eq!(origin.head(), Err(Damaged));
    assert_eq!(origin.read(&Cut::Low, false, 8), Err(Damaged));
    assert_eq!(origin.open(APP, NAME), Ok(one));
    assert_eq!(origin.read(&Cut::Low, false, 8), Ok(before));

    let two = after(2, 2);
    assert_eq!(
        origin.edit(edit(2, one, vec![Write::Put(row("a", "updated"))])),
        committed(operation(2), two)
    );
    first.expected_head = two;
    assert_eq!(origin.edit(first), committed(operation(1), after(1, 3)));
    assert_eq!(
        origin.read(&Cut::Low, false, 8).unwrap().rows[0].row,
        row("a", "first")
    );
}
