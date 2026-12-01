use exact_collection_api::origin::{
    collection_id, Edit, EditDelivery, EditReply, OperationId, OriginHead, OriginInterim,
    OriginPort, OriginRefusal, OriginWindow, Uncertain, Write,
};
use exact_collection_api::{
    Collection, Cut, Descriptor, Field, Holding, Identity, Invalid, Key, Located, Position,
    Presented, Projection, Row, Scalar, Source, Value,
};
use std::collections::BTreeMap;

const APP: &str = "origin.例";
const NAME: &str = "notes";
// First four SHA-256 bytes of 0000000a 6f726967696e2ee4be8b 00000005 6e6f746573.
const ID: u32 = 0x8ce5e37b;
const KEYS: [&str; 8] = ["", "a", "a\0", "aa", "b", "z", "é", "例"];

fn collection(id: u32) -> Collection<'static> {
    Collection {
        id,
        holding: Holding::Windowed,
        shape: 2,
        version: 4,
        fields: &[
            Field {
                number: 3,
                scalar: Scalar::Text,
                nullable: false,
                apart: None,
            },
            Field {
                number: 9,
                scalar: Scalar::Text,
                nullable: false,
                apart: None,
            },
        ],
        primary: &[3],
        order: &[Projection {
            field: 3,
            descending: false,
        }],
        prefix_len: 0,
    }
}

fn key(s: &str) -> Key {
    vec![Value::Text(s.into())]
}

fn row(id: &str, text: &str) -> Row {
    let mut fields = key(id);
    fields.push(Value::Text(text.into()));
    Row {
        shape: 2,
        version: 4,
        fields,
    }
}

fn edit(op: u64, expected_head: OriginHead, writes: Vec<Write>) -> Edit {
    Edit {
        collection: ID,
        op: OperationId {
            epoch: 7,
            counter: op,
        },
        expected_head,
        writes,
    }
}

fn refused(op: OperationId, why: OriginRefusal) -> EditDelivery {
    EditDelivery::Answer(EditReply::Refused { op, why })
}

fn committed(op: OperationId, head: OriginHead) -> EditDelivery {
    EditDelivery::Answer(EditReply::Committed { op, head })
}

#[derive(Debug, Default)]
struct Model {
    rows: BTreeMap<String, Row>,
    head: OriginHead,
    fenced: bool,
    /// Sets in committed edits, and sets refused as missing.
    sets: usize,
    missing: usize,
}

impl Model {
    fn apply(
        &mut self,
        Edit {
            collection,
            op,
            expected_head,
            writes,
        }: Edit,
    ) -> EditDelivery {
        if self.fenced {
            return refused(op, OriginRefusal::Damaged);
        }
        if collection != ID {
            return refused(op, OriginRefusal::NotOpen);
        }
        if expected_head != self.head {
            self.fenced = true;
            return refused(op, OriginRefusal::Damaged);
        }
        if !(1..=8).contains(&writes.len()) {
            return refused(op, OriginRefusal::EditSize(writes.len()));
        }
        let mut candidate = self.rows.clone();
        let mut sets = 0;
        for (index, write) in writes.into_iter().enumerate() {
            let insert = matches!(write, Write::Add(_));
            let invalid = |reason| refused(op, OriginRefusal::InvalidWrite { index, reason });
            match write {
                Write::Add(value) | Write::Put(value) => {
                    let Row {
                        shape,
                        version,
                        ref fields,
                    } = value;
                    if (shape, version) != (2, 4) {
                        return invalid(Invalid::Shape);
                    }
                    let [Value::Text(id), Value::Text(_)] = fields.as_slice() else {
                        return invalid(Invalid::Projection);
                    };
                    if insert && candidate.contains_key(id) {
                        return refused(op, OriginRefusal::KeyPresent { index });
                    }
                    candidate.insert(id.to_owned(), value);
                }
                // A set names the title (number 9) alone, as text, of a row that exists.
                Write::Set { key, fields } => {
                    let ([Value::Text(id)], [(9, title @ Value::Text(_))]) =
                        (key.as_slice(), fields.as_slice())
                    else {
                        return invalid(Invalid::Projection);
                    };
                    let Some(row) = candidate.get_mut(id) else {
                        self.missing += 1;
                        return refused(op, OriginRefusal::KeyMissing { index });
                    };
                    row.fields[1] = title.clone();
                    sets += 1;
                }
                Write::Remove(key) => {
                    let [Value::Text(id)] = key.as_slice() else {
                        return invalid(Invalid::Projection);
                    };
                    candidate.remove(id);
                }
            }
        }
        self.sets += sets;
        self.head = OriginHead {
            seq: self.head.seq + 1,
            last_op: Some(op),
        };
        self.rows = candidate;
        committed(op, self.head)
    }

    fn run(&self) -> Vec<Presented> {
        self.rows
            .iter()
            .map(|(id, row)| Presented {
                at: Located {
                    identity: Identity {
                        collection: ID,
                        key: key(id),
                    },
                    position: Position {
                        order: key(id),
                        key: key(id),
                    },
                },
                row: row.clone(),
            })
            .collect()
    }
}

fn generate(
    Edit {
        collection,
        op,
        expected_head,
        writes,
    }: Edit,
    case: u64,
    count: usize,
) -> Edit {
    let OperationId { epoch, counter } = op;
    let OriginHead { seq, last_op } = expected_head;
    let mut bits = case;
    let mut generated = writes;
    generated.extend((0..count).map(|_| {
        let id = KEYS[(bits % 8) as usize];
        bits = bits
            .rotate_right(3)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(1);
        let mut value = row(id, if bits & 32 == 0 { "first" } else { "second" });
        let Row {
            shape,
            version,
            fields,
        } = &mut value;
        let point = (bits >> 12) % 40;
        match point {
            0 => *shape += 1,
            1 => *version += 1,
            2 => {
                fields.pop();
            }
            _ => {}
        }
        let title = |number, value| Write::Set {
            key: key(id),
            fields: vec![(number, value)],
        };
        match point {
            32 => match bits >> 20 & 3 {
                0 => Write::Set {
                    key: key(id),
                    fields: vec![],
                },
                1 => title(3, Value::Text("key".into())),
                2 => title(9, Value::Number(1.0)),
                _ => title(5, Value::Text("unknown".into())),
            },
            33..=39 => title(9, Value::Text(format!("set {}", bits % 3))),
            3 => Write::Remove(vec![]),
            4..=10 => Write::Remove(key(id)),
            11..=19 => Write::Add(value),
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
        writes: generated,
    }
}

fn compare(mut port: impl OriginPort) -> Result<(usize, Model), String> {
    let mut model = Model::default();
    let mut commits = 0;
    if port.open(APP, NAME) != Ok(model.head) {
        return Err("initial head".into());
    }
    for case in 0..1440 {
        let input = generate(
            edit(case + 1, model.head, vec![]),
            case,
            (case % 10) as usize,
        );
        let committed = compare_step(&mut port, &mut model, input)
            .map_err(|why| format!("case {case}: {why}"))?;
        commits += usize::from(committed);
    }
    Ok((commits, model))
}

fn compare_step(port: &mut impl OriginPort, model: &mut Model, edit: Edit) -> Result<bool, String> {
    use OriginRefusal::Damaged;
    let expected = model.apply(edit.clone());
    let delivery = port.edit(edit);
    if model.fenced {
        let probe = edit_for_read_fence(model.head);
        if port.head() != Err(Damaged)
            || port.read(&Cut::Low, false, 64) != Err(Damaged)
            || port.edit(probe.clone()) != model.apply(probe)
        {
            return Err("damage fence".into());
        }
        if port.open(APP, NAME) != Ok(model.head) {
            return Err("recovery head".into());
        }
        model.fenced = false;
    }
    let window = port
        .read(&Cut::Low, false, 64)
        .map_err(|why| why.to_string())?;
    if window.rows != model.run() {
        return Err(format!("ordered run after {expected:?}"));
    }
    if delivery != expected {
        return Err(format!("reply {delivery:?}, expected {expected:?}"));
    }
    if port.head() != Ok(model.head) || window.head != model.head {
        return Err("head".into());
    }
    Ok(matches!(
        expected,
        EditDelivery::Answer(EditReply::Committed { .. })
    ))
}

fn edit_for_read_fence(head: OriginHead) -> Edit {
    edit(u64::MAX, head, vec![Write::Remove(key("absent"))])
}

fn check_admission(
    admit: impl Fn(&Descriptor<'_>, &str, &str) -> Result<(), OriginRefusal>,
) -> Result<(), String> {
    let collections = [collection(ID)];
    let sourced = [Source {
        id: 42,
        collections: &[ID],
    }];
    let plain = Descriptor {
        sources: &[],
        collections: &collections,
    };
    admit(&plain, APP, NAME).map_err(|why| format!("admit source-free origin: {why}"))?;
    let bound = Descriptor {
        sources: &sourced,
        collections: &collections,
    };
    if admit(&bound, APP, NAME) != Err(OriginRefusal::SourceAssigned) {
        return Err("admitted an origin with a source binding".into());
    }
    let collision = Descriptor {
        sources: &[],
        collections: &[collection(ID), collection(ID)],
    };
    if admit(&collision, APP, NAME) != Err(OriginRefusal::IdCollision) {
        return Err("admitted a colliding collection ID".into());
    }
    Ok(())
}

#[test]
fn origin_interim_admits_source_free_edits() {
    check_admission(|catalog, app, name| OriginInterim::admit(catalog, app, name).map(drop))
        .unwrap();
    assert_eq!(collection_id(APP, NAME), Ok(ID));
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let (commits, model) = compare(OriginInterim::admit(&catalog, APP, NAME).unwrap()).unwrap();
    assert!(commits >= 220, "only {commits} generated edits committed");
    let (sets, missing) = (model.sets, model.missing);
    assert!(
        sets >= 60 && missing >= 20,
        "{sets} sets committed, {missing} missing"
    );
    println!("compared 1440 generated edits, including {commits} commits, {sets} sets committed and {missing} refused as missing");
}

#[path = "origin/edges.rs"]
mod edges;
#[path = "origin/seeds.rs"]
mod seeds;
