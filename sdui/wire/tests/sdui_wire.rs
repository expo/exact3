//! W1 seeded tests for `exact-sdui-wire` (`LLP 1210.000` D1, D2, D3).

use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    compute_skeleton_id, decode_x3rs, decode_x3wd, encode_frame, encode_stream,
    encode_stream_frame, format_number, AssignOp, BinaryOp, CalcDef, CellDef, FormulaExpr, Frame,
    MathFn, NodeAction, NodeAttr, NodeKind, NumFmt, Profile, ScalarValue, SeriesDef, StaticTable,
    StreamDecoder, StylePreset, StylePresetTable, WidgetCellGraph, WireError, WireNode,
    MAX_SLOT_DELTA_PATCHES, MAX_STYLE_PRESETS, SPT1_MAGIC,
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

#[test]
fn seeded_spt1_preset_table_roundtrip_and_raw_sir1_banned_in_x3wd() {
    let mut table = StylePresetTable::new();
    let card_preset = StylePreset {
        surface: StylePreset::surface_from_name("card").unwrap(),
        tone: StylePreset::tone_from_name("accent").unwrap(),
        emphasis: StylePreset::emphasis_from_name("strong").unwrap(),
        padding: StylePreset::spacing_from_name("lg").unwrap(),
        gap: StylePreset::spacing_from_name("md").unwrap(),
        align: StylePreset::align_from_name("start").unwrap(),
    };
    let rule = table.intern(card_preset).unwrap();
    assert_eq!(rule, 1);
    assert_eq!(table.intern(card_preset).unwrap(), 1);
    let encoded = table.encode();
    assert_eq!(&encoded[..4], &SPT1_MAGIC);
    let decoded = StylePresetTable::decode(&encoded).unwrap();
    assert_eq!(
        StylePreset::unpack(decoded.get_word(1)).unwrap(),
        card_preset
    );
    assert_eq!(decoded.get_word(0), 0);
    assert_eq!(decoded.get_word(2), 0);

    // Valid SPT1 inside X3WD decodes cleanly.
    let ok_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 10,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Card,
                template_id: 0,
                style_rule: 1,
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: encoded.clone(),
        },
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert!(decode_x3wd(&ok_frame, &mut b).is_ok());

    // Seeded 1: raw SIR1 inside X3WD MUST be refused with ProfileMismatch.
    let raw_sir1 = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 11,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![],
            style_ir: b"SIR1\x01\x00\x00\x00".to_vec(),
        },
    );
    let mut b2 = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&raw_sir1, &mut b2),
        Err(WireError::ProfileMismatch)
    );

    // Seeded 2: non-zero high byte in SPT1 entry MUST be refused.
    let mut bad_high = encoded.clone();
    bad_high[8] = 0x01;
    assert_eq!(
        StylePresetTable::decode(&bad_high),
        Err(WireError::InvalidTag)
    );

    // Seeded 3: out-of-range nibble (surface=15) MUST be refused.
    let mut bad_nibble = encoded.clone();
    bad_nibble[5] = 0x0F;
    assert_eq!(
        StylePresetTable::decode(&bad_nibble),
        Err(WireError::InvalidTag)
    );

    // Seeded 4: style_rule exceeding SPT1 preset count MUST be refused on decode.
    let bad_rule = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 12,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Card,
                template_id: 0,
                style_rule: 2,
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: encoded,
        },
    );
    let mut b3 = DecodeBudget::sandboxed_widget().track();
    assert_eq!(decode_x3wd(&bad_rule, &mut b3), Err(WireError::InvalidTag));

    // Seeded 5: > 64 presets refused.
    let mut oversized = Vec::new();
    oversized.extend_from_slice(&SPT1_MAGIC);
    oversized.push((MAX_STYLE_PRESETS + 1) as u8);
    oversized.resize(5 + (MAX_STYLE_PRESETS + 1) * 4, 0);
    assert_eq!(
        StylePresetTable::decode(&oversized),
        Err(WireError::BudgetExceeded)
    );
}

#[test]
fn seeded_stream_decoder_and_slot_delta_bounds_fail_closed() {
    let init = encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "notes".into(),
            title: "Notes".into(),
            envelope_digest: 0xAA55,
        },
    );
    let skel = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: 77,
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
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    let delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: 77,
            seq: 1,
            patches: vec![(0, ScalarValue::Str("Updated".into()))],
        },
    );
    let done = encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id: 77 });
    let wire = encode_stream([
        init.as_slice(),
        skel.as_slice(),
        delta.as_slice(),
        done.as_slice(),
    ]);

    // Byte-by-byte feeding handles arbitrary chunk boundaries across 4-byte headers.
    let mut dec = StreamDecoder::new(Profile::FirstParty);
    let mut frames = Vec::new();
    for byte in wire.chunks(1) {
        frames.extend(dec.push(byte).unwrap());
    }
    dec.finish().unwrap();
    assert_eq!(frames.len(), 4);
    assert!(dec.saw_done());

    // Seeded 1: zero-length record fails with InvalidTag.
    let mut dec_zero = StreamDecoder::new(Profile::FirstParty);
    assert_eq!(
        dec_zero.push(&0u32.to_le_bytes()),
        Err(WireError::InvalidTag)
    );

    // Seeded 2: 0xFFFF_FFFF header fails immediately with BudgetExceeded before allocating.
    let mut dec_giant = StreamDecoder::new(Profile::FirstParty);
    assert_eq!(
        dec_giant.push(&u32::MAX.to_le_bytes()),
        Err(WireError::BudgetExceeded)
    );

    // Seeded 3: mid-stream X3WD frame inside X3RS stream fails with ProfileMismatch.
    let bad_wd = encode_frame(Profile::Sandboxed, &Frame::Done { skeleton_id: 1 });
    let mixed = encode_stream([init.as_slice(), bad_wd.as_slice()]);
    let mut dec_mixed = StreamDecoder::new(Profile::FirstParty);
    assert_eq!(dec_mixed.push(&mixed), Err(WireError::ProfileMismatch));

    // Seeded 4: 500 small frames hit MAX_STREAM_FRAMES budget cap cleanly.
    let mut dec_flood = StreamDecoder::new(Profile::FirstParty);
    let small = encode_stream_frame(&delta);
    let mut hit_budget = false;
    for _ in 0..500 {
        if dec_flood.push(&small) == Err(WireError::BudgetExceeded) {
            hit_budget = true;
            break;
        }
    }
    assert!(hit_budget);

    // Seeded 5: stream ending without Done or with trailing truncated bytes returns Truncated.
    let mut dec_no_done = StreamDecoder::new(Profile::FirstParty);
    dec_no_done
        .push(&encode_stream([init.as_slice(), skel.as_slice()]))
        .unwrap();
    assert_eq!(dec_no_done.finish(), Err(WireError::Truncated));

    let mut dec_trunc = StreamDecoder::new(Profile::FirstParty);
    dec_trunc.push(&wire[..wire.len() - 1]).unwrap();
    assert_eq!(dec_trunc.finish(), Err(WireError::Truncated));

    // Seeded 6: SlotDelta with > 64 patches fails with BudgetExceeded.
    let too_many_patches: Vec<(u16, ScalarValue)> = (0..=(MAX_SLOT_DELTA_PATCHES as u16))
        .map(|i| (i, ScalarValue::Number(i as f64)))
        .collect();
    let bad_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: 77,
            seq: 2,
            patches: too_many_patches,
        },
    );
    let mut b = DecodeBudget::first_party_remote().track();
    assert_eq!(
        decode_x3rs(&bad_delta, &mut b),
        Err(WireError::BudgetExceeded)
    );

    // Seeded 7: PushStreamDecoder accepts 4-byte KEEPALIVE_PING without per-ping allocation,
    // splits across arbitrary chunk boundaries, enforces per-frame 1 MiB ceiling, and refuses X3WD frames.
    use exact_sdui_wire::{
        decode_length_prefixed_event, encode_length_prefixed_event, encode_widget_event_json,
        try_encode_frame, PushStreamDecoder, KEEPALIVE_PING, MAX_FIRST_PARTY_FRAME_BYTES,
    };
    let mut pdec = PushStreamDecoder::new();
    let mut push_wire = Vec::new();
    push_wire.extend_from_slice(&KEEPALIVE_PING);
    push_wire.extend_from_slice(&encode_stream_frame(&init));
    push_wire.extend_from_slice(&KEEPALIVE_PING);
    push_wire.extend_from_slice(&encode_stream_frame(&delta));
    let mut frames = Vec::new();
    let mut keepalives = 0usize;
    for ch in push_wire.chunks(3) {
        let out = pdec.push(ch).unwrap();
        keepalives += out.keepalives;
        frames.extend(out.frames);
    }
    assert_eq!(keepalives, 2);
    assert_eq!(pdec.keepalives_received(), 2);
    assert_eq!(pdec.frames_decoded(), 2);
    assert!(matches!(frames[0].0, Frame::Init { .. }));
    assert!(matches!(frames[1].0, Frame::SlotDelta { seq: 1, .. }));

    // 1 MiB of zero keepalive bytes allocates zero frames and counts all 262,144 pings cleanly.
    let mut pdec_zeros = PushStreamDecoder::new();
    let zeros = vec![0u8; 1_048_576];
    let out_z = pdec_zeros.push(&zeros).unwrap();
    assert!(out_z.frames.is_empty());
    assert_eq!(out_z.keepalives, 262_144);
    assert_eq!(pdec_zeros.keepalives_received(), 262_144);

    let mut pdec_oversize = PushStreamDecoder::new();
    assert_eq!(
        pdec_oversize.push(&(MAX_FIRST_PARTY_FRAME_BYTES as u32 + 1).to_le_bytes()),
        Err(WireError::BudgetExceeded)
    );
    // Latched error stays BudgetExceeded until reset().
    assert_eq!(
        pdec_oversize.push(&KEEPALIVE_PING),
        Err(WireError::BudgetExceeded)
    );
    pdec_oversize.reset();
    assert_eq!(pdec_oversize.push(&KEEPALIVE_PING).unwrap().keepalives, 1);

    let x3wd_bad = encode_frame(Profile::Sandboxed, &Frame::Done { skeleton_id: 77 });
    let mut pdec_prof = PushStreamDecoder::new();
    assert_eq!(
        pdec_prof.push(&encode_stream_frame(&x3wd_bad)),
        Err(WireError::ProfileMismatch)
    );

    // Seeded 8: Finite StreamDecoder refuses bytes/frames after Done and preserves latched error.
    let mut sdec_post_done = StreamDecoder::new(Profile::FirstParty);
    let post_done_bytes = encode_stream([init.as_slice(), done.as_slice(), delta.as_slice()]);
    assert_eq!(
        sdec_post_done.push(&post_done_bytes),
        Err(WireError::TrailingBytes)
    );
    assert_eq!(sdec_post_done.finish(), Err(WireError::TrailingBytes));

    // Seeded 9: try_encode_frame refuses >64 SlotDelta patches and >1,024 B strings instead of truncating.
    let over_patches = Frame::SlotDelta {
        skeleton_id: 77,
        seq: 2,
        patches: (0..65u16)
            .map(|i| (i, ScalarValue::Number(i as f64)))
            .collect(),
    };
    assert_eq!(
        try_encode_frame(Profile::FirstParty, &over_patches),
        Err(WireError::BudgetExceeded)
    );
    let over_str = Frame::SlotDelta {
        skeleton_id: 77,
        seq: 2,
        patches: vec![(0, ScalarValue::Str("x".repeat(1_025)))],
    };
    assert_eq!(
        try_encode_frame(Profile::FirstParty, &over_str),
        Err(WireError::BudgetExceeded)
    );

    // Seeded 10: Reserved unrendered tags (10..=13) fail closed at wire decode.
    for kind in [
        NodeKind::Select,
        NodeKind::Tabs,
        NodeKind::TableView,
        NodeKind::Each,
    ] {
        let skel = Frame::Skeleton {
            skeleton_id: 99,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind,
                template_id: 1,
                style_rule: 0,
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        };
        let raw = encode_frame(Profile::Sandboxed, &skel);
        let mut b = DecodeBudget::sandboxed_widget().track();
        assert_eq!(
            decode_x3wd(&raw, &mut b),
            Err(WireError::UnsupportedNodeKind)
        );
    }

    // Seeded 11: Series with to = 1e19 clamps cleanly to 120 points in f64 (zero panic),
    // and set_cell returns Ok(false) on canonical no-op.
    let mut g = WidgetCellGraph::build(
        vec![CellDef {
            name: "n".into(),
            init: ScalarValue::Number(10.0),
        }],
        vec![],
        vec![],
        vec![SeriesDef {
            name: "big".into(),
            from: FormulaExpr::Lit(ScalarValue::Number(0.0)),
            to: FormulaExpr::Lit(ScalarValue::Number(1e19)),
            max_points: 120,
            x_expr: FormulaExpr::LoopVar,
            y_expr: FormulaExpr::LoopVar,
        }],
    )
    .unwrap();
    assert_eq!(g.series_points(0).unwrap().len(), 120);
    assert_eq!(g.set_cell(0, ScalarValue::Number(10.0)).unwrap(), false);
    assert_eq!(g.set_cell(0, ScalarValue::Number(11.0)).unwrap(), true);

    // Seeded 12: Canonical WidgetEvent JSON preserves field order, JS integer float spelling,
    // UTF-8 byte ceiling, and length-prefixed framing round-trips names containing NUL.
    let v_amt = ScalarValue::Number(250_000.0);
    let v_ok = ScalarValue::Bool(true);
    let v_txt = ScalarValue::Str("café".into());
    let json =
        encode_widget_event_json(&[("amount", &v_amt), ("ok", &v_ok), ("label", &v_txt)]).unwrap();
    assert_eq!(json, r#"{"amount":250000,"ok":true,"label":"café"}"#);
    let framed = encode_length_prefixed_event("act\0name", &json).unwrap();
    let (dec_act, dec_json) = decode_length_prefixed_event(&framed).unwrap();
    assert_eq!(dec_act, "act\0name");
    assert_eq!(dec_json, json);
}

#[test]
fn seeded_append_node_enforces_stateless_validation_and_item_budget() {
    let bad_sink = encode_frame(
        Profile::Sandboxed,
        &Frame::AppendNode(WireNode {
            parent: u16::MAX,
            kind: NodeKind::Text,
            template_id: 0,
            style_rule: 0,
            attrs: vec![NodeAttr::ForbiddenStringSink("href".into())],
            action: NodeAction::None,
        }),
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_sink, &mut b),
        Err(WireError::NonTextStringSink)
    );

    let bad_island = encode_frame(
        Profile::Sandboxed,
        &Frame::AppendNode(WireNode {
            parent: u16::MAX,
            kind: NodeKind::Text,
            template_id: 0,
            style_rule: 0,
            attrs: vec![NodeAttr::IslandRef {
                component_id: "Island".into(),
                slot_name: "main".into(),
                fallback_node: None,
            }],
            action: NodeAction::None,
        }),
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_island, &mut b),
        Err(WireError::ProfileMismatch)
    );

    let bad_text_sink = encode_frame(
        Profile::Sandboxed,
        &Frame::AppendNode(WireNode {
            parent: u16::MAX,
            kind: NodeKind::Text,
            template_id: 0,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 6,
                expr: FormulaExpr::Lit(ScalarValue::Str("x".into())),
            }],
            action: NodeAction::None,
        }),
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&bad_text_sink, &mut b),
        Err(WireError::NonTextStringSink)
    );

    let dup_assign = encode_frame(
        Profile::Sandboxed,
        &Frame::AppendNode(WireNode {
            parent: u16::MAX,
            kind: NodeKind::Button,
            template_id: 0,
            style_rule: 0,
            attrs: vec![],
            action: NodeAction::Local {
                assignments: vec![
                    AssignOp {
                        target_cell: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Number(1.0)),
                    },
                    AssignOp {
                        target_cell: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Number(2.0)),
                    },
                ],
                emit: None,
            },
        }),
    );
    let mut b = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&dup_assign, &mut b),
        Err(WireError::DuplicateAssignTarget)
    );

    // AppendNode charges 1 item against DecodeBudget.
    let ok_node = encode_frame(
        Profile::Sandboxed,
        &Frame::AppendNode(WireNode {
            parent: u16::MAX,
            kind: NodeKind::Text,
            template_id: 0,
            style_rule: 0,
            attrs: vec![],
            action: NodeAction::None,
        }),
    );
    let mut zero_items = DecodeBudget {
        max_items: 0,
        ..DecodeBudget::sandboxed_widget()
    }
    .track();
    assert_eq!(
        decode_x3wd(&ok_node, &mut zero_items),
        Err(WireError::BudgetExceeded)
    );
}
