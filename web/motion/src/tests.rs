use super::*;

fn lowered(m: &mut Motion, now: f64) -> Vec<f64> {
    let mut out = Vec::new();
    m.lower(now, &mut out).unwrap();
    out
}

#[test]
fn a_released_hold_springs_home_as_frames_once() {
    let mut m = Motion::new();
    assert!(m.transitions(7, "translate -exact-spring(180, 12, 1)"));
    m.observe(7, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    assert!(
        lowered(&mut m, 0.0).is_empty(),
        "a first observation is taken as it is"
    );
    let (serial, value) = m
        .begin(7, Property::Translate, Value::new(0.0, 0.0), 0.1)
        .unwrap()
        .unwrap();
    assert_eq!(value, Value::new(0.0, 0.0));
    for i in 1..6 {
        assert!(m
            .update(
                serial,
                Value::new(20.0 * i as f64, 0.0),
                0.1 + 0.016 * i as f64
            )
            .unwrap());
    }
    assert!(m.measured(serial, 0.18).x > 500.0);
    let velocity = m.measured(serial, 0.18);
    assert!(m.end(serial, Some(velocity), 0.18).unwrap());
    assert!(!m.live(serial));
    let ops = lowered(&mut m, 0.18);
    assert_eq!(
        ops[..4],
        [1.0, 7.0, 0.0, 0.18],
        "a translate spring on 7 at 0.18 s"
    );
    let n = ops[6] as usize;
    assert_eq!(ops.len(), 7 + 4 * n);
    assert_eq!(
        ops[ops.len() - 4..],
        [0.0, 0.0, 0.0, 0.0],
        "the last frame is the target"
    );
    assert!(
        lowered(&mut m, 0.2).is_empty(),
        "an unchanged spring is not compiled again"
    );
    assert!(m.settle_time().is_some());
}

#[test]
fn an_unknown_node_takes_no_hold_and_a_removed_one_forgets_its_holds() {
    let mut m = Motion::new();
    assert!(m
        .begin(3, Property::Translate, Value::ZERO, 0.0)
        .unwrap()
        .is_none());
    m.observe(3, [5.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    let (serial, _) = m
        .begin(3, Property::Translate, Value::new(5.0, 0.0), 0.0)
        .unwrap()
        .unwrap();
    assert_eq!(m.held(serial), Some((3, Property::Translate)));
    m.remove(3);
    assert!(!m.live(serial));
    assert!(!m.update(serial, Value::ZERO, 0.1).unwrap());
}

#[test]
fn a_new_target_under_an_eased_transition_lowers_nothing() {
    let mut m = Motion::new();
    assert!(m.transitions(1, "translate 300ms ease-out"));
    m.observe(1, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    m.observe(1, [100.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.5)
        .unwrap();
    assert!(
        lowered(&mut m, 0.5).is_empty(),
        "the browser plays CSS transitions"
    );
    assert!(
        !m.transitions(1, "translate bogus"),
        "refused text is no transition"
    );
}

#[test]
fn declaration_only_changes_cancel_browser_springs_before_their_end() {
    for (next, covered) in [
        ("", true),
        ("unset", true),
        ("all 0s", true),
        ("none", false),
        ("scale 1s", false),
    ] {
        for delay in ["", " 0s 500ms"] {
            let mut m = Motion::new();
            assert!(m.transitions(7, &format!("translate -exact-spring(){delay}")));
            let mut values = [0., 0., 0., 0., 1., 0., 1.];
            m.observe(7, values, None, 0.).unwrap();
            lowered(&mut m, 0.);
            values[0] = 100.;
            m.observe(7, values, None, 0.).unwrap();
            assert_eq!(lowered(&mut m, 0.)[0], 1.);
            let end = m.settle_time();
            assert!(m.transitions(7, next));
            m.observe(7, values, None, 0.1).unwrap();
            let ops = lowered(&mut m, 0.1);
            if covered {
                assert!(ops.is_empty(), "{next}: {ops:?}");
                assert_eq!(m.settle_time(), end);
                assert!(lowered(&mut m, end.unwrap()).is_empty());
            } else {
                assert_eq!(ops, [2., 7., 0.], "{next}{delay}");
                assert_eq!(m.settle_time(), None);
                assert!(lowered(&mut m, 0.2).is_empty());
            }
        }
    }
}

#[test]
fn a_pan_releases_at_its_speed_once() {
    let mut m = Motion::new();
    for i in 0..6 {
        m.pan_sample(
            7,
            i == 0,
            100.0 + 20.0 * i as f64,
            50.0,
            1000.0 + 16.0 * i as f64,
        );
    }
    let v = m.pan_release(7, 1080.0);
    assert!((v.x - 1250.0).abs() < 1.0, "{v:?}");
    assert_eq!(m.pan_release(7, 1080.0), Value::ZERO);
}

#[test]
fn a_held_height_springs_to_its_new_target() {
    let mut m = Motion::new();
    assert!(m.transitions(4, "height -exact-spring(300, 30, 1)"));
    m.height(4, 400.0, 0.0).unwrap();
    let (serial, value) = m
        .begin(4, Property::Height, Value::scalar(400.0), 0.1)
        .unwrap()
        .unwrap();
    assert_eq!(value, Value::scalar(400.0));
    assert!(m.update(serial, Value::scalar(300.0), 0.2).unwrap());
    m.height(4, 640.0, 0.2).unwrap();
    assert!(m.end(serial, Some(Value::ZERO), 0.2).unwrap());
    let ops = lowered(&mut m, 0.2);
    assert_eq!(ops[..3], [1.0, 4.0, 4.0], "a height spring on 4");
    assert_eq!(ops[ops.len() - 4], 640.0, "to the new target");
    assert!(m.retire_height(4));
}

#[test]
fn a_transform_pair_moves_together_and_ends_apart() {
    let mut m = Motion::new();
    assert!(m.transitions(
        9,
        "translate -exact-spring(200, 20, 1), scale -exact-spring(200, 20, 1)"
    ));
    m.observe(9, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    let (t, s, v) = m.begin_pair(9, [0.0, 0.0, 1.0], 0.1).unwrap().unwrap();
    assert_eq!(v, [0.0, 0.0, 1.0]);
    assert!(m.update_pair(t, [30.0, 10.0, 2.0], 0.2).unwrap());
    assert_eq!(m.held(t), Some((9, Property::Translate)));
    assert_eq!(m.held(s), Some((9, Property::Scale)));
    assert!(m.end(t, Some(Value::ZERO), 0.2).unwrap());
    assert!(
        !m.update_pair(t, [0.0, 0.0, 1.0], 0.3).unwrap(),
        "half a pair is no pair"
    );
    assert!(m.end(s, None, 0.3).unwrap());
}

#[test]
fn authored_translate_velocity_is_per_axis_and_only_changes_a_new_target() {
    let initial = [0., 0., 0., 0., 1., 0., 1.];
    let target = [100., 100., 0., 0., 1., 0., 1.];
    for velocity in [
        Value::new(800., -600.),
        Value::new(-800., 600.),
        Value::ZERO,
    ] {
        let mut m = Motion::new();
        assert!(m.transitions(1, "translate -exact-spring(260, 24, 1)"));
        m.observe(1, initial, None, 0.).unwrap();
        m.observe(1, initial, Some(velocity), 0.).unwrap();
        assert_eq!(
            m.engine.spring_descriptor(1, Property::Translate),
            None,
            "a release at an unchanged settled target starts no spring"
        );
        m.observe(1, target, Some(velocity), 0.).unwrap();
        let spring = m.engine.spring_descriptor(1, Property::Translate).unwrap();
        assert_eq!(spring.velocity, velocity);
        m.observe(1, target, Some(Value::new(999., 999.)), 0.02)
            .unwrap();
        assert_eq!(
            m.engine.spring_descriptor(1, Property::Translate),
            Some(spring),
            "velocity alone never restarts it"
        );
        let mut next = target;
        next[0] = -100.;
        m.observe(1, next, None, 0.04).unwrap();
        let inherited = m.engine.spring_descriptor(1, Property::Translate).unwrap();
        assert_ne!(
            inherited.velocity,
            Value::ZERO,
            "omission preserves motion on interruption"
        );
        next[1] = -100.;
        m.observe(1, next, Some(Value::ZERO), 0.05).unwrap();
        assert_eq!(
            m.engine
                .spring_descriptor(1, Property::Translate)
                .unwrap()
                .velocity,
            Value::ZERO,
            "cancel can explicitly stop inherited velocity"
        );
        m.remove(1);
        m.observe(1, initial, None, 0.06).unwrap();
        assert!(
            m.engine.spring_descriptor(1, Property::Translate).is_none(),
            "a recreated node starts at rest"
        );
    }
    let mut m = Motion::new();
    m.observe(1, initial, None, 0.).unwrap();
    m.observe(1, target, Some(Value::new(800., -600.)), 0.01)
        .unwrap();
    assert_eq!(
        m.engine.value(1, Property::Translate),
        Some(Value::new(100., 100.))
    );
    assert!(
        m.engine.spring_descriptor(1, Property::Translate).is_none(),
        "no transition means no release spring"
    );
}

#[test]
fn enabling_a_spring_releases_nonzero_velocity_at_an_unchanged_endpoint() {
    let initial = [0., 0., 0., 0., 1., 0., 1.];
    for velocity in [
        Value::new(800., -600.),
        Value::new(-800., 600.),
        Value::ZERO,
    ] {
        let mut m = Motion::new();
        m.transitions(1, "none");
        m.observe(1, initial, None, 0.).unwrap();
        m.transitions(1, "translate -exact-spring(260, 24, 1)");
        m.observe(1, initial, Some(velocity), 0.).unwrap();
        if velocity == Value::ZERO {
            assert_eq!(m.engine.spring_descriptor(1, Property::Translate), None);
            continue;
        }
        let spring = m.engine.spring_descriptor(1, Property::Translate).unwrap();
        assert_eq!(spring.velocity, velocity);
        m.observe(1, initial, Some(Value::new(999., 999.)), 0.001)
            .unwrap();
        assert_eq!(
            m.engine.spring_descriptor(1, Property::Translate),
            Some(spring)
        );
        let shown = m.engine.value(1, Property::Translate).unwrap();
        assert_eq!(shown.x.is_sign_positive(), velocity.x.is_sign_positive());
        assert_eq!(shown.y.is_sign_positive(), velocity.y.is_sign_positive());
        let frames = lowered(&mut m, 0.001);
        assert_eq!(
            &frames[frames.len() - 4..],
            &[0.; 4],
            "returns to the same endpoint"
        );
    }
}

#[test]
fn environment_layout_cause_snaps_without_lowering_spring_and_visibility_and_stillness_track() {
    let mut m = Motion::new();
    assert!(m.transitions(7, "translate -exact-spring(180, 12, 1)"));
    m.observe(7, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    assert!(lowered(&mut m, 0.0).is_empty());

    // Environment shift snaps idle node cleanly with zero spring lowering.
    m.observe_with_cause(
        7,
        [120.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0],
        None,
        LayoutCause::Environment,
        0.1,
    )
    .unwrap();
    assert!(lowered(&mut m, 0.1).is_empty());
    assert_eq!(m.settle_time(), None);
    assert_eq!(
        m.engine.value(7, Property::Translate),
        Some(Value::four(120.0, 0.0, 0.0, 0.0))
    );

    // Visibility and stillness toggles stay scoped to this Motion instance.
    assert!(m.is_visible(7));
    m.set_visible(7, false);
    assert!(!m.is_visible(7));
    m.set_visible(7, true);
    assert!(m.is_visible(7));

    let other = Motion::new();
    m.set_still(true);
    assert!(m.is_still());
    assert!(!other.is_still());
}

#[test]
fn gesture_program_codec_validates_nodes_and_encodes_all_tags() {
    use crate::codec::*;
    use exact_motion::gesture::{
        GestureEventKind, GestureProgramEvent, HapticCue, HapticKind, ProgramId,
    };

    // Valid safe integers pass; NaN, inf, negative, fractional, > 2^53 fail closed.
    assert_eq!(node_from_f64(0.0), Some(0));
    assert_eq!(node_from_f64(42.0), Some(42));
    assert_eq!(node_from_f64(MAX_SAFE_JS_INT), Some((1u64 << 53) - 1));
    assert_eq!(node_from_f64(f64::NAN), None);
    assert_eq!(node_from_f64(f64::INFINITY), None);
    assert_eq!(node_from_f64(-1.0), None);
    assert_eq!(node_from_f64(1.5), None);
    assert_eq!(node_from_f64(MAX_SAFE_JS_INT + 2.0), None);
    assert!(decode_hit_chain(&[1.0, f64::NAN]).is_none());
    assert_eq!(decode_hit_chain(&[11.0, 10.0]), Some(vec![11, 10]));

    let events = vec![
        GestureProgramEvent::Lifecycle {
            program_id: ProgramId(7),
            node: 12,
            property: Property::Translate,
            kind: GestureEventKind::Ended,
            committed_target: Some(Value::new(0.0, 300.0)),
            committed: true,
            velocity: [0.0, 420.0],
        },
        GestureProgramEvent::Present {
            program_id: ProgramId(7),
            node: 12,
            property: Property::Translate,
            value: Value::new(15.0, 80.0),
        },
        GestureProgramEvent::Haptic(HapticCue {
            node: 12,
            kind: HapticKind::Commit,
        }),
    ];
    let mut encoded = Vec::new();
    encode_program_events(&events, &mut encoded);
    // 10 + 6 + 3 = 19 floats
    assert_eq!(encoded.len(), 19);
    assert_eq!(
        &encoded[0..10],
        &[1.0, 7.0, 12.0, 0.0, 2.0, 1.0, 0.0, 300.0, 0.0, 420.0]
    );
    assert_eq!(&encoded[10..16], &[2.0, 7.0, 12.0, 0.0, 15.0, 80.0]);
    assert_eq!(&encoded[16..19], &[3.0, 12.0, 3.0]);
    assert_eq!(
        status_bitmask(&events),
        STATUS_ACCEPTED | STATUS_HAS_EVENTS | STATUS_RELEASED
    );
}

#[test]
fn gesture_program_live_present_same_clock_catch_and_remove_detach() {
    use exact_motion::gesture::{
        GestureEventKind, GestureProgram, GestureProgramEvent, PointerPhase, PointerSample,
    };

    let mut m = Motion::new();
    assert!(m.transitions(7, "translate -exact-spring(180, 12, 1)"));
    m.observe(7, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    let pid = m
        .register_gesture_program(GestureProgram::sheet_detents(
            7,
            Property::Translate,
            vec![0.0, 300.0],
            0.2,
        ))
        .unwrap();
    assert_eq!(m.gesture_touch_action(7).as_css(), "pan-x pinch-zoom");

    // Start a spring to y = 300 and lower it into self.playing at t = 0.05.
    m.observe(7, [0.0, 300.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.05)
        .unwrap();
    let first_ops = lowered(&mut m, 0.05);
    assert!(!first_ops.is_empty(), "spring should lower on observe");

    // Catch mid-flight at t = 0.10, move, and release at t = 0.14.
    m.gesture_pointer(
        PointerSample::new(1, PointerPhase::Down, 50.0, 100.0, 0.10),
        &[7],
    )
    .unwrap();
    let began = m
        .gesture_pointer(
            PointerSample::new(1, PointerPhase::Move, 50.0, 110.0, 0.10),
            &[],
        )
        .unwrap();
    assert!(began.iter().any(|e| matches!(
        e,
        GestureProgramEvent::Present {
            program_id,
            node: 7,
            property: Property::Translate,
            ..
        } if *program_id == pid
    )));
    // While held, m.lower skips held properties; Tag 2.0 Present carries live DOM values!
    let ch = m
        .gesture_pointer(
            PointerSample::new(1, PointerPhase::Move, 50.0, 160.0, 0.12),
            &[],
        )
        .unwrap();
    assert!(ch
        .iter()
        .any(|e| matches!(e, GestureProgramEvent::Present { .. })));

    let ended = m
        .gesture_pointer(
            PointerSample::new(1, PointerPhase::Up, 50.0, 160.0, 0.14),
            &[],
        )
        .unwrap();
    assert!(ended.iter().any(|e| matches!(
        e,
        GestureProgramEvent::Lifecycle {
            kind: GestureEventKind::Ended,
            committed_target: Some(_),
            ..
        }
    )));
    let release_ops = lowered(&mut m, 0.14);
    assert!(
        !release_ops.is_empty() && release_ops[0] == 1.0,
        "releasing a GestureProgram hold must lower fresh spring frames even after prior self.playing entry"
    );

    // Start a second drag and remove(7) mid-gesture: node detaches cleanly without panicking.
    m.gesture_pointer(
        PointerSample::new(2, PointerPhase::Down, 50.0, 100.0, 0.30),
        &[7],
    )
    .unwrap();
    m.gesture_pointer(
        PointerSample::new(2, PointerPhase::Move, 50.0, 120.0, 0.32),
        &[],
    )
    .unwrap();
    m.remove(7);
    assert_eq!(m.gesture_touch_action(7).as_css(), "auto");
    let post = m
        .gesture_pointer(
            PointerSample::new(2, PointerPhase::Move, 50.0, 150.0, 0.34),
            &[],
        )
        .unwrap();
    assert!(post.is_empty());
}

#[test]
fn gesture_dsl_registers_and_runs_detent_sheet() {
    use exact_motion::gesture::{
        GestureEventKind, GestureProgramEvent, PointerPhase, PointerSample,
    };

    let mut m = Motion::new();
    m.observe(11, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], None, 0.0)
        .unwrap();
    let pids = m
        .register_gesture_dsl(11, "detents(translate, 0, 300, 600, resistance=0.2)")
        .expect("register DSL");
    assert_eq!(pids.len(), 1);
    assert_eq!(m.gesture_touch_action(11).as_css(), "pan-x pinch-zoom");

    m.gesture_pointer(
        PointerSample::new(1, PointerPhase::Down, 50.0, 0.0, 0.0),
        &[11],
    )
    .unwrap();
    m.gesture_pointer(
        PointerSample::new(1, PointerPhase::Move, 50.0, 10.0, 0.01),
        &[],
    )
    .unwrap();
    m.gesture_pointer(
        PointerSample::new(1, PointerPhase::Move, 50.0, 110.0, 0.04),
        &[],
    )
    .unwrap();
    let ended = m
        .gesture_pointer(
            PointerSample::new(1, PointerPhase::Up, 50.0, 110.0, 0.05),
            &[],
        )
        .unwrap();
    assert!(ended.iter().any(|e| matches!(
        e,
        GestureProgramEvent::Lifecycle {
            kind: GestureEventKind::Ended,
            committed_target: Some(v),
            ..
        } if v.y >= 300.0
    )));
    assert!(ended.iter().any(|e| matches!(
        e,
        GestureProgramEvent::Commit(c)
            if c.node == 11 && c.wire_id() == exact_motion::gesture::COMMIT_WIRE_DETENT_RELEASE
    )));
    let mut encoded = Vec::new();
    crate::codec::encode_program_events(&ended, &mut encoded);
    // Find the 9-float TAG_COMMIT frame in the self-framing GP_EVENTS stream.
    let mut i = 0;
    let mut saw_commit = false;
    while i < encoded.len() {
        match encoded[i] {
            t if t == crate::codec::TAG_LIFECYCLE => i += 10,
            t if t == crate::codec::TAG_PRESENT => i += 6,
            t if t == crate::codec::TAG_HAPTIC => i += 3,
            t if t == crate::codec::TAG_COMMIT => {
                assert_eq!(encoded[i + 1], 11.0);
                assert_eq!(
                    encoded[i + 2],
                    f64::from(exact_motion::gesture::COMMIT_WIRE_DETENT_RELEASE)
                );
                assert!(encoded[i + 3] >= 300.0);
                assert!(encoded[i + 4].is_finite());
                saw_commit = true;
                i += 9;
            }
            other => panic!("unexpected GP_EVENTS tag {other}"),
        }
    }
    assert!(saw_commit, "expected TAG_COMMIT frame in encoded GP_EVENTS");
    assert!(m
        .register_gesture_dsl(11, "detents(translate, 300, 100)")
        .is_err());
}
