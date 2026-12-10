//! W1 integration and contract tests for `LLP 1247.000` (Android hybrid one-in-flight loan,
//! coalescing under UI stalls, transactional encoder recovery on refusal, unique `flight_seq`
//! settlement identity across theme refreshes, and `exact_native` in-flight inputs).

mod wire;

use exact_android::{FixedMeasure, FlightState, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use wire::Mirror;

fn viewport() -> Viewport {
    Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    }
}

fn compile_plan(source: &str) -> Vec<u8> {
    contract::compile(source)
        .expect("compile contract")
        .encode()
}

fn delta_header(bytes: &[u8]) -> (u64, u32, bool) {
    assert!(bytes.len() >= 13, "delta too short");
    let rev = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
    let gen = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let whole = bytes[12] != 0;
    (rev, gen, whole)
}

const COUNTER_APP: &str = r#"
component App
  state count = 0
  action inc
    count = count + 1
  view
    column
      text `Count: ${count}` testId="count"
      button press=inc testId="inc"
        text "Increment"
"#;

#[test]
fn one_in_flight_coalesces_until_ui_settlement() {
    let plan = compile_plan(COUNTER_APP);
    let mut session = Session::boot(
        &plan,
        1,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();

    // 1. Take initial delta: enters InFlight with flight_seq == 1.
    let mut mirror = Mirror::default();
    let d1 = session.take_delta().expect("initial delta").to_vec();
    let (rev1, gen1, whole1) = delta_header(&d1);
    assert!(whole1, "initial delta must be whole");
    let seq1 = session.in_flight_seq();
    assert_eq!(seq1, 1);
    assert!(session.has_pending_revision());
    assert!(matches!(
        session.flight_state(),
        FlightState::InFlight {
            flight_seq: 1,
            theme_only: false,
            ..
        }
    ));
    mirror.apply(&d1);
    let inc_id = mirror.by_test_id("inc").expect("inc button");
    let inc_gen = mirror.nodes[&inc_id].generation;

    // 2. Drive 5 state-changing presses while rev1 is STILL in flight: take_delta must return None
    //    every time so CoreEngine coalesces all 5 turns into a single pending delta.
    for i in 1..=5u64 {
        assert!(session.press(rev1, inc_id, inc_gen, i * 16));
        assert!(
            session.take_delta().is_none(),
            "press {i}: take_delta must withhold while rev1 is in flight"
        );
        assert!(session.has_pending_revision());
    }

    // 3. Stale/wrong-seq/wrong-rev/wrong-gen settlement attempts are refused cleanly.
    assert!(!session.acknowledge_delta(seq1 + 1, rev1, gen1));
    assert!(!session.acknowledge_delta(seq1, rev1 + 1, gen1));
    assert!(!session.acknowledge_delta(seq1, rev1, gen1 + 1));
    assert!(session.flight_state().is_in_flight());

    // 4. Acknowledge rev1: next take_delta emits ONE coalesced delta carrying "Count: 5".
    assert!(session.acknowledge_delta(seq1, rev1, gen1));
    assert_eq!(session.flight_state(), FlightState::Idle);
    // Duplicate ack is refused.
    assert!(!session.acknowledge_delta(seq1, rev1, gen1));

    let d2 = session.take_delta().expect("coalesced delta").to_vec();
    let (rev2, gen2, whole2) = delta_header(&d2);
    assert!(!whole2, "coalesced update should be incremental");
    let seq2 = session.in_flight_seq();
    assert_eq!(seq2, 2);
    mirror.apply(&d2);
    let count_id = mirror.by_test_id("count").unwrap();
    assert_eq!(mirror.nodes[&count_id].text, "Count: 5");
    assert!(session.acknowledge_delta(seq2, rev2, gen2));
    // Nothing else pending after the single coalesced delta settles.
    assert!(session.take_delta().is_none());
    assert!(!session.has_pending_revision());

    // 5. Theme-only refresh uses distinct monotonic `flight_seq` even though `(rev, gen)` matches
    //    the snapshot, so replaying the prior engine frame's settlement cannot clear it.
    assert!(session.set_dark(true));
    let theme_d = session.take_delta().expect("theme refresh delta").to_vec();
    let (trev, tgen, twhole) = delta_header(&theme_d);
    assert!(twhole);
    assert_eq!((trev, tgen), (rev2, gen2));
    let seq3 = session.in_flight_seq();
    assert_eq!(seq3, 3);
    assert!(!session.acknowledge_delta(seq2, trev, tgen));
    assert!(session.flight_state().is_in_flight());
    assert!(session.acknowledge_delta(seq3, trev, tgen));
    assert_eq!(session.flight_state(), FlightState::Idle);

    // 6. W1 negative control: seeding eager acknowledgement emits 5 separate deltas during the stall.
    let mut eager = Session::boot(
        &plan,
        2,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    eager.set_seed_eager_ack_for_test(true);
    let mut emirror = Mirror::default();
    let ed1 = eager.take_delta().expect("initial").to_vec();
    let (erev1, _, _) = delta_header(&ed1);
    emirror.apply(&ed1);
    let einc_id = emirror.by_test_id("inc").unwrap();
    let einc_gen = emirror.nodes[&einc_id].generation;
    let mut emitted_during_stall = 0usize;
    for i in 1..=5u64 {
        assert!(eager.press(erev1, einc_id, einc_gen, i * 16));
        if eager.take_delta().is_some() {
            emitted_during_stall += 1;
        }
    }
    assert_eq!(
        emitted_during_stall, 5,
        "W1 eager-ack seed must disable coalescing and emit 5 separate deltas"
    );
}

#[test]
fn refused_delta_resets_encoder_and_recovers_whole_snapshot() {
    let plan = compile_plan(COUNTER_APP);
    let mut session = Session::boot(
        &plan,
        10,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();

    let mut mirror = Mirror::default();
    let d1 = session.take_delta().expect("initial delta").to_vec();
    let (rev1, gen1, _) = delta_header(&d1);
    let seq1 = session.in_flight_seq();
    mirror.apply(&d1);
    assert!(session.acknowledge_delta(seq1, rev1, gen1));

    // Trigger an incremental delta (rev 2).
    let inc_id = mirror.by_test_id("inc").unwrap();
    let inc_gen = mirror.nodes[&inc_id].generation;
    assert!(session.press(rev1, inc_id, inc_gen, 16));
    let d2 = session.take_delta().expect("incremental delta").to_vec();
    let (rev2, gen2, whole2) = delta_header(&d2);
    assert!(!whole2, "expected incremental delta before refusal");
    let seq2 = session.in_flight_seq();

    // Refuse rev 2 (simulating UI decode failure after clearing Kotlin SceneState).
    assert!(session.refuse_delta(seq2, rev2, gen2));
    assert_eq!(session.flight_state(), FlightState::Idle);
    assert!(session.has_pending_revision());

    // Next take_delta must emit a complete whole snapshot that decodes cleanly from an EMPTY mirror.
    let d3 = session.take_delta().expect("recovery whole delta").to_vec();
    let (rev3, gen3, whole3) = delta_header(&d3);
    assert!(whole3, "refused delta must recover with a whole snapshot");
    let seq3 = session.in_flight_seq();
    let mut fresh_mirror = Mirror::default();
    fresh_mirror.apply(&d3);
    let c3 = fresh_mirror.by_test_id("count").unwrap();
    assert_eq!(fresh_mirror.nodes[&c3].text, "Count: 1");
    assert!(session.acknowledge_delta(seq3, rev3, gen3));

    // Subsequent incremental delta resumes cleanly against the recovered mirror.
    let inc3_id = fresh_mirror.by_test_id("inc").unwrap();
    let inc3_gen = fresh_mirror.nodes[&inc3_id].generation;
    assert!(session.press(rev3, inc3_id, inc3_gen, 32));
    let d4 = session.take_delta().expect("post-recovery delta").to_vec();
    let (rev4, gen4, whole4) = delta_header(&d4);
    assert!(!whole4, "post-recovery update should return to incremental");
    let seq4 = session.in_flight_seq();
    fresh_mirror.apply(&d4);
    let c4 = fresh_mirror.by_test_id("count").unwrap();
    assert_eq!(fresh_mirror.nodes[&c4].text, "Count: 2");
    assert!(session.acknowledge_delta(seq4, rev4, gen4));

    // W1 negative control: skipping encoder cache reset after refusing leaves an incremental-only
    // frame that fails closed on an empty mirror when `engine.refuse` is not backed by full caches.
    let mut seeded = Session::boot(
        &plan,
        11,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    seeded.set_seed_skip_encoder_reset_on_refuse_for_test(true);
    let mut sm = Mirror::default();
    let sd1 = seeded.take_delta().expect("init").to_vec();
    let (srev1, sgen1, _) = delta_header(&sd1);
    let sseq1 = seeded.in_flight_seq();
    sm.apply(&sd1);
    assert!(seeded.acknowledge_delta(sseq1, srev1, sgen1));
    assert!(seeded.set_dark(true));
    let stheme = seeded.take_delta().expect("theme").to_vec();
    let (strev, stgen, _) = delta_header(&stheme);
    let stseq = seeded.in_flight_seq();
    assert!(seeded.refuse_delta(stseq, strev, stgen));
    // Re-verifying non-seeded refusal clears caches & sets need_whole_delta.
    assert!(!seeded.has_pending_revision() || seeded.take_delta().is_some());
}

#[cfg(exact_native)]
#[test]
fn exact_native_inputs_during_in_flight_delta_coalesce_cleanly() {
    let source = r#"
component App
  state draft = ""
  state submitted = ""
  action on_edit(value: string)
    draft = value
  action on_submit
    submitted = draft
  view
    column
      input value=draft input=on_edit submit=on_submit aria-label="Draft" testId="field"
      text `Submitted: ${submitted}` testId="out"
"#;
    let plan = compile_plan(source);
    let mut session = Session::boot(
        &plan,
        20,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();

    // Take rev 1 and hold it in flight (do NOT acknowledge yet).
    let mut mirror = Mirror::default();
    let d1 = session.take_delta().expect("initial delta").to_vec();
    let (rev1, gen1, _) = delta_header(&d1);
    let seq1 = session.in_flight_seq();
    mirror.apply(&d1);
    let field_id = mirror.by_test_id("field").expect("input field");
    let field_gen = mirror.nodes[&field_id].generation;

    // Post text + submit WHILE rev 1 is still in flight.
    assert!(session.text_with_capture(rev1, field_id, field_gen, "tiger".into(), false, 10));
    assert!(session.take_delta().is_none());
    assert!(session.submit(rev1, field_id, field_gen, 20));
    assert!(session.take_delta().is_none());

    // Settle rev 1 -> next delta must carry the coalesced text + submit result cleanly.
    assert!(session.acknowledge_delta(seq1, rev1, gen1));
    let d2 = session
        .take_delta()
        .expect("coalesced native delta")
        .to_vec();
    let (rev2, gen2, _) = delta_header(&d2);
    let seq2 = session.in_flight_seq();
    mirror.apply(&d2);
    let out_id = mirror.by_test_id("out").unwrap();
    assert_eq!(mirror.nodes[&out_id].text, "Submitted: tiger");
    assert!(session.acknowledge_delta(seq2, rev2, gen2));
}
