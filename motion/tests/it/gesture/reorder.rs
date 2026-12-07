//! Integration and W1 seeded falsification tests for pure-Rust drag-to-reorder (`LLP 1215.004`).

use exact_motion::gesture::{
    format_reorder_drop_payload, GestureCommit, GestureCommitKind, GestureProgramEvent,
    GestureRuntime, PointerPhase, ReorderDropCommit, ReorderHandleDesc, ReorderKeyDir,
    ReorderListDesc, ReorderPhase, ReorderSlot, ReorderStepAction, COMMIT_WIRE_REORDER_DROP,
    REORDER_AUTOSCROLL_SPEED, REORDER_HOLD_TIMEOUT_S,
};
use exact_motion::{Change, Engine, Property, Value};

fn make_list(
    list_node: u64,
    list_id: &str,
    group: Option<&str>,
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    scroll_y: f64,
    total_count: usize,
    mounted_range: std::ops::Range<usize>,
    row_h: f64,
    row_base: u64,
    handle_base: u64,
    keys: &[&str],
) -> (ReorderListDesc, Vec<ReorderHandleDesc>) {
    let mut slots = Vec::new();
    let mut handles = Vec::new();
    for idx in mounted_range {
        let row_node = row_base + idx as u64;
        let handle_node = handle_base + idx as u64;
        slots.push(ReorderSlot {
            row_node,
            logical_index: idx,
            key: keys[idx].to_string(),
            y: idx as f64 * row_h,
            height: row_h,
        });
        handles.push(ReorderHandleDesc {
            handle_node,
            row_node,
            list_node,
            disabled: false,
        });
    }
    let content_extent = total_count as f64 * row_h;
    let desc = ReorderListDesc {
        list_node,
        list_id: list_id.to_string(),
        group: group.map(str::to_string),
        viewport_origin: [origin_x, origin_y],
        viewport_size: [width, height],
        scroll_y,
        max_scroll_y: (content_extent - height).max(0.0),
        content_extent,
        total_count,
        slots,
    };
    (desc, handles)
}

fn commits(evs: &[GestureProgramEvent]) -> Vec<GestureCommit> {
    evs.iter()
        .filter_map(|e| match e {
            GestureProgramEvent::Commit(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn seeded_single_list_reorder_hysteresis_swipe_isolation_and_hold_snap() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let keys = ["a", "b", "c", "d", "e"];
    let (list, handles) = make_list(
        10,
        "tasks",
        None,
        0.0,
        100.0,
        320.0,
        280.0,
        0.0,
        5,
        0..5,
        56.0,
        100,
        200,
        &keys,
    );
    rt.reorder_mut()
        .sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.0);

    // Seed an existing swipe tx=-80 on row 101 ("b") to verify additive channel never clobbers swipe!
    engine
        .observe(Change {
            node: 101,
            property: Property::Translate,
            value: Value::new(-80.0, 0.0),
            velocity: None,
        })
        .unwrap();
    engine.frame();

    // 1. Horizontal-dominant drag on single-list grip cancels Armed -> Idle so swipe wins!
    let (claimed, _) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Down,
        20.0,
        128.0,
        0.0,
        &[200, 100],
        8.0,
        &mut engine,
    );
    assert!(!claimed);
    assert_eq!(rt.reorder().phase(), ReorderPhase::Armed);
    let (claimed, _) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        40.0,
        130.0,
        0.02,
        &[],
        8.0,
        &mut engine,
    );
    assert!(!claimed);
    assert_eq!(rt.reorder().phase(), ReorderPhase::Idle);

    // 2. Vertical drag of row 0 ("a", y=100..156, center=128) downward past row 1 ("b", mid=84)
    //    and row 2 ("c", mid=140):
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Down,
        20.0,
        128.0,
        0.10,
        &[200, 100],
        8.0,
        &mut engine,
    );
    let (claimed, evs) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        20.0,
        140.0,
        0.12,
        &[],
        8.0,
        &mut engine,
    );
    assert!(claimed);
    assert_eq!(rt.reorder().phase(), ReorderPhase::Dragging);
    assert!(!evs.is_empty(), "expected lift haptic");

    // Hysteresis check: moving to content_y = 85 (just 1px past b's midpoint 84, inside 5px hysteresis)
    // must NOT flip gap yet!
    let (_, h_evs) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        20.0,
        185.0,
        0.14,
        &[],
        8.0,
        &mut engine,
    );
    assert!(
        h_evs.is_empty(),
        "hysteresis must suppress 1px midpoint jitter"
    );

    // Move clearly past row 2 ("c", mid=140 + 5 = 145 -> screen y = 250 -> content_y = 150)
    // so target_before_key becomes Some("d") and rows 101 ("b") & 102 ("c") displace by -56!
    let (_, m_evs) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        20.0,
        250.0,
        0.16,
        &[],
        8.0,
        &mut engine,
    );
    assert!(
        !m_evs.is_empty(),
        "crossing slots must emit Selection haptic"
    );
    engine.advance(0.22).unwrap();
    engine.frame();
    let dy_b = rt.reorder().sibling_offset(101, &engine);
    let dy_c = rt.reorder().sibling_offset(102, &engine);
    assert!(
        dy_b < -10.0 && dy_c < -10.0,
        "expected rows b,c springing up: b={dy_b}, c={dy_c}"
    );
    // Verify swipe tx=-80 on row 101 was NOT clobbered!
    assert_eq!(engine.value(101, Property::Translate).unwrap().x, -80.0);

    // 3. Release emits ONE ReorderDrop commit (wire 17) and enters Holding with 1.0s deadline.
    let (claimed, up_evs) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Up,
        20.0,
        250.0,
        0.25,
        &[],
        8.0,
        &mut engine,
    );
    assert!(claimed);
    assert_eq!(rt.reorder().phase(), ReorderPhase::Holding);
    assert!(
        (rt.next_deadline().expect("holding deadline") - (0.25 + REORDER_HOLD_TIMEOUT_S)).abs()
            < 1e-6
    );
    let cs = commits(&up_evs);
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].node, 10);
    assert_eq!(cs[0].wire_id(), COMMIT_WIRE_REORDER_DROP);
    assert_eq!(
        cs[0].kind,
        GestureCommitKind::ReorderDrop(Box::new(ReorderDropCommit {
            item_key: "a".into(),
            before_key: Some("d".into()),
            from_list_id: "tasks".into(),
            to_list_id: "tasks".into(),
        }))
    );
    assert_eq!(cs[0].format_payload(), r#"["a","d","tasks","tasks"]"#);

    // 4. Synchronous commit reconciliation: updated order ["b", "c", "a", "d", "e"] snaps siblings
    //    to 0.0 IMMEDIATELY (zero running spring!) and transitions Holding -> Settling.
    let new_keys = ["b", "c", "a", "d", "e"];
    let (list2, handles2) = make_list(
        10,
        "tasks",
        None,
        0.0,
        100.0,
        320.0,
        280.0,
        0.0,
        5,
        0..5,
        56.0,
        100,
        200,
        &new_keys,
    );
    rt.reorder_mut()
        .sync_lists(vec![list2], handles2, &mut engine, 0.26);
    assert_eq!(rt.reorder().phase(), ReorderPhase::Settling);
    assert_eq!(rt.reorder().sibling_offset(101, &engine), 0.0);
    assert_eq!(rt.reorder().sibling_offset(102, &engine), 0.0);
    assert_eq!(rt.next_deadline(), None);

    // 5. Immediate new pointer down during Settling fast-finishes Settling so back-to-back drags never stall!
    rt.reorder_mut().step_pointer_root(
        2,
        PointerPhase::Down,
        20.0,
        128.0,
        0.28,
        &[200, 100],
        8.0,
        &mut engine,
    );
    assert_eq!(rt.reorder().phase(), ReorderPhase::Armed);
}

#[test]
fn seeded_virtualized_partial_window_guard_autoscroll_and_deletion_distinction() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let all_keys: Vec<String> = (0..50).map(|i| format!("r{i}")).collect();
    let key_refs: Vec<&str> = all_keys.iter().map(String::as_str).collect();

    // Only rows 0..10 are mounted out of 50 total rows (viewport height=200).
    let (list, handles) = make_list(
        10,
        "big",
        None,
        0.0,
        100.0,
        320.0,
        200.0,
        0.0,
        50,
        0..10,
        56.0,
        1000,
        2000,
        &key_refs,
    );
    rt.reorder_mut()
        .sync_lists(vec![list], handles, &mut engine, 0.0);

    // Drag row 0 ("r0") down into the bottom auto-scroll edge band (y=290 in viewport 100..300)
    // and past the edge (y=360) — velocity must saturate cleanly at REORDER_AUTOSCROLL_SPEED!
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Down,
        20.0,
        128.0,
        0.0,
        &[2000, 1000],
        8.0,
        &mut engine,
    );
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        20.0,
        295.0,
        0.05,
        &[],
        8.0,
        &mut engine,
    );
    let hint = rt
        .reorder()
        .autoscroll_hint()
        .expect("bottom edge autoscroll");
    assert_eq!(hint.list_node, 10);
    assert!(hint.velocity_dp_s > 0.0 && hint.velocity_dp_s <= REORDER_AUTOSCROLL_SPEED);

    // Past edge (y=400, 100dp past bottom): must NOT explode quadratically!
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        20.0,
        400.0,
        0.07,
        &[],
        8.0,
        &mut engine,
    );
    let clamped = rt.reorder().autoscroll_hint().expect("clamped past edge");
    assert!((clamped.velocity_dp_s - REORDER_AUTOSCROLL_SPEED).abs() < 1e-6);

    // Scroll far down so mounted window becomes rows 15..25 (row 0 unmounts off-screen!).
    // Virtualization unmount MUST NOT cancel the drag!
    let (list_scrolled, handles_scrolled) = make_list(
        10,
        "big",
        None,
        0.0,
        100.0,
        320.0,
        200.0,
        900.0,
        50,
        15..25,
        56.0,
        1000,
        2000,
        &key_refs,
    );
    rt.reorder_mut()
        .sync_lists(vec![list_scrolled], handles_scrolled, &mut engine, 0.50);
    assert_eq!(
        rt.reorder().phase(),
        ReorderPhase::Dragging,
        "off-screen virtualization unmount must NOT cancel active drag"
    );

    // Drag way below the last mounted row (#24) while rows 25..49 are unmounted:
    // Partial-window guard MUST NOT emit before_key = None (no teleport to row 50!).
    rt.reorder_mut().step_scroll(10, 1200.0, 0.55, &mut engine);
    let lifted = rt.reorder().lifted_visual(&engine).unwrap();
    assert_eq!(
        lifted.target_before_key.as_deref(),
        Some("r24"),
        "partial-window guard must clamp to last mounted row instead of teleporting to None"
    );
    // Sibling rows with logical_index > origin_index (0) must displace by -56 even while origin is unmounted!
    assert!(rt.reorder().sibling_offset(1018, &engine) < -50.0);

    // Now test genuine in-window external deletion: scroll back to 0..10 with "r0" deleted from data.
    let mut after_del = make_list(
        10,
        "big",
        None,
        0.0,
        100.0,
        320.0,
        200.0,
        0.0,
        49,
        0..10,
        56.0,
        1000,
        2000,
        &key_refs[1..],
    );
    // Remap logical_index 0..10 (span covers origin_index 0, and "r0" is absent -> deleted!)
    rt.reorder_mut().sync_lists(
        vec![after_del.0.clone()],
        after_del.1.split_off(0),
        &mut engine,
        0.60,
    );
    assert_ne!(
        rt.reorder().phase(),
        ReorderPhase::Dragging,
        "external deletion within mounted span must cancel active drag"
    );
}

#[test]
fn seeded_cross_list_group_empty_target_timeout_and_keyboard_a11y() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let todo_keys = ["c1", "c2"];
    let done_keys: [&str; 0] = [];
    let other_keys = ["o1"];

    let (todo, mut handles) = make_list(
        10,
        "todo",
        Some("board"),
        0.0,
        100.0,
        140.0,
        240.0,
        0.0,
        2,
        0..2,
        56.0,
        100,
        200,
        &todo_keys,
    );
    let (done, h_done) = make_list(
        11,
        "done",
        Some("board"),
        160.0,
        100.0,
        140.0,
        240.0,
        0.0,
        0,
        0..0,
        56.0,
        110,
        210,
        &done_keys,
    );
    let (other, h_other) = make_list(
        12,
        "other",
        Some("different-group"),
        320.0,
        100.0,
        140.0,
        240.0,
        0.0,
        1,
        0..1,
        56.0,
        120,
        220,
        &other_keys,
    );
    handles.extend(h_done);
    handles.extend(h_other);
    rt.reorder_mut()
        .sync_lists(vec![todo, done, other], handles, &mut engine, 0.0);

    // 1. Cross-group isolation: dragging "c1" over list 12 ("different-group") must NOT target list 12!
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Down,
        20.0,
        128.0,
        0.0,
        &[200, 100],
        8.0,
        &mut engine,
    );
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        380.0,
        128.0,
        0.05,
        &[],
        8.0,
        &mut engine,
    );
    assert_eq!(
        rt.reorder()
            .lifted_visual(&engine)
            .unwrap()
            .target_list_node,
        10
    );

    // 2. Drag "c1" over empty list 11 ("done", same group "board") -> targets list 11, before = None.
    rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Move,
        220.0,
        128.0,
        0.10,
        &[],
        8.0,
        &mut engine,
    );
    let vis = rt.reorder().lifted_visual(&engine).unwrap();
    assert_eq!(vis.target_list_node, 11);
    assert_eq!(vis.target_before_key, None);
    let (_, up_evs) = rt.reorder_mut().step_pointer_root(
        1,
        PointerPhase::Up,
        220.0,
        128.0,
        0.15,
        &[],
        8.0,
        &mut engine,
    );
    let cs = commits(&up_evs);
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].node, 11);
    assert_eq!(cs[0].format_payload(), r#"["c1",null,"todo","done"]"#);

    // 3. Holding timeout: advancing past 0.15 + 1.0s via GestureRuntime::advance wakes via next_deadline()
    //    and springs siblings back cleanly!
    assert!(rt.next_deadline().is_some());
    rt.advance(1.20, &mut engine).unwrap();
    assert_eq!(rt.reorder().phase(), ReorderPhase::Settling);
    rt.advance(3.0, &mut engine).unwrap();
    assert_eq!(rt.reorder().phase(), ReorderPhase::Idle);

    // 4. Interactive keyboard session: Space -> ArrowRight (to "done") -> Enter emits 1 commit;
    //    Escape emits 0 commits.
    rt.reorder_mut().key_begin(200, 3.1, &mut engine);
    assert_eq!(rt.reorder().phase(), ReorderPhase::KeyActive);
    rt.reorder_mut()
        .key_step(ReorderKeyDir::NextList, 3.2, &mut engine);
    let k_drop = rt.reorder_mut().key_drop(3.3, &mut engine);
    let k_cs = commits(&k_drop);
    assert_eq!(k_cs.len(), 1);
    assert_eq!(k_cs[0].node, 11);
    rt.reorder_mut().reject_hold(3.35, &mut engine);
    rt.advance(5.0, &mut engine).unwrap();

    rt.reorder_mut().key_begin(200, 5.1, &mut engine);
    let k_cancel = rt.reorder_mut().key_cancel(5.2, &mut engine);
    assert!(commits(&k_cancel).is_empty());
    assert_eq!(rt.reorder().phase(), ReorderPhase::Idle);

    // 5. Atomic screen-reader actions: row 0 ("c1") cannot move up, CAN move down & move to "done".
    let avail = rt.reorder().available_actions(200);
    assert!(!avail.can_move_up);
    assert!(avail.can_move_down);
    assert_eq!(avail.target_lists, vec![(11, "done".to_string())]);
    let step_ev = rt
        .reorder_mut()
        .step_action(200, ReorderStepAction::MoveDown, 5.3, &mut engine)
        .expect("move down commit");
    match step_ev {
        GestureProgramEvent::Commit(c) => {
            assert_eq!(c.format_payload(), r#"["c1",null,"todo","todo"]"#);
        }
        other => panic!("expected Commit, got {other:?}"),
    }

    // 6. RFC 8259 JSON escaping for keys with quotes, backslashes, commas, empty string.
    assert_eq!(
        format_reorder_drop_payload(r#"a,"b"\c"#, Some(""), "list-1", "list-2"),
        r#"["a,\"b\"\\c","","list-1","list-2"]"#
    );
}
