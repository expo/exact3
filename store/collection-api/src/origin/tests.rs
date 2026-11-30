#[test]
fn origin_storage_work_is_bounded_at_two_sizes() {
    use super::*;
    use crate::{Field, Holding, Projection, Scalar, Value};
    use std::{cell::Cell, hint::black_box, time::Instant};

    let app = "origin.work";
    let name = "rows";
    let id = collection_id(app, name).unwrap();
    let collections = [Collection {
        id,
        holding: Holding::Windowed,
        shape: 0,
        version: 1,
        fields: &[Field {
            number: 1,
            scalar: Scalar::Text,
            nullable: false,
            apart: None,
        }],
        primary: &[1],
        order: &[Projection {
            field: 1,
            descending: false,
        }],
        prefix_len: 0,
    }];
    let catalog = Descriptor {
        sources: &[],
        collections: &collections,
    };
    let value = |number: usize| Row {
        shape: 0,
        version: 1,
        fields: vec![Value::Text(format!("{number:08}"))],
    };
    let key = |number| value(number).fields;
    let position = |number| Position {
        order: key(number),
        key: key(number),
    };
    let count = Cell::new(0);
    let visit = |units| count.set(count.get() + units);
    let materialize = |row: &Presented| {
        visit(1);
        row.clone()
    };
    let bound = |limit, label| {
        let observed = count.replace(0);
        (observed <= limit)
            .then_some(observed)
            .ok_or_else(|| format!("{label}: charged {observed}, bound {limit}"))
    };

    for retained in [1_000, 8_000] {
        let mut origin = OriginInterim::admit(&catalog, app, name).unwrap();
        let mut head = origin.open(app, name).unwrap();
        let start = Instant::now();
        for from in (0..retained).step_by(8) {
            let input = Edit {
                collection: id,
                op: OperationId {
                    epoch: 7,
                    counter: head.seq + 1,
                },
                expected_head: head,
                writes: (from..from + 8).map(|n| Write::Add(value(n))).collect(),
            };
            head = origin.advance(input, visit).unwrap().unwrap();
            assert_eq!(bound(42, "eight distinct adds"), Ok(42));
        }
        let setup = start.elapsed();

        let start = Instant::now();
        let revise = Edit {
            collection: id,
            op: OperationId {
                epoch: 7,
                counter: head.seq + 1,
            },
            expected_head: head,
            writes: vec![Write::Put(value(retained / 2))],
        };
        origin.advance(revise, visit).unwrap().unwrap();
        let edit = bound(7, "one edit").unwrap();
        let forward = origin
            .read_with(&Cut::After(position(retained / 2)), false, 3, materialize)
            .unwrap();
        assert_eq!(forward.rows.len(), 3);
        visit(2);
        let ascending = bound(5, "forward seek").unwrap();
        let backward = origin
            .read_with(&Cut::Before(position(retained / 2)), true, 3, materialize)
            .unwrap();
        assert_eq!(backward.rows.len(), 3);
        visit(2);
        let descending = bound(5, "backward seek").unwrap();

        let invalid = Edit {
            collection: id,
            op: OperationId {
                epoch: 7,
                counter: head.seq + 2,
            },
            expected_head: origin.head().unwrap(),
            writes: vec![Write::Put(value(0)), Write::Remove(vec![])],
        };
        assert_eq!(
            origin.advance(invalid, visit),
            Err(OriginRefusal::InvalidWrite {
                index: 1,
                reason: Invalid::Projection
            }),
        );
        let refusal = bound(12, "last-point refusal").unwrap();

        for outcome in [Uncertain::Applied, Uncertain::Unapplied] {
            origin.uncertain_next(outcome);
            let head = origin.head().unwrap();
            let absent = Edit {
                collection: id,
                op: OperationId {
                    epoch: 7,
                    counter: head.seq + 1,
                },
                expected_head: head,
                writes: vec![Write::Remove(key(retained + 1))],
            };
            assert_eq!(origin.advance(absent, visit), Ok(None));
            let expected = if outcome == Uncertain::Applied { 7 } else { 5 };
            assert_eq!(bound(7, "uncertain edit"), Ok(expected));
            assert_eq!(
                origin.read_with(&Cut::Low, false, 3, materialize),
                Err(OriginRefusal::RecoveryRequired)
            );
            assert_eq!(bound(0, "fenced seek rows"), Ok(0));
            origin.open(app, name).unwrap();
        }
        println!(
            "{retained} retained rows: setup {setup:?}, one edit {edit}, forward {ascending}, backward {descending}, last-point refusal {refusal}, {:?}",
            start.elapsed(),
        );

        // Seed a full retained-row inspection before one otherwise ordinary edit.
        for row in origin.rows.values() {
            black_box(row);
            visit(1);
        }
        let head = origin.head().unwrap();
        let input = Edit {
            collection: id,
            op: OperationId {
                epoch: 7,
                counter: head.seq + 1,
            },
            expected_head: head,
            writes: vec![Write::Remove(key(retained + 1))],
        };
        origin.advance(input, visit).unwrap().unwrap();
        let error = bound(7, "one edit").unwrap_err();
        assert_eq!(
            error,
            format!("one edit: charged {}, bound 7", retained + 7)
        );
        println!("{error}");
    }
}

#[test]
fn origin_open_refuses_a_missing_or_malformed_head() {
    use super::*;
    use crate::{Field, Holding, Projection, Scalar};
    let app = "origin.damage";
    let name = "notes";
    let id = collection_id(app, name).unwrap();
    let catalog = Descriptor {
        sources: &[],
        collections: &[Collection {
            id,
            holding: Holding::Windowed,
            shape: 0,
            version: 1,
            fields: &[Field {
                number: 1,
                scalar: Scalar::Text,
                nullable: false,
                apart: None,
            }],
            primary: &[1],
            order: &[Projection {
                field: 1,
                descending: false,
            }],
            prefix_len: 0,
        }],
    };
    let mut origin = OriginInterim::admit(&catalog, app, name).unwrap();
    let op = OperationId {
        epoch: 7,
        counter: 1,
    };
    for stored in [
        None,
        Some(OriginHead {
            seq: 0,
            last_op: Some(op),
        }),
        Some(OriginHead {
            seq: 1,
            last_op: None,
        }),
    ] {
        origin.open(app, name).unwrap();
        origin.stored = stored;
        assert_eq!(origin.open(app, name), Err(OriginRefusal::Damaged));
        assert_eq!(origin.head(), Err(OriginRefusal::Damaged));
        assert_eq!(
            origin.read(&Cut::Low, false, 1),
            Err(OriginRefusal::Damaged)
        );
        let input = Edit {
            collection: id,
            op,
            expected_head: OriginHead::default(),
            writes: vec![Write::Remove(vec![])],
        };
        assert_eq!(
            origin.edit(input),
            EditDelivery::Answer(EditReply::Refused {
                op,
                why: OriginRefusal::Damaged
            }),
        );
        assert_eq!(origin.stored, stored);
        origin.stored = Some(OriginHead::default());
    }
}
