use exact_collection_host::slab::{
    body_row_rev, decode_viewport_slab, encode_viewport_slab, identity_key_hash, ViewportRow,
};
use exact_js_value::slab::{SlabLayout, StringOffsetUnit, SLAB_MAGIC};
use exact_js_value::Shape;
use exact_plan::Value;

fn item_shape() -> Shape {
    Shape::Record(vec![
        ("id".into(), Shape::Number),
        ("title".into(), Shape::String),
        ("done".into(), Shape::Bool),
        ("note".into(), Shape::Option(Box::new(Shape::String))),
    ])
}

fn make_record(id: f64, title: &str, done: bool, note: Option<&str>) -> Value {
    Value::record(vec![
        Value::Number(id),
        Value::str(title),
        Value::Bool(done),
        match note {
            Some(s) => Value::some(Value::str(s)),
            None => Value::Option(None),
        },
    ])
}

#[test]
fn viewport_slab_roundtrip_preserves_directory_meta_and_utf16_offsets() {
    let layout = SlabLayout::compile(&item_shape()).expect("compile layout");
    let rows = vec![
        ViewportRow {
            identity: b"\x00\x00\x00\x01row-alpha",
            row_rev: 11,
            flags: 0,
            record: make_record(1.0, "Alpha", false, Some("café 🚀")),
        },
        ViewportRow {
            identity: b"\x00\x00\x00\x01row-beta",
            row_rev: 42,
            flags: 3,
            record: make_record(2.0, "Beta 😀", true, None),
        },
    ];

    for unit in [
        StringOffsetUnit::Utf8Bytes,
        StringOffsetUnit::Utf16CodeUnits,
    ] {
        let bytes = encode_viewport_slab(&layout, 99, &rows, unit).expect("encode slab");
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            SLAB_MAGIC
        );
        let decoded = decode_viewport_slab(&layout, &bytes).expect("decode slab");
        assert_eq!(decoded.slab_id, 99);
        assert_eq!(decoded.rows.len(), 2);
        assert_eq!(
            decoded.metas[0].key_hash,
            identity_key_hash(rows[0].identity)
        );
        assert_eq!(decoded.metas[0].row_rev, 11);
        assert_eq!(decoded.metas[0].flags, 0);
        assert_eq!(
            decoded.metas[1].key_hash,
            identity_key_hash(rows[1].identity)
        );
        assert_eq!(decoded.metas[1].row_rev, 42);
        assert_eq!(decoded.metas[1].flags, 3);
        assert_eq!(decoded.rows[0], rows[0].record);
        assert_eq!(decoded.rows[1], rows[1].record);
    }
}

#[test]
fn body_row_rev_reads_big_endian_prefix_and_rejects_short_body() {
    let mut body = Vec::new();
    body.extend_from_slice(&0x0102_0304_0506_0708u64.to_be_bytes());
    body.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(body_row_rev(&body).unwrap(), 0x0102_0304_0506_0708);
    assert!(body_row_rev(&[1, 2, 3]).is_err());
}

#[test]
fn decode_viewport_slab_refuses_corrupt_magic_and_schema_mismatch() {
    let layout = SlabLayout::compile(&item_shape()).expect("compile layout");
    let rows = vec![ViewportRow {
        identity: b"k1",
        row_rev: 1,
        flags: 0,
        record: make_record(1.0, "a", true, None),
    }];
    let mut bytes =
        encode_viewport_slab(&layout, 1, &rows, StringOffsetUnit::Utf16CodeUnits).unwrap();
    bytes[0] ^= 0xff;
    assert!(decode_viewport_slab(&layout, &bytes).is_err());

    let other_layout = SlabLayout::compile(&Shape::Record(vec![("x".into(), Shape::Number)]))
        .expect("other layout");
    let valid = encode_viewport_slab(&layout, 1, &rows, StringOffsetUnit::Utf8Bytes).unwrap();
    assert!(decode_viewport_slab(&other_layout, &valid).is_err());
}
