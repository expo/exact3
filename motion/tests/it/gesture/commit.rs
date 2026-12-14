//! W1 seeded tests for `LLP 1215.003` D2 (`GestureCommit` single-source projection).

use exact_motion::gesture::{
    GestureCommit, GestureCommitKind, GestureProgramEvent, GestureRuntime, PointerPhase,
    PointerSample, COMMIT_WIRE_DETENT_RELEASE, COMMIT_WIRE_HEIGHT_RELEASE, COMMIT_WIRE_SWIPE_LEFT,
    COMMIT_WIRE_SWIPE_RIGHT, COMMIT_WIRE_TRANSFORM_RELEASE,
};
use exact_motion::{Change, Engine, Property, Value};

fn seed_all(engine: &mut Engine, node: u64, height: Option<f64>) {
    for (p, v) in [
        (Property::Translate, Value::new(0.0, 0.0)),
        (Property::Scale, Value::new(1.0, 0.0)),
        (Property::Rotate, Value::new(0.0, 0.0)),
        (Property::Opacity, Value::new(1.0, 0.0)),
    ] {
        engine
            .observe(Change {
                node,
                property: p,
                value: v,
                velocity: None,
            })
            .unwrap();
    }
    if let Some(h) = height {
        engine
            .observe(Change {
                node,
                property: Property::Height,
                value: Value::scalar(h),
                velocity: None,
            })
            .unwrap();
    }
    engine.frame();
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
fn a_drawer_release_uses_the_last_contact_position() {
    fn drag(moves: &[(f64, f64)], phase: PointerPhase) -> Vec<GestureCommit> {
        let mut engine = Engine::new();
        let mut runtime = GestureRuntime::new();
        seed_all(&mut engine, 3, Some(100.0));
        runtime
            .register_dsl(3, "height-drag(min=60, max=340, detents=100 280)")
            .unwrap();
        let sample = |phase, y, time| PointerSample::new(7, phase, 50.0, y, time);
        runtime
            .step_down(sample(PointerPhase::Down, 230.0, 0.0), &[3], &mut engine)
            .unwrap();
        for &(y, time) in moves {
            runtime
                .step(sample(PointerPhase::Move, y, time), &mut engine)
                .unwrap();
        }
        commits(
            &runtime
                .step(sample(phase, 55.0, 0.16), &mut engine)
                .unwrap(),
        )
    }

    let moves = [(220.0, 0.01), (220.0, 0.12), (55.0, 0.16)];
    let reference = drag(&moves, PointerPhase::Up);
    assert!(matches!(reference.as_slice(), [GestureCommit {
        node: 3, kind: GestureCommitKind::HeightRelease { height, velocity }
    }] if *height == 280.0 && *velocity > 0.0));
    assert_eq!(drag(&moves[..2], PointerPhase::Up), reference);
    assert!(drag(&[], PointerPhase::Up).is_empty());
    for phase in [PointerPhase::Cancel, PointerPhase::LostCapture] {
        assert!(drag(&moves[..2], phase).is_empty());
    }
}

#[test]
fn seeded_gesture_commit_projection_and_cancel_refusal() {
    // 1. Commit-less swipe(both, knee=64) with zero release velocity resolves exact direction from projection!
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();
    seed_all(&mut engine, 1, None);
    rt.register_dsl(1, "swipe(both, knee=64)").unwrap();

    // Drag left past knee (-80), dwell 120ms so velocity ~= 0, then release -> SwipeLeft!
    rt.step_down(
        PointerSample::new(1, PointerPhase::Down, 200.0, 50.0, 0.0),
        &[1],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(1, PointerPhase::Move, 180.0, 50.0, 0.01),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(1, PointerPhase::Move, 110.0, 50.0, 0.04),
        &mut engine,
    )
    .unwrap();
    let evs = rt
        .step(
            PointerSample::new(1, PointerPhase::Up, 110.0, 50.0, 0.20),
            &mut engine,
        )
        .unwrap();
    let cs = commits(&evs);
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].node, 1);
    assert_eq!(cs[0].kind, GestureCommitKind::SwipeLeft);
    assert_eq!(cs[0].wire_id(), COMMIT_WIRE_SWIPE_LEFT);
    assert_eq!(cs[0].format_payload(), "");

    // Sub-knee release -> ZERO commits!
    rt.step_down(
        PointerSample::new(2, PointerPhase::Down, 200.0, 50.0, 0.50),
        &[1],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(2, PointerPhase::Move, 210.0, 50.0, 0.51),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(2, PointerPhase::Move, 235.0, 50.0, 0.52),
        &mut engine,
    )
    .unwrap();
    let sub = rt
        .step(
            PointerSample::new(2, PointerPhase::Up, 235.0, 50.0, 0.54),
            &mut engine,
        )
        .unwrap();
    assert!(commits(&sub).is_empty(), "sub-knee swipe must never commit");

    // Cancel past knee -> ZERO commits!
    rt.step_down(
        PointerSample::new(3, PointerPhase::Down, 200.0, 50.0, 1.00),
        &[1],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(3, PointerPhase::Move, 212.0, 50.0, 1.01),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(3, PointerPhase::Move, 320.0, 50.0, 1.03),
        &mut engine,
    )
    .unwrap();
    let cancelled = rt
        .step(
            PointerSample::new(3, PointerPhase::Cancel, 320.0, 50.0, 1.05),
            &mut engine,
        )
        .unwrap();
    assert!(
        commits(&cancelled).is_empty(),
        "Cancel must never emit GestureCommit"
    );

    // Swipe right past knee -> SwipeRight!
    rt.step_down(
        PointerSample::new(4, PointerPhase::Down, 200.0, 50.0, 1.50),
        &[1],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(4, PointerPhase::Move, 212.0, 50.0, 1.51),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(4, PointerPhase::Move, 290.0, 50.0, 1.53),
        &mut engine,
    )
    .unwrap();
    let right = rt
        .step(
            PointerSample::new(4, PointerPhase::Up, 290.0, 50.0, 1.55),
            &mut engine,
        )
        .unwrap();
    let cs_r = commits(&right);
    assert_eq!(cs_r.len(), 1);
    assert_eq!(cs_r[0].kind, GestureCommitKind::SwipeRight);
    assert_eq!(cs_r[0].wire_id(), COMMIT_WIRE_SWIPE_RIGHT);

    // 2. Detent sheet (translate) -> DetentRelease(target, velocity); LostCapture -> ZERO commits!
    seed_all(&mut engine, 2, None);
    rt.register_dsl(2, "detents(translate, -240, -120, 0, resistance=0.2)")
        .unwrap();
    rt.step_down(
        PointerSample::new(5, PointerPhase::Down, 100.0, 300.0, 2.00),
        &[2],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(5, PointerPhase::Move, 100.0, 150.0, 2.04),
        &mut engine,
    )
    .unwrap();
    let lost = rt
        .step(
            PointerSample::new(5, PointerPhase::LostCapture, 100.0, 150.0, 2.05),
            &mut engine,
        )
        .unwrap();
    assert!(commits(&lost).is_empty(), "LostCapture must never commit");

    rt.step_down(
        PointerSample::new(6, PointerPhase::Down, 100.0, 300.0, 2.50),
        &[2],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(6, PointerPhase::Move, 100.0, 280.0, 2.51),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(6, PointerPhase::Move, 100.0, 150.0, 2.54),
        &mut engine,
    )
    .unwrap();
    let detent_end = rt
        .step(
            PointerSample::new(6, PointerPhase::Up, 100.0, 150.0, 2.56),
            &mut engine,
        )
        .unwrap();
    let dc = commits(&detent_end);
    assert_eq!(dc.len(), 1);
    assert_eq!(dc[0].wire_id(), COMMIT_WIRE_DETENT_RELEASE);
    match &dc[0].kind {
        GestureCommitKind::DetentRelease { target, velocity } => {
            assert!((*target - (-240.0)).abs() < 1e-6, "target={target}");
            assert!(velocity.is_finite());
        }
        other => panic!("expected DetentRelease, got {other:?}"),
    }

    // 3. Height detents -> HeightRelease(height, velocity) with wire ID 12.
    seed_all(&mut engine, 3, Some(100.0));
    rt.register_dsl(3, "detents(height, 100, 300, 500, resistance=0.2)")
        .unwrap();
    rt.step_down(
        PointerSample::new(7, PointerPhase::Down, 100.0, 100.0, 3.00),
        &[3],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(7, PointerPhase::Move, 100.0, 120.0, 3.01),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(7, PointerPhase::Move, 100.0, 320.0, 3.04),
        &mut engine,
    )
    .unwrap();
    let h_end = rt
        .step(
            PointerSample::new(7, PointerPhase::Up, 100.0, 320.0, 3.06),
            &mut engine,
        )
        .unwrap();
    let hc = commits(&h_end);
    assert_eq!(hc.len(), 1);
    assert_eq!(hc[0].wire_id(), COMMIT_WIRE_HEIGHT_RELEASE);
    assert!(matches!(
        hc[0].kind,
        GestureCommitKind::HeightRelease { height, velocity } if height >= 300.0 && velocity.is_finite()
    ));

    // 4. photo-transform coalesces Translate + Scale into ONE TransformRelease(x, y, scale, vx, vy, vscale)!
    seed_all(&mut engine, 4, None);
    rt.register_dsl(4, "photo-transform(min-scale=0.6, max-scale=3.0)")
        .unwrap();
    rt.step_down(
        PointerSample::new(10, PointerPhase::Down, -40.0, 0.0, 4.00),
        &[4],
        &mut engine,
    )
    .unwrap();
    rt.step_down(
        PointerSample::new(11, PointerPhase::Down, 40.0, 0.0, 4.005),
        &[4],
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(10, PointerPhase::Move, -70.0, 10.0, 4.03),
        &mut engine,
    )
    .unwrap();
    rt.step(
        PointerSample::new(11, PointerPhase::Move, 90.0, 10.0, 4.035),
        &mut engine,
    )
    .unwrap();
    let mut tc = Vec::new();
    tc.extend(commits(
        &rt.step(
            PointerSample::new(10, PointerPhase::Up, -70.0, 10.0, 4.05),
            &mut engine,
        )
        .unwrap(),
    ));
    tc.extend(commits(
        &rt.step(
            PointerSample::new(11, PointerPhase::Up, 90.0, 10.0, 4.06),
            &mut engine,
        )
        .unwrap(),
    ));
    assert_eq!(
        tc.len(),
        1,
        "photo-transform must coalesce Translate+Scale into exactly ONE commit"
    );
    assert_eq!(tc[0].wire_id(), COMMIT_WIRE_TRANSFORM_RELEASE);
    match &tc[0].kind {
        GestureCommitKind::TransformRelease {
            x,
            y,
            scale,
            vx,
            vy,
            vscale,
        } => {
            assert!(x.is_finite() && y.is_finite());
            assert!(*scale > 1.2 && *scale <= 3.0, "scale={scale}");
            assert!(vx.is_finite() && vy.is_finite() && vscale.is_finite());
            let parts: Vec<f64> = tc[0]
                .format_payload()
                .split(',')
                .map(|p| p.parse().unwrap())
                .collect();
            assert_eq!(parts, vec![*x, *y, *scale, *vx, *vy, *vscale]);
        }
        other => panic!("expected TransformRelease, got {other:?}"),
    }

    // 5. Seeded invalid domain check: scale <= 0 or NaN is refused by is_valid().
    let bad = GestureCommit {
        node: 4,
        kind: GestureCommitKind::TransformRelease {
            x: 0.0,
            y: 0.0,
            scale: 0.0,
            vx: 0.0,
            vy: 0.0,
            vscale: 0.0,
        },
    };
    assert!(!bad.is_valid(), "W1 seed: scale=0 must be refused");
}

#[test]
fn seeded_compound_recognizer_commits_doubletap_longpress_and_sequence_pan() {
    let mut engine = Engine::new();
    let mut rt = GestureRuntime::new();

    // 1. simultaneous(photo-transform, tap(taps=2)) -> DoubleTap on 2 taps, 0 on 1 tap.
    seed_all(&mut engine, 5, None);
    rt.register_dsl(
        5,
        "photo-transform(min-scale=0.6, max-scale=3.0); tap(taps=2); simultaneous(0, 1)",
    )
    .unwrap();
    rt.step_down(
        PointerSample::new(1, PointerPhase::Down, 50.0, 50.0, 1.00),
        &[5],
        &mut engine,
    )
    .unwrap();
    let one_tap = commits(
        &rt.step(
            PointerSample::new(1, PointerPhase::Up, 50.0, 50.0, 1.04),
            &mut engine,
        )
        .unwrap(),
    );
    assert!(one_tap.is_empty(), "single tap must not commit DoubleTap");
    rt.step_down(
        PointerSample::new(2, PointerPhase::Down, 51.0, 50.0, 1.12),
        &[5],
        &mut engine,
    )
    .unwrap();
    let two_tap = commits(
        &rt.step(
            PointerSample::new(2, PointerPhase::Up, 51.0, 50.0, 1.16),
            &mut engine,
        )
        .unwrap(),
    );
    assert_eq!(two_tap.len(), 1);
    assert_eq!(two_tap[0].kind, GestureCommitKind::DoubleTap);

    // 2. sequence(long-press(duration=0.35), pan) -> early release emits 0 commits;
    //    holding 0.36s emits LongPress + Medium haptic; dragging + Up emits PanRelease(vx, vy).
    seed_all(&mut engine, 6, None);
    rt.register_dsl(6, "long-press(duration=0.35); pan; sequence(0, 1)")
        .unwrap();
    rt.step_down(
        PointerSample::new(3, PointerPhase::Down, 20.0, 20.0, 2.00),
        &[6],
        &mut engine,
    )
    .unwrap();
    assert!(rt.next_deadline().is_some());
    let early = commits(
        &rt.step(
            PointerSample::new(3, PointerPhase::Up, 20.0, 20.0, 2.15),
            &mut engine,
        )
        .unwrap(),
    );
    assert!(early.is_empty(), "early release must not fire LongPress");

    rt.step_down(
        PointerSample::new(4, PointerPhase::Down, 20.0, 20.0, 3.00),
        &[6],
        &mut engine,
    )
    .unwrap();
    let hold_evs = rt.advance(3.36, &mut engine).unwrap();
    assert!(
        hold_evs
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Haptic(_))),
        "long-press must emit haptic cue"
    );
    let lp = commits(&hold_evs);
    assert_eq!(lp.len(), 1);
    assert_eq!(lp[0].kind, GestureCommitKind::LongPress);

    // Drag after long-press -> translates live, then Up emits PanRelease!
    let drag_evs = rt
        .step(
            PointerSample::new(4, PointerPhase::Move, 80.0, 110.0, 3.42),
            &mut engine,
        )
        .unwrap();
    assert!(
        drag_evs
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Present { .. })),
        "sequenced pan must stream live Present translation"
    );
    let rel = commits(
        &rt.step(
            PointerSample::new(4, PointerPhase::Up, 120.0, 140.0, 3.46),
            &mut engine,
        )
        .unwrap(),
    );
    assert_eq!(rel.len(), 1);
    assert!(matches!(
        rel[0].kind,
        GestureCommitKind::PanRelease { vx, vy } if vx.is_finite() && vy.is_finite()
    ));
}
