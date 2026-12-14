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
        document_x: origin_x,
        top_clip: 0.,
        first_y: 0.,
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
    rt.reorder_mut().sync_lists(
        vec![todo.clone(), done.clone(), other],
        handles.clone(),
        &mut engine,
        0.0,
    );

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

    // A previously eligible destination can acquire the dragged key before release.
    let mut conflict = rt.reorder().clone();
    let mut changed = done;
    changed.slots.push(todo.slots[0].clone());
    changed.slots[0].row_node = 110;
    changed.total_count = 1;
    let mut fresh = Engine::new();
    let collision = vec![todo, changed];
    for time in [0.12, 0.13] {
        conflict.sync_lists(collision.clone(), handles.clone(), &mut fresh, time);
        let returning = conflict.lifted_visual(&fresh).unwrap();
        assert_eq!(
            returning.hidden_row_node,
            Some(100),
            "hid the conflicting row"
        );
        assert_eq!(returning.target_list_node, 10);
    }
    let (_, events) =
        conflict.step_pointer_root(1, PointerPhase::Up, 220., 128., 0.15, &[], 8., &mut fresh);
    assert!(
        commits(&events).is_empty(),
        "duplicate key in former target"
    );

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

#[test]
fn release_uses_the_last_contact_and_the_current_port() {
    use exact_motion::gesture::reorder::ReorderViewport;
    for (top, clip, release, before, sync) in [
        (50., 0., 190., "d", true),
        (50., 0., 190., "d", false),
        (100., 0., 240., "d", false),
        (100., 0., 190., "c", false),
        (50., 50., 190., "d", true),
        (50., 50., 190., "d", false),
        (100., 80., 190., "c", false),
    ] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let keys = ["a", "b", "c", "d", "e"];
        let (list, handles) = make_list(
            10,
            "tasks",
            None,
            0.,
            100.,
            320.,
            200.,
            0.,
            5,
            0..5,
            50.,
            100,
            200,
            &keys,
        );
        let mut unrelated = list.clone();
        unrelated.list_node = 11;
        unrelated.slots.clear();
        unrelated.total_count = 0;
        let reorder = rt.reorder_mut();
        let mut lists = vec![list, unrelated];
        reorder.sync_lists(lists.clone(), handles.clone(), &mut engine, 0.);
        for (phase, y, time) in [
            (PointerPhase::Down, 125., 0.),
            (PointerPhase::Move, 190., 0.05),
        ] {
            reorder.step_pointer_root(1, phase, 20., y, time, &[200], 8., &mut engine);
        }
        let sample = |node| {
            assert_eq!(node, 10, "unrelated list sampled during drag");
            Some(ReorderViewport {
                document_x: 0.,
                top_clip: clip,
                origin: [0., top + clip],
                size: [320., 200. - clip],
                offset: 0.,
                maximum: 50.,
                extent: 250.,
            })
        };
        if sync {
            lists[0].viewport_origin[1] = top + clip;
            lists[0].viewport_size[1] -= clip;
            lists[0].top_clip = clip;
            let events = reorder.sync_lists(lists, handles, &mut engine, 0.07);
            assert_eq!(events.len(), 1, "snapshot lost a stationary gap change");
        }
        let events = reorder
            .refresh_viewports(sample, None, 0.08, &mut engine)
            .unwrap();
        assert_eq!(events.len(), usize::from(!sync && top != 100.));
        assert!(
            reorder.autoscroll_hint().is_none(),
            "parent clip invented travel"
        );
        if top == 50. {
            assert!(
                reorder.sibling_offset(102, &engine).abs() < 0.01,
                "mounted sibling snapped on the first sample"
            );
            engine.advance(0.085).unwrap();
            assert!(reorder.sibling_offset(102, &engine) < 0.);
        }
        assert!(reorder
            .refresh_viewports(sample, None, 0.09, &mut engine)
            .unwrap()
            .is_empty());
        let (_, events) = reorder.step_pointer_root(
            1,
            PointerPhase::Up,
            20.,
            release,
            0.10,
            &[],
            8.,
            &mut engine,
        );
        let dropped = commits(&events);
        assert_eq!(dropped.len(), 1);
        let GestureCommitKind::ReorderDrop(drop) = &dropped[0].kind else {
            panic!()
        };
        assert_eq!(
            drop.before_key.as_deref(),
            Some(before),
            "port {top}, release {release}"
        );
    }
}

#[test]
fn source_only_window_cannot_certify_a_drop_at_the_end() {
    for (contact, mounted) in [(135., 1), (245., 1), (245., 0)] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let (mut list, mut handles) = make_list(
            10,
            "tasks",
            None,
            0.,
            100.,
            320.,
            150.,
            0.,
            3,
            0..3,
            50.,
            100,
            200,
            &["a", "b", "c"],
        );
        let reorder = rt.reorder_mut();
        reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.);
        for (phase, y, time) in [
            (PointerPhase::Down, 125., 0.),
            (PointerPhase::Move, contact, 0.05),
        ] {
            reorder.step_pointer_root(1, phase, 20., y, time, &[200], 8., &mut engine);
        }
        list.slots.truncate(mounted);
        handles.truncate(mounted);
        reorder.sync_lists(vec![list], handles, &mut engine, 0.08);
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 20., contact, 0.1, &[], 8., &mut engine);
        assert!(
            commits(&events).is_empty(),
            "uncertified drop at {contact} with {mounted} mounted rows: {events:?}"
        );
    }
}

#[test]
fn changed_source_group_cancels_before_a_cross_list_release() {
    for movement in [Some(40.), Some(180.), None] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (mut a, mut handles) = make_list(
            10,
            "a",
            Some("g"),
            0.,
            0.,
            140.,
            120.,
            0.,
            2,
            0..2,
            60.,
            100,
            200,
            &["x", "y"],
        );
        let (b, more) = make_list(
            11,
            "b",
            Some("g"),
            160.,
            0.,
            140.,
            120.,
            0.,
            1,
            0..1,
            60.,
            110,
            210,
            &["z"],
        );
        handles.extend(more);
        reorder.sync_lists(vec![a.clone(), b.clone()], handles.clone(), &mut engine, 0.);
        reorder.step_pointer_root(1, PointerPhase::Down, 20., 30., 0., &[200], 8., &mut engine);
        if let Some(x) = movement {
            reorder.step_pointer_root(1, PointerPhase::Move, x, 30., 0.05, &[], 8., &mut engine);
        }
        a.group = Some("h".into());
        reorder.sync_lists(vec![a, b], handles, &mut engine, 0.08);
        let phase = reorder.phase();
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 180., 30., 0.1, &[], 8., &mut engine);
        assert!(
            commits(&events).is_empty(),
            "source left the group before release"
        );
        assert!(
            matches!(phase, ReorderPhase::Idle | ReorderPhase::Settling),
            "stale group still owns contact"
        );
    }
}

#[test]
fn autoscroll_follows_an_unresolved_source_window() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let reorder = rt.reorder_mut();
    let (mut a, mut handles) = make_list(
        10,
        "a",
        Some("g"),
        0.,
        0.,
        140.,
        120.,
        0.,
        2,
        0..2,
        120.,
        100,
        200,
        &["x", "y"],
    );
    let (b, more) = make_list(
        11,
        "b",
        Some("g"),
        160.,
        0.,
        140.,
        120.,
        0.,
        3,
        0..3,
        60.,
        110,
        210,
        &["p", "q", "r"],
    );
    handles.extend(more);
    let mut partial = a.clone();
    partial.slots.truncate(1);
    let mut visible = handles.clone();
    visible.remove(1);
    reorder.sync_lists(vec![partial, b.clone()], visible, &mut engine, 0.);
    reorder.step_pointer_root(1, PointerPhase::Down, 20., 60., 0., &[200], 8., &mut engine);
    reorder.step_pointer_root(
        1,
        PointerPhase::Move,
        180.,
        115.,
        0.05,
        &[],
        8.,
        &mut engine,
    );
    assert_eq!(reorder.autoscroll_hint().unwrap().list_node, 11);
    let (_, events) =
        reorder.step_pointer_root(1, PointerPhase::Move, 20., 115., 0.08, &[], 8., &mut engine);
    assert_eq!(
        reorder.autoscroll_hint().unwrap().list_node,
        10,
        "scrolled the previous destination"
    );
    assert!(events.is_empty());
    a.scroll_y = 100.;
    reorder.sync_lists(
        vec![a.clone(), b.clone()],
        handles.clone(),
        &mut engine,
        0.1,
    );
    let vis = reorder.lifted_visual(&engine).unwrap();
    assert_eq!(vis.target_list_node, 10);
    assert_eq!(vis.target_before_key, None);
    let (_, events) =
        reorder.step_pointer_root(1, PointerPhase::Up, 20., 115., 0.12, &[], 8., &mut engine);
    assert_eq!(
        commits(&events)[0].format_payload(),
        r#"["x",null,"a","a"]"#
    );
    for n in [2, 1, 2] {
        let mut window = a.clone();
        window.slots.truncate(n);
        reorder.sync_lists(vec![window, b.clone()], handles.clone(), &mut engine, 0.14);
        assert_eq!(
            reorder.phase(),
            ReorderPhase::Holding,
            "window change confirmed an unchanged order"
        );
    }
    a.slots[0].key = "y".into();
    a.slots[1].key = "x".into();
    reorder.sync_lists(vec![a, b], handles, &mut engine, 0.16);
    assert_ne!(reorder.phase(), ReorderPhase::Holding);
}

#[test]
fn a_fully_mounted_source_cannot_commit_after_deletion() {
    for (x, n) in [(40., 1), (180., 1), (40., 2), (180., 2)] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (mut a, handles) = make_list(
            10,
            "a",
            Some("g"),
            0.,
            0.,
            140.,
            120.,
            0.,
            n,
            0..n,
            60.,
            100,
            200,
            &["x", "y"],
        );
        let (b, _) = make_list(
            11,
            "b",
            Some("g"),
            160.,
            0.,
            140.,
            120.,
            0.,
            0,
            0..0,
            60.,
            110,
            210,
            &[],
        );
        reorder.sync_lists(vec![a.clone(), b.clone()], handles, &mut engine, 0.);
        let y = 60. * n as f64 - 30.;
        reorder.step_pointer_root(
            1,
            PointerPhase::Down,
            20.,
            y,
            0.,
            &[199 + n as u64],
            8.,
            &mut engine,
        );
        reorder.step_pointer_root(
            1,
            PointerPhase::Move,
            x,
            y + 15.,
            0.05,
            &[],
            8.,
            &mut engine,
        );
        a.slots.pop();
        a.total_count = n - 1;
        reorder.sync_lists(vec![a, b], vec![], &mut engine, 0.08);
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, x, y + 15., 0.1, &[], 8., &mut engine);
        assert!(commits(&events).is_empty(), "deleted item committed");
    }
}

#[test]
fn keyboard_drop_requires_a_move_and_a_current_gap() {
    for (start, finish, step, expected) in [
        (1, 1, false, 0),
        (1, 3, false, 0),
        (3, 1, true, 0),
        (3, 3, true, 1),
    ] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let mount = |n| {
            make_list(
                10,
                "a",
                None,
                0.,
                0.,
                140.,
                120.,
                0.,
                3,
                0..n,
                60.,
                100,
                200,
                &["x", "y", "z"],
            )
        };
        let (a, handles) = mount(start);
        reorder.sync_lists(vec![a], handles, &mut engine, 0.);
        reorder.key_begin(200, 0.01, &mut engine);
        if step {
            reorder.key_step(ReorderKeyDir::Down, 0.02, &mut engine);
            reorder.key_step(ReorderKeyDir::Down, 0.03, &mut engine);
        }
        let (a, handles) = mount(finish);
        reorder.sync_lists(vec![a], handles, &mut engine, 0.05);
        let events = reorder.key_drop(0.08, &mut engine);
        assert_eq!(
            commits(&events).len(),
            expected,
            "keyboard window {start} to {finish}, step {step}"
        );
    }
}

#[test]
fn armed_snapshot_reindexes_a_surviving_grip() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let reorder = rt.reorder_mut();
    let (mut list, mut handles) = make_list(
        10,
        "a",
        None,
        0.,
        0.,
        180.,
        240.,
        0.,
        4,
        0..4,
        60.,
        100,
        200,
        &["x", "a", "b", "c"],
    );
    reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.);
    reorder.step_pointer_root(
        1,
        PointerPhase::Down,
        20.,
        150.,
        0.,
        &[202],
        8.,
        &mut engine,
    );
    list.slots.remove(0);
    handles.remove(0);
    list.total_count -= 1;
    for slot in &mut list.slots {
        slot.logical_index -= 1;
        slot.y -= 60.;
    }
    reorder.sync_lists(vec![list], handles, &mut engine, 0.01);
    reorder.step_pointer_root(1, PointerPhase::Move, 20., 210., 0.05, &[], 8., &mut engine);
    let (_, events) =
        reorder.step_pointer_root(1, PointerPhase::Up, 20., 220., 0.1, &[], 8., &mut engine);
    assert_eq!(
        commits(&events).len(),
        1,
        "stale armed index suppressed a move"
    );
}

#[test]
fn covered_source_fades_without_springing_to_zero() {
    for live in [false, true] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (mut list, handles) = make_list(
            10,
            "a",
            None,
            120.,
            300.,
            180.,
            180.,
            0.,
            3,
            0..3,
            60.,
            100,
            200,
            &["x", "y", "z"],
        );
        reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.);
        reorder.step_pointer_root(
            1,
            PointerPhase::Down,
            140.,
            330.,
            0.,
            &[200],
            8.,
            &mut engine,
        );
        reorder.step_pointer_root(
            1,
            PointerPhase::Move,
            140.,
            410.,
            0.05,
            &[],
            8.,
            &mut engine,
        );
        list.viewport_size = [0., 0.];
        list.viewport_origin = [0., 0.];
        if live {
            assert!(reorder
                .refresh_viewports(|_| None, None, 0.08, &mut engine)
                .is_none());
            reorder.cancel(0.08, &mut engine);
        } else {
            for t in [0.08, 0.09] {
                reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, t);
            }
        }
        engine.advance(0.13).unwrap();
        let visual = reorder.lifted_visual(&engine).unwrap();
        assert!(
            visual.opacity < 1. && visual.dx.abs() < 0.01,
            "covered source used as spring destination: {visual:?}"
        );
    }
}

#[test]
fn virtualized_source_uses_its_known_successor_after_an_index_shift() {
    for (keys, start, expected) in [
        (vec!["b", "c", "d", "e", "f"], 2, 1),
        (vec!["x", "a", "b", "c", "d", "e", "f"], 3, 0),
    ] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (a, handles) = make_list(
            10,
            "a",
            None,
            0.,
            0.,
            180.,
            180.,
            0.,
            6,
            0..3,
            60.,
            100,
            200,
            &["a", "b", "c", "d", "e", "f"],
        );
        reorder.sync_lists(vec![a], handles, &mut engine, 0.);
        reorder.step_pointer_root(1, PointerPhase::Down, 20., 90., 0., &[201], 8., &mut engine);
        reorder.step_pointer_root(1, PointerPhase::Move, 20., 10., 0.04, &[], 8., &mut engine);
        let (next, more) = make_list(
            10,
            "a",
            None,
            0.,
            0.,
            180.,
            180.,
            start as f64 * 60.,
            keys.len(),
            start..keys.len(),
            60.,
            110,
            210,
            &keys,
        );
        reorder.sync_lists(vec![next], more, &mut engine, 0.06);
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 20., 10., 0.08, &[], 8., &mut engine);
        assert_eq!(
            commits(&events).len(),
            expected,
            "stale offscreen index for {keys:?}"
        );
    }
}

#[test]
fn a_new_unmounted_successor_invalidates_the_old_logical_end() {
    for intermediate in [true, false] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let mount = |n, range| {
            make_list(
                10,
                "a",
                None,
                0.,
                0.,
                180.,
                120.,
                0.,
                n,
                range,
                60.,
                100,
                200,
                &["x", "y"],
            )
        };
        let (a, handles) = mount(2, 0..2);
        reorder.sync_lists(vec![a], handles, &mut engine, 0.);
        reorder.step_pointer_root(1, PointerPhase::Down, 20., 30., 0., &[200], 8., &mut engine);
        reorder.step_pointer_root(1, PointerPhase::Move, 20., 110., 0.04, &[], 8., &mut engine);
        for (n, range, t) in [(1, 0..1, 0.05), (2, 0..1, 0.06), (2, 1..2, 0.07)] {
            if !intermediate && n == 2 && range.start == 0 {
                continue;
            }
            let (a, handles) = mount(n, range);
            reorder.sync_lists(vec![a], handles, &mut engine, t);
        }
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 20., 110., 0.08, &[], 8., &mut engine);
        assert_eq!(
            commits(&events).len(),
            1,
            "stale logical end suppressed the drop"
        );
    }
}

#[test]
fn horizontal_hit_inset_never_moves_the_returning_row() {
    use exact_motion::gesture::reorder::ReorderViewport;
    for cancel in [true, false] {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (mut list, handles) = make_list(
            10,
            "a",
            None,
            0.,
            0.,
            320.,
            120.,
            0.,
            2,
            0..2,
            60.,
            100,
            200,
            &["x", "y"],
        );
        list.viewport_origin[0] = 44.;
        list.viewport_size[0] = 276.;
        reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.);
        reorder.step_pointer_root(1, PointerPhase::Down, 75., 30., 0., &[200], 8., &mut engine);
        assert!(reorder.measure_armed_row(|_| Some(ReorderViewport {
            origin: [0., 0.],
            size: [320., 60.],
            ..Default::default()
        })));
        reorder.step_pointer_root(1, PointerPhase::Move, 75., 110., 0.04, &[], 8., &mut engine);
        if cancel {
            reorder.cancel(0.05, &mut engine);
        } else {
            reorder.step_pointer_root(1, PointerPhase::Up, 75., 110., 0.05, &[], 8., &mut engine);
            list.slots[0].key = "y".into();
            list.slots[1].key = "x".into();
        }
        reorder.sync_lists(vec![list], handles, &mut engine, 0.07);
        engine.advance(0.1).unwrap();
        let vis = reorder.lifted_visual(&engine).unwrap();
        assert!(
            vis.dx.abs() < 0.01,
            "lift moved sideways on return: {vis:?}"
        );
    }
}

#[test]
fn uncommitted_returns_use_the_measured_source_after_parent_motion() {
    use exact_motion::gesture::reorder::REORDER_OVERLAY_NODE;
    for (exit, clip) in ["no-op", "rejection", "timeout"]
        .into_iter()
        .flat_map(|exit| [(exit, 0.), (exit, 20.)])
    {
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (mut list, handles) = make_list(
            10,
            "a",
            None,
            0.,
            100.,
            320.,
            120.,
            0.,
            2,
            0..2,
            60.,
            100,
            200,
            &["x", "y"],
        );
        reorder.sync_lists(vec![list.clone()], handles.clone(), &mut engine, 0.);
        reorder.step_pointer_root(
            1,
            PointerPhase::Down,
            75.,
            130.,
            0.,
            &[200],
            8.,
            &mut engine,
        );
        let y = if exit == "no-op" { 115. } else { 190. };
        reorder.step_pointer_root(1, PointerPhase::Move, 75., y, 0.04, &[], 8., &mut engine);
        list.viewport_origin[1] -= 20. - clip;
        list.top_clip = clip;
        list.viewport_size[1] -= list.top_clip;
        reorder.sync_lists(vec![list], handles, &mut engine, 0.05);
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 75., y, 0.07, &[], 8., &mut engine);
        assert_eq!(commits(&events).len(), usize::from(exit != "no-op"));
        match exit {
            "rejection" => {
                reorder.reject_hold(0.09, &mut engine);
            }
            "timeout" => {
                reorder.advance(0.1 + REORDER_HOLD_TIMEOUT_S, &mut engine);
            }
            _ => {}
        }
        let target = engine
            .target(REORDER_OVERLAY_NODE, Property::Translate)
            .unwrap();
        assert_eq!(target.y, -20., "{exit} missed the moving source");
    }
}

#[test]
fn screen_reader_moves_only_offer_and_commit_known_gaps() {
    fn payload(event: GestureProgramEvent) -> String {
        let GestureProgramEvent::Commit(commit) = event else {
            panic!("expected a reorder commit");
        };
        commit.format_payload()
    }

    use ReorderStepAction::{MoveDown, MoveToList, MoveUp};
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    let reorder = rt.reorder_mut();
    let (source, handles) = make_list(
        10,
        "tasks",
        Some("work"),
        0.,
        0.,
        320.,
        200.,
        0.,
        4,
        0..4,
        50.,
        100,
        200,
        &["a", "b", "c", "d"],
    );
    let (dest, _) = make_list(
        11,
        "done",
        Some("work"),
        320.,
        0.,
        320.,
        200.,
        0.,
        3,
        0..3,
        50.,
        300,
        400,
        &["e", "f", "g"],
    );
    for (count, window, expected) in [
        (3, 0..3, Some(r#"["b",null,"tasks","done"]"#)),
        (3, 0..0, None),
        (3, 1..2, Some(r#"["b","f","tasks","done"]"#)),
        (0, 0..0, Some(r#"["b",null,"tasks","done"]"#)),
    ] {
        let mut target = dest.clone();
        target.total_count = count;
        target.slots = dest.slots[window].to_vec();
        reorder.sync_lists(
            vec![source.clone(), target],
            handles.clone(),
            &mut engine,
            0.,
        );
        let offered = reorder.available_actions(201).target_lists;
        let event = reorder.step_action(201, MoveToList(11), 0., &mut engine);
        let actual = event.map(payload);
        assert_eq!(
            actual.as_deref(),
            expected,
            "unmounted destination became an append"
        );
        assert_eq!(
            offered.iter().map(|(id, _)| *id).next(),
            expected.map(|_| 11)
        );
    }
    for (mounted, up, down) in [
        (&[0, 1, 2, 3][..], true, true),
        (&[1, 2][..], false, false),
        (&[0, 1, 3][..], true, false),
        (&[1, 2, 3][..], false, true),
    ] {
        let mut list = source.clone();
        list.slots.retain(|s| mounted.contains(&s.logical_index));
        reorder.sync_lists(vec![list], handles.clone(), &mut engine, 0.);
        let actions = reorder.available_actions(201);
        assert_eq!(
            (actions.can_move_up, actions.can_move_down),
            (up, down),
            "mounted {mounted:?}"
        );
        for (action, expected) in [
            (MoveUp, up.then_some(r#"["b","a","tasks","tasks"]"#)),
            (MoveDown, down.then_some(r#"["b","d","tasks","tasks"]"#)),
        ] {
            let event = reorder.step_action(201, action, 0., &mut engine);
            assert_eq!(
                event.map(payload).as_deref(),
                expected,
                "{action:?} with {mounted:?}"
            );
        }
    }
}

mod clipping;
