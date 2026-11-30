use super::*;
use exact_partition_writer as origin;

type Origin<'a, D> = origin::Writer<'a, D, usize>;

fn with_writers<D: StoreDirectory>(
    directory: impl Fn() -> D,
    app: AppCollection<'_>,
    test: impl FnOnce(&mut Door<'_, D, usize>, &mut Origin<'_, D>),
) {
    let root = root();
    let id = collection_id(app.app_id, app.name).unwrap();
    let mut catalog = Catalog::notes();
    catalog.ids[0] = id;
    catalog.collections[0].id = id;
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::launch(
        directory(),
        &root.path().join("sync"),
        partition(&descriptor, 1),
        app,
    )
    .unwrap();
    let collections = [Collection {
        id,
        holding: Holding::Windowed,
        shape: app.shape,
        version: app.version,
        fields: &NOTE_FIELDS[..2],
        primary: &[1],
        order: KEY_ORDER,
        prefix_len: 0,
    }];
    let schema = Descriptor {
        sources: &[],
        collections: &collections,
    };
    let mut origin = origin::Writer::launch(
        directory(),
        &root.path().join("origin"),
        origin::Partition {
            schema: &schema,
            app_id: app.app_id,
            name: app.name,
        },
    )
    .unwrap();
    test(&mut door, &mut origin);
}

fn origin_turn<D: StoreDirectory>(origin: &mut Origin<'_, D>, op: CollectionOp) -> CollectionReply {
    let capability = 1;
    origin
        .post(origin::Posted::Origin(CollectionWork { capability, op }))
        .unwrap();
    let answer = loop {
        match origin.step() {
            origin::Step::Answered(answer) => break answer,
            origin::Step::Ran | origin::Step::Owed => {}
            origin::Step::Idle => panic!("the partition writer answers the posted operation"),
        }
    };
    let origin::Answer::Origin {
        capability: actual,
        reply,
    } = answer
    else {
        panic!("the partition writer answers an origin operation");
    };
    assert_eq!(actual, capability);
    reply
}

fn compare<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    origin: &mut Origin<'_, D>,
    op: CollectionOp,
    case: &str,
) -> CollectionReply {
    let expected = origin_turn(origin, op.clone());
    let actual = turn(door, 1, op);
    assert_eq!(actual, expected, "{case}");
    actual
}

fn names<D: StoreDirectory>(directory: impl Fn() -> D) {
    let app = AppCollection {
        app_id: "origin.collision",
        name: "87",
        ..APP_COLLECTION
    };
    let id = collection_id(app.app_id, app.name).unwrap();
    assert_eq!(id, 0x1cb9f4a9);
    assert_eq!(collection_id(app.app_id, "63212"), Ok(id));
    with_writers(&directory, app, |door, origin| {
        let correct = CollectionOp::Open {
            app_id: app.app_id.into(),
            name: app.name.into(),
        };
        let colliding = CollectionOp::Open {
            app_id: app.app_id.into(),
            name: "63212".into(),
        };
        let refused = CollectionReply::Opened(Err(OriginRefusal::Descriptor));
        assert_eq!(
            compare(door, origin, colliding.clone(), "first open"),
            refused
        );
        assert_eq!(
            compare(door, origin, correct, "declared open"),
            CollectionReply::Opened(Ok(OriginHead::default()))
        );
        assert_eq!(compare(door, origin, colliding, "later open"), refused);
    });

    let root = root();
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let launch = Door::<_, ()>::launch(
        observed.directory(directory()),
        &root.path().join("mismatch"),
        partition(&descriptor, 1),
        app,
    );
    assert!(matches!(launch, Err(Refused::Binding)));
    assert_eq!(observed.take_calls(), []);
}

#[test]
fn opens_require_exact_names_even_when_collection_ids_collide() {
    names(native);
    names(|| SqliteDirectory);
}

fn refusals<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_writers(directory, APP_COLLECTION, |door, origin| {
        compare(door, origin, open(), "open");
        let base = row("key", "title");
        let key = base.fields[0].clone();
        let with_fields = |fields| Row {
            fields,
            ..base.clone()
        };
        let cases = [
            (
                "shape",
                Write::Add(Row {
                    shape: base.shape + 1,
                    ..base.clone()
                }),
                Invalid::Shape,
            ),
            (
                "version",
                Write::Put(Row {
                    version: base.version + 1,
                    ..base.clone()
                }),
                Invalid::Shape,
            ),
            (
                "one field",
                Write::Add(with_fields(vec![key.clone()])),
                Invalid::Projection,
            ),
            (
                "three fields",
                Write::Add(with_fields(vec![key.clone(); 3])),
                Invalid::Projection,
            ),
            (
                "numeric key",
                Write::Add(with_fields(vec![Value::Number(1.0), key.clone()])),
                Invalid::Projection,
            ),
            (
                "numeric title",
                Write::Put(with_fields(vec![key.clone(), Value::Number(1.0)])),
                Invalid::Projection,
            ),
            (
                "non-finite title",
                Write::Add(with_fields(vec![key.clone(), Value::Number(f64::INFINITY)])),
                Invalid::Number,
            ),
            (
                "boolean title",
                Write::Add(with_fields(vec![key.clone(), Value::Boolean(false)])),
                Invalid::Projection,
            ),
            (
                "two-field remove key",
                Write::Remove(vec![key.clone(), key]),
                Invalid::Projection,
            ),
        ];
        for (index, (case, write, reason)) in cases.into_iter().enumerate() {
            let op = operation(door.epoch(), index as u64 + 1);
            let call = edit(op, door.head(), vec![write]);
            let expected = refused(op, OriginRefusal::InvalidWrite { index: 0, reason });
            assert_eq!(compare(door, origin, call, case), expected, "{case}");
        }

        // An origin text key can be empty. The synced Notes operation codec
        // requires at least one byte, so this edit is refused on the door.
        let op = operation(door.epoch(), 10);
        let call = edit(op, door.head(), vec![Write::Add(row("", "title"))]);
        assert_eq!(origin_turn(origin, call.clone()), committed(op, 1));
        assert_eq!(
            turn(door, 1, call),
            refused(
                op,
                OriginRefusal::InvalidWrite {
                    index: 0,
                    reason: Invalid::Length
                }
            )
        );
        assert_eq!(door.head(), OriginHead::default());
    });
}

#[test]
fn refused_rows_match_the_partition_writer() {
    refusals(native);
    refusals(|| SqliteDirectory);
}

fn cuts<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_writers(directory, APP_COLLECTION, |door, origin| {
        compare(door, origin, open(), "open");
        let keys = ["b", "A", "aa", "é", "a"];
        for key in keys {
            let op = operation(door.epoch(), door.head().seq + 1);
            let call = edit(op, door.head(), vec![Write::Add(row(key, key))]);
            compare(door, origin, call, &format!("add {key:?}"));
        }

        let mut cuts = vec![("low".to_owned(), Cut::Low), ("high".to_owned(), Cut::High)];
        for (order, key) in keys.into_iter().map(|key| (key, key)).chain([
            ("0", "0"),
            ("ab", "ab"),
            ("à", "à"),
            ("ê", "ê"),
            ("a", "b"),
            ("b", "a"),
        ]) {
            let at = Position {
                order: position(order).order,
                key: position(key).key,
            };
            cuts.push((
                format!("before ({order:?}, {key:?})"),
                Cut::Before(at.clone()),
            ));
            cuts.push((format!("after ({order:?}, {key:?})"), Cut::After(at)));
        }
        for (case, cut) in cuts {
            for limit in [0, 1, keys.len(), keys.len() + 1] {
                compare(
                    door,
                    origin,
                    read(cut.clone(), limit),
                    &format!("{case}, limit {limit}"),
                );
            }
        }

        for write in [
            Write::Put(row("b", "renamed")),
            Write::Remove(position("a").key),
        ] {
            let op = operation(door.epoch(), door.head().seq + 1);
            let call = edit(op, door.head(), vec![write]);
            compare(door, origin, call, "edit existing row");
        }
        compare(
            door,
            origin,
            read(Cut::Low, keys.len()),
            "rows after put and remove",
        );
    });
}

#[test]
fn replies_match_the_partition_writer_for_the_same_notes_script() {
    cuts(native);
    cuts(|| SqliteDirectory);
}
