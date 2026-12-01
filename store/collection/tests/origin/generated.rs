use super::*;
use exact_collection_api::origin::Edit;

const KEYS: [&str; 8] = ["", "a", "a\0", "aa", "b", "z", "é", "例"];

fn generate(
    Edit {
        collection,
        op,
        expected_head,
        writes,
    }: Edit,
    case: u64,
) -> Edit {
    let OperationId { epoch, counter } = op;
    let OriginHead { seq, last_op } = expected_head;
    let mut writes = writes;
    let mut bits = case;
    let points = match case % 97 {
        0 => 0,
        1 => 9,
        _ => 1 + case % 8,
    };
    writes.extend((0..points).map(|_| {
        bits = bits
            .rotate_right(3)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(1);
        let id = KEYS[(bits & 7) as usize];
        let mut value = row(id, if bits & 32 == 0 { "first" } else { "second" });
        let Row {
            shape,
            version,
            fields,
        } = &mut value;
        let point = (bits >> 12) % 64;
        match point {
            0 => *shape += 1,
            1 => *version += 1,
            2 => {
                fields.pop();
            }
            _ => {}
        }
        let named = |fields: &[(u32, Value)]| Write::Set {
            key: key(id),
            fields: fields.to_vec(),
        };
        let title = |number, value| named(&[(number, value)]);
        let text = |s: &str| Value::Text(s.into());
        match point {
            3 => Write::Remove(Vec::new()),
            4..=27 => Write::Remove(key(id)),
            28..=37 => Write::Add(value),
            // Sets that name no field, the key's, a value of another kind, a number the
            // shape lacks, and two or three fields: repeated, descending, with the key's.
            38 => match bits >> 20 & 7 {
                0 => named(&[]),
                1 => title(3, Value::Text(id.into())),
                2 => title(9, Value::Number(1.0)),
                3 => title(5, Value::Text("unknown".into())),
                4 => named(&[(9, text("one")), (9, text("two"))]),
                5 => named(&[(9, text("one")), (3, text(id))]),
                6 => named(&[(3, text(id)), (9, text("one")), (9, text("two"))]),
                _ => named(&[(9, text("one")), (9, text("two")), (9, text("three"))]),
            },
            39..=45 => title(9, Value::Text(format!("set {}", bits % 3))),
            _ => Write::Put(value),
        }
    }));
    Edit {
        collection: if case % 53 == 1 {
            collection ^ 1
        } else {
            collection
        },
        op: OperationId {
            epoch: epoch ^ (case & 1),
            counter,
        },
        expected_head: match case % 47 {
            1 => OriginHead {
                seq: seq + 1,
                last_op,
            },
            2 if seq > 0 => OriginHead { seq, last_op: None },
            _ => expected_head,
        },
        writes,
    }
}

/// The rows `writes` leave when they commit, computed here and not by the store's merge: a
/// set writes each named field at the place its number has in the declaration.
fn modelled(rows: &mut std::collections::BTreeMap<String, Row>, writes: &[Write]) {
    let id = |key: &[Value]| match key {
        [Value::Text(id)] => id.clone(),
        _ => unreachable!("a committed write names a text key"),
    };
    for write in writes {
        match write {
            Write::Add(row) | Write::Put(row) => {
                rows.insert(id(&row.fields[..1]), row.clone());
            }
            Write::Remove(key) => {
                rows.remove(&id(key));
            }
            Write::Set { key, fields } => {
                let row = rows.get_mut(&id(key)).expect("a committed set's row");
                for (number, value) in fields {
                    let place = (COLLECTION.fields.iter())
                        .position(|field| field.number == *number)
                        .expect("a committed set's number");
                    row.fields[place] = value.clone();
                }
            }
        }
    }
}

/// The store's rows by key, read whole, or `None` while a fenced handle reads nothing.
fn stored(port: &impl OriginPort) -> Option<std::collections::BTreeMap<String, Row>> {
    let window = port.read(&Cut::Low, false, 64).ok()?;
    let id = |row: &Row| match &row.fields[0] {
        Value::Text(id) => id.clone(),
        other => panic!("a text key, not {other:?}"),
    };
    Some(
        (window.rows.into_iter())
            .map(|p| (id(&p.row), p.row))
            .collect(),
    )
}

#[test]
fn origin_generated_edits_match_interim_before_and_after_each_reopen() {
    let dirs = Directories::default();
    let mut real = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let mut interim = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut real, APP, NAME),
        interim.open(APP, NAME)
    );
    let mut latest = None;
    let mut commits = 0;
    let mut reposts = 0;
    let mut restamped_reposts = 0;
    let mut edit_sizes = [0; 10];
    let (mut sets, mut missing) = (0, 0);
    let mut model = std::collections::BTreeMap::new();
    let mut modelled_reads = 0;
    const CASES: u64 = 4_096;
    for case in 1..=CASES {
        let head = interim.head().unwrap();
        let mut input = generate(input(case, head, vec![]), case);
        if let Some(previous) = &latest {
            if case % 31 == 0 {
                input = Edit::clone(previous);
                reposts += 1;
            } else if case % 37 == 0 {
                input = Edit {
                    expected_head: head,
                    ..Edit::clone(previous)
                };
                restamped_reposts += 1;
            }
        }
        edit_sizes[input.writes.len()] += 1;
        let expected = interim.edit(input.clone());
        let actual = real.edit(input.clone());
        assert_eq!(actual, expected, "case {case}");
        let set = |write: &Write| matches!(write, Write::Set { .. });
        let why = |delivery: &EditDelivery| match delivery {
            EditDelivery::Answer(EditReply::Refused { why, .. }) => Some(why.clone()),
            _ => None,
        };
        missing += usize::from(matches!(
            why(&actual),
            Some(OriginRefusal::KeyMissing { .. })
        ));
        // A repost of a committed edit applies nothing; its writes, applied again, leave
        // the rows they left.
        if matches!(actual, EditDelivery::Answer(EditReply::Committed { .. })) {
            modelled(&mut model, &input.writes);
        }
        if matches!(actual, EditDelivery::Answer(EditReply::Committed { .. })) {
            sets += input.writes.iter().filter(|w| set(w)).count();
            commits += 1;
            latest = Some(input);
        }
        compare(&real, &interim).unwrap_or_else(|error| panic!("case {case}: {error}"));
        if let Some(rows) = stored(&real) {
            assert_eq!(rows, model, "case {case}");
            modelled_reads += 1;
        }
        drop(real);
        real = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
        assert_eq!(
            OriginPort::open(&mut real, APP, NAME),
            interim.open(APP, NAME),
            "case {case} reopen"
        );
        compare(&real, &interim).unwrap_or_else(|error| panic!("case {case} reopen: {error}"));
        assert_eq!(stored(&real), Some(model.clone()), "case {case} reopen");
        modelled_reads += 1;
    }
    assert!(commits >= 1_000, "{commits} edits committed");
    assert!(
        modelled_reads >= CASES,
        "{modelled_reads} reads compared with the rows computed field by field"
    );
    assert!(
        sets >= 250 && missing >= 100,
        "{sets} sets committed, {missing} missing"
    );
    assert!(reposts >= 100, "{reposts} reposts");
    assert!(
        restamped_reposts >= 100,
        "{restamped_reposts} restamped reposts"
    );
    assert!(
        edit_sizes.into_iter().all(|count| count >= 30),
        "{edit_sizes:?}"
    );
    println!("{CASES} edits and reopens, {modelled_reads} reads compared with the model, {commits} committed with {sets} sets, {missing} refused as missing, {reposts} reposted, {restamped_reposts} with the current expected head, sizes 0–9 {edit_sizes:?}");
}
