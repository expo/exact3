//! W1 seeded tests for `exact-sdui-wire` (`LLP 1210.000` D1, D2, D3).

use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    compute_skeleton_id, decode_x3rs, decode_x3wd, encode_frame, format_number, AssignOp, BinaryOp,
    CalcDef, CellDef, FormulaExpr, Frame, MathFn, NodeAction, NodeAttr, NodeKind, NumFmt, Profile,
    ScalarValue, SeriesDef, StaticTable, WidgetCellGraph, WireError, WireNode,
};

#[test]
fn seeded_profile_mismatch_and_forbidden_first_party_constructs_refused() {
    let init_rs = encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "screen".into(),
            title: "Feed".into(),
            envelope_digest: 0x1234,
        },
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&init_rs, &mut b),
        Err(WireError::ProfileMismatch)
    );

    let init_wd = encode_frame(
        Profile::Sandboxed,
        &Frame::Init {
            id: "w1".into(),
            title: "Calc".into(),
            envelope_digest: 0,
        },
    );
    let mut b2 = DecodeBudget::first_party_remote().track();
    assert_eq!(
        decode_x3rs(&init_wd, &mut b2),
        Err(WireError::ProfileMismatch)
    );

    // A Sandboxed skeleton attempting to mount a ComponentIsland or ServerAction fails closed.
    let bad_island = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 1,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::ComponentIsland,
                template_id: 0,
                style_rule: 0,
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    let mut b3 = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_island, &mut b3),
        Err(WireError::ProfileMismatch)
    );

    let bad_action = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 2,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Button,
                template_id: 0,
                style_rule: 0,
                attrs: vec![],
                action: NodeAction::ServerAction {
                    action_name: "deleteAccount".into(),
                    envelope_digest: 99,
                },
            }],
            style_ir: vec![],
        },
    );
    let mut b4 = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_action, &mut b4),
        Err(WireError::ProfileMismatch)
    );
}

#[test]
fn seeded_cycle_duplicate_target_nested_scan_and_non_text_sink_refused() {
    // 1. Cyclic calc (self/forward reference) refused.
    assert_eq!(
        WidgetCellGraph::build(
            vec![],
            vec![],
            vec![CalcDef {
                name: "loop".into(),
                expr: FormulaExpr::Calc(0),
            }],
            vec![],
        )
        .unwrap_err(),
        WireError::CyclicFormula
    );

    // 2. count() inside series body (nested table scan DoS) refused.
    let tbl = StaticTable {
        name: "qs".into(),
        cols: vec!["ans".into()],
        rows: vec![vec![ScalarValue::Str("a".into())]],
    };
    assert_eq!(
        WidgetCellGraph::build(
            vec![],
            vec![tbl.clone()],
            vec![],
            vec![SeriesDef {
                name: "dos".into(),
                from: FormulaExpr::Lit(ScalarValue::Number(0.0)),
                to: FormulaExpr::Lit(ScalarValue::Number(10.0)),
                max_points: 10,
                x_expr: FormulaExpr::LoopVar,
                y_expr: FormulaExpr::TableCount {
                    table: 0,
                    col: 0,
                    op: BinaryOp::Eq,
                    rhs: Box::new(FormulaExpr::Lit(ScalarValue::Str("a".into()))),
                },
            }],
        )
        .unwrap_err(),
        WireError::NestedTableScan
    );

    // 3. Duplicate assignment target in one event block refused (`P13`).
    let mut g = WidgetCellGraph::build(
        vec![
            CellDef {
                name: "a".into(),
                init: ScalarValue::Number(1.0),
            },
            CellDef {
                name: "b".into(),
                init: ScalarValue::Number(2.0),
            },
        ],
        vec![],
        vec![],
        vec![],
    )
    .unwrap();
    assert_eq!(
        g.apply_assignments(&[
            AssignOp {
                target_cell: 0,
                expr: FormulaExpr::Lit(ScalarValue::Number(10.0)),
            },
            AssignOp {
                target_cell: 0,
                expr: FormulaExpr::Lit(ScalarValue::Number(20.0)),
            },
        ]),
        Err(WireError::DuplicateAssignTarget)
    );
    // Simultaneous swap (a=b, b=a) uses pre-event snapshot cleanly!
    g.apply_assignments(&[
        AssignOp {
            target_cell: 0,
            expr: FormulaExpr::Cell(1),
        },
        AssignOp {
            target_cell: 1,
            expr: FormulaExpr::Cell(0),
        },
    ])
    .unwrap();
    assert_eq!(g.cell_value(0), Some(&ScalarValue::Number(2.0)));
    assert_eq!(g.cell_value(1), Some(&ScalarValue::Number(1.0)));

    // 4. Non-text string sink refused on wire decode.
    let bad_sink = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 3,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Text,
                template_id: 0,
                style_rule: 0,
                attrs: vec![NodeAttr::ForbiddenStringSink("href".into())],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    let mut budget = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_sink, &mut budget),
        Err(WireError::NonTextStringSink)
    );
}

#[test]
fn seeded_nan_formatting_migration_and_skeleton_id_are_deterministic() {
    assert_eq!(format_number(f64::NAN, NumFmt::Usd), "—");
    assert_eq!(format_number(f64::INFINITY, NumFmt::Percent2), "—");
    assert_eq!(format_number(-0.0, NumFmt::Usd), "$0.00");
    assert_eq!(format_number(2528.272, NumFmt::Usd), "$2,528.27");
    assert_eq!(format_number(0.065, NumFmt::Percent1), "6.5%");
    assert_eq!(format_number(400_000.0, NumFmt::Compact), "400.0K");

    // Mortgage amortization formula + migration preserves edited slider cell.
    let mut g = WidgetCellGraph::build(
        vec![
            CellDef {
                name: "loan".into(),
                init: ScalarValue::Number(400_000.0),
            },
            CellDef {
                name: "years".into(),
                init: ScalarValue::Number(30.0),
            },
        ],
        vec![],
        vec![
            CalcDef {
                name: "r".into(),
                expr: FormulaExpr::Binary(
                    BinaryOp::Div,
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(0.065))),
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(12.0))),
                ),
            },
            CalcDef {
                name: "pow_n".into(),
                expr: FormulaExpr::Math(
                    MathFn::Pow,
                    vec![
                        FormulaExpr::Binary(
                            BinaryOp::Add,
                            Box::new(FormulaExpr::Lit(ScalarValue::Number(1.0))),
                            Box::new(FormulaExpr::Calc(0)),
                        ),
                        FormulaExpr::Binary(
                            BinaryOp::Mul,
                            Box::new(FormulaExpr::Cell(1)),
                            Box::new(FormulaExpr::Lit(ScalarValue::Number(12.0))),
                        ),
                    ],
                ),
            },
            CalcDef {
                name: "pmt".into(),
                expr: FormulaExpr::Binary(
                    BinaryOp::Div,
                    Box::new(FormulaExpr::Binary(
                        BinaryOp::Mul,
                        Box::new(FormulaExpr::Binary(
                            BinaryOp::Mul,
                            Box::new(FormulaExpr::Cell(0)),
                            Box::new(FormulaExpr::Calc(0)),
                        )),
                        Box::new(FormulaExpr::Calc(1)),
                    )),
                    Box::new(FormulaExpr::Binary(
                        BinaryOp::Sub,
                        Box::new(FormulaExpr::Calc(1)),
                        Box::new(FormulaExpr::Lit(ScalarValue::Number(1.0))),
                    )),
                ),
            },
        ],
        vec![],
    )
    .unwrap();
    let pmt = g.calc_value(2).unwrap().as_number();
    assert_eq!(format_number(pmt, NumFmt::Usd), "$2,528.27");

    g.set_cell(0, ScalarValue::Number(500_000.0)).unwrap();
    let saved = g.snapshot();
    let mut g2 = g.clone();
    g2.set_cell(0, ScalarValue::Number(100_000.0)).unwrap();
    g2.migrate_from(&saved).unwrap();
    assert_eq!(g2.cell_value(0), Some(&ScalarValue::Number(500_000.0)));
    assert_eq!(compute_skeleton_id(b"abc"), compute_skeleton_id(b"abc"));
    assert_ne!(compute_skeleton_id(b"abc"), compute_skeleton_id(b"abd"));
}
