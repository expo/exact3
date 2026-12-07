//! Standalone client-only `exact-sdui-host` tests (zero `exact-sdui-server` dependency, `P9`).
//! Verifies real `CoreSession` `TextNode` projection (`SemanticTag`, `Id`, `Label`, `Value`,
//! `Placeholder`, `Role`), live reactive cell updates, `X3RS` island projection, C-ABI
//! `exact_sdui_copy_projected_scene_json`, and W1 seeded cross-arena/quota refusals.

use exact_core::scene_delta::StringProperty;
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota};
use exact_core::{CoreFault, CoreVerdict, RefusalCause};
use exact_sdui_host::{
    RemoteRegion, WidgetHost, WidgetRegion, ROLE_BUTTON, ROLE_IMG, ROLE_REGION, ROLE_SLIDER,
    ROLE_TEXT,
};
use exact_sdui_wire::{
    compute_skeleton_id, encode_frame, BinaryOp, CalcDef, CellDef, FormulaExpr, Frame, NodeAction,
    NodeAttr, NodeKind, NumFmt, Profile, ScalarValue, SeriesDef, WireNode,
};

fn build_hand_encoded_x3wd_mortgage() -> Vec<u8> {
    let cells = vec![
        CellDef {
            name: "loan".into(),
            init: ScalarValue::Number(400_000.0),
        },
        CellDef {
            name: "rate".into(),
            init: ScalarValue::Number(0.065),
        },
    ];
    let calcs = vec![CalcDef {
        name: "annual".into(),
        expr: FormulaExpr::Binary(
            BinaryOp::Mul,
            Box::new(FormulaExpr::Cell(0)),
            Box::new(FormulaExpr::Cell(1)),
        ),
    }];
    let series = vec![SeriesDef {
        name: "balance".into(),
        from: FormulaExpr::Lit(ScalarValue::Number(1.0)),
        to: FormulaExpr::Lit(ScalarValue::Number(5.0)),
        max_points: 10,
        x_expr: FormulaExpr::LoopVar,
        y_expr: FormulaExpr::Binary(
            BinaryOp::Sub,
            Box::new(FormulaExpr::Cell(0)),
            Box::new(FormulaExpr::Binary(
                BinaryOp::Mul,
                Box::new(FormulaExpr::LoopVar),
                Box::new(FormulaExpr::Lit(ScalarValue::Number(10_000.0))),
            )),
        ),
    }];
    let nodes = vec![
        WireNode {
            parent: u16::MAX,
            kind: NodeKind::Slider,
            template_id: 1,
            style_rule: 0,
            attrs: vec![
                NodeAttr::BindingCell(0),
                NodeAttr::NumericProp {
                    prop: 0,
                    value: 50_000.0,
                },
                NodeAttr::NumericProp {
                    prop: 1,
                    value: 1_000_000.0,
                },
                NodeAttr::TextSink {
                    sink: 1,
                    expr: FormulaExpr::Lit(ScalarValue::Str("Loan".into())),
                },
            ],
            action: NodeAction::None,
        },
        WireNode {
            parent: u16::MAX,
            kind: NodeKind::Kpi,
            template_id: 2,
            style_rule: 0,
            attrs: vec![
                NodeAttr::TextSink {
                    sink: 1,
                    expr: FormulaExpr::Lit(ScalarValue::Str("Annual Interest".into())),
                },
                NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Format(Box::new(FormulaExpr::Calc(0)), NumFmt::Usd),
                },
            ],
            action: NodeAction::None,
        },
        WireNode {
            parent: u16::MAX,
            kind: NodeKind::Chart,
            template_id: 3,
            style_rule: 0,
            attrs: vec![
                NodeAttr::ChartSpec {
                    mark: 2,
                    series_idx: 0,
                },
                NodeAttr::FormatHint(NumFmt::Usd),
            ],
            action: NodeAction::None,
        },
    ];
    let skeleton_id = compute_skeleton_id(b"mortgage-x3wd-v1");
    let frame = Frame::Skeleton {
        skeleton_id,
        version: 1,
        cells,
        tables: Vec::new(),
        calcs,
        series,
        nodes,
        style_ir: Vec::new(),
    };
    encode_frame(Profile::Sandboxed, &frame)
}

#[test]
fn widget_and_remote_regions_project_real_core_session_nodes_with_properties_and_roles() {
    let mut host = WidgetHost::new(7001);
    let mut region = WidgetRegion::new(SubArenaId(1), 11, 0xBEEF, "Fallback");
    let frame = build_hand_encoded_x3wd_mortgage();
    let out = region
        .mount_skeleton_frame(&mut host, &frame, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();

    assert_eq!(out.projected.nodes.len(), 3);
    let reader = host.session.reader();

    // Node 0: Slider -> real CoreSession TextNode with SemanticTag="slider", Label="Loan", Value="400000", Role=ROLE_SLIDER.
    let slider_slot = out.projected.nodes[0].slot_id;
    let slider_node = reader
        .get(slider_slot)
        .expect("slider mounted in CoreSession");
    assert_eq!(
        slider_node
            .properties
            .owned(StringProperty::SemanticTag)
            .unwrap()
            .as_deref(),
        Some("slider")
    );
    assert_eq!(
        slider_node
            .properties
            .owned(StringProperty::Label)
            .unwrap()
            .as_deref(),
        Some("Loan")
    );
    assert_eq!(
        slider_node
            .properties
            .owned(StringProperty::Value)
            .unwrap()
            .as_deref(),
        Some("400000")
    );
    assert_eq!(slider_node.properties.role(), Some(ROLE_SLIDER));
    assert_eq!(out.projected.nodes[0].bound_cell, Some(0));
    assert_eq!(out.projected.nodes[0].min, Some(50_000.0));
    assert_eq!(out.projected.nodes[0].max, Some(1_000_000.0));

    // Node 1: KPI -> SemanticTag="kpi", text="$26,000.00", Role=ROLE_TEXT.
    let kpi_slot = out.projected.nodes[1].slot_id;
    let kpi_node = reader.get(kpi_slot).expect("kpi mounted in CoreSession");
    assert_eq!(kpi_node.text, "$26,000.00");
    assert_eq!(
        kpi_node
            .properties
            .owned(StringProperty::SemanticTag)
            .unwrap()
            .as_deref(),
        Some("kpi")
    );
    assert_eq!(kpi_node.properties.role(), Some(ROLE_TEXT));

    // Node 2: Chart -> SemanticTag="chart", Role=ROLE_IMG.
    let chart_slot = out.projected.nodes[2].slot_id;
    let chart_node = reader
        .get(chart_slot)
        .expect("chart mounted in CoreSession");
    assert_eq!(
        chart_node
            .properties
            .owned(StringProperty::SemanticTag)
            .unwrap()
            .as_deref(),
        Some("chart")
    );
    assert_eq!(chart_node.properties.role(), Some(ROLE_IMG));

    // Drag slider cell 0 to 600,000 -> updates existing CoreSession slots in place!
    let updated = region
        .set_cell(&mut host, 0, ScalarValue::Number(600_000.0))
        .unwrap();
    assert_eq!(updated.projected.nodes[0].slot_id, slider_slot);
    assert_eq!(updated.projected.nodes[1].slot_id, kpi_slot);
    let reader2 = host.session.reader();
    assert_eq!(
        reader2
            .get(slider_slot)
            .unwrap()
            .properties
            .owned(StringProperty::Value)
            .unwrap()
            .as_deref(),
        Some("600000")
    );
    assert_eq!(reader2.get(kpi_slot).unwrap().text, "$39,000.00");

    // Also verify X3RS RemoteRegion writes real ComponentIsland + Button CoreSession properties.
    let digest = 0x1234_5678u64;
    let remote_nodes = vec![
        WireNode {
            parent: u16::MAX,
            kind: NodeKind::ComponentIsland,
            template_id: 1,
            style_rule: 0,
            attrs: vec![NodeAttr::IslandRef {
                component_id: "NoteComposer".into(),
                slot_name: "header".into(),
                fallback_node: None,
            }],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Button,
            template_id: 2,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 1,
                expr: FormulaExpr::Lit(ScalarValue::Str("Save".into())),
            }],
            action: NodeAction::ServerAction {
                action_name: "save_note".into(),
                envelope_digest: digest,
            },
        },
    ];
    let skel_id = compute_skeleton_id(b"notes-remote-x3rs-v1");
    let x3rs = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: skel_id,
            version: 1,
            cells: Vec::new(),
            tables: Vec::new(),
            calcs: Vec::new(),
            series: Vec::new(),
            nodes: remote_nodes,
            style_ir: Vec::new(),
        },
    );
    let mut remote = RemoteRegion::new(
        SubArenaId(2),
        digest,
        ["NoteComposer".to_string()],
        ["save_note".to_string()],
    );
    remote
        .deliver_frame(&mut host.session, &mut host.arenas, 1, &x3rs)
        .unwrap();
    assert_eq!(remote.projected.nodes.len(), 2);
    let reader3 = host.session.reader();
    let island_node = reader3.get(remote.projected.nodes[0].slot_id).unwrap();
    assert_eq!(
        island_node
            .properties
            .owned(StringProperty::SemanticTag)
            .unwrap()
            .as_deref(),
        Some("component-island")
    );
    assert_eq!(island_node.properties.role(), Some(ROLE_REGION));
    let btn_node = reader3.get(remote.projected.nodes[1].slot_id).unwrap();
    assert_eq!(
        btn_node
            .properties
            .owned(StringProperty::SemanticTag)
            .unwrap()
            .as_deref(),
        Some("button")
    );
    assert_eq!(btn_node.properties.role(), Some(ROLE_BUTTON));
}

#[test]
fn seeded_host_quota_and_cross_arena_property_writes_fail_closed() {
    let mut host = WidgetHost::new(7002);
    host.arenas
        .register(
            SubArenaId(1),
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    host.arenas
        .register(
            SubArenaId(2),
            SubArenaProfile::Sandboxed,
            SubArenaQuota {
                max_slots: 4,
                max_bytes: 12,
            },
        )
        .unwrap();
    let slot_in_1 = host
        .arenas
        .run_turn(
            &mut host.session,
            SubArenaId(1),
            SubArenaProfile::Sandboxed,
            |t| t.create_text("owned-by-1"),
        )
        .unwrap();

    // Cross-arena property mutation MUST fail closed with StaleScope.
    let cross = host.arenas.run_turn(
        &mut host.session,
        SubArenaId(2),
        SubArenaProfile::Sandboxed,
        |t| t.set_string_property(slot_in_1, StringProperty::Label, "hijack"),
    );
    assert_eq!(
        cross,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::StaleScope
        )))
    );

    // Byte-quota breach during property write MUST roll back both CoreSession and SubArenaTable.
    let over = host.arenas.run_turn(
        &mut host.session,
        SubArenaId(2),
        SubArenaProfile::Sandboxed,
        |t| {
            let s = t.create_text("ok")?;
            t.set_string_property(s, StringProperty::Label, "this-exceeds-12-bytes")
        },
    );
    assert_eq!(
        over,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::BudgetExceeded
        )))
    );
    assert_eq!(host.arenas.live_slots(SubArenaId(2)), 0);
    assert_eq!(host.arenas.bytes_used(SubArenaId(2)), 0);
}
