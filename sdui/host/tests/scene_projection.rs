//! Standalone client-only `exact-sdui-host` tests (zero `exact-sdui-server` dependency, `P9`).
//! Verifies real `CoreSession` `TextNode` projection (`SemanticTag`, `Id`, `Label`, `Value`,
//! `Placeholder`, `Role`), live reactive cell updates, `X3RS` island projection, C-ABI
//! `exact_sdui_copy_projected_scene_json`, and W1 seeded cross-arena/quota refusals.

use exact_core::scene_delta::StringProperty;
use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota};
use exact_core::{CoreFault, CoreVerdict, RefusalCause};
use exact_sdui_host::ffi::{
    exact_sdui_copy_arena_projected_scene_json, exact_sdui_deliver_x3rs_stream,
    exact_sdui_host_create, exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget,
    exact_sdui_register_action, exact_sdui_set_quarantine_path, exact_sdui_widget_set_bool_cell,
    exact_sdui_widget_set_string_cell, SDUI_ERR_BUDGET_EXCEEDED, SDUI_ERR_BUFFER_TOO_SMALL,
    SDUI_ERR_QUARANTINED, SDUI_OK,
};
use exact_sdui_host::scene_project::commit_projected_scene;
use exact_sdui_host::{
    RemoteRegion, WidgetHost, WidgetRegion, WidgetRenderState, ROLE_BUTTON, ROLE_IMG, ROLE_REGION,
    ROLE_SLIDER, ROLE_TEXT,
};
use exact_sdui_wire::{
    compute_skeleton_id, encode_frame, encode_stream, encode_stream_frame, BinaryOp, CalcDef,
    CellDef, FormulaExpr, Frame, NodeAction, NodeAttr, NodeKind, NumFmt, Profile, ScalarValue,
    SeriesDef, StylePreset, StylePresetTable, WireError, WireNode,
};
use std::collections::BTreeMap;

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

#[test]
fn seeded_per_arena_projection_node_idx_slot_stability_and_register_propagation() {
    // 1. Registering SubArenaId::HOST must fail closed instead of being swallowed.
    let mut host = WidgetHost::new(7010);
    let err = commit_projected_scene(
        &mut host.session,
        &mut host.arenas,
        SubArenaId::HOST,
        SubArenaProfile::Sandboxed,
        SubArenaQuota::SANDBOXED_DEFAULT,
        1,
        1,
        &BTreeMap::new(),
        None,
        Vec::new(),
    );
    assert_eq!(err, Err(WireError::BudgetExceeded));

    // Profile mismatch on an existing arena must fail closed with ProfileMismatch.
    commit_projected_scene(
        &mut host.session,
        &mut host.arenas,
        SubArenaId(9),
        SubArenaProfile::FirstParty,
        SubArenaQuota::FIRST_PARTY_DEFAULT,
        1,
        1,
        &BTreeMap::new(),
        None,
        Vec::new(),
    )
    .unwrap();
    let cross_profile = commit_projected_scene(
        &mut host.session,
        &mut host.arenas,
        SubArenaId(9),
        SubArenaProfile::Sandboxed,
        SubArenaQuota::SANDBOXED_DEFAULT,
        1,
        2,
        &BTreeMap::new(),
        None,
        Vec::new(),
    );
    assert_eq!(cross_profile, Err(WireError::ProfileMismatch));

    // 2. Conditional `when` toggle preserves surviving sibling node's CoreSession SlotId!
    let mut presets = StylePresetTable::new();
    let card_style = presets
        .intern(StylePreset {
            surface: StylePreset::surface_from_name("card").unwrap(),
            tone: StylePreset::tone_from_name("accent").unwrap(),
            emphasis: StylePreset::emphasis_from_name("strong").unwrap(),
            padding: StylePreset::spacing_from_name("md").unwrap(),
            gap: StylePreset::spacing_from_name("sm").unwrap(),
            align: StylePreset::align_from_name("start").unwrap(),
        })
        .unwrap();
    let cond_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: compute_skeleton_id(b"cond-widget"),
            version: 1,
            cells: vec![
                CellDef {
                    name: "show".into(),
                    init: ScalarValue::Bool(true),
                },
                CellDef {
                    name: "note".into(),
                    init: ScalarValue::Str("alpha".into()),
                },
            ],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Switch,
                    template_id: 0,
                    style_rule: card_style,
                    attrs: vec![
                        NodeAttr::BindingCell(0),
                        NodeAttr::TextSink {
                            sink: 1,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Show Banner".into())),
                        },
                    ],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Text,
                    template_id: 0,
                    style_rule: 0,
                    attrs: vec![
                        NodeAttr::Visibility(FormulaExpr::Cell(0)),
                        NodeAttr::TextSink {
                            sink: 0,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Banner".into())),
                        },
                    ],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Input,
                    template_id: 0,
                    style_rule: 0,
                    attrs: vec![
                        NodeAttr::BindingCell(1),
                        NodeAttr::TextSink {
                            sink: 1,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Note".into())),
                        },
                    ],
                    action: NodeAction::None,
                },
            ],
            style_ir: presets.encode(),
        },
    );
    let mut region = WidgetRegion::new(SubArenaId(10), 1, 0x1010, "Fallback");
    let first = region
        .mount_skeleton_frame(&mut host, &cond_frame, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    assert_eq!(first.projected.profile, "sandboxed");
    assert_eq!(first.projected.nodes.len(), 3);
    assert_eq!(first.projected.nodes[0].bool_value, Some(true));
    assert_eq!(first.projected.nodes[0].style, presets.get_word(card_style));
    let surviving_input_slot = first.projected.nodes[2].slot_id;

    // Hide node 1 -> node 2 MUST keep its exact SlotId!
    let hidden = region.set_bool_cell(&mut host, 0, false).unwrap();
    assert_eq!(hidden.projected.nodes.len(), 2);
    assert_eq!(hidden.projected.nodes[1].node_idx, 2);
    assert_eq!(hidden.projected.nodes[1].slot_id, surviving_input_slot);
    assert_eq!(hidden.projected.nodes[0].bool_value, Some(false));

    // Re-show node 1 -> node 2 STILL keeps its exact SlotId!
    let shown = region.set_bool_cell(&mut host, 0, true).unwrap();
    assert_eq!(shown.projected.nodes.len(), 3);
    assert_eq!(shown.projected.nodes[2].slot_id, surviving_input_slot);

    // 3. Per-arena C-ABI projection: two concurrent arenas must never clobber each other!
    let digest = 0xCAFE_BABEu64;
    let ffi_host = exact_sdui_host_create(7011, digest, 844.0);
    assert!(!ffi_host.is_null());
    unsafe {
        assert_eq!(
            exact_sdui_register_action(ffi_host, b"ping".as_ptr(), 4),
            SDUI_OK
        );
        // Arena 10: Sandboxed widget with bool + string cells + SPT1 style.
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                ffi_host,
                10,
                1,
                0x11,
                cond_frame.as_ptr(),
                cond_frame.len(),
                b"fb".as_ptr(),
                2,
            ),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_widget_set_bool_cell(ffi_host, 10, 0, false),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_widget_set_string_cell(ffi_host, 10, 1, b"updated".as_ptr(), 7),
            SDUI_OK
        );
        // Oversized > 1024 B string cell must fail closed.
        let giant = vec![b'x'; 1_025];
        assert_eq!(
            exact_sdui_widget_set_string_cell(ffi_host, 10, 1, giant.as_ptr(), giant.len()),
            SDUI_ERR_BUDGET_EXCEEDED
        );

        // Arena 20: FirstParty X3RS length-prefixed stream.
        let skel_id = compute_skeleton_id(b"remote-20");
        let init = encode_frame(
            Profile::FirstParty,
            &Frame::Init {
                id: "s".into(),
                title: "S".into(),
                envelope_digest: digest,
            },
        );
        let skel = encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id: skel_id,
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
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Initial".into())),
                    }],
                    action: NodeAction::None,
                }],
                style_ir: vec![],
            },
        );
        let delta = encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: skel_id,
                seq: 1,
                patches: vec![(0, ScalarValue::Str("Streamed!".into()))],
            },
        );
        let done = encode_frame(
            Profile::FirstParty,
            &Frame::Done {
                skeleton_id: skel_id,
            },
        );
        let stream = encode_stream([
            init.as_slice(),
            skel.as_slice(),
            delta.as_slice(),
            done.as_slice(),
        ]);
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(ffi_host, 20, 1, stream.as_ptr(), stream.len()),
            SDUI_OK
        );

        // Read BOTH arenas independently via exact_sdui_copy_arena_projected_scene_json.
        let read_arena = |arena_id: u32| -> serde_json::Value {
            let mut len = 0usize;
            assert_eq!(
                exact_sdui_copy_arena_projected_scene_json(
                    ffi_host,
                    arena_id,
                    std::ptr::null_mut(),
                    0,
                    &mut len,
                ),
                SDUI_ERR_BUFFER_TOO_SMALL
            );
            let mut buf = vec![0u8; len];
            let mut written = 0usize;
            assert_eq!(
                exact_sdui_copy_arena_projected_scene_json(
                    ffi_host,
                    arena_id,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                ),
                SDUI_OK
            );
            serde_json::from_slice(&buf[..written]).unwrap()
        };

        let s10 = read_arena(10);
        let s20 = read_arena(20);
        assert_eq!(s10["arenaId"], 10);
        assert_eq!(s10["profile"], "sandboxed");
        assert_eq!(s10["nodes"][0]["boolValue"], false);
        assert_eq!(s10["nodes"][1]["value"], "updated");
        assert_eq!(s20["arenaId"], 20);
        assert_eq!(s20["profile"], "first_party");
        assert_eq!(s20["nodes"][0]["text"], "Streamed!");

        // Also check chartIndex + numberValue on mortgage widget mounted in arena 30.
        let mortgage = build_hand_encoded_x3wd_mortgage();
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                ffi_host,
                30,
                2,
                0x30,
                mortgage.as_ptr(),
                mortgage.len(),
                b"fb".as_ptr(),
                2,
            ),
            SDUI_OK
        );
        let s30 = read_arena(30);
        assert_eq!(s30["nodes"][0]["numberValue"], 400_000.0);
        assert_eq!(s30["nodes"][2]["chartIndex"], 0);

        exact_sdui_host_destroy(ffi_host);
    }
}

#[test]
fn seeded_remote_region_digest_version_slot_bounds_and_atomic_keep_restore() {
    let digest = 0x55AA_1234u64;
    let mut host = WidgetHost::new(7020);
    let mut remote = RemoteRegion::new(
        SubArenaId(25),
        digest,
        ["Editor".to_string()],
        ["save".to_string()],
    )
    .with_canonical_url("https://app.example/notes");

    let skel1_id = compute_skeleton_id(b"s1");
    let skel2_id = compute_skeleton_id(b"s2");

    // 1. SlotDelta or Done before Skeleton MUST fail with InvalidTag.
    let early_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: skel1_id,
            seq: 1,
            patches: vec![],
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 1, &early_delta),
        Err(WireError::InvalidTag)
    );
    let early_done = encode_frame(
        Profile::FirstParty,
        &Frame::Done {
            skeleton_id: skel1_id,
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 1, &early_done),
        Err(WireError::InvalidTag)
    );

    // 2. Init with mismatched envelope_digest poisons that stream_id.
    let bad_init = encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "notes".into(),
            title: "Notes".into(),
            envelope_digest: digest ^ 1,
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 1, &bad_init),
        Err(WireError::ProfileMismatch)
    );
    let skel_v2 = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: skel1_id,
            version: 2,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Text,
                    template_id: 0,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Old Title".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Button,
                    template_id: 0,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Save".into())),
                    }],
                    action: NodeAction::ServerAction {
                        action_name: "save".into(),
                        envelope_digest: digest,
                    },
                },
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::ComponentIsland,
                    template_id: 0,
                    style_rule: 0,
                    attrs: vec![NodeAttr::IslandRef {
                        component_id: "Editor".into(),
                        slot_name: "main".into(),
                        fallback_node: None,
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    );
    // Stream 1 stays poisoned even for valid frames.
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 1, &skel_v2),
        Err(WireError::ProfileMismatch)
    );

    // Stream 2 with matching Init + Skeleton(v2) mounts cleanly.
    let good_init = encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "notes".into(),
            title: "Notes".into(),
            envelope_digest: digest,
        },
    );
    remote
        .deliver_frame(&mut host.session, &mut host.arenas, 2, &good_init)
        .unwrap();
    remote
        .deliver_frame(&mut host.session, &mut host.arenas, 2, &skel_v2)
        .unwrap();

    // 3. Regressive Skeleton(version=1) for same skeleton_id MUST fail.
    let skel_v1 = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: skel1_id,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![],
            style_ir: vec![],
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 2, &skel_v1),
        Err(WireError::InvalidTag)
    );

    // 4. Out-of-bounds slot_idx and non-patchable ComponentIsland slot_idx fail closed.
    let oob_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: skel1_id,
            seq: 1,
            patches: vec![(99, ScalarValue::Str("bad".into()))],
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 2, &oob_delta),
        Err(WireError::InvalidTag)
    );
    let island_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: skel1_id,
            seq: 1,
            patches: vec![(2, ScalarValue::Str("hijack".into()))],
        },
    );
    assert_eq!(
        remote.deliver_frame(&mut host.session, &mut host.arenas, 2, &island_delta),
        Err(WireError::InvalidTag)
    );

    // Valid SlotDelta patches Text (0) and Button label (1) uniformly.
    let good_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: skel1_id,
            seq: 5,
            patches: vec![
                (0, ScalarValue::Str("New Title".into())),
                (1, ScalarValue::Str("Saved!".into())),
            ],
        },
    );
    let texts = remote
        .deliver_frame(&mut host.session, &mut host.arenas, 2, &good_delta)
        .unwrap();
    assert!(texts.contains(&"New Title".to_string()));
    assert!(texts.contains(&"Saved!".to_string()));

    // 5. KeepSnapshot digest/url verification + single-turn atomic restore.
    let mut bad_snap = remote.save_keep_snapshot();
    bad_snap.envelope_digest ^= 0xFF;
    let mut cold_host = WidgetHost::new(7021);
    let mut cold_remote = RemoteRegion::new(SubArenaId(26), digest, [], [])
        .with_canonical_url("https://app.example/notes");
    assert_eq!(
        cold_remote.restore_keep_snapshot(&mut cold_host.session, &mut cold_host.arenas, &bad_snap),
        Err(WireError::ProfileMismatch)
    );
    assert!(!cold_remote.has_skeleton);

    let good_snap = remote.save_keep_snapshot();
    let restored = cold_remote
        .restore_keep_snapshot(&mut cold_host.session, &mut cold_host.arenas, &good_snap)
        .unwrap();
    assert!(restored.contains(&"New Title".to_string()));
    assert!(restored.contains(&"Saved!".to_string()));
    // Single atomic CoreSession turn -> epoch is exactly 1 (not 2!).
    assert_eq!(cold_host.session.take_revision().unwrap().epoch, 1);

    // 6. Switching to a new skeleton_id atomically clears slot_values and resets last_seq = 0.
    let new_skel = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: skel2_id,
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
                attrs: vec![NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Lit(ScalarValue::Str("Screen 2".into())),
                }],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    let s2_texts = remote
        .deliver_frame(&mut host.session, &mut host.arenas, 2, &new_skel)
        .unwrap();
    assert_eq!(s2_texts, vec!["Screen 2".to_string()]);
    assert!(remote.slot_values.is_empty());
    assert_eq!(remote.last_seq, 0);
    // seq = 1 is accepted cleanly after skeleton switch!
    let s2_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: skel2_id,
            seq: 1,
            patches: vec![(0, ScalarValue::Str("Screen 2 Live".into()))],
        },
    );
    let s2_live = remote
        .deliver_frame(&mut host.session, &mut host.arenas, 2, &s2_delta)
        .unwrap();
    assert_eq!(s2_live, vec!["Screen 2 Live".to_string()]);
}

#[test]
fn seeded_prj1_binary_projection_delta_and_refusals_hold() {
    use exact_sdui_host::ffi::{
        exact_sdui_copy_arena_projected_scene_bin, exact_sdui_copy_arena_projected_scene_json,
        exact_sdui_host_create, exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget,
        exact_sdui_widget_set_number_cell, SDUI_OK,
    };
    use exact_sdui_host::scene_project::{
        ProjectedScene, PRJ1_KIND_DELTA, PRJ1_KIND_FULL, PRJ1_MAGIC,
    };

    // Build a 12-node sandboxed widget where dragging cell 0 updates only 2 nodes.
    let mut nodes = vec![WireNode {
        parent: u16::MAX,
        kind: NodeKind::Column,
        template_id: 0,
        style_rule: 0,
        attrs: vec![],
        action: NodeAction::None,
    }];
    nodes.push(WireNode {
        parent: 0,
        kind: NodeKind::Slider,
        template_id: 0,
        style_rule: 0,
        attrs: vec![
            NodeAttr::BindingCell(0),
            NodeAttr::NumericProp {
                prop: 0,
                value: 0.0,
            },
            NodeAttr::NumericProp {
                prop: 1,
                value: 100.0,
            },
            NodeAttr::NumericProp {
                prop: 2,
                value: 1.0,
            },
            NodeAttr::TextSink {
                sink: 1,
                expr: FormulaExpr::Lit(ScalarValue::Str("Amount".into())),
            },
        ],
        action: NodeAction::None,
    });
    nodes.push(WireNode {
        parent: 0,
        kind: NodeKind::Kpi,
        template_id: 0,
        style_rule: 0,
        attrs: vec![
            NodeAttr::TextSink {
                sink: 1,
                expr: FormulaExpr::Lit(ScalarValue::Str("Doubled".into())),
            },
            NodeAttr::TextSink {
                sink: 2,
                expr: FormulaExpr::Calc(0),
            },
        ],
        action: NodeAction::None,
    });
    for i in 0..9 {
        nodes.push(WireNode {
            parent: 0,
            kind: NodeKind::Text,
            template_id: 0,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 0,
                expr: FormulaExpr::Lit(ScalarValue::Str(format!("Static row #{i} description"))),
            }],
            action: NodeAction::None,
        });
    }
    let skel_id = compute_skeleton_id(b"prj1-delta-test-v1");
    let frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: skel_id,
            version: 1,
            cells: vec![CellDef {
                name: "amount".into(),
                init: ScalarValue::Number(25.0),
            }],
            tables: vec![],
            calcs: vec![CalcDef {
                name: "doubled".into(),
                expr: FormulaExpr::Binary(
                    BinaryOp::Mul,
                    Box::new(FormulaExpr::Cell(0)),
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(2.0))),
                ),
            }],
            series: vec![],
            nodes,
            style_ir: vec![],
        },
    );

    unsafe {
        let host = exact_sdui_host_create(9001, 0, 800.0);
        let fb = b"fallback";
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                7,
                1,
                0xABCD,
                frame.as_ptr(),
                frame.len(),
                fb.as_ptr(),
                fb.len()
            ),
            SDUI_OK
        );

        let mut json_buf = vec![0u8; 32_768];
        let mut json_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_json(
                host,
                7,
                json_buf.as_mut_ptr(),
                json_buf.len(),
                &mut json_len
            ),
            SDUI_OK
        );

        // Initial PRJ1 Full fetch (since_revision = 0).
        let mut bin_buf = vec![0u8; 32_768];
        let mut bin_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                7,
                0,
                bin_buf.as_mut_ptr(),
                bin_buf.len(),
                &mut bin_len
            ),
            SDUI_OK
        );
        let full_bytes = &bin_buf[..bin_len];
        assert_eq!(&full_bytes[0..4], &PRJ1_MAGIC);
        assert_eq!(full_bytes[5], PRJ1_KIND_FULL);
        assert!(
            full_bytes.len() < json_len,
            "PRJ1 Full ({}) should be smaller than JSON ({json_len})",
            full_bytes.len()
        );
        let (is_delta, full_scene) = ProjectedScene::from_prj1_bytes(full_bytes).unwrap();
        assert!(!is_delta);
        assert_eq!(full_scene.arena_id, SubArenaId(7));
        assert_eq!(full_scene.profile, "sandboxed");
        assert_eq!(full_scene.nodes.len(), 12);
        let rev1 = full_scene.revision;

        // Same revision returns empty 0-node PRJ1 Delta (25-byte header only).
        let mut noop_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                7,
                rev1,
                bin_buf.as_mut_ptr(),
                bin_buf.len(),
                &mut noop_len
            ),
            SDUI_OK
        );
        assert_eq!(noop_len, 25);
        let (is_noop_delta, noop_scene) =
            ProjectedScene::from_prj1_bytes(&bin_buf[..noop_len]).unwrap();
        assert!(is_noop_delta);
        assert!(noop_scene.nodes.is_empty());

        // Mutate cell 0 -> PRJ1 Delta contains ONLY the 2 changed nodes (slider + KPI), not the 9 static rows!
        assert_eq!(exact_sdui_widget_set_number_cell(host, 7, 0, 42.0), SDUI_OK);
        let mut delta_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                7,
                rev1,
                bin_buf.as_mut_ptr(),
                bin_buf.len(),
                &mut delta_len
            ),
            SDUI_OK
        );
        let delta_bytes = &bin_buf[..delta_len];
        assert_eq!(delta_bytes[5], PRJ1_KIND_DELTA);
        assert!(
            delta_bytes.len() * 4 < json_len,
            "PRJ1 Delta ({}) should be <25% of JSON ({json_len})",
            delta_bytes.len()
        );
        let (is_delta2, delta_scene) = ProjectedScene::from_prj1_bytes(delta_bytes).unwrap();
        assert!(is_delta2);
        assert_eq!(delta_scene.nodes.len(), 2);
        assert_eq!(delta_scene.nodes[0].node_idx, 1);
        assert_eq!(delta_scene.nodes[0].number_value, Some(42.0));
        assert_eq!(delta_scene.nodes[1].node_idx, 2);
        assert_eq!(delta_scene.nodes[1].value.as_deref(), Some("84"));

        // Seeded refusals: bad magic, truncated buffer, node budget overflow, sandboxed privileged construct.
        let mut bad_magic = delta_bytes.to_vec();
        bad_magic[0] = b'X';
        assert_eq!(
            ProjectedScene::from_prj1_bytes(&bad_magic),
            Err(WireError::InvalidTag)
        );
        assert_eq!(
            ProjectedScene::from_prj1_bytes(&delta_bytes[..12]),
            Err(WireError::Truncated)
        );
        let mut too_many = delta_bytes.to_vec();
        too_many[23..25].copy_from_slice(&513u16.to_le_bytes());
        assert_eq!(
            ProjectedScene::from_prj1_bytes(&too_many),
            Err(WireError::BudgetExceeded)
        );
        // Seeded profile mismatch: sandboxed PRJ1 carrying ComponentIsland tag (128).
        let mut priv_node = delta_bytes.to_vec();
        priv_node[25 + 8] = NodeKind::ComponentIsland as u8;
        assert_eq!(
            ProjectedScene::from_prj1_bytes(&priv_node),
            Err(WireError::ProfileMismatch)
        );

        exact_sdui_host_destroy(host);
    }
}

#[test]
fn seeded_widget_quarantine_persists_across_independent_hosts_and_clears_after_bless() {
    let dir =
        std::env::temp_dir().join(format!("exact-sdui-quarantine-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ledger_path = dir.join("widget_quarantine.bin");

    let valid_frame = build_hand_encoded_x3wd_mortgage();
    let corrupt_frame = b"not-valid-x3wd-bytes";
    let msg_id = 9001u64;
    let widget_hash = 0xDEAD_BEEF_7701u64;

    // Restart 1: mount persists attempt #1, then host exits without acknowledging.
    {
        let mut host1 = WidgetHost::with_quarantine_path(1, &ledger_path);
        let mut w1 = WidgetRegion::new(SubArenaId(1), msg_id, widget_hash, "Static fallback");
        w1.mount_skeleton_frame(&mut host1, &valid_frame, SubArenaQuota::SANDBOXED_DEFAULT)
            .unwrap();
        assert!(matches!(w1.state, WidgetRenderState::Mounted { .. }));
    }

    // Restart 2: independent host observes attempt #1, persists attempt #2, exits unblessed.
    {
        let mut host2 = WidgetHost::with_quarantine_path(2, &ledger_path);
        assert!(!host2.arenas.is_quarantined(msg_id, widget_hash));
        let mut w2 = WidgetRegion::new(SubArenaId(1), msg_id, widget_hash, "Static fallback");
        w2.mount_skeleton_frame(&mut host2, &valid_frame, SubArenaQuota::SANDBOXED_DEFAULT)
            .unwrap();
        assert!(matches!(w2.state, WidgetRenderState::Mounted { .. }));
    }

    // Restart 3: third independent host chooses static fallback BEFORE decoding the frame.
    {
        let mut host3 = WidgetHost::with_quarantine_path(3, &ledger_path);
        assert!(host3.arenas.is_quarantined(msg_id, widget_hash));
        let mut w3 = WidgetRegion::new(SubArenaId(1), msg_id, widget_hash, "Static fallback");
        let out = w3
            .mount_skeleton_frame(&mut host3, corrupt_frame, SubArenaQuota::SANDBOXED_DEFAULT)
            .expect("quarantined widget must return fallback before decoding bytes");
        assert_eq!(out.rendered_texts, vec!["Static fallback"]);
        assert!(matches!(
            w3.state,
            WidgetRenderState::FallbackQuarantined { .. }
        ));
    }

    // FFI host configured with the same ledger path also refuses before decoding.
    unsafe {
        let ffi_host = exact_sdui_host_create(4, 0, 800.0);
        assert!(!ffi_host.is_null());
        let path_str = ledger_path.to_str().unwrap();
        assert_eq!(
            exact_sdui_set_quarantine_path(ffi_host, path_str.as_ptr(), path_str.len()),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                ffi_host,
                1,
                msg_id,
                widget_hash,
                corrupt_frame.as_ptr(),
                corrupt_frame.len(),
                b"Static fallback".as_ptr(),
                15,
            ),
            SDUI_ERR_QUARANTINED
        );
        exact_sdui_host_destroy(ffi_host);
    }

    // Healthy widget: acknowledged + blessed boots clear persisted attempts across restarts.
    let healthy_msg = 9002u64;
    let healthy_hash = 0xCAFE_7702u64;
    for session_id in 10..14u64 {
        let mut host = WidgetHost::with_quarantine_path(session_id, &ledger_path);
        let mut w = WidgetRegion::new(SubArenaId(2), healthy_msg, healthy_hash, "Fallback");
        w.mount_skeleton_frame(&mut host, &valid_frame, SubArenaQuota::SANDBOXED_DEFAULT)
            .unwrap();
        assert!(matches!(w.state, WidgetRenderState::Mounted { .. }));
        host.acknowledge_and_bless(healthy_msg, healthy_hash);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn seeded_stream_cancel_allows_consecutive_reconnect_and_preserves_newer_cold_sync() {
    let digest = 0x1222_FACE_CAFEu64;
    let build_screen = |skel_id: u64, label: &str| -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let init = encode_stream_frame(&encode_frame(
            Profile::FirstParty,
            &Frame::Init {
                id: "stream-cancel".into(),
                title: "Stream Cancel".into(),
                envelope_digest: digest,
            },
        ));
        let skel = encode_stream_frame(&encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id: skel_id,
                version: 1,
                cells: vec![],
                tables: vec![],
                calcs: vec![],
                series: vec![],
                nodes: vec![
                    WireNode {
                        parent: u16::MAX,
                        kind: NodeKind::Column,
                        template_id: 1,
                        style_rule: 0,
                        attrs: vec![],
                        action: NodeAction::None,
                    },
                    WireNode {
                        parent: 0,
                        kind: NodeKind::Text,
                        template_id: 2,
                        style_rule: 0,
                        attrs: vec![NodeAttr::TextSink {
                            sink: 0,
                            expr: FormulaExpr::Lit(ScalarValue::Str(label.into())),
                        }],
                        action: NodeAction::None,
                    },
                ],
                style_ir: vec![],
            },
        ));
        let done = encode_stream_frame(&encode_frame(
            Profile::FirstParty,
            &Frame::Done {
                skeleton_id: skel_id,
            },
        ));
        (init, skel, done)
    };

    let mut host = WidgetHost::new(1222_500);
    let mut remote = RemoteRegion::new(SubArenaId(50), digest, [], []);

    // 1. Consecutive reconnect after cancelling stream 1 admits stream 2 and rejects <= 1.
    remote.begin_push_connection(1, 1).unwrap();
    let (init1, skel1, done1) = build_screen(100, "v1");
    let stream1_bytes: Vec<u8> = [init1, skel1, done1].concat();
    let (applied1, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 1, &stream1_bytes)
        .unwrap();
    assert_eq!(applied1, 1);
    assert_eq!(remote.visible_texts(), vec!["v1"]);

    remote.cancel_stream(1);
    assert_eq!(
        remote.begin_push_connection(1, 1),
        Err(WireError::InvalidTag),
        "cancelled stream ID 1 must remain rejected"
    );
    remote
        .begin_push_connection(2, 2)
        .expect("consecutive reconnect ID 2 must succeed after cancel_stream(1)");

    // 2. Late stale cancel_stream(1) between stream 2's staged cold-sync Skeleton and Done
    // does not erase stream 2's staged snapshot.
    let (init2, skel2, done2) = build_screen(200, "v2-fresh");
    let partial2: Vec<u8> = [init2, skel2].concat();
    let (applied_stage, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 2, &partial2)
        .unwrap();
    assert_eq!(applied_stage, 0);
    assert_eq!(remote.visible_texts(), vec!["v1"]);

    remote.cancel_stream(1);

    let (applied_done, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 2, &done2)
        .expect("stale cancel_stream(1) must not discard stream 2's staged cold sync");
    assert_eq!(applied_done, 1);
    assert_eq!(remote.visible_texts(), vec!["v2-fresh"]);
    assert_eq!(remote.resume_cursor(), (true, 2, 200, 0));

    // 3. Cancelling active stream 3 discards its staged cold sync and drops its late frames,
    // while consecutive stream 4 is accepted.
    remote.begin_push_connection(3, 3).unwrap();
    let (init3, skel3, done3) = build_screen(300, "v3-cancelled");
    let partial3: Vec<u8> = [init3, skel3].concat();
    remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 3, &partial3)
        .unwrap();
    remote.cancel_stream(3);
    let (applied_late3, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 3, &done3)
        .unwrap();
    assert_eq!(applied_late3, 0);
    assert_eq!(remote.visible_texts(), vec!["v2-fresh"]);

    remote
        .begin_push_connection(4, 4)
        .expect("consecutive reconnect ID 4 must succeed after cancel_stream(3)");
}

#[test]
fn seeded_prj1_truncates_utf8_on_char_boundary_and_sdv1_rejects_huge_vec_len() {
    use exact_core::SlotId;
    use exact_sdui_host::{
        decode_sdv1, ProjectedAction, ProjectedNode, ProjectedScene, SDV1_MAGIC,
    };

    // Place a 2-byte UTF-8 character straddling byte offset 65,535.
    let mut text = "a".repeat(65_534);
    text.push('é');
    text.push_str("tail");
    let scene = ProjectedScene {
        arena_id: SubArenaId(1),
        profile: "sandboxed",
        skeleton_id: 1,
        revision: 1,
        nodes: vec![ProjectedNode {
            node_idx: 0,
            parent_idx: None,
            slot_id: SlotId {
                slot: 1,
                generation: 0,
            },
            kind: NodeKind::Text,
            semantic_tag: "text",
            style: 0,
            text,
            label: None,
            value: None,
            number_value: None,
            bool_value: None,
            placeholder: None,
            aria_label: None,
            bound_cell: None,
            min: None,
            max: None,
            step: None,
            action: ProjectedAction::None,
            island: None,
            chart: None,
            chart_index: None,
        }],
    };
    let bin = scene.to_prj1_bytes(None, 0).expect("encode PRJ1");
    let (is_delta, decoded) = ProjectedScene::from_prj1_bytes(&bin)
        .expect("PRJ1 must preserve valid UTF-8 on truncation");
    assert!(!is_delta);
    assert_eq!(decoded.nodes[0].text.len(), 65_534);

    // Crafted SDV1 header with vec_len = u32::MAX must return Truncated without overflowing.
    let mut bad = Vec::new();
    bad.extend_from_slice(&SDV1_MAGIC);
    bad.extend_from_slice(&100.0f32.to_le_bytes());
    bad.extend_from_slice(&100.0f32.to_le_bytes());
    bad.extend_from_slice(&u32::MAX.to_le_bytes());
    bad.extend_from_slice(&[0u8; 4]);
    assert_eq!(decode_sdv1(&bad), Err(WireError::Truncated));
}
