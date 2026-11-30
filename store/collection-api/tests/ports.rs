use exact_collection_api::*;

fn order_check(mut encode: impl FnMut(&Value) -> Vec<u8>) -> Result<usize, String> {
    use Value::*;
    let samples = [
        vec![Unsigned(0), Unsigned(1), Unsigned(256), Unsigned(u64::MAX)],
        vec![Signed(i64::MIN), Signed(-1), Signed(0), Signed(i64::MAX)],
        vec![
            Number(-f64::MAX),
            Number(-1.0),
            Number(-0.0),
            Number(0.0),
            Number(f64::MIN_POSITIVE),
            Number(f64::MAX),
        ],
        vec![Boolean(false), Boolean(true)],
        ["", "\0", "\0a", "\0é", "a", "é"]
            .map(|s| Text(s.into()))
            .to_vec(),
        [&[][..], &[0], &[0, 0], &[0, 255], &[1], &[255]]
            .map(|b| Bytes(b.into()))
            .to_vec(),
    ];
    let mut compared = 0;
    for group in samples {
        for (i, left) in group.iter().enumerate() {
            for (j, right) in group.iter().enumerate() {
                let logical = if left == right {
                    std::cmp::Ordering::Equal
                } else {
                    i.cmp(&j)
                };
                if encode(left).cmp(&encode(right)) != logical {
                    return Err(format!("byte order differs for {left:?} and {right:?}"));
                }
                compared += 1;
            }
        }
    }
    Ok(compared)
}

#[test]
fn byte_order_matches_value_order() {
    assert_eq!(order_check(|v| order_component(v).unwrap()).unwrap(), 144);
}

#[test]
fn seeded_unsigned_little_endian() {
    let mismatch = order_check(|v| match v {
        Value::Unsigned(n) => n.to_le_bytes().into(),
        value => order_component(value).unwrap(),
    })
    .unwrap_err();
    assert_eq!(
        mismatch,
        "byte order differs for Unsigned(1) and Unsigned(256)"
    );
    println!("{mismatch}");
}

fn trailing_check<T>(
    record: &[u8],
    decode: impl Fn(&[u8]) -> Result<T, Invalid>,
) -> Result<(), &'static str> {
    assert!(decode(record).is_ok());
    let mut corrupt = record.to_vec();
    corrupt.push(0);
    if decode(&corrupt).err() != Some(Invalid::Trailing) {
        return Err("decoder accepted a trailing byte");
    }
    Ok(())
}

#[test]
fn refuses_trailing_byte() {
    let bytes = encode(
        &Descriptor::default(),
        &Resume {
            head: 29,
            tokens: vec![0, 255],
            durable: true,
        },
    )
    .unwrap();
    trailing_check(&bytes, |packet| {
        decode::<Resume>(&Descriptor::default(), packet)
    })
    .unwrap();
}

#[test]
fn seeded_decoder_ignores_trailing_byte() {
    let bytes = encode(
        &Descriptor::default(),
        &Resume {
            head: 29,
            tokens: vec![0, 255],
            durable: false,
        },
    )
    .unwrap();
    let refused = trailing_check(&bytes, |packet| {
        decode::<Resume>(&Descriptor::default(), &packet[..bytes.len()])
    })
    .unwrap_err();
    assert_eq!(refused, "decoder accepted a trailing byte");
    println!("{refused}");
}

const FIELDS: &[Field] = &[
    Field {
        number: 10,
        scalar: Scalar::Unsigned,
        nullable: false,
        apart: None,
    },
    Field {
        number: 50,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
    Field {
        number: 20,
        scalar: Scalar::Signed,
        nullable: false,
        apart: None,
    },
    Field {
        number: 80,
        scalar: Scalar::Number,
        nullable: true,
        apart: None,
    },
    Field {
        number: 90,
        scalar: Scalar::Boolean,
        nullable: false,
        apart: None,
    },
    Field {
        number: 60,
        scalar: Scalar::Bytes,
        nullable: false,
        apart: None,
    },
];
const COLLECTION: Collection<'static> = Collection {
    id: 9,
    holding: Holding::Windowed,
    shape: 155,
    version: 2,
    fields: FIELDS,
    primary: &[60, 10],
    order: &[
        Projection {
            field: 90,
            descending: false,
        },
        Projection {
            field: 50,
            descending: true,
        },
        Projection {
            field: 20,
            descending: false,
        },
    ],
    prefix_len: 1,
};
const SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: 8,
        collections: &[9],
    }],
    collections: &[COLLECTION],
};

fn row(id: u64, label: &str, rank: i64) -> Row {
    Row {
        shape: COLLECTION.shape,
        version: COLLECTION.version,
        fields: vec![
            Value::Unsigned(id),
            Value::Text(label.into()),
            Value::Signed(rank),
            Value::Null,
            Value::Boolean(true),
            Value::Bytes(vec![0, 255]),
        ],
    }
}

#[test]
fn composed_positions_and_cuts_have_the_declared_order() {
    let rows = [
        row(1, "é", i64::MAX),
        row(2, "a\0", -2),
        row(256, "a\0", -2),
        row(1, "a\0", 0),
        row(1, "a", i64::MIN),
    ];
    let prefix = [Value::Boolean(true)];
    assert_eq!(COLLECTION.prefix_key(&prefix).unwrap(), [1]);
    let mut bytes = vec![COLLECTION.cut_key(&prefix, &Cut::Low).unwrap()];
    for row in rows {
        let position = COLLECTION.position(&row).unwrap();
        let key = COLLECTION.position_key(&position).unwrap();
        let before = COLLECTION
            .cut_key(&prefix, &Cut::Before(position.clone()))
            .unwrap();
        let after = COLLECTION.cut_key(&prefix, &Cut::After(position)).unwrap();
        assert!(
            before < key && key < after,
            "finite cuts do not bracket the row"
        );
        bytes.extend([before, key, after]);
    }
    bytes.push(COLLECTION.cut_key(&prefix, &Cut::High).unwrap());
    assert!(bytes.is_sorted_by(|left, right| left < right));
    assert_eq!(bytes.first().unwrap(), &[0]);
    assert_eq!(bytes.last().unwrap(), &[2]);
    assert_eq!(
        order_component(&Value::Bytes(vec![0, 255, 0])).unwrap(),
        [0, 255, 255, 0, 255, 0, 0]
    );
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(order_component(&Value::Number(n)), Err(Invalid::Number));
    }
}

fn packet<T: Record + std::fmt::Debug + PartialEq>(value: &T) -> Vec<u8> {
    let bytes = encode(&SCHEMA, value).unwrap();
    assert_eq!(&decode::<T>(&SCHEMA, &bytes).unwrap(), value);
    for prefix in 0..bytes.len() {
        assert!(
            decode::<T>(&SCHEMA, &bytes[..prefix]).is_err(),
            "accepted a truncated {value:?}"
        );
    }
    trailing_check(&bytes, |bytes| decode::<T>(&SCHEMA, bytes)).unwrap();
    bytes
}

#[test]
fn nested_frames_and_projection_refusals() {
    let position = COLLECTION.position(&row(1, "\0", 0)).unwrap();
    let span = Span {
        prefix: vec![Value::Boolean(true)],
        lo: Cut::Before(position.clone()),
        hi: Cut::After(position.clone()),
    };
    let ticket = Ticket {
        grant: 123,
        source: 8,
        collection: 9,
        span,
        captured_seq: u64::MAX - 1,
        nonce: 946,
    };
    packet(&ticket);
    let at = Located {
        identity: Identity {
            collection: 9,
            key: position.key.clone(),
        },
        position,
    };
    let anchor = Anchor::At(at);
    packet(&anchor);
    packet(&Demand {
        collection: 9,
        prefix: vec![Value::Boolean(true)],
        anchor,
        before: 128,
        after: 64,
        velocity_rows_per_second: -77.0,
    });
    let record = Delta {
        collection: 9,
        edit: DeltaEdit::Replace(Page {
            ticket,
            served_position: Some(vec![0, 24, 255]),
            rows: vec![row(1, "\0", 0)],
        }),
    };
    let bytes = packet(&record);
    let batch = Batch {
        source: 8,
        seq: u64::MAX,
        state: SourceState::Advance(Advance {
            expected: vec![0, 7],
            next: vec![9, 0],
        }),
        durability: Durability::Relaxed,
        deltas: vec![record],
    };
    packet(&batch);

    let mut malformed = bytes.clone();
    malformed[0] = 2;
    assert_eq!(decode::<Delta>(&SCHEMA, &malformed), Err(Invalid::Version));
    malformed = bytes.clone();
    malformed[2] = 255;
    assert_eq!(decode::<Delta>(&SCHEMA, &malformed), Err(Invalid::Tag));
    malformed = bytes.clone();
    malformed[7..11].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(decode::<Delta>(&SCHEMA, &malformed), Err(Invalid::Length));
    malformed = bytes;
    let frame_size = u32::from_be_bytes(malformed[7..11].try_into().unwrap());
    malformed[7..11].copy_from_slice(&(frame_size + 1).to_be_bytes());
    malformed.push(255);
    assert_eq!(decode::<Delta>(&SCHEMA, &malformed), Err(Invalid::Trailing));

    let key = Delta {
        collection: 9,
        edit: DeltaEdit::Remove(vec![Value::Bytes(vec![0, 9]), Value::Unsigned(5)]),
    };
    let bytes = packet(&key);
    let wrong = Descriptor {
        sources: SCHEMA.sources,
        collections: &[Collection {
            primary: &[60],
            ..COLLECTION
        }],
    };
    assert_eq!(decode::<Delta>(&wrong, &bytes), Err(Invalid::Projection));
    let nullable_key = Descriptor {
        sources: SCHEMA.sources,
        collections: &[Collection {
            order: &[Projection {
                field: 80,
                descending: false,
            }],
            ..COLLECTION
        }],
    };
    assert_eq!(encode(&nullable_key, &batch), Err(Invalid::Projection));
}

#[test]
fn all_numbering_refusals_and_acknowledgements_round_trip() {
    let size = Size {
        actual: 2_000,
        limit: 1_000,
    };
    let refusals = [
        Refusal::Gap(42),
        Refusal::WrongSource,
        Refusal::WrongCollection,
        Refusal::WrongShape,
        Refusal::WrongKey,
        Refusal::WrongNumber,
        Refusal::WrongSpan,
        Refusal::WrongPage,
        Refusal::StaleTicket,
        Refusal::StatePrecondition,
        Refusal::OversizeBatch(size),
        Refusal::Aborted,
        Refusal::Unposted,
        Refusal::LostAuthority,
        Refusal::Full,
        Refusal::Busy,
        Refusal::IncompatibleStore,
        Refusal::DamagedStore,
        Refusal::Exhausted,
        Refusal::LostReply,
        Refusal::HostFailure,
        Refusal::SchemaChanged,
        Refusal::OversizeDemand(DemandSize {
            size,
            before: 8,
            after: 64,
        }),
        Refusal::LeaseExists,
        Refusal::GenerationExhausted,
        Refusal::TooManyTickets,
        Refusal::StrictRequired,
    ];
    for refusal in refusals {
        let generated_code = match &refusal {
            Refusal::Gap(_) => 0,
            Refusal::WrongSource => 1,
            Refusal::WrongCollection => 2,
            Refusal::WrongShape => 3,
            Refusal::WrongKey => 4,
            Refusal::WrongNumber => 5,
            Refusal::WrongSpan => 6,
            Refusal::WrongPage => 7,
            Refusal::StaleTicket => 8,
            Refusal::StatePrecondition => 9,
            Refusal::OversizeBatch(Size {
                actual: _,
                limit: _,
            }) => 10,
            Refusal::Aborted => 11,
            Refusal::Unposted => 12,
            Refusal::LostAuthority => 13,
            Refusal::Full => 14,
            Refusal::Busy => 15,
            Refusal::IncompatibleStore => 16,
            Refusal::DamagedStore => 17,
            Refusal::Exhausted => 18,
            Refusal::LostReply => 19,
            Refusal::HostFailure => 20,
            Refusal::SchemaChanged => 21,
            Refusal::OversizeDemand(DemandSize {
                size:
                    Size {
                        actual: _,
                        limit: _,
                    },
                before: _,
                after: _,
            }) => 22,
            Refusal::LeaseExists => 23,
            Refusal::GenerationExhausted => 26,
            Refusal::TooManyTickets => 27,
            Refusal::StrictRequired => 28,
        };
        assert_eq!(packet(&refusal)[2], generated_code);
        assert!(!refusal.remedy().is_empty());
        packet(&ApplyReply::Refused(refusal));
    }
    for retired in [24, 25] {
        assert_eq!(Refusal::read(&mut [retired].as_slice()), Err(Invalid::Tag));
    }
    let ack = Ack {
        seq: u64::MAX,
        durability: Durability::Strict,
        counts: Counts {
            inserted: 1,
            edited: 256,
            moved: 16_385,
            identical: 65_537,
            absent: u32::MAX,
            removed: 2,
        },
    };
    assert_eq!(packet(&ack).len(), 35);
    packet(&ApplyReply::Accepted(ack));
    packet(&ApplyReply::Repeated(u64::MAX));
}

#[test]
fn seeded_negative_zero_packet_is_noncanonical() {
    let demand = Demand {
        collection: 9,
        prefix: vec![Value::Boolean(true)],
        anchor: Anchor::Start,
        before: 0,
        after: 0,
        velocity_rows_per_second: -0.0,
    };
    let mut bytes = packet(&demand);
    let bits = bytes.len() - 8;
    assert_eq!(&bytes[bits..], &[0; 8]);
    bytes[bits] = 0x80;
    assert_eq!(
        decode::<Demand>(&SCHEMA, &bytes),
        Err(Invalid::Number),
        "decoder accepted negative zero bits"
    );
}

fn bad_page(rows: Vec<Row>) {
    let position = COLLECTION.position(&row(1, "same", 0)).unwrap();
    let delta = Delta {
        collection: 9,
        edit: DeltaEdit::Replace(Page {
            ticket: Ticket {
                grant: 1,
                source: 8,
                collection: 9,
                span: Span {
                    prefix: vec![Value::Boolean(true)],
                    lo: Cut::Before(position.clone()),
                    hi: Cut::After(position),
                },
                captured_seq: 0,
                nonce: 1,
            },
            served_position: None,
            rows,
        }),
    };
    let mut bytes = vec![1, Delta::TAG];
    delta.write(&mut bytes).unwrap();
    assert_eq!(decode::<Delta>(&SCHEMA, &bytes), Err(Invalid::Page));
}

#[test]
fn seeded_duplicate_page_key_is_refused() {
    let row = row(1, "same", 0);
    bad_page(vec![row.clone(), row]);
}

#[test]
fn seeded_page_row_outside_finite_span_is_refused() {
    bad_page(vec![row(1, "same", 1)]);
}

#[test]
fn seeded_duplicate_declarations_and_bad_projections_name_the_entry() {
    use DescriptorError::*;
    let collection = |override_fields, override_primary, override_order| Collection {
        fields: override_fields,
        primary: override_primary,
        order: override_order,
        ..COLLECTION
    };
    fn test(collections: &[Collection<'_>], expected: DescriptorError) {
        assert_eq!(
            Descriptor {
                sources: SCHEMA.sources,
                collections
            }
            .validate(),
            Err(expected)
        );
    }
    test(&[COLLECTION, COLLECTION], DuplicateCollection(9));
    let fields = [
        Field {
            number: 10,
            scalar: Scalar::Text,
            nullable: false,
            apart: None,
        },
        Field {
            number: 10,
            scalar: Scalar::Signed,
            nullable: false,
            apart: None,
        },
    ];
    test(
        &[collection(&fields, &[10], COLLECTION.order)],
        DuplicateField(9, 10),
    );
    test(
        &[collection(FIELDS, &[999], COLLECTION.order)],
        MissingField(9, 999),
    );
    test(
        &[Collection {
            order: &[Projection {
                field: 80,
                descending: true,
            }],
            ..COLLECTION
        }],
        NullableProjection(9, 80),
    );
    test(
        &[collection(FIELDS, &[], COLLECTION.order)],
        EmptyPrimary(9),
    );
    test(
        &[Collection {
            prefix_len: 4,
            ..COLLECTION
        }],
        InvalidPrefix(9),
    );
    let duplicate_sources = [
        Source {
            id: 8,
            collections: &[9],
        },
        Source {
            id: 8,
            collections: &[],
        },
    ];
    assert_eq!(
        Descriptor {
            sources: &duplicate_sources,
            ..SCHEMA
        }
        .validate(),
        Err(DuplicateSource(8))
    );
    let unknown = [Source {
        id: 8,
        collections: &[9, 99],
    }];
    assert_eq!(
        Descriptor {
            sources: &unknown,
            ..SCHEMA
        }
        .validate(),
        Err(UnknownCollection(8, 99))
    );
    assert_eq!(
        Descriptor {
            sources: &[],
            ..SCHEMA
        }
        .validate(),
        Err(MissingOwner(9))
    );
    SCHEMA.validate().unwrap();
}

#[test]
fn delta_opcode_collection_and_payload_frame_match_the_wire() {
    let delta = Delta {
        collection: 9,
        edit: DeltaEdit::Remove(vec![Value::Bytes(vec![]), Value::Unsigned(1)]),
    };
    let bytes = packet(&delta);
    assert_eq!(
        bytes,
        [
            1, 2, // Packet version and Delta record tag.
            1, 0, 0, 0, 9, // Remove opcode and collection.
            0, 0, 0, 18, // Payload length.
            0, 0, 0, 2, // Two key fields.
            6, 0, 0, 0, 0, // Empty bytes.
            1, 0, 0, 0, 0, 0, 0, 0, 1, // Unsigned one.
        ]
    );
}

#[test]
fn seeded_noncanonical_option_and_length_tags_are_refused() {
    let only_none = [0];
    let mut option = only_none.as_slice();
    assert_eq!(Option::<Vec<u8>>::read(&mut option), Ok(None));
    assert_eq!(
        Option::<Vec<u8>>::read(&mut [2].as_slice()),
        Err(Invalid::Tag)
    );

    let mut bytes = packet(&Resume {
        head: 4,
        tokens: vec![8, 0],
        durable: false,
    });
    *bytes.last_mut().unwrap() = 2;
    assert_eq!(decode::<Resume>(&SCHEMA, &bytes), Err(Invalid::Tag));
    *bytes.last_mut().unwrap() = 0;
    bytes[10..14].copy_from_slice(&1u32.to_be_bytes());
    assert_eq!(decode::<Resume>(&SCHEMA, &bytes), Err(Invalid::Trailing));
    bytes[10..14].copy_from_slice(&3u32.to_be_bytes());
    assert_eq!(decode::<Resume>(&SCHEMA, &bytes), Err(Invalid::Length));
}

#[test]
fn seeded_apart_mark_on_the_key_the_order_or_a_fixed_width_field_is_refused() {
    let marked = |number: u32| -> Vec<Field> {
        FIELDS
            .iter()
            .map(|field| Field {
                apart: if field.number == number { APART } else { None },
                ..*field
            })
            .chain([Field {
                number: 70,
                scalar: Scalar::Text,
                nullable: true,
                apart: if number == 70 { APART } else { None },
            }])
            .collect()
    };
    let validate = |number| {
        let fields = marked(number);
        let collections = [Collection {
            fields: &fields,
            ..COLLECTION
        }];
        Descriptor {
            sources: SCHEMA.sources,
            collections: &collections,
        }
        .validate()
    };
    assert_eq!(validate(70), Ok(()));
    for (number, place) in [(60, "primary key"), (50, "order"), (80, "fixed width")] {
        let refused = validate(number).unwrap_err();
        assert_eq!(refused, DescriptorError::ApartField(9, number), "{place}");
        println!("{refused}");
    }
}

#[test]
fn refusal_wire_bytes_are_stable() {
    fn requires_copy_eq<T: Copy + Eq>() {}
    requires_copy_eq::<DescriptorError>();
    requires_copy_eq::<Refusal>();
    requires_copy_eq::<Size>();
    requires_copy_eq::<DemandSize>();

    let size = Size {
        actual: 2_000,
        limit: 1_000,
    };
    let mut bytes = Vec::new();
    size.write(&mut bytes).unwrap();
    assert_eq!(bytes, [0, 0, 0, 0, 0, 0, 7, 208, 0, 0, 0, 0, 0, 0, 3, 232]);
    let demand = DemandSize {
        size,
        before: 8,
        after: 64,
    };
    bytes.clear();
    demand.write(&mut bytes).unwrap();
    assert_eq!(
        bytes,
        [0, 0, 0, 0, 0, 0, 7, 208, 0, 0, 0, 0, 0, 0, 3, 232, 0, 0, 0, 8, 0, 0, 0, 64]
    );
    assert_eq!(encode(&SCHEMA, &Refusal::Busy).unwrap(), [1, 7, 15]);
    assert_eq!(
        encode(&SCHEMA, &Refusal::OversizeDemand(demand)).unwrap(),
        [1, 7, 22, 0, 0, 0, 0, 0, 0, 7, 208, 0, 0, 0, 0, 0, 0, 3, 232, 0, 0, 0, 8, 0, 0, 0, 64]
    );
}
