//! Integration and W1 seeded-failure tests for `LLP 1215.000` and `LLP 1215.001`.

use exact_motion::gesture::{
    EdgeDistances, EdgeYield, GestureArena, GestureError, GestureEvent, GestureEventKind,
    GesturePayload, GestureScript, GestureSpec, PanAxes, PointerPhase, PointerSample, Relation,
    ScrollAxes, ScrollDecision, ScrollPolicy, SequenceMode, TouchAction, MAX_COMBINATOR_DEPTH,
    MAX_CONTACTS, SWIPE_EDGE,
};
use exact_motion::{Change, Engine, Property, Value};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::Path;

fn observe_val(engine: &mut Engine, node: u64, property: Property, value: Value, time_s: f64) {
    if time_s > engine.now() {
        engine.advance(time_s).expect("advance");
    }
    engine
        .observe(Change {
            node,
            property,
            value,
            velocity: None,
        })
        .expect("observe");
    engine.frame();
}

fn assert_exact_once_invariants(events: &[GestureEvent]) -> Result<(), String> {
    let mut active: BTreeMap<exact_motion::gesture::GestureId, usize> = BTreeMap::new();
    for ev in events {
        match ev.kind {
            GestureEventKind::Began => {
                let count = active.entry(ev.gesture_id).or_insert(0);
                if *count != 0 {
                    return Err(format!(
                        "gesture {:?} emitted Began while already active",
                        ev.gesture_id
                    ));
                }
                *count = 1;
            }
            GestureEventKind::Changed => {
                if active.get(&ev.gesture_id).copied().unwrap_or(0) != 1 {
                    return Err(format!(
                        "gesture {:?} emitted Changed while not active",
                        ev.gesture_id
                    ));
                }
            }
            GestureEventKind::Ended | GestureEventKind::Cancelled => {
                let count = active.get(&ev.gesture_id).copied().unwrap_or(0);
                if count != 1 {
                    return Err(format!(
                        "gesture {:?} terminated without matching active Began (count={count})",
                        ev.gesture_id
                    ));
                }
                active.insert(ev.gesture_id, 0);
            }
        }
    }
    for (id, count) in active {
        if count != 0 {
            return Err(format!(
                "gesture {id:?} leaked active without terminal event"
            ));
        }
    }
    Ok(())
}

/// Property `1215.000/exact-once-contact-release` (D1, E6, P12).
#[test]
fn seeded_exact_once_release_and_isolation() {
    // 1. Source scan: zero process-wide `static` or `thread_local!` in `motion/src/gesture/`.
    let gesture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gesture");
    let mut stack = vec![gesture_dir];
    let mut scanned = 0usize;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read gesture dir") {
            let p = entry.expect("dir entry").path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") {
                scanned += 1;
                let src = std::fs::read_to_string(&p).expect("read source");
                for (lineno, line) in src.lines().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    assert!(
                        !trimmed.contains("thread_local!")
                            && !trimmed.starts_with("static ")
                            && !trimmed.starts_with("pub static "),
                        "forbidden process-wide static/thread_local in {}:{}: {}",
                        p.display(),
                        lineno + 1,
                        trimmed
                    );
                }
            }
        }
    }
    assert!(scanned >= 6, "expected to scan gesture module sources");

    // 2. Exercise every terminal path: Up, Cancel, LostCapture, Cancel+LostCapture,
    // duplicate Down, detach_node, set_node_enabled(false), interrupt_all.
    let mut arena = GestureArena::new();
    let pan = arena
        .register(
            10,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let mut trace = Vec::new();

    // Path A: normal Up
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.0),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                120.0,
                50.0,
                0.016,
            ))
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(1, PointerPhase::Up, 140.0, 50.0, 0.032))
            .unwrap(),
    );

    // Path B: Cancel followed immediately by LostCapture (browser double-cancel)
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.1),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                130.0,
                50.0,
                0.116,
            ))
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Cancel,
                130.0,
                50.0,
                0.132,
            ))
            .unwrap(),
    );
    let dup = arena
        .step(PointerSample::new(
            1,
            PointerPhase::LostCapture,
            130.0,
            50.0,
            0.133,
        ))
        .unwrap();
    assert!(dup.is_empty(), "post-Cancel LostCapture must be a no-op");

    // Path C: LostCapture alone
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.2),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                130.0,
                50.0,
                0.216,
            ))
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::LostCapture,
                130.0,
                50.0,
                0.232,
            ))
            .unwrap(),
    );

    // Path D: duplicate Down on live pointer_id (dropped OS Up)
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.3),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                130.0,
                50.0,
                0.316,
            ))
            .unwrap(),
    );
    let dup_down = arena
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 200.0, 50.0, 0.332),
            &[10],
        )
        .unwrap();
    assert_eq!(dup_down.len(), 1);
    assert_eq!(dup_down[0].kind, GestureEventKind::Cancelled);
    trace.extend(dup_down);
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                230.0,
                50.0,
                0.348,
            ))
            .unwrap(),
    );

    // Path E: set_node_enabled(false) mid-gesture + zero mid-contact resurrection on subsequent Move
    let disable_ev = arena.set_node_enabled(10, false);
    assert_eq!(disable_ev.len(), 1);
    assert_eq!(disable_ev[0].kind, GestureEventKind::Cancelled);
    trace.extend(disable_ev);
    let after_disable = arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            260.0,
            50.0,
            0.376,
        ))
        .unwrap();
    assert!(
        after_disable.is_empty(),
        "disabled node must not resurrect mid-contact"
    );
    trace.extend(
        arena
            .step(PointerSample::new(1, PointerPhase::Up, 260.0, 50.0, 0.390))
            .unwrap(),
    );
    let _ = arena.set_node_enabled(10, true);

    // Path F: interrupt_all mid-gesture + subsequent Move ignored
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.5),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                130.0,
                50.0,
                0.516,
            ))
            .unwrap(),
    );
    let intr = arena.interrupt_all(0.532).unwrap();
    assert_eq!(intr.len(), 1);
    assert_eq!(intr[0].kind, GestureEventKind::Cancelled);
    trace.extend(intr);
    assert!(arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            160.0,
            50.0,
            0.548
        ))
        .unwrap()
        .is_empty());
    assert!(arena
        .step(PointerSample::new(1, PointerPhase::Up, 160.0, 50.0, 0.560))
        .unwrap()
        .is_empty());

    // Path G: detach_node mid-gesture
    trace.extend(
        arena
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.6),
                &[10],
            )
            .unwrap(),
    );
    trace.extend(
        arena
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                130.0,
                50.0,
                0.616,
            ))
            .unwrap(),
    );
    let detach_ev = arena.detach_node(10);
    assert_eq!(detach_ev.len(), 1);
    assert_eq!(detach_ev[0].gesture_id, pan);
    assert_eq!(detach_ev[0].kind, GestureEventKind::Cancelled);
    trace.extend(detach_ev);
    assert!(arena
        .step(PointerSample::new(1, PointerPhase::Up, 130.0, 50.0, 0.648))
        .unwrap()
        .is_empty());
    assert_exact_once_invariants(&trace).expect("exact-once trace invariant");

    // 3. W1 seeded failure double: dropping LostCapture teardown MUST be refused by our checker.
    let mut broken_trace = trace.clone();
    broken_trace.push(GestureEvent {
        gesture_id: pan,
        node: 10,
        kind: GestureEventKind::Began,
        time_s: 1.0,
        payload: GesturePayload::Pan {
            x: 100.0,
            y: 50.0,
            translation: [0.0, 0.0],
            velocity: [0.0, 0.0],
            pointers: 1,
        },
    });
    assert!(
        assert_exact_once_invariants(&broken_trace).is_err(),
        "W1 seeded failure: missing LostCapture terminal event must be refused"
    );

    // 4. Validation refusals: backwards clock, NaN, MAX_CONTACTS overflow.
    let err = arena.step(PointerSample::new(1, PointerPhase::Move, 10.0, 10.0, 0.1));
    assert!(matches!(err, Err(GestureError::InvalidSample(_))));
    let err = arena.step_down(
        PointerSample::new(1, PointerPhase::Down, f64::NAN, 10.0, 1.0),
        &[10],
    );
    assert!(matches!(err, Err(GestureError::InvalidSample(_))));
    let mut cap_arena = GestureArena::new();
    for p in 0..MAX_CONTACTS as u32 {
        cap_arena
            .step_down(
                PointerSample::new(p, PointerPhase::Down, 10.0, 10.0, 0.0),
                &[1],
            )
            .unwrap();
    }
    let overflow = cap_arena.step_down(
        PointerSample::new(99, PointerPhase::Down, 10.0, 10.0, 0.01),
        &[1],
    );
    assert!(matches!(overflow, Err(GestureError::ContactLimitExceeded)));

    // 5. Two independent GestureArena instances interleaved on one thread stay strictly isolated.
    let mut a1 = GestureArena::new();
    let mut a2 = GestureArena::new();
    let g1 = a1
        .register(
            1,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let g2 = a2
        .register(
            1,
            GestureSpec::pan(PanAxes::Vertical),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    assert_eq!(
        g1, g2,
        "fresh arenas allocate independent session-scoped IDs"
    );
    a1.step_down(
        PointerSample::new(1, PointerPhase::Down, 50.0, 50.0, 0.0),
        &[1],
    )
    .unwrap();
    a2.step_down(
        PointerSample::new(1, PointerPhase::Down, 50.0, 50.0, 10.0),
        &[1],
    )
    .unwrap();
    let e1 = a1
        .step(PointerSample::new(1, PointerPhase::Move, 80.0, 50.0, 0.02))
        .unwrap();
    let e2 = a2
        .step(PointerSample::new(1, PointerPhase::Move, 50.0, 80.0, 10.02))
        .unwrap();
    assert_eq!(e1.len(), 1);
    assert_eq!(e1[0].kind, GestureEventKind::Began);
    assert_eq!(e2.len(), 1);
    assert_eq!(e2[0].kind, GestureEventKind::Began);
}

/// Property `1215.000/composable-recognizers-and-cycles` (D2, P13).
#[test]
fn seeded_combinators_deadlines_and_cycle_refusal() {
    // 1. Sequence(LongPress, Pan, OnFirstBegan): zero-jump drag-to-reorder handoff.
    let mut arena = GestureArena::new();
    let lp = arena
        .register(1, GestureSpec::long_press(0.30), ScrollPolicy::BlockScroll)
        .unwrap();
    let pan = arena
        .register(1, GestureSpec::pan(PanAxes::Any), ScrollPolicy::BlockScroll)
        .unwrap();
    arena
        .add_relation(Relation::Sequence {
            first: lp,
            second: pan,
            mode: SequenceMode::OnFirstBegan,
        })
        .unwrap();

    arena
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
            &[1],
        )
        .unwrap();
    // Moving before LongPress fires does NOT start Pan because Sequence blocks it.
    let early = arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            104.0,
            100.0,
            0.10,
        ))
        .unwrap();
    assert!(early.is_empty());
    assert_eq!(arena.next_deadline(), Some(0.30));
    let lp_ev = arena.advance(0.30).unwrap();
    assert_eq!(lp_ev.len(), 1);
    assert_eq!(lp_ev[0].gesture_id, lp);
    assert_eq!(lp_ev[0].kind, GestureEventKind::Began);

    // Now move past SLOP: Pan begins with zero jump (translation == [0, 0]), then moves cleanly.
    let pan_began = arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            114.0,
            100.0,
            0.35,
        ))
        .unwrap();
    assert!(pan_began
        .iter()
        .any(|e| e.gesture_id == pan && e.kind == GestureEventKind::Began));
    let began_ev = pan_began.iter().find(|e| e.gesture_id == pan).unwrap();
    match began_ev.payload {
        GesturePayload::Pan { translation, .. } => assert_eq!(translation, [0.0, 0.0]),
        other => panic!("expected Pan payload, got {other:?}"),
    }
    let pan_moved = arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            134.0,
            110.0,
            0.40,
        ))
        .unwrap();
    let ch = pan_moved.iter().find(|e| e.gesture_id == pan).unwrap();
    match ch.payload {
        GesturePayload::Pan { translation, .. } => {
            assert!((translation[0] - 20.0).abs() < 1e-9);
            assert!((translation[1] - 10.0).abs() < 1e-9);
        }
        other => panic!("expected Pan payload, got {other:?}"),
    }
    let end_ev = arena
        .step(PointerSample::new(1, PointerPhase::Up, 134.0, 110.0, 0.45))
        .unwrap();
    assert!(end_ev
        .iter()
        .any(|e| e.gesture_id == lp && e.kind == GestureEventKind::Ended));
    assert!(end_ev
        .iter()
        .any(|e| e.gesture_id == pan && e.kind == GestureEventKind::Ended));
    assert_eq!(
        arena.next_deadline(),
        None,
        "idle arena must return None deadline"
    );

    // 2. Sequence(Tap, Pan, OnFirstEnded { max_gap_s: 0.25 }): expires cleanly on deadline.
    let mut seq_end = GestureArena::new();
    let t = seq_end
        .register(2, GestureSpec::tap(), ScrollPolicy::DirectionalLock)
        .unwrap();
    let p = seq_end
        .register(
            2,
            GestureSpec::pan(PanAxes::Vertical),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    seq_end
        .add_relation(Relation::Sequence {
            first: t,
            second: p,
            mode: SequenceMode::OnFirstEnded { max_gap_s: 0.25 },
        })
        .unwrap();
    seq_end
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 50.0, 50.0, 0.0),
            &[2],
        )
        .unwrap();
    let tap_ev = seq_end
        .step(PointerSample::new(1, PointerPhase::Up, 50.0, 50.0, 0.05))
        .unwrap();
    assert_eq!(tap_ev.len(), 2, "discrete Tap emits [Began, Ended]");
    assert_eq!(seq_end.next_deadline(), Some(0.30));
    seq_end.advance(0.31).unwrap();
    assert_eq!(seq_end.next_deadline(), None);
    // After expiry, Pan is blocked again until Tap fires.
    seq_end
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 50.0, 50.0, 0.40),
            &[2],
        )
        .unwrap();
    let blocked = seq_end
        .step(PointerSample::new(1, PointerPhase::Move, 50.0, 80.0, 0.45))
        .unwrap();
    assert!(
        blocked.is_empty(),
        "expired Sequence(OnFirstEnded) must not unlock second"
    );
    seq_end
        .step(PointerSample::new(1, PointerPhase::Up, 50.0, 80.0, 0.50))
        .unwrap();

    // 3. RequireFailure(Tap(1), Tap(2)): PendingRecognition flushes at deadline, suppresses on double-tap.
    let mut rf = GestureArena::new();
    let single = rf
        .register(3, GestureSpec::tap(), ScrollPolicy::DirectionalLock)
        .unwrap();
    let double = rf
        .register(3, GestureSpec::multi_tap(2), ScrollPolicy::DirectionalLock)
        .unwrap();
    rf.add_relation(Relation::RequireFailure {
        waiter: single,
        dependency: double,
    })
    .unwrap();

    // Case 3a: single tap waits until double-tap gap expires, then flushes [Began, Ended].
    rf.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
        &[3],
    )
    .unwrap();
    let up = rf
        .step(PointerSample::new(1, PointerPhase::Up, 100.0, 100.0, 0.05))
        .unwrap();
    assert!(
        up.is_empty(),
        "single tap must stay PendingRecognition until double tap fails"
    );
    let dl = rf.next_deadline().expect("double tap gap deadline");
    assert!((dl - 0.35).abs() < 1e-9);
    let flushed = rf.advance(0.36).unwrap();
    assert_eq!(flushed.len(), 2);
    assert_eq!(flushed[0].gesture_id, single);
    assert_eq!(flushed[0].kind, GestureEventKind::Began);
    assert_eq!(flushed[1].gesture_id, single);
    assert_eq!(flushed[1].kind, GestureEventKind::Ended);

    // Case 3b: double tap succeeds -> single tap is suppressed completely.
    rf.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 1.0),
        &[3],
    )
    .unwrap();
    assert!(rf
        .step(PointerSample::new(1, PointerPhase::Up, 100.0, 100.0, 1.05))
        .unwrap()
        .is_empty());
    rf.step_down(
        PointerSample::new(1, PointerPhase::Down, 102.0, 101.0, 1.15),
        &[3],
    )
    .unwrap();
    let dbl = rf
        .step(PointerSample::new(1, PointerPhase::Up, 102.0, 101.0, 1.20))
        .unwrap();
    assert_eq!(dbl.len(), 2);
    assert!(dbl.iter().all(|e| e.gesture_id == double));
    assert!(
        rf.advance(2.0).unwrap().is_empty(),
        "suppressed single tap must never fire"
    );

    // 4. Simultaneous(Pan, Pinch, Rotate) all active together.
    let mut sim = GestureArena::new();
    let mut sp_spec = GestureSpec::pan(PanAxes::Any);
    if let GestureSpec::Pan { max_pointers, .. } = &mut sp_spec {
        *max_pointers = 2;
    }
    let sp = sim.register(4, sp_spec, ScrollPolicy::BlockScroll).unwrap();
    let sz = sim
        .register(4, GestureSpec::pinch(), ScrollPolicy::BlockScroll)
        .unwrap();
    let sr = sim
        .register(4, GestureSpec::rotate(), ScrollPolicy::BlockScroll)
        .unwrap();
    sim.add_relation(Relation::Simultaneous(sp, sz)).unwrap();
    sim.add_relation(Relation::Simultaneous(sp, sr)).unwrap();
    sim.add_relation(Relation::Simultaneous(sz, sr)).unwrap();
    sim.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
        &[4],
    )
    .unwrap();
    sim.step_down(
        PointerSample::new(2, PointerPhase::Down, 200.0, 100.0, 0.001),
        &[4],
    )
    .unwrap();
    let ev = sim
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            220.0,
            160.0,
            0.020,
        ))
        .unwrap();
    assert!(ev
        .iter()
        .any(|e| e.gesture_id == sp && e.kind == GestureEventKind::Began));
    assert!(ev
        .iter()
        .any(|e| e.gesture_id == sz && e.kind == GestureEventKind::Began));
    assert!(ev
        .iter()
        .any(|e| e.gesture_id == sr && e.kind == GestureEventKind::Began));

    // 5. Exclusive preemption ordering: loser::Cancelled strictly BEFORE winner::Began.
    let mut exc = GestureArena::new();
    let loser = exc
        .register(5, GestureSpec::pan(PanAxes::Any), ScrollPolicy::BlockScroll)
        .unwrap();
    let winner = exc
        .register(5, GestureSpec::pinch(), ScrollPolicy::BlockScroll)
        .unwrap();
    exc.add_relation(Relation::Exclusive { winner, loser })
        .unwrap();
    exc.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
        &[5],
    )
    .unwrap();
    let b1 = exc
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            120.0,
            100.0,
            0.016,
        ))
        .unwrap();
    assert_eq!(b1[0].gesture_id, loser);
    assert_eq!(b1[0].kind, GestureEventKind::Began);
    exc.step_down(
        PointerSample::new(2, PointerPhase::Down, 200.0, 100.0, 0.032),
        &[5],
    )
    .unwrap();
    let preempt = exc
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            260.0,
            100.0,
            0.048,
        ))
        .unwrap();
    let cancel_pos = preempt
        .iter()
        .position(|e| e.gesture_id == loser && e.kind == GestureEventKind::Cancelled);
    let win_pos = preempt
        .iter()
        .position(|e| e.gesture_id == winner && e.kind == GestureEventKind::Began);
    assert!(cancel_pos.is_some() && win_pos.is_some());
    assert!(
        cancel_pos.unwrap() < win_pos.unwrap(),
        "Exclusive must emit loser::Cancelled before winner::Began"
    );

    // 6. Default inner-before-outer vs disjoint two-handed simultaneous touches.
    let mut hier = GestureArena::new();
    let outer = hier
        .register(
            10,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let inner = hier
        .register(
            11,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let sibling = hier
        .register(
            12,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    hier.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.0),
        &[11, 10],
    )
    .unwrap();
    hier.step_down(
        PointerSample::new(2, PointerPhase::Down, 300.0, 50.0, 0.005),
        &[12],
    )
    .unwrap();
    let e_in = hier
        .step(PointerSample::new(1, PointerPhase::Move, 120.0, 50.0, 0.02))
        .unwrap();
    let e_sib = hier
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            320.0,
            50.0,
            0.025,
        ))
        .unwrap();
    assert_eq!(e_in.len(), 1);
    assert_eq!(e_in[0].gesture_id, inner);
    assert_eq!(e_sib.len(), 1);
    assert_eq!(e_sib[0].gesture_id, sibling);
    assert_ne!(e_in[0].gesture_id, outer);

    // 7. Fail-closed relation refusals: self-edge, contradiction, mixed cycle, depth > MAX_COMBINATOR_DEPTH.
    let mut bad = GestureArena::new();
    let a = bad
        .register(1, GestureSpec::tap(), ScrollPolicy::DirectionalLock)
        .unwrap();
    let b = bad
        .register(
            1,
            GestureSpec::pan(PanAxes::Any),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    assert!(matches!(
        bad.add_relation(Relation::Simultaneous(a, a)),
        Err(GestureError::ConflictingRelation(_))
    ));
    bad.add_relation(Relation::Simultaneous(a, b)).unwrap();
    assert!(matches!(
        bad.add_relation(Relation::Exclusive {
            winner: a,
            loser: b
        }),
        Err(GestureError::ConflictingRelation(_))
    ));
    let mut cyc = GestureArena::new();
    let c1 = cyc
        .register(1, GestureSpec::tap(), ScrollPolicy::DirectionalLock)
        .unwrap();
    let c2 = cyc
        .register(
            1,
            GestureSpec::pan(PanAxes::Any),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    cyc.add_relation(Relation::Sequence {
        first: c1,
        second: c2,
        mode: SequenceMode::OnFirstBegan,
    })
    .unwrap();
    // Mixed cycle: Sequence(c1 -> c2) + RequireFailure(waiter=c1, dep=c2) => cycle c1 -> c2 -> c1!
    assert!(matches!(
        cyc.add_relation(Relation::RequireFailure {
            waiter: c1,
            dependency: c2,
        }),
        Err(GestureError::CyclicRelation)
    ));
    let mut deep = GestureArena::new();
    let mut ids = Vec::new();
    for _ in 0..=(MAX_COMBINATOR_DEPTH + 1) {
        ids.push(
            deep.register(1, GestureSpec::tap(), ScrollPolicy::DirectionalLock)
                .unwrap(),
        );
    }
    for i in 0..MAX_COMBINATOR_DEPTH {
        deep.add_relation(Relation::RequireFailure {
            waiter: ids[i],
            dependency: ids[i + 1],
        })
        .unwrap();
    }
    assert!(matches!(
        deep.add_relation(Relation::RequireFailure {
            waiter: ids[MAX_COMBINATOR_DEPTH],
            dependency: ids[MAX_COMBINATOR_DEPTH + 1],
        }),
        Err(GestureError::DepthExceeded)
    ));
}

/// Property `1215.000/scroll-arbitration-and-touch-action` (D3, E14, P11).
#[test]
fn seeded_nested_scroll_arbitration_and_touch_action() {
    let mut arena = GestureArena::new();
    let yield_h = arena
        .register(
            1,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::YieldToScroll,
        )
        .unwrap();
    let block_h = arena
        .register(
            2,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let sim_v = arena
        .register(
            3,
            GestureSpec::pan(PanAxes::Vertical),
            ScrollPolicy::SimultaneousWithScroll,
        )
        .unwrap();
    let dir_h = arena
        .register(
            4,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    let dir_v = arena
        .register(
            5,
            GestureSpec::pan(PanAxes::Vertical),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();

    assert_eq!(
        arena.scroll_arbitration(yield_h, ScrollAxes::Vertical),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: false,
            block_scroll_intercept: false,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(yield_h, ScrollAxes::Horizontal),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: true,
            block_scroll_intercept: false,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(block_h, ScrollAxes::Vertical),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: false,
            block_scroll_intercept: true,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(sim_v, ScrollAxes::Vertical),
        Some(ScrollDecision {
            allow_simultaneous: true,
            require_scroll_failure: false,
            block_scroll_intercept: false,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(dir_h, ScrollAxes::Vertical),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: false,
            block_scroll_intercept: false,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(dir_h, ScrollAxes::Horizontal),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: false,
            block_scroll_intercept: true,
        })
    );
    assert_eq!(
        arena.scroll_arbitration(dir_v, ScrollAxes::Horizontal),
        Some(ScrollDecision {
            allow_simultaneous: false,
            require_scroll_failure: false,
            block_scroll_intercept: false,
        })
    );

    // 6-bit TouchAction intersection & canonical CSS strings.
    assert_eq!(arena.touch_action_for_node(4).as_css(), "pan-y pinch-zoom");
    assert_eq!(arena.touch_action_for_node(5).as_css(), "pan-x pinch-zoom");
    arena
        .register(6, GestureSpec::multi_tap(2), ScrollPolicy::DirectionalLock)
        .unwrap();
    assert_eq!(arena.touch_action_for_node(6).as_css(), "manipulation");
    arena
        .register(7, GestureSpec::pinch(), ScrollPolicy::DirectionalLock)
        .unwrap();
    assert_eq!(arena.touch_action_for_node(7).as_css(), "pan-x pan-y");
    arena
        .register(
            7,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    arena
        .register(
            7,
            GestureSpec::pan(PanAxes::Vertical),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    assert_eq!(arena.touch_action_for_node(7), TouchAction::NONE);
    assert_eq!(arena.touch_action_for_node(7).as_css(), "none");

    // 45° off-axis vertical drag immediately fails a Horizontal Pan recognizer.
    arena
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
            &[4],
        )
        .unwrap();
    assert!(arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            102.0,
            120.0,
            0.02
        ))
        .unwrap()
        .is_empty());
    assert!(arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            160.0,
            120.0,
            0.04
        ))
        .unwrap()
        .is_empty());
    arena
        .step(PointerSample::new(1, PointerPhase::Up, 160.0, 120.0, 0.06))
        .unwrap();

    // System edge yield: Leading (LTR & RTL via leading edge distance) + BothEdges (Android).
    let mut edge_arena = GestureArena::new();
    edge_arena
        .register(
            20,
            GestureSpec::pan(PanAxes::Horizontal),
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();
    edge_arena
        .register(
            21,
            GestureSpec::Pan {
                axes: PanAxes::Horizontal,
                min_distance: 4.0,
                min_pointers: 1,
                max_pointers: 1,
                lock_angle_rad: std::f64::consts::FRAC_PI_4,
                edge_yield: EdgeYield::BothEdges {
                    leading_inset: SWIPE_EDGE,
                    trailing_inset: SWIPE_EDGE,
                },
            },
            ScrollPolicy::DirectionalLock,
        )
        .unwrap();

    edge_arena
        .step_down(
            PointerSample {
                edge: EdgeDistances {
                    leading: 10.0,
                    trailing: 380.0,
                },
                ..PointerSample::new(1, PointerPhase::Down, 10.0, 50.0, 0.0)
            },
            &[20],
        )
        .unwrap();
    assert!(
        edge_arena
            .step(PointerSample::new(1, PointerPhase::Move, 80.0, 50.0, 0.02))
            .unwrap()
            .is_empty(),
        "leading edge touch must yield to system back"
    );
    edge_arena
        .step(PointerSample::new(1, PointerPhase::Up, 80.0, 50.0, 0.03))
        .unwrap();

    edge_arena
        .step_down(
            PointerSample {
                edge: EdgeDistances {
                    leading: 385.0,
                    trailing: 12.0,
                },
                ..PointerSample::new(1, PointerPhase::Down, 385.0, 50.0, 0.1)
            },
            &[21],
        )
        .unwrap();
    assert!(
        edge_arena
            .step(PointerSample::new(1, PointerPhase::Move, 300.0, 50.0, 0.12))
            .unwrap()
            .is_empty(),
        "trailing edge touch must yield under EdgeYield::BothEdges"
    );
}

/// Property `1215.000/held-clock-release-velocity` (D4, E15).
#[test]
fn seeded_timed_multipoint_flick_velocity_and_pinch() {
    // 1. Timed flick preserves non-zero release velocity under held clock.
    let mut arena = GestureArena::new();
    let pan = arena
        .register(
            1,
            GestureSpec::Pan {
                axes: PanAxes::Any,
                min_distance: 4.0,
                min_pointers: 1,
                max_pointers: 2,
                lock_angle_rad: std::f64::consts::FRAC_PI_4,
                edge_yield: EdgeYield::None,
            },
            ScrollPolicy::BlockScroll,
        )
        .unwrap();
    let script =
        GestureScript::new().drag(1, &[1], [100.0, 100.0], [260.0, 100.0], 0.0, 0.08, 5, true);
    let events = script.run_arena(&mut arena).unwrap();
    let ended = events
        .iter()
        .find(|e| e.gesture_id == pan && e.kind == GestureEventKind::Ended)
        .expect("flick Ended event");
    match ended.payload {
        GesturePayload::Pan { velocity, .. } => {
            assert!(
                velocity[0] > 1000.0,
                "expected high positive release velocity on fast flick, got {:?}",
                velocity
            );
        }
        other => panic!("expected Pan payload, got {other:?}"),
    }

    // 2. Multi-pointer join/leave zero-jump re-anchoring.
    arena
        .step_down(
            PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 1.0),
            &[1],
        )
        .unwrap();
    arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            120.0,
            100.0,
            1.016,
        ))
        .unwrap();
    let ch1 = arena
        .step(PointerSample::new(
            1,
            PointerPhase::Move,
            150.0,
            100.0,
            1.032,
        ))
        .unwrap();
    let tr_before = match ch1[0].payload {
        GesturePayload::Pan { translation, .. } => translation,
        _ => panic!(),
    };
    assert!((tr_before[0] - 30.0).abs() < 1e-9);
    arena
        .step_down(
            PointerSample::new(2, PointerPhase::Down, 300.0, 100.0, 1.048),
            &[1],
        )
        .unwrap();
    let ch2 = arena
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            310.0,
            100.0,
            1.064,
        ))
        .unwrap();
    let tr_after_join = match ch2[0].payload {
        GesturePayload::Pan {
            translation,
            pointers,
            ..
        } => {
            assert_eq!(pointers, 2);
            translation
        }
        _ => panic!(),
    };
    assert!(
        (tr_after_join[0] - 35.0).abs() < 1e-6,
        "re-anchor jump detected: expected 35.0, got {}",
        tr_after_join[0]
    );
    arena
        .step(PointerSample::new(1, PointerPhase::Up, 150.0, 100.0, 1.080))
        .unwrap();
    let ch3 = arena
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            320.0,
            100.0,
            1.096,
        ))
        .unwrap();
    let tr_after_leave = match ch3[0].payload {
        GesturePayload::Pan {
            translation,
            pointers,
            ..
        } => {
            assert_eq!(pointers, 1);
            translation
        }
        _ => panic!(),
    };
    assert!((tr_after_leave[0] - 45.0).abs() < 1e-6);
    arena
        .step(PointerSample::new(2, PointerPhase::Up, 320.0, 100.0, 1.112))
        .unwrap();

    // 3. 2-finger pinch scale, coincident-pointer span guard, and 3rd-finger ignore.
    let mut pr = GestureArena::new();
    let pinch = pr
        .register(2, GestureSpec::pinch(), ScrollPolicy::BlockScroll)
        .unwrap();
    let rotate = pr
        .register(2, GestureSpec::rotate(), ScrollPolicy::BlockScroll)
        .unwrap();
    pr.add_relation(Relation::Simultaneous(pinch, rotate))
        .unwrap();

    pr.step_down(
        PointerSample::new(1, PointerPhase::Down, 100.0, 100.0, 0.0),
        &[2],
    )
    .unwrap();
    pr.step_down(
        PointerSample::new(2, PointerPhase::Down, 100.0, 100.0, 0.001),
        &[2],
    )
    .unwrap();
    let sep = pr
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            150.0,
            100.0,
            0.016,
        ))
        .unwrap();
    assert!(
        sep.is_empty(),
        "anchor initializes on first span >= MIN_PINCH_SPAN"
    );
    let scale_ev = pr
        .step(PointerSample::new(
            2,
            PointerPhase::Move,
            200.0,
            100.0,
            0.032,
        ))
        .unwrap();
    let pe = scale_ev
        .iter()
        .find(|e| e.gesture_id == pinch)
        .expect("pinch began");
    match pe.payload {
        GesturePayload::Pinch { scale, .. } => assert!((scale - 2.0).abs() < 1e-6),
        other => panic!("expected Pinch payload, got {other:?}"),
    }
    pr.step_down(
        PointerSample::new(3, PointerPhase::Down, 500.0, 500.0, 0.040),
        &[2],
    )
    .unwrap();
    assert!(pr
        .step(PointerSample::new(
            3,
            PointerPhase::Move,
            600.0,
            600.0,
            0.048
        ))
        .unwrap()
        .is_empty());
    pr.step(PointerSample::new(3, PointerPhase::Up, 600.0, 600.0, 0.056))
        .unwrap();
    pr.step(PointerSample::new(1, PointerPhase::Up, 100.0, 100.0, 0.064))
        .unwrap();
    pr.step(PointerSample::new(2, PointerPhase::Up, 200.0, 100.0, 0.072))
        .unwrap();

    // 4. Continuous ±π Rotate unwrapping (0 -> 1.2 * PI across +π/-π seam).
    let rot_script = GestureScript::new().two_finger(
        1,
        2,
        &[2],
        [200.0, 200.0],
        100.0,
        100.0,
        0.0,
        1.2 * PI,
        1.0,
        1.24,
        12,
        true,
    );
    let rot_events = rot_script.run_arena(&mut pr).unwrap();
    let rot_end = rot_events
        .iter()
        .rev()
        .find(|e| e.gesture_id == rotate && e.kind == GestureEventKind::Ended)
        .expect("rotate ended");
    match rot_end.payload {
        GesturePayload::Rotate {
            rotation_rad,
            angular_velocity_rad_s,
            ..
        } => {
            assert!(
                (rotation_rad - 1.2 * PI).abs() < 0.05,
                "unwrapped rotation across ±π should be ~{:.3}, got {:.3}",
                1.2 * PI,
                rotation_rad
            );
            assert!(
                angular_velocity_rad_s > 5.0,
                "continuous unwrapped angular velocity should remain positive across ±π, got {angular_velocity_rad_s}"
            );
        }
        other => panic!("expected Rotate payload, got {other:?}"),
    }
}

mod commit;
mod dsl;
mod program;
mod reorder;
