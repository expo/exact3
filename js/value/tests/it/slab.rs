use exact_js_value::{
    slab::{
        decode_rows, encode_rows, encode_rows_into, encode_rows_into_with_meta,
        encode_rows_with_meta, ColumnKind, RowMeta, SlabLayout, SlabView, StringOffsetUnit,
        FLAG_HAS_NULL_MASK, FLAG_STR_OFFS_UTF16, JS_MAX_SAFE_INT, JS_MIN_SAFE_INT,
        SLAB_DIR_ENTRY_BYTES, SLAB_HEADER_BYTES,
    },
    Shape,
};
use exact_plan::Value;
use std::rc::Rc;

#[test]
fn repeated_column_names_are_refused() {
    let columns = vec![
        ("x".into(), ColumnKind::Number, false),
        ("x".into(), ColumnKind::Number, false),
    ];
    assert_eq!(
        SlabLayout::with_schema(1, columns).unwrap_err(),
        "duplicate TypedSlab column `x`",
    );
}

fn native_layout() -> SlabLayout {
    use ColumnKind::*;
    SlabLayout::from_fields(
        Some(0xe0c0_0001),
        [
            ("id", String, false),
            ("body", String, false),
            ("timestamp", I64, false),
            ("score", F64, false),
            ("reactions", U32, false),
            ("edited", Bool, false),
            ("replyTo", String, true),
        ]
        .map(|(name, kind, nullable)| (name.into(), kind, nullable))
        .to_vec(),
    )
    .unwrap()
}

fn rows() -> Vec<Value> {
    [
        (
            "m1",
            "Hello 🚀 café 日本語!",
            1733270400000.,
            99.5,
            4.,
            true,
            None,
        ),
        ("m2", "plain ascii", -42., 1.25, 0., false, Some("m1")),
    ]
    .map(|(id, body, stamp, score, reactions, edited, reply)| {
        Value::record(vec![
            Value::str(id),
            Value::str(body),
            Value::Number(stamp),
            Value::Number(score),
            Value::Number(reactions),
            Value::Bool(edited),
            Value::Option(reply.map(|text| Rc::new(Value::str(text)))),
        ])
    })
    .to_vec()
}

fn native_wire(mode: &str) -> Vec<u8> {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("typed-slab-v1.json")).unwrap();
    fixtures[mode]
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn typed_slab_matches_native_wire_in_both_offset_modes() {
    let layout = native_layout();
    assert_eq!(layout.schema_id(), 0xe0c0_0001);
    assert!(layout.has_null_mask());
    let rows = rows();
    let directory = [
        RowMeta {
            key_hash: 1001,
            row_rev: 10,
            flags: 0,
        },
        RowMeta {
            key_hash: 1002,
            row_rev: 11,
            flags: 3,
        },
    ];
    let mut reused = vec![255; 512];
    for (mode, unit, expected_units) in [
        ("utf8", StringOffsetUnit::Utf8Bytes, 0),
        ("utf16", StringOffsetUnit::Utf16CodeUnits, 35),
    ] {
        let wire = native_wire(mode);
        assert_eq!(
            encode_rows_with_meta(&rows, Some(&directory), 42, &layout, unit).unwrap(),
            wire
        );
        encode_rows_into_with_meta(&rows, Some(&directory), 42, &layout, unit, &mut reused)
            .unwrap();
        assert_eq!(reused, wire);
        let view = SlabView::open(&wire, &layout).unwrap();
        assert_eq!(view.slab_id(), 42);
        assert_eq!(view.string_offset_unit(), unit);
        assert_eq!(view.pool_utf16_len(), expected_units);
        assert_eq!(
            view.flags(),
            FLAG_HAS_NULL_MASK
                | if expected_units == 0 {
                    0
                } else {
                    FLAG_STR_OFFS_UTF16
                }
        );
        assert_eq!(view.row_meta(0).unwrap(), directory[0]);
        assert_eq!(view.row_meta(1).unwrap(), directory[1]);
        assert!(view.row_meta(2).is_err());
        assert!(view.is_null(0, 6).unwrap());
        assert!(!view.is_null(1, 6).unwrap());
        assert_eq!(view.decode_row(1).unwrap(), rows[1]);
        assert_eq!(view.f64_at(1, 2).unwrap(), Some(-42.));
        assert_eq!(view.str_at(0, 1).unwrap(), Some("Hello 🚀 café 日本語!"));
        assert_eq!(view.bool_at(0, 5).unwrap(), Some(true));
        assert_eq!(view.str_at(0, 6).unwrap(), None);
        assert_eq!(view.decode_all().unwrap(), rows);
    }
}

#[test]
fn typed_slab_empty_and_large_contract_batches() {
    let shape = Shape::Record(vec![
        ("number".into(), Shape::Number),
        ("str".into(), Shape::Option(Box::new(Shape::String))),
        ("bool".into(), Shape::Bool),
    ]);
    let layout = SlabLayout::compile(&shape).unwrap();
    assert_eq!(layout.opt_count(), 1);
    assert_eq!(layout.schema_hash(), 0x547c_2fb9_d0d4_b800);
    let empty = encode_rows(&[], &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    assert_eq!(empty.len(), SLAB_HEADER_BYTES);
    assert!(SlabView::open(&empty, &layout).unwrap().is_empty());
    let rows: Vec<_> = (0..4096)
        .map(|row| {
            Value::record(vec![
                Value::Number(f64::from(row) / 2.),
                Value::Option((row % 2 == 0).then(|| Rc::new(Value::str("\u{feff}🚀 café")))),
                Value::Bool(row % 3 == 0),
            ])
        })
        .collect();
    let mut bytes = Vec::new();
    for unit in [
        StringOffsetUnit::Utf8Bytes,
        StringOffsetUnit::Utf16CodeUnits,
    ] {
        encode_rows_into(&rows, &layout, unit, &mut bytes).unwrap();
        let view = SlabView::open(&bytes, &layout).unwrap();
        assert_eq!(
            view.uses_utf16_offsets(),
            unit == StringOffsetUnit::Utf16CodeUnits
        );
        assert_eq!(view.decode_all().unwrap(), rows);
    }
    let prior = bytes.clone();
    assert!(encode_rows_into(
        &[Value::Unit],
        &layout,
        StringOffsetUnit::Utf8Bytes,
        &mut bytes
    )
    .is_err());
    assert_eq!(bytes, prior);
}

#[test]
fn typed_slab_refuses_named_corruptions() {
    let layout = native_layout();
    let wire = native_wire("utf16");
    for (at, bytes, reason) in [
        (0, &[0][..], "magic"),
        (4, &[2], "version"),
        (8, &[0], "schema hash"),
        (28, &[57], "row stride"),
        (32, &[128], "flags"),
        (36, &[65], "directory"),
        (40, &[104], "section bounds"),
        (44, &[216], "section bounds"),
        (48, &[250], "section bounds"),
        (52, &[45], "UTF-16 pool length"),
        (56, &[8], "section bounds"),
        (112, &[65], "null mask"),
        (132, &[7], "splits a character"),
        (136, &i64::MAX.to_le_bytes(), "safe range"),
        (144, &f64::INFINITY.to_le_bytes(), "non-finite"),
        (156, &[2], "boolean"),
        (224, &[255], "invalid UTF-8"),
    ] {
        let mut bad = wire.clone();
        bad[at..at + bytes.len()].copy_from_slice(bytes);
        let error = decode_rows(&bad, &layout).unwrap_err();
        assert!(error.contains(reason), "{at}: {error}");
    }
    assert!(decode_rows(&wire[..63], &layout)
        .unwrap_err()
        .contains("truncated"));
    let mut invalid = rows();
    invalid[0] = Value::record(vec![
        Value::str("m1"),
        Value::str("body"),
        Value::Number(9007199254740992.),
        Value::Number(1.),
        Value::Number(0.),
        Value::Bool(false),
        Value::Option(None),
    ]);
    assert!(encode_rows(&invalid, &layout, StringOffsetUnit::Utf8Bytes)
        .unwrap_err()
        .contains("timestamp"));
    let nested = Shape::Record(vec![("items".into(), Shape::List(Box::new(Shape::Number)))]);
    assert!(SlabLayout::compile(&nested).is_err());
}

#[test]
fn default_slab_matches_the_pinned_writer() {
    let layout = SlabLayout::from_fields(
        None,
        vec![
            ("number".into(), ColumnKind::F64, false),
            ("str".into(), ColumnKind::String, true),
            ("bool".into(), ColumnKind::Bool, false),
        ],
    )
    .unwrap();
    assert_eq!(layout.schema_id(), 0x547c_2fb9_d0d4_b800);
    assert_eq!(
        (JS_MIN_SAFE_INT, JS_MAX_SAFE_INT),
        (-(1_i64 << 53) + 1, (1_i64 << 53) - 1)
    );
    let rows = vec![
        Value::record(vec![
            Value::Number(7.5),
            Value::Option(Some(Rc::new(Value::str("café 🚀")))),
            Value::Bool(true),
        ]),
        Value::record(vec![
            Value::Number(-2.0),
            Value::Option(None),
            Value::Bool(false),
        ]),
    ];
    let mut wire = native_wire("default");
    assert_eq!(
        encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap(),
        wire
    );
    assert_eq!(
        &wire[SLAB_HEADER_BYTES..SLAB_HEADER_BYTES + 2 * SLAB_DIR_ENTRY_BYTES],
        &[0; 48]
    );
    assert_eq!(decode_rows(&wire, &layout).unwrap(), rows);
    wire[36..40].fill(0);
    assert!(decode_rows(&wire, &layout)
        .unwrap_err()
        .contains("directory"));
}

#[test]
fn typed_slab_unit_occupies_no_cell() {
    let fields = vec![
        ("10".into(), Shape::Number),
        ("marker".into(), Shape::Unit),
        ("2".into(), Shape::Bool),
    ];
    let layout = SlabLayout::compile(&Shape::Record(fields)).unwrap();
    assert_eq!(layout.schema_hash(), 0xa630_d3ae_771e_eb43);
    assert_eq!(layout.row_stride(), 16);
    assert_eq!(layout.columns()[2].byte_offset, 8);
    let rows = [Value::record(vec![
        Value::Number(3.5),
        Value::Unit,
        Value::Bool(true),
    ])];
    let wire = encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    assert_eq!(decode_rows(&wire, &layout).unwrap(), rows);
    let wrong = [Value::record(vec![
        Value::Number(3.5),
        Value::Bool(false),
        Value::Bool(true),
    ])];
    assert!(encode_rows(&wrong, &layout, StringOffsetUnit::Utf8Bytes)
        .unwrap_err()
        .contains("marker"));
}

/// One string row of "a": directory at 64, row at 88 and a one-byte pool at 96.
fn unpadded_tail_wire() -> Vec<u8> {
    let layout =
        SlabLayout::with_schema(1, vec![("text".into(), ColumnKind::String, false)]).unwrap();
    let rows = [Value::record(vec![Value::str("a")])];
    let mut wire = encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    let word = |at: usize| u32::from_le_bytes(wire[at..at + 4].try_into().unwrap());
    assert_eq!(
        (wire.len(), word(36), word(40), word(44), word(48)),
        (104, 64, 88, 96, 1)
    );
    wire.truncate(97);
    wire[56..64].copy_from_slice(&97u64.to_le_bytes());
    wire
}

#[test]
fn aligned_sections_may_end_in_an_unpadded_tail() {
    let layout =
        SlabLayout::with_schema(1, vec![("text".into(), ColumnKind::String, false)]).unwrap();
    let wire = unpadded_tail_wire();
    let view = SlabView::open(&wire, &layout).unwrap();
    assert_eq!((view.len(), view.str_at(0, 0).unwrap()), (1, Some("a")));
    let mut moved = wire.clone();
    moved[44..48].copy_from_slice(&97u32.to_le_bytes());
    moved[48..52].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_rows(&moved, &layout)
        .unwrap_err()
        .contains("alignment"));
    let mut short = wire;
    short[56..64].copy_from_slice(&98u64.to_le_bytes());
    assert!(decode_rows(&short, &layout)
        .unwrap_err()
        .contains("section bounds"));
}

#[test]
fn explicit_nullable_unit_preserves_absent_and_present_values() {
    let layout =
        SlabLayout::from_fields(Some(1), vec![("marker".into(), ColumnKind::Unit, true)]).unwrap();
    let rows = [
        Value::record(vec![Value::Option(None)]),
        Value::record(vec![Value::Option(Some(Rc::new(Value::Unit)))]),
    ];
    let wire = encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    // The Web writer must emit these bytes for `{marker: undefined}` then `{marker: null}`.
    assert_eq!(wire, native_wire("nullableUnit"));
    let view = SlabView::open(&wire, &layout).unwrap();
    assert_eq!(layout.row_stride(), 8);
    assert!(view.is_null(0, 0).unwrap());
    assert!(!view.is_null(1, 0).unwrap());
    assert_eq!(decode_rows(&wire, &layout).unwrap(), rows);
}

#[test]
fn typed_slab_checks_column_kinds_even_when_a_cell_is_null() {
    let layout = native_layout();
    let wire = native_wire("utf8");
    let view = SlabView::open(&wire, &layout).unwrap();
    assert_eq!(view.str_at(0, 6).unwrap(), None);
    assert!(view.bool_at(0, 6).unwrap_err().contains("not boolean"));
    assert!(view.f64_at(0, 6).unwrap_err().contains("not numeric"));
    let layout =
        SlabLayout::with_schema(1, vec![("optional_bool".into(), ColumnKind::Bool, true)]).unwrap();
    let wire = encode_rows(
        &[Value::record(vec![Value::Option(None)])],
        &layout,
        StringOffsetUnit::Utf8Bytes,
    )
    .unwrap();
    let view = SlabView::open(&wire, &layout).unwrap();
    assert_eq!(view.bool_at(0, 0).unwrap(), None);
    assert!(view.str_at(0, 0).unwrap_err().contains("not a string"));
}
