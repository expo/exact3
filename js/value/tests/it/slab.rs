use exact_js_value::slab::{
    decode_rows, encode_rows, encode_rows_into, encode_rows_with_meta, ColumnKind, RowMeta,
    SlabLayout, SlabView, StringOffsetUnit, FLAG_ASCII_ONLY, FLAG_HAS_NULL_MASK,
    FLAG_STR_OFFS_UTF16, SLAB_HEADER_BYTES, SLAB_MAGIC,
};
use exact_js_value::Shape;
use exact_plan::Value;
use std::rc::Rc;

const IBSL_UTF8_HEX: &str = concat!(
    "4942534c010000000100c0e0000000002a000000000000000200000038000000",
    "040000004000000070000000e00000002c000000000000001001000000000000",
    "e9030000000000000a000000000000000000000000000000ea03000000000000",
    "0b00000000000000030000000000000040000000000000000000000002000000",
    "020000001b000000006cf78e930100000000000000e058400400000001000000",
    "000000000000000000000000000000001d000000020000001f0000000b000000",
    "d6ffffffffffffff000000000000f43f00000000000000002a00000002000000",
    "6d3148656c6c6f20f09f9a8020636166c3a920e697a5e69cace8aa9e216d3270",
    "6c61696e2061736369696d3100000000"
);

const IBSL_UTF16_HEX: &str = concat!(
    "4942534c010000000100c0e0000000002a000000000000000200000038000000",
    "060000004000000070000000e00000002c000000230000001001000000000000",
    "e9030000000000000a000000000000000000000000000000ea03000000000000",
    "0b00000000000000030000000000000040000000000000000000000002000000",
    "0200000012000000006cf78e930100000000000000e058400400000001000000",
    "000000000000000000000000000000001400000002000000160000000b000000",
    "d6ffffffffffffff000000000000f43f00000000000000002100000002000000",
    "6d3148656c6c6f20f09f9a8020636166c3a920e697a5e69cace8aa9e216d3270",
    "6c61696e2061736369696d3100000000"
);

fn message_shape() -> Shape {
    Shape::Record(vec![
        ("id".into(), Shape::Number),
        ("channelId".into(), Shape::Number),
        ("authorName".into(), Shape::String),
        ("text".into(), Shape::String),
        ("pinned".into(), Shape::Bool),
        ("editedAt".into(), Shape::Option(Box::new(Shape::Number))),
        ("badge".into(), Shape::Option(Box::new(Shape::String))),
        ("muted".into(), Shape::Option(Box::new(Shape::Bool))),
        ("marker".into(), Shape::Unit),
    ])
}

fn sample_rows() -> Vec<Value> {
    vec![
        Value::record(vec![
            Value::Number(1001.0),
            Value::Number(7.0),
            Value::str("author_1"),
            Value::str("Hello café 🚀 日本語!"),
            Value::Bool(true),
            Value::Option(Some(Rc::new(Value::Number(1_735_689_645_000.0)))),
            Value::Option(Some(Rc::new(Value::str("mod ✅")))),
            Value::Option(Some(Rc::new(Value::Bool(false)))),
            Value::Unit,
        ]),
        Value::record(vec![
            Value::Number(1002.0),
            Value::Number(7.0),
            Value::str("author_2"),
            Value::str("Plain ASCII reply"),
            Value::Bool(false),
            Value::Option(None),
            Value::Option(None),
            Value::Option(None),
            Value::Unit,
        ]),
        Value::record(vec![
            Value::Number(1003.0),
            Value::Number(12.0),
            Value::str(""),
            Value::str("🚀"),
            Value::Bool(true),
            Value::Option(Some(Rc::new(Value::Number(0.0)))),
            Value::Option(Some(Rc::new(Value::str("")))),
            Value::Option(Some(Rc::new(Value::Bool(true)))),
            Value::Unit,
        ]),
    ]
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn ibsl_v1_golden_wire_parity_with_ibex_seam_and_web() {
    // Matches ibex-seam::TypedSlabBuilder and host/web-js/typed-slab.test.mjs byte-for-byte.
    let layout = SlabLayout::from_fields(
        Some(0xe0c0_0001),
        vec![
            ("id".into(), ColumnKind::String, false),
            ("body".into(), ColumnKind::String, false),
            ("timestamp".into(), ColumnKind::I64, false),
            ("score".into(), ColumnKind::F64, false),
            ("reactions".into(), ColumnKind::U32, false),
            ("edited".into(), ColumnKind::Bool, false),
            ("replyTo".into(), ColumnKind::String, true),
        ],
    )
    .unwrap();
    assert_eq!(layout.row_stride(), 56);
    assert!(layout.has_null_mask());

    let rows = vec![
        Value::record(vec![
            Value::str("m1"),
            Value::str("Hello 🚀 café 日本語!"),
            Value::Number(1_733_270_400_000.0),
            Value::Number(99.5),
            Value::Number(4.0),
            Value::Bool(true),
            Value::Option(None),
        ]),
        Value::record(vec![
            Value::str("m2"),
            Value::str("plain ascii"),
            Value::Number(-42.0),
            Value::Number(1.25),
            Value::Number(0.0),
            Value::Bool(false),
            Value::Option(Some(Rc::new(Value::str("m1")))),
        ]),
    ];
    let metas = [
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

    let utf8 = encode_rows_with_meta(
        &rows,
        Some(&metas),
        42,
        &layout,
        StringOffsetUnit::Utf8Bytes,
    )
    .unwrap();
    let utf16 = encode_rows_with_meta(
        &rows,
        Some(&metas),
        42,
        &layout,
        StringOffsetUnit::Utf16CodeUnits,
    )
    .unwrap();

    assert_eq!(utf8.len(), 272);
    assert_eq!(utf16.len(), 272);
    assert_eq!(to_hex(&utf8), IBSL_UTF8_HEX);
    assert_eq!(to_hex(&utf16), IBSL_UTF16_HEX);

    for raw in [&utf8, &utf16] {
        let view = SlabView::open(raw, &layout).unwrap();
        assert_eq!(view.slab_id(), 42);
        assert_eq!(view.row_meta(0).unwrap(), metas[0]);
        assert_eq!(view.row_meta(1).unwrap(), metas[1]);
        assert_eq!(decode_rows(raw, &layout).unwrap(), rows);
    }
}

#[test]
fn typed_slab_roundtrip_utf8_and_utf16_offsets_with_unicode_and_options() {
    let layout = SlabLayout::compile(&message_shape()).unwrap();
    assert!(layout.has_null_mask());
    assert_eq!(layout.row_stride(), 72);

    let rows = sample_rows();
    for unit in [
        StringOffsetUnit::Utf8Bytes,
        StringOffsetUnit::Utf16CodeUnits,
    ] {
        let bytes = encode_rows(&rows, &layout, unit).unwrap();
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            SLAB_MAGIC
        );
        let flags = u32::from_le_bytes(bytes[32..36].try_into().unwrap());
        assert_eq!(
            flags,
            match unit {
                StringOffsetUnit::Utf8Bytes => FLAG_HAS_NULL_MASK,
                StringOffsetUnit::Utf16CodeUnits => FLAG_HAS_NULL_MASK | FLAG_STR_OFFS_UTF16,
            }
        );

        let view = SlabView::open(&bytes, &layout).unwrap();
        assert_eq!(view.len(), 3);
        assert_eq!(view.f64_at(0, 0).unwrap(), Some(1001.0));
        assert_eq!(view.str_at(0, 2).unwrap(), Some("author_1"));
        assert_eq!(view.str_at(0, 3).unwrap(), Some("Hello café 🚀 日本語!"));
        assert_eq!(view.bool_at(0, 4).unwrap(), Some(true));
        assert_eq!(view.f64_at(0, 5).unwrap(), Some(1_735_689_645_000.0));
        assert_eq!(view.str_at(0, 6).unwrap(), Some("mod ✅"));
        assert_eq!(view.bool_at(0, 7).unwrap(), Some(false));
        assert_eq!(view.f64_at(1, 5).unwrap(), None);
        assert_eq!(view.str_at(1, 6).unwrap(), None);
        assert_eq!(view.bool_at(1, 7).unwrap(), None);
        assert_eq!(view.str_at(2, 2).unwrap(), Some(""));
        assert_eq!(view.str_at(2, 3).unwrap(), Some("🚀"));

        let decoded = decode_rows(&bytes, &layout).unwrap();
        assert_eq!(decoded, rows);
    }
}

#[test]
fn typed_slab_empty_and_large_4096_batch_reusing_buffer() {
    let layout = SlabLayout::compile(&message_shape()).unwrap();
    let mut buf = Vec::new();
    encode_rows_into(&[], &layout, StringOffsetUnit::Utf16CodeUnits, &mut buf).unwrap();
    assert_eq!(buf.len(), SLAB_HEADER_BYTES);
    let view = SlabView::open(&buf, &layout).unwrap();
    assert_eq!(
        view.flags(),
        FLAG_ASCII_ONLY | FLAG_STR_OFFS_UTF16 | FLAG_HAS_NULL_MASK
    );
    assert_eq!(decode_rows(&buf, &layout).unwrap(), Vec::<Value>::new());

    let mut rows = Vec::with_capacity(4096);
    for i in 0..4096u32 {
        rows.push(Value::record(vec![
            Value::Number(i as f64),
            Value::Number((i % 16) as f64),
            Value::str(&format!("user_{}", i % 100)),
            Value::str(if i % 7 == 0 {
                "emoji 🚀 café"
            } else {
                "plain ascii payload"
            }),
            Value::Bool((i & 1) == 0),
            if i % 3 == 0 {
                Value::Option(Some(Rc::new(Value::Number(i as f64 + 0.5))))
            } else {
                Value::Option(None)
            },
            if i % 5 == 0 {
                Value::Option(Some(Rc::new(Value::str("vip"))))
            } else {
                Value::Option(None)
            },
            Value::Option(Some(Rc::new(Value::Bool((i & 2) != 0)))),
            Value::Unit,
        ]));
    }
    encode_rows_into(&rows, &layout, StringOffsetUnit::Utf16CodeUnits, &mut buf).unwrap();
    assert_eq!(decode_rows(&buf, &layout).unwrap(), rows);
}

#[test]
fn typed_slab_refuses_nested_shapes_and_seeded_corruptions() {
    let nested = Shape::Record(vec![("tags".into(), Shape::List(Box::new(Shape::String)))]);
    assert!(SlabLayout::compile(&nested).is_err());
    assert!(SlabLayout::compile(&Shape::Number).is_err());

    let layout = SlabLayout::compile(&message_shape()).unwrap();
    let rows = sample_rows();

    // Seeded: non-finite number refused on encode.
    let mut bad_rows = rows.clone();
    bad_rows[0] = Value::record(vec![
        Value::Number(f64::NAN),
        Value::Number(1.0),
        Value::str("a"),
        Value::str("b"),
        Value::Bool(false),
        Value::Option(None),
        Value::Option(None),
        Value::Option(None),
        Value::Unit,
    ]);
    assert!(encode_rows(&bad_rows, &layout, StringOffsetUnit::Utf8Bytes).is_err());

    let valid = encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    let rows_off = u32::from_le_bytes(valid[40..44].try_into().unwrap()) as usize;

    // Seeded 1: bad magic.
    let mut corrupt = valid.clone();
    corrupt[0] ^= 0xFF;
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 2: unknown flags bit.
    let mut corrupt = valid.clone();
    corrupt[32..36].copy_from_slice(&(1u32 << 15).to_le_bytes());
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 3: schema_id mismatch.
    let mut corrupt = valid.clone();
    corrupt[8] ^= 1;
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 4: truncated buffer.
    assert!(decode_rows(&valid[..valid.len() - 1], &layout).is_err());
    assert!(decode_rows(&valid[..12], &layout).is_err());

    // Seeded 5: non-finite number injected into row slot.
    let mut corrupt = valid.clone();
    let num_off = rows_off + layout.columns()[0].byte_offset;
    corrupt[num_off..num_off + 8].copy_from_slice(&f64::INFINITY.to_le_bytes());
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 6: invalid bool tag (2).
    let mut corrupt = valid.clone();
    let bool_off = rows_off + layout.columns()[4].byte_offset;
    corrupt[bool_off..bool_off + 4].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 7: out-of-bounds string slice length.
    let mut corrupt = valid.clone();
    let str_off = rows_off + layout.columns()[3].byte_offset;
    corrupt[str_off + 4..str_off + 8].copy_from_slice(&999_999u32.to_le_bytes());
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 8: invalid UTF-8 byte in string pool.
    let mut corrupt = valid.clone();
    let pool_off = u32::from_le_bytes(corrupt[44..48].try_into().unwrap()) as usize;
    corrupt[pool_off] = 0xFF;
    assert!(decode_rows(&corrupt, &layout).is_err());

    // Seeded 9: UTF-16 slice splitting a surrogate pair ("🚀" is 2 UTF-16 code units).
    let mut utf16 = encode_rows(&rows, &layout, StringOffsetUnit::Utf16CodeUnits).unwrap();
    let utf16_rows_off = u32::from_le_bytes(utf16[40..44].try_into().unwrap()) as usize;
    let row2_text = utf16_rows_off + 2 * layout.row_stride() + layout.columns()[3].byte_offset;
    utf16[row2_text + 4..row2_text + 8].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode_rows(&utf16, &layout).is_err());
}
