use super::{probe::*, *};
use exact_collection::{
    layout::layout_key,
    storage::{order_key, primary_key, PrimaryRecord},
};
use exact_store_api::{Batch, Durability, Operation};

fn install_empty(dirs: &Directories) -> OriginHead {
    let mut engine = Engine::new_origin(&SCHEMA, store(dirs), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    assert!(matches!(
        engine.edit(input(
            1,
            zero,
            vec![Write::Add(row("b", "notes")), Write::Remove(key("b"))]
        )),
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
    assert!(engine.read(&Cut::Low, false, 1).unwrap().rows.is_empty());
    engine.head().unwrap()
}

fn refused_open(
    schema: &Descriptor<'_>,
    store: Probe<Memory>,
    expected: OriginRefusal,
) -> Result<(), String> {
    let mut engine = Engine::new_origin(schema, store, APP, NAME).unwrap();
    let actual = OriginPort::open(&mut engine, APP, NAME);
    if actual != Err(expected.clone()) {
        return Err(format!("unexpected open result: {actual:?}"));
    }
    let expected_calls = [Call::Gather(vec![
        CATALOG.into(),
        head_key(ID),
        layout_key(ID),
    ])];
    if *engine.store().calls.borrow() != expected_calls {
        return Err("open visited rows before comparing the catalog".into());
    }
    assert_eq!(engine.read(&Cut::Low, false, 1), Err(expected));
    assert_eq!(engine.store().calls.borrow().len(), 1);
    Ok(())
}

#[test]
fn origin_compares_the_installed_descriptor_before_reading_rows() {
    let dirs = Directories::default();
    let head = install_empty(&dirs);
    let changes = [
        Collection {
            shape: 99,
            ..COLLECTION
        },
        Collection {
            version: 99,
            ..COLLECTION
        },
        Collection {
            primary: &[9],
            order: &[Projection {
                field: 9,
                descending: false,
            }],
            ..COLLECTION
        },
        Collection {
            holding: Holding::Resident,
            ..COLLECTION
        },
    ];
    for change in changes {
        let schema = Descriptor {
            collections: &[change],
            sources: &[],
        };
        refused_open(
            &schema,
            Probe::new(store(&dirs), Seed::None),
            OriginRefusal::Descriptor,
        )
        .unwrap();
    }
    let wrong_order = Descriptor {
        collections: &[Collection {
            order: &[Projection {
                field: 3,
                descending: true,
            }],
            ..COLLECTION
        }],
        sources: &[],
    };
    let probe = Probe::new(store(&dirs), Seed::None);
    assert!(matches!(
        Engine::new_origin(&wrong_order, probe, APP, NAME),
        Err(OriginRefusal::Descriptor)
    ));

    let changed = Descriptor {
        collections: &[Collection {
            shape: 99,
            ..COLLECTION
        }],
        sources: &[],
    };
    let seeded = refused_open(
        &changed,
        Probe::new(store(&dirs), Seed::ReadBeforeCatalog),
        OriginRefusal::Descriptor,
    )
    .unwrap_err();
    assert_eq!(seeded, "open visited rows before comparing the catalog");
    println!("premature open scan: {seeded}");
    let mut restored = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut restored, APP, NAME), Ok(head));
    assert!(restored.read(&Cut::Low, false, 1).unwrap().rows.is_empty());
}

#[test]
fn origin_open_compares_full_names_even_when_ids_collide() {
    let app = "origin.collision";
    let id = collection_id(app, "87").unwrap();
    assert_eq!(id, 0x1cb9f4a9);
    assert_eq!(collection_id(app, "63212"), Ok(id));
    let schema = Descriptor {
        collections: &[Collection { id, ..COLLECTION }],
        sources: &[],
    };
    let dirs = Directories::default();
    let mut installed = Engine::new_origin(&schema, store(&dirs), app, "87").unwrap();
    let zero = OriginPort::open(&mut installed, app, "87").unwrap();
    drop(installed);
    let mut other = Engine::new_origin(&schema, store(&dirs), app, "63212").unwrap();
    assert_eq!(
        OriginPort::open(&mut other, app, "63212"),
        Err(OriginRefusal::IdCollision)
    );
    drop(other);
    let mut restored = Engine::new_origin(&schema, store(&dirs), app, "87").unwrap();
    assert_eq!(OriginPort::open(&mut restored, app, "87"), Ok(zero));
}

#[test]
fn origin_open_under_another_app_id_names_the_app_whose_rows_they_are() {
    let dirs = Directories::default();
    let head = install_empty(&dirs);
    let before = snapshot(&store(&dirs));
    let other = "origin.other";
    let id = collection_id(other, NAME).unwrap();
    let schema = Descriptor {
        collections: &[Collection { id, ..COLLECTION }],
        sources: &[],
    };
    let mut engine = Engine::new_origin(&schema, store(&dirs), other, NAME).unwrap();
    let whose = OriginRefusal::OtherApp {
        app: APP.into(),
        name: NAME.into(),
    };
    assert_eq!(
        OriginPort::open(&mut engine, other, NAME),
        Err(whose.clone())
    );
    assert_eq!(
        engine.head(),
        Err(whose.clone()),
        "and the handle stays refused"
    );
    assert_eq!(
        whose.to_string(),
        "open as the app `origin.例`, whose collection `notes` these rows are"
    );
    drop(engine);
    assert_eq!(
        snapshot(&store(&dirs)),
        before,
        "rows and catalog untouched"
    );
    let mut restored = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut restored, APP, NAME), Ok(head));
}

#[test]
fn origin_refuses_missing_or_malformed_head_and_apart_layout() {
    for corrupt in [
        Operation::Delete(head_key(ID)),
        Operation::Put(head_key(ID), vec![1]),
        Operation::Put(head_key(ID), vec![0; 24]),
        Operation::Put(head_key(ID), 1u64.to_be_bytes().into()),
        Operation::Put(layout_key(ID), vec![7]),
        Operation::Delete(CATALOG.into()),
    ] {
        let dirs = Directories::default();
        install_empty(&dirs);
        store(&dirs)
            .commit(&Batch::new([corrupt]).unwrap(), Durability::Strict)
            .unwrap();
        refused_open(
            &SCHEMA,
            Probe::new(store(&dirs), Seed::None),
            OriginRefusal::Damaged,
        )
        .unwrap();
    }
    let dirs = Directories::default();
    install_empty(&dirs);
    store(&dirs)
        .commit(
            &Batch::new([Operation::Put(layout_key(ID), Vec::new())]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME).unwrap().seq, 1);
}

#[test]
fn origin_reads_the_pre_slice_inline_primary_codec() {
    let dirs = Directories::default();
    let head = install_empty(&dirs);
    let row = row("b", "old");
    let position = COLLECTION.position(&row).unwrap();
    // Inline primary V1, with a version-4 row and stamp one.
    let inline = [
        1, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0, 18, 0, 0, 0, 2, 5, 0, 0, 0, 1, b'b', 5, 0, 0, 0, 3,
        b'o', b'l', b'd', 0x8c, 0xe5, 0xe3, 0x7b, 0, 0, 0, 1, 5, 0, 0, 0, 1, b'b', 0, 0, 0, 1, 5,
        0, 0, 0, 1, b'b', 0, 0, 0, 1, 5, 0, 0, 0, 1, b'b', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 1,
    ];
    let primary = primary_key(&COLLECTION, &key("b")).unwrap();
    let locator = order_key(&COLLECTION, &position, 0).unwrap();
    let bytes = Batch::new([
        Operation::Put(primary.clone(), inline.into()),
        Operation::Put(locator.clone(), Vec::new()),
    ])
    .unwrap();
    store(&dirs).commit(&bytes, Durability::Strict).unwrap();
    let mut engine = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    assert_eq!(
        engine.read(&Cut::High, true, 1).unwrap(),
        OriginWindow {
            head,
            rows: vec![Presented {
                at: Located {
                    identity: Identity {
                        collection: ID,
                        key: key("b")
                    },
                    position,
                },
                row: row.clone()
            }],
        }
    );

    let edit = input(2, head, vec![Write::Put(row)]);
    let reply = engine.edit(edit);
    assert!(matches!(
        reply,
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
    let stored = engine.store().get(&primary).unwrap().unwrap();
    let record = PrimaryRecord::decode(&stored, None).unwrap();
    assert_eq!((record.generation, record.stamp), (0, 2));
    assert_eq!(engine.store().get(&locator).unwrap(), Some(Vec::new()));

    let head = engine.head().unwrap();
    assert!(matches!(
        engine.edit(input(3, head, vec![Write::Remove(key("b"))])),
        EditDelivery::Answer(EditReply::Committed { .. })
    ));
    assert_eq!(engine.store().get(&primary).unwrap(), None);
    assert_eq!(engine.store().get(&locator).unwrap(), None);
}

#[test]
fn a_plain_engine_never_reads_origin_metadata() {
    let dirs = Directories::default();
    let probe = Probe::new(store(&dirs), Seed::None);
    let mut plain = Engine::new(&crate::fixture::SCHEMA, probe).unwrap();
    plain.resume(crate::fixture::CHAT).unwrap();
    assert_eq!(plain.reclaim(), Ok(false));
    let forbidden =
        |key: &[u8]| key == CATALOG || key.starts_with(b"C\x01") && key.get(6) == Some(&8);
    let calls = plain.store().calls.borrow();
    assert!(!calls.is_empty());
    for call in &*calls {
        let origin = match call {
            Call::Get(key) | Call::Seek(key, _) => forbidden(key),
            Call::Gather(keys) => keys.iter().any(|key| forbidden(key)),
            _ => false,
        };
        assert!(!origin, "plain engine read an origin key: {call:?}");
    }
    println!(
        "{} plain store calls, zero origin metadata reads",
        calls.len()
    );
}

#[test]
fn exhausted_origin_head_refuses_before_staging_and_fences() {
    let dirs = Directories::default();
    install_empty(&dirs);
    let op = OperationId {
        epoch: EPOCH,
        counter: u64::MAX - 1,
    };
    let bytes = [
        u64::MAX.to_be_bytes(),
        op.epoch.to_be_bytes(),
        op.counter.to_be_bytes(),
    ]
    .concat();
    store(&dirs)
        .commit(
            &Batch::new([Operation::Put(head_key(ID), bytes.clone())]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), Seed::None), APP, NAME).unwrap();
    let head = OriginHead {
        seq: u64::MAX,
        last_op: Some(op),
    };
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    engine.store().calls.borrow_mut().clear();
    let edit = input(u64::MAX, head, vec![Write::Add(row("b", "too late"))]);
    let op = edit.op;
    assert_eq!(engine.edit(edit), refused(op, OriginRefusal::Damaged));
    assert_eq!(engine.head(), Err(OriginRefusal::Damaged));
    assert_eq!(
        engine.read(&Cut::Low, false, 1),
        Err(OriginRefusal::Damaged)
    );
    assert_eq!(*engine.store().calls.borrow(), [Call::Get(head_key(ID))]);
    assert_eq!(store(&dirs).get(&head_key(ID)).unwrap(), Some(bytes));
    assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    assert!(engine.read(&Cut::Low, false, 1).unwrap().rows.is_empty());
}

#[test]
fn origin_creation_refuses_every_existing_collection_family_record() {
    for case in [
        "lost metadata",
        "sourced",
        "orphan locator",
        "other collection",
    ] {
        let dirs = Directories::default();
        let value = row("old", case);
        let position = COLLECTION.position(&value).unwrap();
        let primary = primary_key(&COLLECTION, &position.key).unwrap();
        let locator = order_key(&COLLECTION, &position, 0).unwrap();
        let mut raw = store(&dirs);
        match case {
            "lost metadata" => {
                let mut engine = Engine::new_origin(&SCHEMA, raw, APP, NAME).unwrap();
                let head = OriginPort::open(&mut engine, APP, NAME).unwrap();
                assert!(matches!(
                    engine.edit(input(1, head, vec![Write::Put(value)])),
                    EditDelivery::Answer(EditReply::Committed { .. })
                ));
                raw = engine.into_store();
                raw.commit(
                    &Batch::new([
                        Operation::Delete(CATALOG.into()),
                        Operation::Delete(head_key(ID)),
                    ])
                    .unwrap(),
                    Durability::Strict,
                )
                .unwrap();
            }
            "sourced" => {
                let schema = Descriptor {
                    sources: &[Source {
                        id: crate::fixture::CHAT,
                        collections: &[ID],
                    }],
                    ..SCHEMA
                };
                let mut engine = Engine::new(&schema, raw).unwrap();
                let batch = crate::fixture::batch(
                    1,
                    [Delta {
                        collection: ID,
                        edit: DeltaEdit::Put(value),
                    }],
                );
                assert!(matches!(
                    engine
                        .source_grant_for(crate::fixture::CHAT, 0)
                        .apply(&batch),
                    ApplyReply::Accepted(_)
                ));
                raw = engine.into_store();
                assert!(raw.get(&primary).unwrap().is_some());
            }
            "orphan locator" => raw
                .commit(
                    &Batch::new([Operation::Put(locator, Vec::new())]).unwrap(),
                    Durability::Strict,
                )
                .unwrap(),
            "other collection" => {
                let other = Collection {
                    id: ID + 1,
                    ..COLLECTION
                };
                let other_primary = primary_key(&other, &position.key).unwrap();
                raw.commit(
                    &Batch::new([Operation::Put(other_primary, vec![1])]).unwrap(),
                    Durability::Strict,
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        let before = snapshot(&raw);
        let mut engine =
            Engine::new_origin(&SCHEMA, Probe::new(raw, Seed::None), APP, NAME).unwrap();
        let opened = OriginPort::open(&mut engine, APP, NAME);
        let edit = input(2, OriginHead::default(), vec![Write::Put(row("new", case))]);
        let op = edit.op;
        let delivered = engine.edit(edit);
        assert_eq!(
            (opened, delivered),
            (
                Err(OriginRefusal::Damaged),
                refused(op, OriginRefusal::Damaged)
            ),
            "{case}"
        );
        assert_eq!(snapshot(&store(&dirs)), before, "{case}");
        assert_eq!(
            *engine.store().calls.borrow(),
            [
                Call::Gather(vec![CATALOG.into(), head_key(ID), layout_key(ID)]),
                Call::Seek(b"C\x01".to_vec(), 1),
            ],
            "{case}"
        );
    }
}

const FROZEN_CATALOG: &[u8] = &[
    1, 0, 0, 0, 10, b'o', b'r', b'i', b'g', b'i', b'n', b'.', 0xe4, 0xbe, 0x8b, 0, 0, 0, 5, b'n',
    b'o', b't', b'e', b's', 0x8c, 0xe5, 0xe3, 0x7b, 0, 0, 0, 2, 0, 0, 0, 4, 1, 0, 0, 0, 3, 0, 0, 0,
    2, 0, 0, 0, 3, 4, 0, 0, 0, 0, 9, 4, 0,
];
const FROZEN_ZERO: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 0];
const FROZEN_ONE: &[u8] = &[
    0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 1,
];

fn check_written_metadata(seed: Seed) -> Result<(), &'static str> {
    let dirs = Directories::default();
    let mut engine =
        Engine::new_origin(&SCHEMA, Probe::new(store(&dirs), seed), APP, NAME).unwrap();
    let zero = OriginPort::open(&mut engine, APP, NAME).unwrap();
    if engine.store().get(b"O\x01\x01").unwrap().as_deref() != Some(FROZEN_CATALOG) {
        return Err("catalog bytes changed");
    }
    let head_key = b"C\x01\x8c\xe5\xe3\x7b\x08";
    if engine.store().get(head_key).unwrap().as_deref() != Some(FROZEN_ZERO) {
        return Err("head zero bytes changed");
    }
    let edit = input(1, zero, vec![Write::Remove(key("absent"))]);
    let op = edit.op;
    let head = OriginHead {
        seq: 1,
        last_op: Some(op),
    };
    assert_eq!(
        engine.edit(edit),
        EditDelivery::Answer(EditReply::Committed { op, head })
    );
    if engine.store().get(head_key).unwrap().as_deref() != Some(FROZEN_ONE) {
        return Err("head one bytes changed");
    }
    Ok(())
}

#[test]
fn origin_metadata_bytes_are_frozen() {
    check_written_metadata(Seed::None).unwrap();
    for (seed, error) in [
        (Seed::ChangeCatalog, "catalog bytes changed"),
        (Seed::ChangeHeadZero, "head zero bytes changed"),
        (Seed::ChangeHeadOne, "head one bytes changed"),
    ] {
        assert_eq!(check_written_metadata(seed), Err(error));
    }
    let one = OriginHead {
        seq: 1,
        last_op: Some(OperationId {
            epoch: 7,
            counter: 1,
        }),
    };
    for (bytes, head) in [(FROZEN_ZERO, OriginHead::default()), (FROZEN_ONE, one)] {
        let dirs = Directories::default();
        let mut raw = store(&dirs);
        raw.commit(
            &Batch::new([
                Operation::Put(b"O\x01\x01".to_vec(), FROZEN_CATALOG.to_vec()),
                Operation::Put(b"C\x01\x8c\xe5\xe3\x7b\x08".to_vec(), bytes.to_vec()),
            ])
            .unwrap(),
            Durability::Strict,
        )
        .unwrap();
        let mut engine = Engine::new_origin(&SCHEMA, raw, APP, NAME).unwrap();
        assert_eq!(OriginPort::open(&mut engine, APP, NAME), Ok(head));
    }
}

#[test]
fn origin_creation_keeps_source_records_outside_the_collection_family() {
    let dirs = Directories::default();
    let mut raw = store(&dirs);
    let source_key = exact_collection::storage::head_key(ID);
    let source_head = 1u64.to_be_bytes();
    raw.commit(
        &Batch::new([Operation::Put(source_key.clone(), source_head.to_vec())]).unwrap(),
        Durability::Strict,
    )
    .unwrap();
    let mut engine = Engine::new_origin(&SCHEMA, raw, APP, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut engine, APP, NAME),
        Ok(OriginHead::default())
    );
    assert_eq!(
        engine.store().get(&source_key).unwrap().as_deref(),
        Some(source_head.as_slice())
    );
}

/// The open's answer under `app`, after the installed catalog is replaced by `catalog`.
fn opened_over(catalog: Vec<u8>, app: &str) -> Result<OriginHead, OriginRefusal> {
    let dirs = Directories::default();
    install_empty(&dirs);
    let put = Operation::Put(CATALOG.into(), catalog);
    store(&dirs)
        .commit(&Batch::new([put]).unwrap(), Durability::Strict)
        .unwrap();
    let id = collection_id(app, NAME).unwrap();
    let schema = Descriptor {
        collections: &[Collection { id, ..COLLECTION }],
        sources: &[],
    };
    let mut engine = Engine::new_origin(&schema, store(&dirs), app, NAME).unwrap();
    OriginPort::open(&mut engine, app, NAME)
}

#[test]
fn a_catalog_whose_shape_record_does_not_read_whole_is_damaged_to_every_app() {
    let dirs = Directories::default();
    install_empty(&dirs);
    let stored = snapshot(&store(&dirs));
    let catalog = &stored.iter().find(|(key, _)| key == CATALOG).unwrap().1;
    let mut names = vec![1];
    APP.to_owned().write(&mut names).unwrap();
    NAME.to_owned().write(&mut names).unwrap();
    ID.write(&mut names).unwrap();
    assert!(catalog.starts_with(&names), "names, then the id");
    let shape = &catalog[names.len()..];
    // shape, version, holding, primary, then a u32 count of six-byte fields.
    let count_at = names.len() + 13;
    assert_eq!(shape.len(), 13 + 4 + 6 * COLLECTION.fields.len());
    let mut more = catalog.clone();
    more[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut scalar = catalog.clone();
    scalar[count_at + 8] = 9;
    let mut holding = catalog.clone();
    holding[names.len() + 8] = 3;
    let damaged = [
        ("cut after the id", names.clone()),
        ("cut in a field", catalog[..catalog.len() - 1].to_vec()),
        (
            "a byte after the last field",
            [catalog.as_slice(), &[0]].concat(),
        ),
        ("a count the bytes left cannot hold", more),
        ("an unknown scalar", scalar),
        ("an unknown holding", holding),
    ];
    for (what, bytes) in damaged {
        for app in [APP, "origin.other"] {
            let opened = opened_over(bytes.clone(), app);
            assert_eq!(
                opened,
                Err(OriginRefusal::Damaged),
                "{what}, opened as {app}"
            );
        }
    }
}

#[test]
fn a_collection_id_two_apps_share_is_answered_with_the_app_whose_rows_they_are() {
    let (first, second) = ("dev.example.a34574", "dev.example.a61058");
    let id = collection_id(first, NAME).unwrap();
    assert_eq!((id, collection_id(second, NAME)), (0x6be28016, Ok(id)));
    let schema = Descriptor {
        collections: &[Collection { id, ..COLLECTION }],
        sources: &[],
    };
    let dirs = Directories::default();
    let mut installed = Engine::new_origin(&schema, store(&dirs), first, NAME).unwrap();
    OriginPort::open(&mut installed, first, NAME).unwrap();
    drop(installed);
    let mut other = Engine::new_origin(&schema, store(&dirs), second, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut other, second, NAME),
        Err(OriginRefusal::OtherApp {
            app: first.into(),
            name: NAME.into()
        })
    );
}
