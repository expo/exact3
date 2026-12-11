//! End-to-end Slice 2 tests: 4 interactive widget fixtures (Mortgage Calculator, 5-Question Quiz,
//! Flashcard Deck, Booking Picker) + W1 seeded faults (`LLP 1210.000` S2).

use exact_core::sub_arena::{SubArenaId, SubArenaQuota};
use exact_sdui_host::{WidgetHost, WidgetRegion, WidgetRenderState};
use exact_sdui_server::JsonlCompiler;
use exact_sdui_wire::{ScalarValue, WireError};

#[test]
fn end_to_end_mortgage_calculator_quiz_flashcards_and_booking_picker() {
    let mut host = WidgetHost::new(1);

    // 1. Mortgage Calculator
    let mortgage_jsonl = r#"
{"op":"init","id":"mortgage","title":"Mortgage Calculator"}
{"op":"cell","id":"loan","kind":"number","value":400000}
{"op":"cell","id":"years","kind":"number","value":30}
{"op":"calc","id":"r","expr":"0.065 / 12"}
{"op":"calc","id":"pmt","expr":"loan * r * pow(1 + r, years * 12) / (pow(1 + r, years * 12) - 1)"}
{"op":"series","id":"amort","var":"y","from":1,"to":"years","max":120,"x":"y","y":"loan * (1 - y / years)"}
{"op":"node","id":"n1","parent":"root","kind":"slider","cell":"loan","min":50000,"max":1000000,"fmt":"USD"}
{"op":"node","id":"n2","parent":"root","kind":"kpi","label":"Monthly","ref":"pmt","fmt":"USD"}
{"op":"node","id":"n3","parent":"root","kind":"chart","mark":"area","series":"amort"}
{"op":"done"}
"#;
    let (frames, degraded) = JsonlCompiler::compile_document(mortgage_jsonl).unwrap();
    assert_eq!(degraded, 0);
    let skeleton = &frames[frames.len() - 2].bytes;
    let mut w1 = WidgetRegion::new(SubArenaId(1), 101, 0x1111, "Mortgage summary");
    let out = w1
        .mount_skeleton_frame(&mut host, skeleton, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    assert!(out.rendered_texts.contains(&"$2,528.27".to_string()));
    assert_eq!(
        w1.graph.as_ref().unwrap().series_points(0).unwrap().len(),
        30
    );
    // Drag slider to $500,000 -> updates KPI & series in place.
    let updated = w1
        .set_cell(&mut host, 0, ScalarValue::Number(500_000.0))
        .unwrap();
    assert!(updated.rendered_texts.contains(&"$3,160.34".to_string()));
    host.acknowledge_and_bless(101, 0x1111);

    // 2. 5-Question Quiz
    let quiz_jsonl = r#"
{"op":"init","id":"quiz","title":"Rust Quiz"}
{"op":"cell","id":"step","kind":"number","value":0}
{"op":"cell","id":"score","kind":"number","value":0}
{"op":"table","id":"qs","cols":["q","a","b","ans"]}
{"op":"row","table":"qs","vals":["Q1","A1","B1","a"]}
{"op":"row","table":"qs","vals":["Q2","A2","B2","b"]}
{"op":"row","table":"qs","vals":["Q3","A3","B3","a"]}
{"op":"row","table":"qs","vals":["Q4","A4","B4","b"]}
{"op":"row","table":"qs","vals":["Q5","A5","B5","a"]}
{"op":"calc","id":"cur_q","expr":"qs[step].q"}
{"op":"calc","id":"cur_ans","expr":"qs[step].ans"}
{"op":"node","id":"qtext","parent":"root","kind":"text","ref":"cur_q"}
{"op":"node","id":"btn_a","parent":"root","kind":"button","label":"Choose A","when":"step < 5","onPress":{"set":{"score":"cur_ans == \"a\" ? score + 1 : score","step":"step + 1"}}}
{"op":"node","id":"summary","parent":"root","kind":"text","text":"Score: {score}/5","when":"step == 5"}
{"op":"done"}
"#;
    let (qframes, _) = JsonlCompiler::compile_document(quiz_jsonl).unwrap();
    let qskel = &qframes[qframes.len() - 2].bytes;
    let mut w2 = WidgetRegion::new(SubArenaId(2), 102, 0x2222, "Quiz summary");
    let qout = w2
        .mount_skeleton_frame(&mut host, qskel, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    assert_eq!(qout.rendered_texts[0], "Q1");
    for _ in 0..5 {
        let _ = w2.press_node(&mut host, 1, true).unwrap();
    }
    assert_eq!(
        w2.graph.as_ref().unwrap().cell_value(1),
        Some(&ScalarValue::Number(3.0))
    );

    // 3. Flashcard Deck
    let flash_jsonl = r#"
{"op":"init","id":"cards","title":"Flashcards"}
{"op":"cell","id":"idx","kind":"number","value":0}
{"op":"cell","id":"flipped","kind":"bool","value":false}
{"op":"table","id":"deck","cols":["front","back"]}
{"op":"row","table":"deck","vals":["Hola","Hello"]}
{"op":"row","table":"deck","vals":["Gracias","Thanks"]}
{"op":"calc","id":"face","expr":"flipped ? deck[idx].back : deck[idx].front"}
{"op":"node","id":"card","parent":"root","kind":"text","ref":"face"}
{"op":"node","id":"flip","parent":"root","kind":"button","label":"Flip","onPress":{"set":{"flipped":"not flipped"}}}
{"op":"node","id":"next","parent":"root","kind":"button","label":"Next","onPress":{"set":{"idx":"mod(idx + 1, 2)","flipped":false}}}
{"op":"done"}
"#;
    let (fframes, _) = JsonlCompiler::compile_document(flash_jsonl).unwrap();
    let mut w3 = WidgetRegion::new(SubArenaId(3), 103, 0x3333, "Flashcards");
    let fout = w3
        .mount_skeleton_frame(
            &mut host,
            &fframes[fframes.len() - 2].bytes,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    assert_eq!(fout.rendered_texts[0], "Hola");
    let flipped = w3.press_node(&mut host, 1, true).unwrap();
    assert_eq!(flipped.rendered_texts[0], "Hello");
    let next_card = w3.press_node(&mut host, 2, true).unwrap();
    assert_eq!(next_card.rendered_texts[0], "Gracias");

    // 4. Booking Picker with gesture-gated WidgetEvent emission + eviction snapshot restore.
    let booking_jsonl = r#"
{"op":"init","id":"book","title":"Pick a Slot"}
{"op":"cell","id":"picked","kind":"number","value":0}
{"op":"table","id":"slots","cols":["time"]}
{"op":"row","table":"slots","vals":["09:00"]}
{"op":"row","table":"slots","vals":["11:30"]}
{"op":"calc","id":"chosen","expr":"slots[picked].time"}
{"op":"node","id":"sel","parent":"root","kind":"button","label":"Select 11:30","onPress":{"set":{"picked":1}}}
{"op":"node","id":"confirm","parent":"root","kind":"button","label":"Confirm","onPress":{"emit":{"action":"book_slot","payload":{"time":"chosen"}}}}
{"op":"done"}
"#;
    let (bframes, _) = JsonlCompiler::compile_document(booking_jsonl).unwrap();
    let bskel = &bframes[bframes.len() - 2].bytes;
    let mut w4 = WidgetRegion::new(SubArenaId(4), 104, 0x4444, "Booking");
    w4.mount_skeleton_frame(&mut host, bskel, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    w4.press_node(&mut host, 0, true).unwrap();
    // Non-gesture programmatic emit must be refused.
    assert_eq!(
        w4.press_node(&mut host, 1, false),
        Err(WireError::ProfileMismatch)
    );
    let confirmed = w4.press_node(&mut host, 1, true).unwrap();
    assert_eq!(
        confirmed.emitted_event,
        Some(("book_slot".into(), r#"{"time":"11:30"}"#.into()))
    );
    // Evict offscreen and restore saved snapshot cleanly.
    let snap = w4.evict_saving_snapshot(&mut host);
    assert_eq!(snap.len(), 1);
    host.acknowledge_and_bless(104, 0x4444);
    w4.mount_skeleton_frame(&mut host, bskel, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    w4.graph.as_mut().unwrap().migrate_from(&snap).unwrap();
    assert_eq!(
        w4.graph.as_ref().unwrap().calc_value(0),
        Some(&ScalarValue::Str("11:30".into()))
    );
}

#[test]
fn seeded_fail_soft_calc_non_text_sink_quota_rollback_and_poison_pill() {
    // 1. Fail-soft malformed calc degrades to "—" without aborting widget stream.
    let bad_calc = r#"
{"op":"init","id":"w","title":"Degraded"}
{"op":"calc","id":"broken","expr":"unknown_var +++ ("}
{"op":"node","id":"n1","parent":"root","kind":"text","ref":"broken"}
{"op":"done"}
"#;
    let (frames, degraded) = JsonlCompiler::compile_document(bad_calc).unwrap();
    assert_eq!(degraded, 1);
    let mut host = WidgetHost::new(2);
    let mut w = WidgetRegion::new(SubArenaId(10), 201, 0xaaaa, "Fallback");
    let out = w
        .mount_skeleton_frame(
            &mut host,
            &frames[frames.len() - 2].bytes,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    assert_eq!(out.rendered_texts, vec!["—"]);

    // 2. Non-text string sink (href/style/component) fails closed in server lowering.
    let bad_sink = r#"
{"op":"init","id":"w","title":"Evil"}
{"op":"node","id":"n1","parent":"root","kind":"text","href":"javascript:alert(1)"}
"#;
    assert_eq!(
        JsonlCompiler::compile_document(bad_sink).unwrap_err(),
        WireError::NonTextStringSink
    );

    // 3. Sub-arena slot quota breach rolls back to fallback card cleanly.
    let tiny_quota = SubArenaQuota {
        max_slots: 1,
        max_bytes: 1024,
    };
    let two_texts = r#"
{"op":"init","id":"w","title":"Two"}
{"op":"node","id":"n1","parent":"root","kind":"text","text":"one"}
{"op":"node","id":"n2","parent":"root","kind":"text","text":"two"}
{"op":"done"}
"#;
    let (tframes, _) = JsonlCompiler::compile_document(two_texts).unwrap();
    let mut w_over = WidgetRegion::new(SubArenaId(11), 202, 0xbbbb, "Static fallback card");
    assert_eq!(
        w_over.mount_skeleton_frame(&mut host, &tframes[tframes.len() - 2].bytes, tiny_quota),
        Err(WireError::BudgetExceeded)
    );
    assert!(matches!(
        w_over.state,
        WidgetRenderState::FallbackQuarantined { .. }
    ));

    // 4. Write-ahead 2-boot poison-pill quarantine: two unblessed boots quarantine on 3rd open.
    let valid_skel = &frames[frames.len() - 2].bytes;
    let mut w_crash = WidgetRegion::new(SubArenaId(12), 203, 0xcccc, "Crash fallback");
    host.arenas.begin_widget_attempt(203, 0xcccc).unwrap();
    host.arenas.begin_widget_attempt(203, 0xcccc).unwrap();
    assert!(host.arenas.is_quarantined(203, 0xcccc));
    let fb = w_crash
        .mount_skeleton_frame(&mut host, valid_skel, SubArenaQuota::SANDBOXED_DEFAULT)
        .unwrap();
    assert_eq!(fb.rendered_texts, vec!["Crash fallback"]);
    assert!(matches!(
        w_crash.state,
        WidgetRenderState::FallbackQuarantined { .. }
    ));
}

#[test]
fn seeded_expr_parser_utf8_escape_and_jsonl_streaming_caps_hold() {
    // Multi-byte UTF-8 after backslash inside expression string literal must not panic.
    let mut c = JsonlCompiler::new();
    let res =
        c.feed_line(r#"{"op":"node","id":"n","parent":"root","kind":"text","text":"{\"\\é\"}"}"#);
    assert!(res.is_ok());

    // Streaming >512 nodes must fail closed before `done` without u16 wraparound.
    let mut nc = JsonlCompiler::new();
    nc.feed_line_checked(r#"{"op":"init","id":"w","title":"W"}"#)
        .unwrap();
    for i in 0..512 {
        nc.feed_line_checked(&format!(
            r#"{{"op":"node","id":"n{i}","parent":"root","kind":"text","text":"x"}}"#
        ))
        .unwrap();
    }
    let over_node = nc
        .feed_line_checked(r#"{"op":"node","id":"n512","parent":"root","kind":"text","text":"x"}"#)
        .expect_err("513th node must be refused");
    assert_eq!(over_node.code, "BUDGET_EXCEEDED");

    // Streaming >32 cells must fail closed before `done`.
    let mut cc = JsonlCompiler::new();
    for i in 0..32 {
        cc.feed_line_checked(&format!(
            r#"{{"op":"cell","id":"c{i}","kind":"number","value":0}}"#
        ))
        .unwrap();
    }
    let over_cell = cc
        .feed_line_checked(r#"{"op":"cell","id":"c32","kind":"number","value":0}"#)
        .expect_err("33rd cell must be refused");
    assert_eq!(over_cell.code, "BUDGET_EXCEEDED");

    // Streaming >256 table rows must fail closed before `done`.
    let mut rc = JsonlCompiler::new();
    rc.feed_line_checked(r#"{"op":"table","id":"t","cols":["a"]}"#)
        .unwrap();
    for i in 0..256 {
        rc.feed_line_checked(&format!(r#"{{"op":"row","table":"t","vals":[{i}]}}"#))
            .unwrap();
    }
    let over_row = rc
        .feed_line_checked(r#"{"op":"row","table":"t","vals":[256]}"#)
        .expect_err("257th row must be refused");
    assert_eq!(over_row.code, "BUDGET_EXCEEDED");
}
