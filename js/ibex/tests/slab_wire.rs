use exact_js_value::{
    slab::{encode_rows, ColumnKind, SlabLayout, SlabView, StringOffsetUnit},
    Shape,
};
use exact_plan::Value;
use ibex_seam::{RowMeta, SharedBytes, SlabError, SlabFieldKind, TypedSlab, TypedSlabSchema};
use std::{path::Path, process::Command, rc::Rc};

#[test]
fn native_reader_opens_default_rust_and_web_writers() {
    // Schema ID from the pinned writer's default golden vector.
    let native = TypedSlabSchema::new(
        0x547c_2fb9_d0d4_b800,
        vec![
            ("number".into(), SlabFieldKind::F64, false),
            ("str".into(), SlabFieldKind::Str, true),
            ("bool".into(), SlabFieldKind::Bool, false),
        ],
    )
    .unwrap();
    let shape = Shape::Record(vec![
        ("number".into(), Shape::Number),
        ("str".into(), Shape::Option(Box::new(Shape::String))),
        ("bool".into(), Shape::Bool),
    ]);
    let layout = SlabLayout::compile(&shape).unwrap();
    let rust = encode_rows(
        &[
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
        ],
        &layout,
        StringOffsetUnit::Utf8Bytes,
    )
    .unwrap();
    let web = Command::new("bun")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["--eval", r#"
          import {compileSlabLayout, encodeSlabObjects} from './store/collection-host/typed-slab.js';
          const layout = compileSlabLayout({number: 'n', str: ['?', 's'], bool: 'b'});
          const rows = [{number: 7.5, str: 'café 🚀', bool: true}, {number: -2, str: null, bool: false}];
          process.stdout.write(new Uint8Array(encodeSlabObjects(rows, layout)));
        "#])
        .output()
        .expect("start Bun for the Web TypedSlab writer");
    assert!(
        web.status.success(),
        "{}",
        String::from_utf8_lossy(&web.stderr)
    );
    for (writer, bytes) in [("Rust", rust.as_slice()), ("Web", web.stdout.as_slice())] {
        let open = |bytes: &[u8]| {
            TypedSlab::from_shared_bytes(SharedBytes::from_slice(bytes), bytes.len())
        };
        let slab = open(bytes).unwrap_or_else(|error| panic!("{writer}: {error}"));
        assert_eq!(slab.schema_id(), native.schema_id);
        assert_eq!(slab.row_stride(), native.row_stride as usize);
        assert_eq!(slab.slab_id(), 0);
        assert_eq!(slab.row_count(), 2);
        let first = slab.row_view(&native, 0).unwrap();
        assert_eq!(first.get_f64(0), Some(7.5));
        assert_eq!(first.get_str(1), Some("café 🚀"));
        assert_eq!(first.get_bool(2), Some(true));
        let second = slab.row_view(&native, 1).unwrap();
        assert_eq!(second.get_f64(0), Some(-2.0));
        assert!(second.is_null(1));
        assert_eq!(second.get_bool(2), Some(false));
        for row in 0..2 {
            assert_eq!(
                slab.row_meta(row),
                Some(RowMeta {
                    key_hash: 0,
                    row_rev: 0,
                    flags: 0
                })
            );
        }
        let mut no_directory = bytes.to_vec();
        no_directory[36..40].fill(0);
        assert!(matches!(
            open(&no_directory),
            Err(SlabError::InvalidSlab(
                "overlapping or out-of-bounds sections"
            ))
        ));
    }
    assert_eq!(rust, web.stdout);
}

#[test]
fn native_and_rust_readers_open_an_unpadded_tail() {
    let layout =
        SlabLayout::with_schema(1, vec![("text".into(), ColumnKind::String, false)]).unwrap();
    let rows = [Value::record(vec![Value::str("a")])];
    let mut wire = encode_rows(&rows, &layout, StringOffsetUnit::Utf8Bytes).unwrap();
    assert_eq!(
        (wire.len(), &wire[44..52]),
        (104, &[96, 0, 0, 0, 1, 0, 0, 0][..])
    );
    wire.truncate(97);
    wire[56..64].copy_from_slice(&97u64.to_le_bytes());
    let native = TypedSlabSchema::new(1, vec![("text".into(), SlabFieldKind::Str, false)]).unwrap();
    let slab = TypedSlab::from_shared_bytes(SharedBytes::from_slice(&wire), wire.len()).unwrap();
    assert_eq!(slab.row_view(&native, 0).unwrap().get_str(0), Some("a"));
    let view = SlabView::open(&wire, &layout).unwrap();
    assert_eq!(view.str_at(0, 0).unwrap(), Some("a"));
}
