//! Behavioral conformance and hardening tests for `LLP 1222.000` & `LLP 1222.001` (Layer 3).

use exact_core::sub_arena::{SubArenaId, SubArenaQuota};
use exact_sdui_host::ffi::{
    exact_sdui_copy_arena_projected_scene_bin, exact_sdui_copy_arena_projected_scene_json,
    exact_sdui_deliver_x3rs_frame, exact_sdui_deliver_x3rs_stream, exact_sdui_host_create,
    exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget, exact_sdui_register_action,
    exact_sdui_remote_invoke_server_action, exact_sdui_remote_push_begin,
    exact_sdui_remote_push_feed, exact_sdui_remote_resume_cursor, exact_sdui_unmount_arena,
    exact_sdui_widget_lower_chart, exact_sdui_widget_press_node, exact_sdui_widget_set_bool_cell,
    exact_sdui_widget_set_number_cell, exact_sdui_widget_set_string_cell,
    exact_sdui_widget_take_event, SDUI_ERR_BUFFER_TOO_SMALL, SDUI_ERR_INVALID_DATA,
    SDUI_ERR_PROFILE_MISMATCH, SDUI_ERR_QUARANTINED, SDUI_OK,
};
use exact_sdui_host::{ProjectedNode, ProjectedScene, RemoteRegion, WidgetHost, WidgetRegion};
use exact_sdui_wire::{
    decode_length_prefixed_event, encode_frame, encode_stream_frame, try_encode_frame, AssignOp,
    BinaryOp, CalcDef, CellDef, FormulaExpr, Frame, NodeAction, NodeAttr, NodeKind, NumFmt,
    Profile, ScalarValue, SeriesDef, WireError, WireNode, KEEPALIVE_PING,
};

fn build_chart_and_event_widget(skel_id: u64) -> Vec<u8> {
    let nodes = vec![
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
            kind: NodeKind::Slider,
            template_id: 2,
            style_rule: 0,
            attrs: vec![
                NodeAttr::BindingCell(0),
                NodeAttr::NumericProp {
                    prop: 0,
                    value: 1.0,
                },
                NodeAttr::NumericProp {
                    prop: 1,
                    value: 100.0,
                },
                NodeAttr::NumericProp {
                    prop: 2,
                    value: 1.0,
                },
            ],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Chart,
            template_id: 3,
            style_rule: 0,
            attrs: vec![
                NodeAttr::ChartSpec {
                    mark: 0,
                    series_idx: 0,
                },
                NodeAttr::FormatHint(NumFmt::Usd),
            ],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Text,
            template_id: 4,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 0,
                expr: FormulaExpr::Cell(1),
            }],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Button,
            template_id: 5,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 1,
                expr: FormulaExpr::Lit(ScalarValue::Str("Submit".into())),
            }],
            action: NodeAction::Local {
                assignments: vec![AssignOp {
                    target_cell: 0,
                    expr: FormulaExpr::Binary(
                        BinaryOp::Add,
                        Box::new(FormulaExpr::Cell(0)),
                        Box::new(FormulaExpr::Lit(ScalarValue::Number(1.0))),
                    ),
                }],
                emit: Some((
                    "apply_plan".into(),
                    vec![
                        ("amount".into(), FormulaExpr::Cell(0)),
                        ("note".into(), FormulaExpr::Cell(1)),
                    ],
                )),
            },
        },
    ];
    try_encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: skel_id,
            version: 1,
            cells: vec![
                CellDef {
                    name: "rate".into(),
                    init: ScalarValue::Number(10.0),
                },
                CellDef {
                    name: "note".into(),
                    init: ScalarValue::Str("init".into()),
                },
            ],
            tables: vec![],
            calcs: vec![CalcDef {
                name: "doubled".into(),
                expr: FormulaExpr::Binary(
                    BinaryOp::Mul,
                    Box::new(FormulaExpr::Cell(0)),
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(2.0))),
                ),
            }],
            series: vec![SeriesDef {
                name: "curve".into(),
                from: FormulaExpr::Lit(ScalarValue::Number(1.0)),
                to: FormulaExpr::Cell(0),
                max_points: 60,
                x_expr: FormulaExpr::LoopVar,
                y_expr: FormulaExpr::Binary(
                    BinaryOp::Mul,
                    Box::new(FormulaExpr::LoopVar),
                    Box::new(FormulaExpr::LoopVar),
                ),
            }],
            nodes,
            style_ir: vec![],
        },
    )
    .unwrap()
}

#[test]
fn seeded_10000_slider_drags_noop_and_chart_delta_invalidation_hold() {
    let widget = build_chart_and_event_widget(5001);
    let mut host = WidgetHost::new(8001);
    let mut reg = WidgetRegion::new(SubArenaId(1), 10, 10, "fallback");
    reg.mount_skeleton_frame(&mut host, &widget, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    let _ = host.acknowledge_and_bless(10, 10);

    // Drag 2 ticks to stabilize baseline bytes, then run 10,000 alternating slider drags.
    reg.set_cell(&mut host, 0, ScalarValue::Number(20.0))
        .unwrap();
    let _ = host.acknowledge_committed_revision();
    reg.set_cell(&mut host, 0, ScalarValue::Number(30.0))
        .unwrap();
    let _ = host.acknowledge_committed_revision();
    let baseline_bytes = host.arenas.bytes_used(SubArenaId(1));

    for i in 0..10_000u32 {
        let v = if i % 2 == 0 { 20.0 } else { 30.0 };
        reg.set_cell(&mut host, 0, ScalarValue::Number(v)).unwrap();
        let _ = host.acknowledge_committed_revision();
    }
    assert_eq!(host.arenas.bytes_used(SubArenaId(1)), baseline_bytes);

    // Canonical no-op emits zero revision advance and zero CoreSession wake.
    let rev_before = reg.revision;
    let out_noop = reg
        .set_cell(&mut host, 0, ScalarValue::Number(30.0))
        .unwrap();
    assert_eq!(out_noop.projected.revision, rev_before);
    assert!(host.session.take_revision().is_none());

    // Changing cell 0 (drives series 0) MUST include chart node (node_idx=2) in PRJ1 Delta
    // AND change lowered chart vector bytes!
    let prev_scene = reg.projected.clone();
    let prev_chart_wire = reg.lower_charts(340.0, 180.0).unwrap()[0].wire.clone();
    reg.set_cell(&mut host, 0, ScalarValue::Number(55.0))
        .unwrap();
    let delta_bytes = reg
        .projected
        .to_prj1_bytes(Some(&prev_scene), prev_scene.revision)
        .unwrap();
    let (is_delta, delta_scene) = ProjectedScene::from_prj1_bytes(&delta_bytes).unwrap();
    assert!(is_delta);
    assert!(
        delta_scene.nodes.iter().any(|n| n.node_idx == 2),
        "PRJ1 Delta MUST include chart node when series points change"
    );
    let next_chart_wire = reg.lower_charts(340.0, 180.0).unwrap()[0].wire.clone();
    assert_ne!(prev_chart_wire, next_chart_wire);

    // Changing unrelated cell 1 (`note`) MUST omit chart node from PRJ1 Delta!
    let prev_scene2 = reg.projected.clone();
    reg.set_string_cell(&mut host, 1, "unrelated").unwrap();
    let delta2_bytes = reg
        .projected
        .to_prj1_bytes(Some(&prev_scene2), prev_scene2.revision)
        .unwrap();
    let (is_delta2, delta2_scene) = ProjectedScene::from_prj1_bytes(&delta2_bytes).unwrap();
    assert!(is_delta2);
    assert!(
        !delta2_scene.nodes.iter().any(|n| n.node_idx == 2),
        "PRJ1 Delta must omit chart node when series points are unchanged"
    );
}

#[test]
fn seeded_atomic_commit_rollback_on_quota_and_gesture_refusal() {
    let widget = build_chart_and_event_widget(5002);
    let mut host = WidgetHost::new(8002);
    let mut reg = WidgetRegion::new(SubArenaId(2), 11, 11, "fallback");
    // Tight byte quota: allows mount + small edits, refuses 900-byte string write.
    let tight = SubArenaQuota {
        max_slots: 16,
        max_bytes: 256,
    };
    reg.mount_skeleton_frame(&mut host, &widget, tight).unwrap();
    let _ = host.acknowledge_and_bless(11, 11);

    let snap_before = reg.graph.as_ref().unwrap().snapshot();
    let rev_before = reg.revision;
    let prj_before = reg.projected.to_prj1_bytes(None, 0).unwrap();

    // Quota refusal on set_string_cell must leave graph, revision, and PRJ1 byte-identical.
    let err = reg.set_string_cell(&mut host, 1, &"z".repeat(500));
    assert_eq!(err, Err(WireError::BudgetExceeded));
    assert_eq!(reg.graph.as_ref().unwrap().snapshot(), snap_before);
    assert_eq!(reg.revision, rev_before);
    assert_eq!(reg.projected.to_prj1_bytes(None, 0).unwrap(), prj_before);

    // Non-gesture press on emitting button must refuse BEFORE applying cell assignment.
    let err_g = reg.press_node(&mut host, 4, false);
    assert_eq!(err_g, Err(WireError::ProfileMismatch));
    assert_eq!(reg.graph.as_ref().unwrap().snapshot(), snap_before);
    assert_eq!(reg.revision, rev_before);

    // Subsequent valid write succeeds cleanly!
    reg.set_string_cell(&mut host, 1, "ok").unwrap();
    assert_ne!(reg.revision, rev_before);
}

#[test]
fn seeded_prj1_profile_matched_ceilings_admit_600_first_party_and_refuse_513_sandboxed() {
    let mk_node = |i: u16| ProjectedNode {
        node_idx: i,
        parent_idx: (i > 0).then_some(0),
        slot_id: exact_core::SlotId {
            slot: u32::from(i) + 1,
            generation: 1,
        },
        kind: if i == 0 {
            NodeKind::Column
        } else {
            NodeKind::Text
        },
        semantic_tag: if i == 0 { "column" } else { "text" },
        style: 0,
        text: format!("item-{i}"),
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
        action: exact_sdui_host::ProjectedAction::None,
        island: None,
        chart: None,
        chart_index: None,
    };

    // 600-node FirstParty screen MUST encode and decode cleanly without truncation!
    let fp_scene = ProjectedScene {
        arena_id: SubArenaId(1),
        profile: "first_party",
        skeleton_id: 777,
        revision: 1,
        nodes: (0..600u16).map(mk_node).collect(),
    };
    let fp_bytes = fp_scene.to_prj1_bytes(None, 0).unwrap();
    let (is_delta, fp_decoded) = ProjectedScene::from_prj1_bytes(&fp_bytes).unwrap();
    assert!(!is_delta);
    assert_eq!(fp_decoded.nodes.len(), 600);
    assert_eq!(fp_decoded.nodes[599].text, "item-599");

    // 513-node Sandboxed scene MUST fail closed with BudgetExceeded (never truncate to 512!).
    let sb_scene = ProjectedScene {
        arena_id: SubArenaId(2),
        profile: "sandboxed",
        skeleton_id: 778,
        revision: 1,
        nodes: (0..513u16).map(mk_node).collect(),
    };
    assert_eq!(
        sb_scene.to_prj1_bytes(None, 0),
        Err(WireError::BudgetExceeded)
    );
}

#[test]
fn seeded_visibility_cascade_and_empty_string_slot_delta_hold() {
    // Hidden container hides child text and child chart in both projection and lower_charts.
    let skel = try_encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 5003,
            version: 1,
            cells: vec![CellDef {
                name: "show".into(),
                init: ScalarValue::Bool(true),
            }],
            tables: vec![],
            calcs: vec![],
            series: vec![SeriesDef {
                name: "s".into(),
                from: FormulaExpr::Lit(ScalarValue::Number(0.0)),
                to: FormulaExpr::Lit(ScalarValue::Number(4.0)),
                max_points: 5,
                x_expr: FormulaExpr::LoopVar,
                y_expr: FormulaExpr::LoopVar,
            }],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Column,
                    template_id: 1,
                    style_rule: 0,
                    attrs: vec![NodeAttr::Visibility(FormulaExpr::Cell(0))],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 2,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("child-visible".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Chart,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![NodeAttr::ChartSpec {
                        mark: 0,
                        series_idx: 0,
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    )
    .unwrap();
    let mut host = WidgetHost::new(8003);
    let mut reg = WidgetRegion::new(SubArenaId(3), 12, 12, "fb");
    reg.mount_skeleton_frame(&mut host, &skel, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    assert_eq!(reg.projected.nodes.len(), 3);
    assert_eq!(reg.lower_charts(300.0, 150.0).unwrap().len(), 1);

    // Toggle parent visibility off -> child text and chart vanish too!
    reg.set_bool_cell(&mut host, 0, false).unwrap();
    assert!(reg.projected.nodes.is_empty());
    assert!(reg.lower_charts(300.0, 150.0).unwrap().is_empty());

    // 10,000 visibility toggles with ack stay well below 8,192 slot quarantine limit.
    for i in 0..10_000u32 {
        reg.set_bool_cell(&mut host, 0, i % 2 == 0).unwrap();
        let _ = host.acknowledge_committed_revision();
    }
    assert!(host.arenas.aggregate_sandboxed_slots() <= 3);

    // Empty-string SlotDelta override clears skeleton literal instead of resurrecting it.
    let fp_skel = try_encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: 6001,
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
                        expr: FormulaExpr::Lit(ScalarValue::Str("Original".into())),
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    )
    .unwrap();
    let clear_delta = try_encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: 6001,
            seq: 1,
            patches: vec![(1, ScalarValue::Str(String::new()))],
        },
    )
    .unwrap();
    let mut remote = RemoteRegion::new(SubArenaId(4), 0x1122, [], []);
    remote
        .deliver_frame(&mut host.session, &mut host.arenas, 1, &fp_skel)
        .unwrap();
    assert_eq!(remote.projected.nodes[1].text, "Original");
    remote
        .deliver_frame(&mut host.session, &mut host.arenas, 1, &clear_delta)
        .unwrap();
    assert_eq!(remote.projected.nodes[1].text, "");
}

#[test]
fn seeded_ffi_lifecycle_remount_auth_events_and_100_push_deltas_hold() {
    let digest = 0xCAFE_BABE_1234_5678u64;
    let widget_v1 = build_chart_and_event_widget(7001);
    let widget_v2 = build_chart_and_event_widget(7002);
    let fp_skel = try_encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: 8001,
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
                        expr: FormulaExpr::Lit(ScalarValue::Str("v0".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Button,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Run".into())),
                    }],
                    action: NodeAction::ServerAction {
                        action_name: "increment".into(),
                        envelope_digest: digest,
                    },
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Button,
                    template_id: 4,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Forged".into())),
                    }],
                    action: NodeAction::ServerAction {
                        action_name: "increment".into(),
                        envelope_digest: digest ^ 1,
                    },
                },
            ],
            style_ir: vec![],
        },
    )
    .unwrap();
    let fp_init = try_encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "s".into(),
            title: "S".into(),
            envelope_digest: digest,
        },
    )
    .unwrap();
    let fp_done =
        try_encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id: 8001 }).unwrap();

    unsafe {
        let host = exact_sdui_host_create(9001, digest, 844.0);
        assert!(!host.is_null());
        assert_eq!(
            exact_sdui_register_action(host, b"increment".as_ptr(), 9),
            SDUI_OK
        );

        // 1. Mount widget on arena 10, edit cell 0 to 77, remount 100 times with same message_id:
        //    live edits survive, slots never leak (43rd remount previously died at 512 slots!),
        //    and revision strictly increases.
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                10,
                42,
                1,
                widget_v1.as_ptr(),
                widget_v1.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_widget_set_number_cell(host, 10, 0, 77.0),
            SDUI_OK
        );
        let mut prev_rev = 0u32;
        let mut buf = vec![0u8; 8192];
        for r in 0..100u64 {
            let bytes = if r % 2 == 0 { &widget_v2 } else { &widget_v1 };
            assert_eq!(
                exact_sdui_mount_x3wd_widget(
                    host,
                    10,
                    42,
                    r + 2,
                    bytes.as_ptr(),
                    bytes.len(),
                    b"fb".as_ptr(),
                    2
                ),
                SDUI_OK
            );
            let mut out_len = 0usize;
            assert_eq!(
                exact_sdui_copy_arena_projected_scene_bin(
                    host,
                    10,
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut out_len
                ),
                SDUI_OK
            );
            let (_, sc) = ProjectedScene::from_prj1_bytes(&buf[..out_len]).unwrap();
            assert!(sc.revision > prev_rev);
            prev_rev = sc.revision;
            assert_eq!(sc.nodes[1].number_value, Some(77.0));
        }

        // Different message_id remount MUST NOT inherit cell value 77 (returns to default 10).
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                10,
                999,
                200,
                widget_v1.as_ptr(),
                widget_v1.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_OK
        );
        let mut out_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                10,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len
            ),
            SDUI_OK
        );
        let (_, sc_new_msg) = ProjectedScene::from_prj1_bytes(&buf[..out_len]).unwrap();
        assert_eq!(sc_new_msg.nodes[1].number_value, Some(10.0));

        // 2. Single-shot WidgetEvent retrieval: probe with -5 without consuming, then read once.
        assert_eq!(exact_sdui_widget_press_node(host, 10, 4, true), SDUI_OK);
        let mut ev_len = 0usize;
        assert_eq!(
            exact_sdui_widget_take_event(host, 10, std::ptr::null_mut(), 0, &mut ev_len),
            SDUI_ERR_BUFFER_TOO_SMALL
        );
        assert!(ev_len > 6);
        let mut ev_buf = vec![0u8; ev_len];
        let mut ev_written = 0usize;
        assert_eq!(
            exact_sdui_widget_take_event(
                host,
                10,
                ev_buf.as_mut_ptr(),
                ev_buf.len(),
                &mut ev_written
            ),
            SDUI_OK
        );
        let (act, payload) = decode_length_prefixed_event(&ev_buf[..ev_written]).unwrap();
        assert_eq!(act, "apply_plan");
        assert_eq!(payload, r#"{"amount":11,"note":"init"}"#);
        // Second take returns OK with length 0.
        let mut ev_len2 = 99usize;
        assert_eq!(
            exact_sdui_widget_take_event(host, 10, ev_buf.as_mut_ptr(), ev_buf.len(), &mut ev_len2),
            SDUI_OK
        );
        assert_eq!(ev_len2, 0);

        // Lower chart succeeds on arena 10 before unmount.
        let mut chart_len = 0usize;
        assert_eq!(
            exact_sdui_widget_lower_chart(
                host,
                10,
                0,
                320.0,
                180.0,
                std::ptr::null_mut(),
                0,
                &mut chart_len
            ),
            SDUI_ERR_BUFFER_TOO_SMALL
        );
        assert!(chart_len > 0);
        // Unmount arena 10 cleanly (idempotent).
        assert_eq!(exact_sdui_unmount_arena(host, 10), SDUI_OK);
        assert_eq!(exact_sdui_unmount_arena(host, 10), SDUI_OK);

        // 3. Quarantined widget returns -6 on re-attempt.
        let bad_frame = b"X3WD\x01\x99";
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                11,
                777,
                777,
                bad_frame.as_ptr(),
                bad_frame.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_ERR_INVALID_DATA
        );
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                11,
                777,
                777,
                widget_v1.as_ptr(),
                widget_v1.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_ERR_QUARANTINED
        );

        // 4. FirstParty persistent push: 100 deltas in 7-byte chunks, interrupted checkpoint discard,
        //    stale stream_id refusal, cross-profile mount refusal, and authorized vs forged ServerAction!
        assert_eq!(exact_sdui_remote_push_begin(host, 20, 1, 555), SDUI_OK);
        // Stale push_begin with stream_id <= 1 refuses.
        assert_eq!(
            exact_sdui_remote_push_begin(host, 20, 1, 555),
            SDUI_ERR_INVALID_DATA
        );

        // Cold sync: Init + Skeleton + Done commits epoch 555 and skeleton 8001.
        let cold = [
            encode_stream_frame(&fp_init),
            encode_stream_frame(&fp_skel),
            encode_stream_frame(&fp_done),
        ]
        .concat();
        let mut applied = 0u32;
        let mut keepalives = 0u32;
        assert_eq!(
            exact_sdui_remote_push_feed(
                host,
                20,
                1,
                cold.as_ptr(),
                cold.len(),
                &mut applied,
                &mut keepalives
            ),
            SDUI_OK
        );
        assert_eq!((applied, keepalives), (1, 0));

        // Cross-profile sandboxed mount on FirstParty arena 20 returns -2 leaving arena 20 intact!
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                20,
                88,
                88,
                widget_v1.as_ptr(),
                widget_v1.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_ERR_PROFILE_MISMATCH
        );

        // Server action auth: node 2 (valid digest + allowed) -> OK; node 3 (forged digest) -> -2.
        let mut name_buf = [0u8; 64];
        let mut name_len = 0usize;
        let mut out_dig = 0u64;
        assert_eq!(
            exact_sdui_remote_invoke_server_action(
                host,
                20,
                2,
                name_buf.as_mut_ptr(),
                name_buf.len(),
                &mut name_len,
                &mut out_dig
            ),
            SDUI_OK
        );
        assert_eq!(&name_buf[..name_len], b"increment");
        assert_eq!(out_dig, digest);
        assert_eq!(
            exact_sdui_remote_invoke_server_action(
                host,
                20,
                3,
                name_buf.as_mut_ptr(),
                name_buf.len(),
                &mut name_len,
                &mut out_dig
            ),
            SDUI_ERR_PROFILE_MISMATCH
        );

        // 100 live push deltas split into 7-byte chunks (proves 16-delta credit fuse is GONE!).
        let mut stream = Vec::new();
        for seq in 1..=100u64 {
            let d = try_encode_frame(
                Profile::FirstParty,
                &Frame::SlotDelta {
                    skeleton_id: 8001,
                    seq,
                    patches: vec![(1, ScalarValue::Str(format!("v{seq}")))],
                },
            )
            .unwrap();
            stream.extend_from_slice(&encode_stream_frame(&d));
            if seq % 10 == 0 {
                stream.extend_from_slice(&KEEPALIVE_PING);
            }
        }
        let mut total_applied = 0u32;
        let mut total_ka = 0u32;
        for ch in stream.chunks(7) {
            let mut a = 0u32;
            let mut k = 0u32;
            assert_eq!(
                exact_sdui_remote_push_feed(host, 20, 1, ch.as_ptr(), ch.len(), &mut a, &mut k),
                SDUI_OK
            );
            total_applied += a;
            total_ka += k;
        }
        assert_eq!(total_applied, 100);
        assert_eq!(total_ka, 10);

        let mut has_skel = 0u8;
        let mut ep = 0u64;
        let mut sk = 0u64;
        let mut sq = 0u64;
        assert_eq!(
            exact_sdui_remote_resume_cursor(host, 20, &mut has_skel, &mut ep, &mut sk, &mut sq),
            SDUI_OK
        );
        assert_eq!((has_skel, ep, sk, sq), (1, 555, 8001, 100));

        // Interrupted multi-chunk checkpoint (epoch 999): send Skeleton + delta chunk 1 WITHOUT Done ->
        // committed cursor MUST remain (555, 8001, 100)!
        assert_eq!(exact_sdui_remote_push_begin(host, 20, 2, 999), SDUI_OK);
        let partial_delta = try_encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: 8001,
                seq: 199,
                patches: vec![(1, ScalarValue::Str("partial".into()))],
            },
        )
        .unwrap();
        let partial = [
            encode_stream_frame(&fp_init),
            encode_stream_frame(&fp_skel),
            encode_stream_frame(&partial_delta),
        ]
        .concat();
        let mut a = 0u32;
        let mut k = 0u32;
        assert_eq!(
            exact_sdui_remote_push_feed(
                host,
                20,
                2,
                partial.as_ptr(),
                partial.len(),
                &mut a,
                &mut k
            ),
            SDUI_OK
        );
        assert_eq!(
            a, 0,
            "interrupted cold checkpoint must not commit before Done"
        );
        assert_eq!(
            exact_sdui_remote_resume_cursor(host, 20, &mut has_skel, &mut ep, &mut sk, &mut sq),
            SDUI_OK
        );
        assert_eq!((has_skel, ep, sk, sq), (1, 555, 8001, 100));

        // Retired stream_id=1 chunks after stream 2 began are ignored without corrupting stream 2.
        let junk = [0xFFu8; 16];
        assert_eq!(
            exact_sdui_remote_push_feed(host, 20, 1, junk.as_ptr(), junk.len(), &mut a, &mut k),
            SDUI_OK
        );
        assert_eq!((a, k), (0, 0));

        // Finish stream 2 with Done -> now cursor commits atomically to (999, 8001, 199)!
        let done_framed = encode_stream_frame(&fp_done);
        assert_eq!(
            exact_sdui_remote_push_feed(
                host,
                20,
                2,
                done_framed.as_ptr(),
                done_framed.len(),
                &mut a,
                &mut k
            ),
            SDUI_OK
        );
        assert_eq!(a, 1);
        assert_eq!(
            exact_sdui_remote_resume_cursor(host, 20, &mut has_skel, &mut ep, &mut sk, &mut sq),
            SDUI_OK
        );
        assert_eq!((has_skel, ep, sk, sq), (1, 999, 8001, 199));

        // Unused symbol check: verify deliver_x3rs_frame still refuses X3WD.
        let x3wd_done = encode_frame(Profile::Sandboxed, &Frame::Done { skeleton_id: 1 });
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 20, 3, x3wd_done.as_ptr(), x3wd_done.len()),
            SDUI_ERR_PROFILE_MISMATCH
        );
        assert_eq!(exact_sdui_widget_set_bool_cell(host, 999, 0, true), -1);
        assert_eq!(
            exact_sdui_widget_set_string_cell(host, 999, 0, b"a".as_ptr(), 1),
            -1
        );

        exact_sdui_host_destroy(host);
    }
}

#[test]
fn seeded_identical_remount_blessing_full_skeleton_replace_and_atomic_stream_hold() {
    let digest = 0xCAFE_BEEF_1222u64;
    let widget_frame = build_chart_and_event_widget(10);
    let encode_stream = |frames: &[&[u8]]| -> Vec<u8> {
        frames.iter().flat_map(|f| encode_stream_frame(f)).collect()
    };

    unsafe {
        let host = exact_sdui_host_create(1222_99, digest, 844.0);
        assert!(!host.is_null());

        // 1. Remounting the EXACT SAME (message_id, widget_hash, frame) 10 consecutive times
        // in a quiet session must bless every healthy commit and NEVER trip quarantine (-6)!
        for i in 0..10 {
            let rc = exact_sdui_mount_x3wd_widget(
                host,
                2,
                1,
                0x1210,
                widget_frame.as_ptr(),
                widget_frame.len(),
                b"fallback".as_ptr(),
                8,
            );
            assert_eq!(
                rc, SDUI_OK,
                "healthy identical remount #{i} must not falsely quarantine"
            );
        }

        // 2. Event-only press emits zero revision bump; non-emitting press preserves unread event.
        let mut prj_buf = vec![0u8; 4096];
        let mut prj_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                2,
                0,
                prj_buf.as_mut_ptr(),
                prj_buf.len(),
                &mut prj_len,
            ),
            SDUI_OK
        );
        let rev_before = u32::from_le_bytes(prj_buf[6..10].try_into().unwrap());
        let event_only_widget = encode_frame(
            Profile::Sandboxed,
            &Frame::Skeleton {
                skeleton_id: 9001,
                version: 1,
                cells: vec![CellDef {
                    name: "n".into(),
                    init: ScalarValue::Number(1.0),
                }],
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
                        kind: NodeKind::Button,
                        template_id: 2,
                        style_rule: 0,
                        attrs: vec![NodeAttr::TextSink {
                            sink: 1,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Emit".into())),
                        }],
                        action: NodeAction::Local {
                            assignments: vec![],
                            emit: Some(("ping".into(), vec![("v".into(), FormulaExpr::Cell(0))])),
                        },
                    },
                    WireNode {
                        parent: 0,
                        kind: NodeKind::Button,
                        template_id: 3,
                        style_rule: 0,
                        attrs: vec![NodeAttr::TextSink {
                            sink: 1,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Noop".into())),
                        }],
                        action: NodeAction::None,
                    },
                ],
                style_ir: vec![],
            },
        );
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                3,
                77,
                0x7777,
                event_only_widget.as_ptr(),
                event_only_widget.len(),
                b"fb".as_ptr(),
                2,
            ),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                3,
                0,
                prj_buf.as_mut_ptr(),
                prj_buf.len(),
                &mut prj_len,
            ),
            SDUI_OK
        );
        let rev3_before = u32::from_le_bytes(prj_buf[6..10].try_into().unwrap());
        assert_ne!(rev_before, rev3_before);
        assert_eq!(exact_sdui_widget_press_node(host, 3, 1, true), SDUI_OK);
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                3,
                0,
                prj_buf.as_mut_ptr(),
                prj_buf.len(),
                &mut prj_len,
            ),
            SDUI_OK
        );
        assert_eq!(
            u32::from_le_bytes(prj_buf[6..10].try_into().unwrap()),
            rev3_before,
            "event-only press must not advance scene revision"
        );
        // Pressing a non-emitting button must NOT erase the unread WidgetEvent!
        assert_eq!(exact_sdui_widget_press_node(host, 3, 2, true), SDUI_OK);
        let mut ev_buf = vec![0u8; 256];
        let mut ev_len = 0usize;
        assert_eq!(
            exact_sdui_widget_take_event(host, 3, ev_buf.as_mut_ptr(), ev_buf.len(), &mut ev_len),
            SDUI_OK
        );
        assert!(
            ev_len > 0,
            "unread WidgetEvent must survive non-emitting press"
        );

        // 3. Full-skeleton finite stream replaces reverted slot values and resets last_seq;
        // bad Done fails atomically leaving prior committed projection untouched.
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
                skeleton_id: 5001,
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
                            expr: FormulaExpr::Lit(ScalarValue::Str("DefaultA".into())),
                        }],
                        action: NodeAction::None,
                    },
                ],
                style_ir: vec![],
            },
        );
        let d_custom = encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: 5001,
                seq: 5,
                patches: vec![(1, ScalarValue::Str("CustomA".into()))],
            },
        );
        let done_ok = encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id: 5001 });
        let stream1 = encode_stream(&[&init, &skel, &d_custom, &done_ok]);
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(host, 10, 1, stream1.as_ptr(), stream1.len()),
            SDUI_OK
        );
        // Empty-patch higher seq must advance cursor with zero revision bump!
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                10,
                0,
                prj_buf.as_mut_ptr(),
                prj_buf.len(),
                &mut prj_len,
            ),
            SDUI_OK
        );
        let rev10_before = u32::from_le_bytes(prj_buf[6..10].try_into().unwrap());
        let d_empty = encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: 5001,
                seq: 6,
                patches: vec![],
            },
        );
        let stream_empty = encode_stream(&[&d_empty, &done_ok]);
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(host, 10, 2, stream_empty.as_ptr(), stream_empty.len()),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                10,
                0,
                prj_buf.as_mut_ptr(),
                prj_buf.len(),
                &mut prj_len,
            ),
            SDUI_OK
        );
        assert_eq!(
            u32::from_le_bytes(prj_buf[6..10].try_into().unwrap()),
            rev10_before,
            "empty SlotDelta must not bump scene revision"
        );

        // Deliver a full Skeleton with the SAME skeleton_id where slot 1 reverted to DefaultA:
        // must clear CustomA (replace, not merge) and reset seq so seq=1 after restart applies!
        let d_restart = encode_frame(
            Profile::FirstParty,
            &Frame::SlotDelta {
                skeleton_id: 5001,
                seq: 1,
                patches: vec![(1, ScalarValue::Str("RestartedA".into()))],
            },
        );
        let stream_reverted = encode_stream(&[&init, &skel, &done_ok]);
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(
                host,
                10,
                3,
                stream_reverted.as_ptr(),
                stream_reverted.len()
            ),
            SDUI_OK
        );
        let mut txt_buf = vec![0u8; 4096];
        let mut txt_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_json(
                host,
                10,
                txt_buf.as_mut_ptr(),
                txt_buf.len(),
                &mut txt_len
            ),
            SDUI_OK
        );
        assert!(
            std::str::from_utf8(&txt_buf[..txt_len])
                .unwrap()
                .contains("DefaultA"),
            "full skeleton stream must replace prior slot overrides"
        );
        let stream_seq1 = encode_stream(&[&d_restart, &done_ok]);
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(host, 10, 4, stream_seq1.as_ptr(), stream_seq1.len()),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_json(
                host,
                10,
                txt_buf.as_mut_ptr(),
                txt_buf.len(),
                &mut txt_len
            ),
            SDUI_OK
        );
        assert!(
            std::str::from_utf8(&txt_buf[..txt_len])
                .unwrap()
                .contains("RestartedA"),
            "seq=1 after full skeleton replacement must apply cleanly"
        );

        // Replacement skeleton followed by bad Done(9999) must fail atomically leaving RestartedA intact!
        let bad_done = encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id: 9999 });
        let stream_bad = encode_stream(&[&init, &skel, &bad_done]);
        assert_ne!(
            exact_sdui_deliver_x3rs_stream(host, 10, 5, stream_bad.as_ptr(), stream_bad.len()),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_json(
                host,
                10,
                txt_buf.as_mut_ptr(),
                txt_buf.len(),
                &mut txt_len
            ),
            SDUI_OK
        );
        assert!(
            std::str::from_utf8(&txt_buf[..txt_len])
                .unwrap()
                .contains("RestartedA"),
            "bad Done must not partially commit replacement skeleton"
        );

        exact_sdui_host_destroy(host);
    }
}

#[test]
fn seeded_long_session_prunes_settled_core_outcomes_past_outcome_limit() {
    let mut host = WidgetHost::new(1222_400);
    // Tight cap: without `forget_settled_outcomes()` after ack/bless, turn 33 fails with
    // `CoreVerdict::ResourceExhausted`.
    host.session.limits().outcome_records = 32;
    let frame = build_chart_and_event_widget(4001);
    let mut region = WidgetRegion::new(SubArenaId(40), 1, 0x4001, "fb");
    region
        .mount_skeleton_frame(&mut host, &frame, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    host.acknowledge_and_bless(1, 0x4001);

    // 200 live slider updates + 200 quiet identical remounts = 400+ turns >> 32 limit!
    for i in 0..200 {
        let v = 10.0 + ((i % 80) as f64);
        region
            .set_cell(&mut host, 0, ScalarValue::Number(v))
            .unwrap();
        host.acknowledge_committed_revision();
        assert!(
            host.session.outcomes().len() <= 1,
            "settled journal outcomes leaked at live turn {i}: len={}",
            host.session.outcomes().len()
        );
    }
    for i in 0..200 {
        let res = region
            .remount_preserving(
                &mut host,
                1,
                0x4001,
                &frame,
                "fb",
                SubArenaQuota::SANDBOXED_DEFAULT,
            )
            .unwrap();
        assert!(res.is_ok(), "quiet remount #{i} must not quarantine");
        host.acknowledge_and_bless(1, 0x4001);
        assert!(
            host.session.outcomes().len() <= 1,
            "settled journal outcomes leaked at quiet remount {i}: len={}",
            host.session.outcomes().len()
        );
    }
}
