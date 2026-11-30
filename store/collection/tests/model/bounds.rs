use crate::{durable::audit_order, fixture::*};
use exact_collection::{
    storage::{head_key, order_key, primary_key, state_key, PrimaryRecord},
    Engine,
};
use exact_collection_api::*;
use exact_store_api::{
    Batch as WriteBatch, Durability as Flush, Operation, Store, StoreDirectory, MAX_KEY_BYTES,
};
use exact_store_memory::Directories;
use std::path::Path;

fn engine() -> Engine<'static, exact_store_memory::Memory> {
    let directories = Directories::default();
    Engine::new(&SCHEMA, directories.open(Path::new("bounds"), 1).unwrap()).unwrap()
}

#[test]
fn complete_primary_and_order_keys_have_the_store_limit() {
    let mut engine = engine();
    // For this shape the order key is the longer complete key.
    let descriptor = SCHEMA.collection(MESSAGES).unwrap();
    let sample = descriptor.position(&message("", 0.0)).unwrap();
    let overhead = order_key(descriptor, &sample, 0).unwrap().len();
    let id = "x".repeat(MAX_KEY_BYTES - overhead);
    let last = message(&id, 0.0);
    let wanted = batch(1, [delta(DeltaEdit::Put(last.clone()))]);
    let bad = batch(1, [delta(DeltaEdit::Put(message(&format!("{id}x"), 0.0)))]);
    assert_eq!(
        engine.source_grant(0).apply(&bad),
        ApplyReply::Refused(Refusal::WrongKey)
    );
    assert_eq!(engine.resume(CHAT).unwrap().head, 0);
    assert!(matches!(
        engine.source_grant(0).apply(&wanted),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(engine.lookup(MESSAGES, &key(&id)).unwrap(), Some(last));
    assert_eq!(
        engine.lookup(MESSAGES, &key(&"x".repeat(MAX_KEY_BYTES))),
        Err(Refusal::WrongKey)
    );
    let remove = batch(
        2,
        [delta(DeltaEdit::Remove(key(&"x".repeat(MAX_KEY_BYTES))))],
    );
    assert_eq!(
        engine.source_grant(0).apply(&remove),
        ApplyReply::Refused(Refusal::WrongKey)
    );
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    audit_order(&SCHEMA, engine.store()).unwrap();
}

pub fn compare_limit_cases(
    backend: &str,
    engine: &mut Engine<'_, impl Store>,
    reference: &mut crate::reference::Reference<'_>,
) {
    use crate::{
        order::attach,
        price::{order_bytes, Charge, BATCH_LIMIT},
    };

    let c = SCHEMA.collection(MESSAGES).unwrap();
    for (id, target) in [
        ("over", BATCH_LIMIT + 1),
        ("under", BATCH_LIMIT - 1),
        ("exact", BATCH_LIMIT),
    ] {
        let first = message(id, 0.0);
        let second = first.clone();
        let presented = attach(c, first.clone()).unwrap();
        let mut charge = Charge::new(&SourceState::Keep);
        charge.put(&presented, None).unwrap();
        charge
            .put(&presented, Some((&presented.at.position, false)))
            .unwrap();
        let mut padded = first;
        let Value::Text(body) = &mut padded.fields[4] else {
            unreachable!()
        };
        body.push_str(&"x".repeat(target - charge.bytes()));
        let before = engine.resume(CHAT).unwrap();
        let input = batch(
            before.head + 1,
            [
                delta(DeltaEdit::Put(padded)),
                delta(DeltaEdit::Put(second.clone())),
            ],
        );
        let actual = engine.source_grant(0).apply(&input);
        assert_eq!(
            actual,
            reference.apply(input),
            "{backend} {target}-byte charge"
        );
        if target > BATCH_LIMIT {
            assert_eq!(
                actual,
                ApplyReply::Refused(Refusal::OversizeBatch(Size {
                    actual: target as u64,
                    limit: BATCH_LIMIT as u64,
                }))
            );
            assert_eq!(engine.resume(CHAT).unwrap(), before);
            assert_eq!(engine.lookup(MESSAGES, &key(id)).unwrap(), None);
        } else {
            assert!(matches!(actual, ApplyReply::Accepted(_)));
            assert_eq!(engine.resume(CHAT).unwrap().head, before.head + 1);
            assert_eq!(engine.lookup(MESSAGES, &key(id)).unwrap(), Some(second));
        }
    }

    let overhead = order_bytes(&attach(c, message("", 0.0)).unwrap().at.position);
    for length in [1025, 1024] {
        let id = "x".repeat(length - overhead);
        let row = message(&id, 0.0);
        let before = engine.resume(CHAT).unwrap();
        let input = batch(before.head + 1, [delta(DeltaEdit::Put(row.clone()))]);
        let actual = engine.source_grant(0).apply(&input);
        assert_eq!(
            actual,
            reference.apply(input),
            "{backend} {length}-byte complete key"
        );
        if length == 1025 {
            assert_eq!(actual, ApplyReply::Refused(Refusal::WrongKey));
            assert_eq!(engine.resume(CHAT).unwrap(), before);
            assert_eq!(engine.lookup(MESSAGES, &key(&id)).unwrap(), None);
        } else {
            assert!(matches!(actual, ApplyReply::Accepted(_)));
            assert_eq!(engine.lookup(MESSAGES, &key(&id)).unwrap(), Some(row));
        }
    }
    audit_order(&SCHEMA, engine.store()).unwrap();
    println!("{backend}: 4 MiB charge at -1/0/+1 byte and complete keys at 1,024/1,025 bytes");
}

#[test]
fn page_with_an_oversize_order_key_refuses_with_wrong_key() {
    let mut engine = engine();
    let collection = SCHEMA.collection(MESSAGES).unwrap();
    let sample = collection.position(&message("", 0.0)).unwrap();
    let overhead = order_key(collection, &sample, 0).unwrap().len();
    let id = "x".repeat(MAX_KEY_BYTES + 1 - overhead);
    assert!(primary_key(collection, &key(&id)).is_ok());

    let mut grant = engine.source_grant_for(CHAT, 1);
    let ticket = grant.begin_page(MESSAGES, all()).unwrap();
    let page = |id: &str| {
        batch(
            1,
            [delta(DeltaEdit::Replace(Page {
                ticket: ticket.clone(),
                served_position: None,
                rows: vec![message(id, 0.0)],
            }))],
        )
    };
    assert_eq!(
        grant.apply(&page(&id)),
        ApplyReply::Refused(Refusal::WrongKey)
    );
    assert_eq!(grant.resume().unwrap().head, 0);
    assert_eq!(
        grant.apply(&page(&id[..id.len() - 1])),
        ApplyReply::Accepted(Ack {
            seq: 1,
            durability: Durability::Strict,
            counts: Counts {
                inserted: 1,
                ..Counts::default()
            },
        })
    );
}

#[test]
fn pages_refuse_without_reserving_the_number() {
    let mut engine = engine();
    let edit = DeltaEdit::Replace(Page {
        ticket: Ticket {
            grant: 1,
            source: CHAT,
            collection: MESSAGES,
            span: all(),
            captured_seq: 0,
            nonce: 1,
        },
        served_position: None,
        rows: vec![],
    });
    let input = batch(
        1,
        [delta(DeltaEdit::Put(message("staged", 0.0))), delta(edit)],
    );
    let refusal = Refusal::StaleTicket;
    assert_eq!(
        refusal.remedy(),
        "recapture the page and reuse the successor"
    );
    assert_eq!(
        roundtrip(&engine.source_grant(1).apply(&input)),
        ApplyReply::Refused(refusal)
    );
    assert_eq!(engine.resume(CHAT).unwrap().head, 0);
    assert_eq!(engine.lookup(MESSAGES, &key("staged")).unwrap(), None);
    assert!(matches!(
        engine.source_grant(0).apply(&batch(1, [])),
        ApplyReply::Accepted(_)
    ));
    audit_order(&SCHEMA, engine.store()).unwrap();
}

#[test]
fn repeat_at_exhaustion_does_not_wrap_to_a_new_head() {
    let engine = engine();
    let mut store = engine.into_store();
    let start = WriteBatch::new([
        Operation::Put(head_key(CHAT), (u64::MAX - 1).to_be_bytes().into()),
        Operation::Put(state_key(CHAT), vec![0, 255]),
    ])
    .unwrap();
    store.commit(&start, Flush::Strict).unwrap();
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    assert!(matches!(
        engine.source_grant(0).apply(&batch(u64::MAX, [])),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(
        engine.source_grant(0).apply(&batch(u64::MAX - 1, [])),
        ApplyReply::Repeated(u64::MAX)
    );
    assert_eq!(
        engine.source_grant(0).apply(&batch(0, [])),
        ApplyReply::Repeated(u64::MAX)
    );
    assert_eq!(
        engine.resume(CHAT).unwrap(),
        Resume {
            head: u64::MAX,
            tokens: vec![0, 255],
            durable: true,
        }
    );
}

#[test]
fn ordered_bytes_hold_a_second_shape_and_descending_prefix() {
    use crate::reference::Reference;
    let collections = [Collection {
        id: 7,
        holding: Holding::Windowed,
        shape: 1,
        version: 1,
        fields: &[Field {
            number: 1,
            scalar: Scalar::Boolean,
            nullable: false,
            apart: None,
        }],
        primary: &[1],
        order: &[Projection {
            field: 1,
            descending: true,
        }],
        prefix_len: 1,
    }];
    let schema = Descriptor {
        sources: &[Source {
            id: 3,
            collections: &[7],
        }],
        collections: &collections,
    };
    let directories = Directories::default();
    let mut engine = Engine::new(
        &schema,
        directories.open(Path::new("ordered-bytes"), 1).unwrap(),
    )
    .unwrap();
    let mut reference = Reference::new(&schema, 1);
    let row = |value| Row {
        shape: 1,
        version: 1,
        fields: vec![Value::Boolean(value)],
    };
    let mut input = batch(
        1,
        [
            delta(DeltaEdit::Put(row(false))),
            delta(DeltaEdit::Put(row(true))),
        ],
    );
    input.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![0, 255],
    });
    assert_eq!(engine.source_grant(0).apply(&input), reference.apply(input));
    audit_order(&schema, engine.store()).unwrap();
    let primary = b"C\x01\0\0\0\x07\x01\x01";
    let order = b"C\x01\0\0\0\x07\x02\0\0\0\x01\xfe\0\0\0\0\0\0\0\0\x01\x01\x01";
    let encoded =
        "01 00000001 00000001 00000006 00000001 0401 00000007 00000001 0401 00000001 0401 00000001 0401 0000000000000000 0000000000000001";
    let bytes = engine.store().get(primary).unwrap().unwrap();
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in &bytes {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    assert_eq!(hex, encoded.replace(' ', ""));
    assert_eq!(engine.store().get(order).unwrap(), Some(vec![]));
    assert_eq!(
        engine.store().get(b"S\x01\0\0\0\x03head").unwrap(),
        Some(1u64.to_be_bytes().into())
    );
    assert_eq!(
        engine.store().get(b"S\x01\0\0\0\x03state").unwrap(),
        Some(vec![0, 255])
    );
    assert_eq!(
        engine.lookup(7, &[Value::Boolean(true)]).unwrap(),
        Some(row(true))
    );
    let mut seen = Vec::new();
    engine
        .store()
        .range(
            exact_store_api::Range {
                lo: exact_store_api::Bound::Included(order.as_slice()),
                hi: exact_store_api::Bound::Unbounded,
                limit: 2,
                reverse: false,
            },
            &mut |key, _| {
                seen.push(key[11]);
                true
            },
        )
        .unwrap();
    assert_eq!(seen, [0xfe, 0xff]);
}

#[test]
fn an_identical_put_stamps_the_successor_and_a_repeat_preserves_it() {
    let mut engine = engine();
    let descriptor = SCHEMA.collection(MESSAGES).unwrap();
    let input = |seq, at| batch(seq, [delta(DeltaEdit::Put(message("same", at)))]);
    let primary = primary_key(descriptor, &key("same")).unwrap();
    let stamp = |engine: &Engine<'_, exact_store_memory::Memory>| {
        PrimaryRecord::decode(&engine.store().get(&primary).unwrap().unwrap(), None)
            .unwrap()
            .stamp
    };
    assert!(matches!(
        engine.source_grant(0).apply(&input(1, 0.0)),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(stamp(&engine), 1);
    assert!(matches!(
        engine.source_grant(0).apply(&input(2, -0.0)),
        ApplyReply::Accepted(Ack {
            counts: Counts { identical: 1, .. },
            ..
        })
    ));
    assert_eq!(stamp(&engine), 2);
    assert_eq!(
        engine.source_grant(0).apply(&input(1, 42.0)),
        ApplyReply::Repeated(2)
    );
    assert_eq!(stamp(&engine), 2);
    assert_eq!(
        engine.lookup(MESSAGES, &key("same")).unwrap(),
        Some(message("same", 0.0))
    );
    audit_order(&SCHEMA, engine.store()).unwrap();
}

fn check_order_family(
    order: impl Fn(&Collection<'_>, &Position, u64) -> Vec<u8>,
    cut: impl Fn(&Collection<'_>, &[Value], &Cut) -> Vec<u8>,
) -> Result<usize, &'static str> {
    use crate::order::{compare, contains, position_cmp};
    use exact_collection::storage::collection_prefix;
    use exact_store_api::{Bound, Range};

    let samples = [
        (
            Scalar::Unsigned,
            vec![Value::Unsigned(1), Value::Unsigned(256)],
        ),
        (Scalar::Signed, vec![Value::Signed(-1), Value::Signed(0)]),
        (
            Scalar::Number,
            vec![Value::Number(-0.5), Value::Number(0.0), Value::Number(1.0)],
        ),
        (
            Scalar::Boolean,
            vec![Value::Boolean(false), Value::Boolean(true)],
        ),
        (
            Scalar::Text,
            ["", "\0", "\0é", "é"]
                .map(|s| Value::Text(s.into()))
                .to_vec(),
        ),
        (
            Scalar::Bytes,
            [&[][..], &[0], &[0, 255], &[255]]
                .map(|b| Value::Bytes(b.into()))
                .to_vec(),
        ),
    ];
    let dirs = Directories::default();
    let mut cases = 0;
    for (scalar, samples) in samples {
        assert!(samples.is_sorted_by(|a, b| compare(a, b).is_lt()));
        for descending in [false, true] {
            let fields = [
                Field {
                    number: 1,
                    scalar: Scalar::Text,
                    nullable: false,
                    apart: None,
                },
                Field {
                    number: 2,
                    scalar,
                    nullable: false,
                    apart: None,
                },
                Field {
                    number: 3,
                    scalar,
                    nullable: false,
                    apart: None,
                },
            ];
            let projections = [
                Projection {
                    field: 1,
                    descending: false,
                },
                Projection {
                    field: 2,
                    descending,
                },
            ];
            let collection = Collection {
                id: MESSAGES,
                holding: Holding::Windowed,
                shape: 1,
                version: 1,
                fields: &fields,
                primary: &[3],
                order: &projections,
                prefix_len: 1,
            };
            let prefix = key("room\0");
            let mut positions = Vec::new();
            for value in &samples {
                for primary in &samples {
                    positions.push(Position {
                        order: vec![prefix[0].clone(), value.clone()],
                        key: vec![primary.clone()],
                    });
                }
            }
            positions.sort_by(|a, b| position_cmp(&collection, a, b));
            let gen = 10u64;
            let family = [
                collection_prefix(MESSAGES).as_slice(),
                &[2],
                &1u32.to_be_bytes(),
                &collection.prefix_key(&prefix).unwrap(),
                &gen.to_be_bytes(),
            ]
            .concat();
            let bounds = |c: &Cut| [family.as_slice(), &cut(&collection, &prefix, c)].concat();
            let keys: Vec<_> = positions
                .iter()
                .map(|p| order(&collection, p, gen))
                .collect();
            let mut ordered = vec![bounds(&Cut::Low)];
            let mut cuts = vec![Cut::Low];
            for (position, row) in positions.iter().zip(&keys) {
                let before = Cut::Before(position.clone());
                let after = Cut::After(position.clone());
                ordered.extend([bounds(&before), row.clone(), bounds(&after)]);
                cuts.extend([before, after]);
            }
            cuts.push(Cut::High);
            ordered.push(bounds(&Cut::High));
            if !ordered.is_sorted_by(|a, b| a < b) {
                return Err("stored rows and finite cuts do not interleave");
            }

            let path = format!("order-{scalar:?}-{descending}");
            let mut store = dirs.open(Path::new(&path), 1).unwrap();
            let writes = keys.iter().cloned().map(|key| Operation::Put(key, vec![]));
            store
                .commit(&WriteBatch::new(writes).unwrap(), Flush::Strict)
                .unwrap();
            for (i, lo) in cuts.iter().enumerate() {
                for hi in &cuts[i + 1..] {
                    let span = Span {
                        prefix: prefix.clone(),
                        lo: lo.clone(),
                        hi: hi.clone(),
                    };
                    let expected: Vec<_> = positions
                        .iter()
                        .zip(&keys)
                        .filter_map(|(p, key)| {
                            contains(&collection, &span, p).then_some(key.clone())
                        })
                        .collect();
                    let mut actual = Vec::new();
                    store
                        .range(
                            Range {
                                lo: Bound::Included(&bounds(lo)),
                                hi: Bound::Excluded(&bounds(hi)),
                                limit: positions.len(),
                                reverse: false,
                            },
                            &mut |key, value| {
                                assert!(value.is_empty());
                                actual.push(key.to_vec());
                                true
                            },
                        )
                        .unwrap();
                    if actual != expected {
                        return Err("byte range differs from the logical half-open span");
                    }
                    cases += 1;
                }
            }
        }
    }
    Ok(cases)
}

#[test]
fn order_family_bounds_select_the_logical_span() {
    let cases = check_order_family(
        |c, p, g| order_key(c, p, g).unwrap(),
        |c, prefix, cut| c.cut_key(prefix, cut).unwrap(),
    )
    .unwrap();
    assert_eq!(cases, 2_894);
}

#[test]
fn seeded_old_cut_encoding_excludes_its_row() {
    let error = check_order_family(
        |c, p, g| {
            let mut bytes = order_key(c, p, g).unwrap();
            assert_eq!(bytes.pop(), Some(1));
            bytes
        },
        |c, prefix, cut| match cut {
            Cut::Low | Cut::High => c.cut_key(prefix, cut).unwrap(),
            Cut::Before(p) | Cut::After(p) => {
                let mut bytes = c.position_key(p).unwrap();
                *bytes.last_mut().unwrap() = u8::from(matches!(cut, Cut::After(_)));
                bytes
            }
        },
    )
    .unwrap_err();
    assert_eq!(error, "stored rows and finite cuts do not interleave");
}

#[test]
fn reference_repeats_zero_at_exhaustion() {
    let mut reference = crate::reference::Reference::new(&SCHEMA, 1);
    reference.state.heads.get_mut(&CHAT).unwrap().head = u64::MAX;
    assert_eq!(
        reference.apply(batch(0, [])),
        ApplyReply::Repeated(u64::MAX)
    );
    assert_eq!(reference.resume(CHAT).unwrap().head, u64::MAX);
}

#[test]
fn reference_refuses_a_charge_over_four_mib_without_binding() {
    let mut reference = crate::reference::Reference::new(&SCHEMA, 1);
    let mut row = message("large", 0.0);
    row.fields[4] = Value::Text("x".repeat(4 * 1024 * 1024));
    assert!(
        matches!(
            reference.apply(batch(1, [delta(DeltaEdit::Put(row))])),
            ApplyReply::Refused(Refusal::OversizeBatch(_))
        ),
        "reference accepted a charge over 4 MiB"
    );
    assert_eq!(reference.resume(CHAT).unwrap().head, 0);
}

#[test]
fn reference_refuses_a_complete_order_key_over_the_limit() {
    let mut reference = crate::reference::Reference::new(&SCHEMA, 1);
    // Collection header, order, escaped prefix, generation, lead, time, key terminator and discriminator.
    let overhead = 7 + 4 + 8 + 8 + 1 + 8 + 2 + 1;
    let row = |len| delta(DeltaEdit::Put(message(&"x".repeat(len), 0.0)));
    assert_eq!(
        reference.apply(batch(1, [row(1025 - overhead)])),
        ApplyReply::Refused(Refusal::WrongKey),
        "reference accepted a 1,025-byte order key"
    );
    assert_eq!(reference.resume(CHAT).unwrap().head, 0);
    assert!(matches!(
        reference.apply(batch(1, [row(1024 - overhead)])),
        ApplyReply::Accepted(_)
    ));
}

#[test]
fn remove_acknowledgement_reports_the_visible_removal() {
    let mut engine = engine();
    assert!(matches!(
        engine
            .source_grant(0)
            .apply(&batch(1, [delta(DeltaEdit::Put(message("a", 0.0)))])),
        ApplyReply::Accepted(_)
    ));
    let ApplyReply::Accepted(ack) = engine
        .source_grant(0)
        .apply(&batch(2, [delta(DeltaEdit::Remove(key("a")))]))
    else {
        panic!("visible remove was refused");
    };
    let mut counts = Vec::new();
    ack.counts.write(&mut counts).unwrap();
    assert_eq!(
        counts,
        [0, 0, 0, 0, 0, 1]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>(),
        "visible remove must have a sixth count of one"
    );
}

#[test]
fn rejects_a_descriptor_with_two_owners() {
    let collections = [Collection {
        id: MESSAGES,
        ..*SCHEMA.collection(MESSAGES).unwrap()
    }];
    let schema = Descriptor {
        sources: &[
            Source {
                id: CHAT,
                collections: &[MESSAGES],
            },
            Source {
                id: OTHER,
                collections: &[MESSAGES],
            },
        ],
        collections: &collections,
    };
    let dirs = Directories::default();
    let store = dirs.open(Path::new("two-owners"), 1).unwrap();
    let refusal = Engine::new(&schema, store)
        .err()
        .expect("expected descriptor refusal");
    assert_eq!(
        refusal,
        DescriptorError::DuplicateOwner(MESSAGES, CHAT, OTHER)
    );
    assert_eq!(
        refusal.to_string(),
        "list collection 7 once across sources 3 and 4"
    );
}
