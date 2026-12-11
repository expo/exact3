//! W1 seeded runtime bounds tests for vector records (`LLP 1210.000` D6.2, S0.3).
use exact_vector::record::{
    check_dash_budget, encode, validate_runtime_wire, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
    RUNTIME_MAX_NODES,
};

fn base_shape(geometry: Geometry) -> Shape {
    Shape {
        fill: Paint::Color { light: 0x0000_00ff, dark: 0x0000_00ff },
        fill_opacity: 1.0,
        stroke: Paint::Color { light: 0xff00_00ff, dark: 0xff00_00ff },
        stroke_opacity: 1.0,
        width: 2.0,
        cap: Cap::Butt,
        join: Join::Miter,
        miter: 4.0,
        dashes: Vec::new(),
        dash_offset: 0.0,
        even_odd: false,
        geometry,
    }
}

fn single_node_record(shape: Shape) -> Record {
    Record {
        view_box: Some([0.0, 0.0, 100.0, 100.0]),
        align: Align::None,
        slice: false,
        label: None,
        nodes: vec![Node { parent: None, transform: None, opacity: 1.0, shape: Some(shape) }],
        rows: Vec::new(),
    }
}

#[test]
fn seeded_dash_expansion_bomb_1e7_refused() {
    let mut bomb = base_shape(Geometry::Path(vec![Seg::Move(0.0, 0.0), Seg::Line(1000.0, 0.0)]));
    bomb.dashes = vec![0.0001, 0.0001];
    assert!(check_dash_budget(&bomb.geometry, &bomb.dashes).is_err());
    let wire = encode(&single_node_record(bomb));
    assert!(validate_runtime_wire(&wire).is_err());

    // Even with period >= 0.25, > 1,000 computed dashes on a long path must fail.
    let mut many_dashes = base_shape(Geometry::Path(vec![Seg::Move(0.0, 0.0), Seg::Line(500.0, 0.0)]));
    many_dashes.dashes = vec![0.25, 0.25];
    assert!(check_dash_budget(&many_dashes.geometry, &many_dashes.dashes).is_err());
    let wire2 = encode(&single_node_record(many_dashes));
    assert!(validate_runtime_wire(&wire2).is_err());

    // Valid bounded dash array passes both compile-time and runtime validation.
    let mut ok = base_shape(Geometry::Path(vec![Seg::Move(0.0, 0.0), Seg::Line(100.0, 0.0)]));
    ok.dashes = vec![4.0, 4.0];
    assert!(check_dash_budget(&ok.geometry, &ok.dashes).is_ok());
    let ok_wire = encode(&single_node_record(ok));
    assert!(validate_runtime_wire(&ok_wire).is_ok());
}

#[test]
fn seeded_non_finite_and_invalid_parent_refused() {
    // Non-finite coordinate (NaN).
    let nan_shape = base_shape(Geometry::Rect { x: f32::NAN, y: 0.0, w: 10.0, h: 10.0, rx: 0.0, ry: 0.0 });
    assert!(validate_runtime_wire(&encode(&single_node_record(nan_shape))).is_err());

    // Non-finite stroke width (Infinity).
    let mut inf_shape = base_shape(Geometry::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0, rx: 0.0, ry: 0.0 });
    inf_shape.width = f32::INFINITY;
    assert!(validate_runtime_wire(&encode(&single_node_record(inf_shape))).is_err());

    // Forward/cyclic parent index (parent >= index).
    let cyclic = Record {
        view_box: Some([0.0, 0.0, 100.0, 100.0]),
        align: Align::None,
        slice: false,
        label: None,
        nodes: vec![
            Node { parent: Some(1), transform: None, opacity: 1.0, shape: None },
            Node { parent: Some(0), transform: None, opacity: 1.0, shape: None },
        ],
        rows: Vec::new(),
    };
    assert!(validate_runtime_wire(&encode(&cyclic)).is_err());
}

#[test]
fn seeded_invalid_row_and_node_limit_refused() {
    // Dynamic paint row index out of bounds (rows is empty, paint references row 0).
    let mut oob_row = base_shape(Geometry::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0, rx: 0.0, ry: 0.0 });
    oob_row.fill = Paint::Row(0);
    assert!(validate_runtime_wire(&encode(&single_node_record(oob_row))).is_err());

    // Oversized node count (> RUNTIME_MAX_NODES).
    let too_many = Record {
        view_box: None,
        align: Align::None,
        slice: false,
        label: None,
        nodes: (0..=RUNTIME_MAX_NODES)
            .map(|_| Node { parent: None, transform: None, opacity: 1.0, shape: None })
            .collect(),
        rows: Vec::new(),
    };
    assert!(validate_runtime_wire(&encode(&too_many)).is_err());
}

#[test]
fn seeded_apple_vector_record_decoder_enforces_runtime_guards() {
    let swift_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apple/vectors/swift/VectorRecord.swift");
    let src = std::fs::read_to_string(&swift_path).expect("read VectorRecord.swift");
    for needle in ["nonFinite", "invalidParent", "invalidRow", "budgetExceeded", "minDashPeriod", "maxComputedDashes"] {
        assert!(src.contains(needle), "VectorRecord.swift missing runtime safety guard `{needle}`");
    }
}

#[test]
fn seeded_dash_period_overflow_and_decode_runtime_header_tree_row_guards() {
    let g = Geometry::Path(vec![Seg::Move(0.0, 0.0), Seg::Line(100.0, 0.0)]);
    assert!(check_dash_budget(&g, &[f32::MAX, f32::MAX]).is_err());

    let mut overflow_dash = base_shape(g);
    overflow_dash.dashes = vec![f32::MAX, f32::MAX];
    assert!(validate_runtime_wire(&encode(&single_node_record(overflow_dash))).is_err());

    // Valid empty record baseline: flags=0, align=0, count=0, row_count=0.
    let valid_empty = encode(&Record {
        view_box: None,
        align: Align::None,
        slice: false,
        label: None,
        nodes: Vec::new(),
        rows: Vec::new(),
    });
    assert!(validate_runtime_wire(&valid_empty).is_ok());

    // Out-of-range align_byte (> 9).
    let mut bad_align = valid_empty.clone();
    bad_align[1] = 10;
    assert!(validate_runtime_wire(&bad_align).is_err());
    bad_align[1] = 250;
    assert!(validate_runtime_wire(&bad_align).is_err());

    // Non-group (shape) node referenced as parent.
    let shape_parent = Record {
        view_box: None,
        align: Align::None,
        slice: false,
        label: None,
        nodes: vec![
            Node {
                parent: None,
                transform: None,
                opacity: 1.0,
                shape: Some(base_shape(Geometry::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0, rx: 0.0, ry: 0.0 })),
            },
            Node { parent: Some(0), transform: None, opacity: 1.0, shape: None },
        ],
        rows: Vec::new(),
    };
    assert!(validate_runtime_wire(&encode(&shape_parent)).is_err());

    // Short payload claiming row_count = u16::MAX must fail before allocating.
    let bad_rows = [0u8, 0, 0, 0, 0xFF, 0xFF];
    assert!(validate_runtime_wire(&bad_rows).is_err());

    // Trailing bytes after a valid record must be refused.
    let mut with_trailing = valid_empty;
    with_trailing.push(0);
    assert!(validate_runtime_wire(&with_trailing).is_err());
}
