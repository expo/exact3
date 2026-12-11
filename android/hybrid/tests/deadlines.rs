//! Hostless integration, W1 seeded, and contract tests for Android hybrid timer deadlines
//! (`Deadlines::live_clock` / `armed_deadline` / `post_deadline` / P9 `DeadlineWake` link unit).

mod wire;

use exact_android::{FixedMeasure, Session, WakeOutcome};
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

const TIMER_APP: &str = r##"
component App
  state count = 0
  state taps = 0
  state running = true
  action tick
    count = count + 1
  action tap
    taps = taps + 1
  action toggle
    running = !running
  task ticker when running
    every(250, tick)
  view
    column width="100%" height="100%"
      text `Count: ${count}` testId="count"
      text `Taps: ${taps}` testId="taps"
      button press=tap testId="tap"
        text "Tap"
      button press=toggle testId="toggle"
        text "Toggle"
"##;

const ONE_SHOT_APP: &str = r##"
component App
  state status = "waiting"
  state taps = 0
  action done
    status = "ready"
  action tap
    taps = taps + 1
  task boot mount
    after(1000, done)
  view
    column width="100%" height="100%"
      text status testId="status"
      button press=tap testId="tap"
        text "Tap"
"##;

const STATIC_APP: &str = r##"
component App
  view
    column width="100%" height="100%"
      text "Hello" testId="hello"
"##;

const PARTIAL_FAIL_DUAL_TIMER_APP: &str = r##"
component App
  state first = "idle"
  state keyNum = 1
  action ok_action
    first = "committed"
  action trap_action
    keyNum = 1 / 0
  action noop
    first = first
  task t1 mount
    after(100, ok_action)
  task t2 mount
    after(100, trap_action)
  task keyed when keyNum != 1 key=keyNum
    every(100, noop)
  view
    column width="100%" height="100%"
      text first testId="first"
"##;

#[test]
fn repeating_every_timer_ticks_skips_stalled_beats_cancels_and_resumes_cleanly() {
    let plan = compile_plan(TIMER_APP);
    let mut session = Session::boot(
        &plan,
        1,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    session.set_test_clock_ms(0.0);

    let mut mirror = Mirror::default();
    mirror.apply(&session.take_and_acknowledge_delta().expect("initial delta"));
    let count_id = mirror.by_test_id("count").expect("count node");
    let tap_id = mirror.by_test_id("tap").expect("tap button");
    let toggle_id = mirror.by_test_id("toggle").expect("toggle button");
    assert_eq!(mirror.nodes[&count_id].text, "Count: 0");

    // 1. Initial deadline is 250ms ahead; redundant queries return the identical arm token.
    let d1 = session.next_deadline().expect("first repeating deadline");
    assert_eq!(d1.at_ms, 250.0);
    assert_eq!(d1.delay_ms, 250.0);
    assert_ne!(d1.token, 0);
    assert_eq!(session.next_deadline(), Some(d1));

    // 2. Stale/wrong token is ignored without disturbing the live arm.
    assert_eq!(
        session.wake_deadline(d1.token.wrapping_add(99), 250),
        WakeOutcome::Ignored
    );
    assert_eq!(session.next_deadline(), Some(d1));

    // 3. Intervening unrelated press at t=150ms retires the old token, advances live clock,
    //    and preserves the same target `at_ms = 250.0` with shrinking remaining `delay_ms = 100.0`
    //    (must NOT starve the timer by resetting delay back to 250ms).
    session.set_test_clock_ms(150.0);
    let tap_gen = mirror.nodes[&tap_id].generation;
    assert!(session.press(mirror.revision, tap_id, tap_gen, 150));
    mirror.apply(
        &session
            .take_and_acknowledge_delta()
            .expect("delta after tap"),
    );
    let d1_after_tap = session
        .next_deadline()
        .expect("re-armed deadline after tap");
    assert_eq!(d1_after_tap.at_ms, 250.0);
    assert!(
        (d1_after_tap.delay_ms - 100.0).abs() < 1e-6,
        "intervening press at 150ms must leave 100ms remaining, got {}",
        d1_after_tap.delay_ms
    );
    assert_ne!(d1_after_tap.token, d1.token);

    // 4. Firing at t=250ms advances count to 1 and schedules next beat at 500ms.
    session.set_test_clock_ms(250.0);
    assert_eq!(
        session.wake_deadline(d1_after_tap.token, 250),
        WakeOutcome::Ran
    );
    mirror.apply(
        &session
            .take_and_acknowledge_delta()
            .expect("delta after tick 1"),
    );
    assert_eq!(mirror.nodes[&count_id].text, "Count: 1");

    // Duplicate fire of consumed token is ignored.
    assert_eq!(
        session.wake_deadline(d1_after_tap.token, 260),
        WakeOutcome::Ignored
    );

    // 5. Late wake after a 4-interval stall (t=1250ms while beat was due at 500ms) fires ONE
    //    live beat and skips missed intervals via `beat_after` instead of bursting 4 ticks.
    let d2 = session.next_deadline().expect("second repeating deadline");
    assert_eq!(d2.at_ms, 500.0);
    session.set_test_clock_ms(1250.0);
    assert_eq!(session.wake_deadline(d2.token, 1250), WakeOutcome::Ran);
    mirror.apply(
        &session
            .take_and_acknowledge_delta()
            .expect("delta after stalled tick"),
    );
    assert_eq!(
        mirror.nodes[&count_id].text, "Count: 2",
        "live-clock stall must run one beat instead of bursting 4 catch-up ticks"
    );
    let d3 = session.next_deadline().expect("post-stall deadline");
    assert_eq!(
        d3.at_ms, 1500.0,
        "next beat must advance past stall cutoff via beat_after"
    );

    // 6. Gating the task off cancels the deadline and ignores any stale token.
    let toggle_gen = mirror.nodes[&toggle_id].generation;
    assert!(session.press(mirror.revision, toggle_id, toggle_gen, 1260));
    if let Some(delta) = session.take_and_acknowledge_delta() {
        mirror.apply(&delta);
    }
    assert!(session.next_deadline().is_none());
    assert_eq!(session.wake_deadline(d3.token, 1500), WakeOutcome::Ignored);
    assert_eq!(mirror.nodes[&count_id].text, "Count: 2");

    // 7. Re-enabling the task arms a fresh deadline and resumes ticking.
    session.set_test_clock_ms(2000.0);
    assert!(session.press(mirror.revision, toggle_id, toggle_gen, 2000));
    if let Some(delta) = session.take_and_acknowledge_delta() {
        mirror.apply(&delta);
    }
    let d4 = session.next_deadline().expect("re-enabled deadline");
    assert!((d4.delay_ms - 250.0).abs() < 1e-6);
    session.set_test_clock_ms(d4.at_ms);
    assert_eq!(
        session.wake_deadline(d4.token, d4.at_ms as u64),
        WakeOutcome::Ran
    );
    mirror.apply(
        &session
            .take_and_acknowledge_delta()
            .expect("delta after resumed tick"),
    );
    assert_eq!(mirror.nodes[&count_id].text, "Count: 3");
}

#[test]
fn intervening_press_never_starves_one_shot_and_timer_free_plans_never_wake() {
    // 1. Timer-free plan reports `never_wakes == true` (P9 gate) and no deadlines.
    let static_bytes = compile_plan(STATIC_APP);
    let static_plan = exact_plan::Plan::decode(&static_bytes).unwrap();
    assert!(
        exact_core_plan::never_wakes(&static_plan),
        "static plan must report never_wakes == true so android/hybrid links DeadlineWakeStub"
    );
    let mut plain = Session::boot(
        &static_bytes,
        2,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    assert!(plain.next_deadline().is_none());
    assert_eq!(plain.wake_deadline(1, 100), WakeOutcome::Ignored);

    // 2. One-shot `after(1000, done)` survives repeated intervening presses at 400ms and 900ms.
    let one_shot_bytes = compile_plan(ONE_SHOT_APP);
    let one_shot_plan = exact_plan::Plan::decode(&one_shot_bytes).unwrap();
    assert!(
        !exact_core_plan::never_wakes(&one_shot_plan),
        "plan with after(1000) must report never_wakes == false"
    );
    let mut session = Session::boot(
        &one_shot_bytes,
        3,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    session.set_test_clock_ms(0.0);
    let mut mirror = Mirror::default();
    mirror.apply(&session.take_and_acknowledge_delta().expect("initial delta"));
    let status_id = mirror.by_test_id("status").expect("status node");
    let tap_id = mirror.by_test_id("tap").expect("tap button");
    let tap_gen = mirror.nodes[&tap_id].generation;
    assert_eq!(mirror.nodes[&status_id].text, "waiting");

    let d0 = session.next_deadline().expect("after(1000) deadline");
    assert_eq!(d0.at_ms, 1000.0);

    // Press at 400ms and 900ms -> remaining delay must shrink to 600ms then 100ms, never reset to 1000ms.
    session.set_test_clock_ms(400.0);
    assert!(session.press(mirror.revision, tap_id, tap_gen, 400));
    if let Some(delta) = session.take_and_acknowledge_delta() {
        mirror.apply(&delta);
    }
    let d400 = session.next_deadline().expect("deadline at 400ms");
    assert_eq!(d400.at_ms, 1000.0);
    assert!((d400.delay_ms - 600.0).abs() < 1e-6);

    session.set_test_clock_ms(900.0);
    assert!(session.press(mirror.revision, tap_id, tap_gen, 900));
    if let Some(delta) = session.take_and_acknowledge_delta() {
        mirror.apply(&delta);
    }
    let d900 = session.next_deadline().expect("deadline at 900ms");
    assert_eq!(d900.at_ms, 1000.0);
    assert!((d900.delay_ms - 100.0).abs() < 1e-6);

    // Early wake (998ms < 1000ms) restores the arm cleanly so the host re-arms for the remaining 2ms.
    session.set_test_clock_ms(998.0);
    assert_eq!(session.wake_deadline(d900.token, 998), WakeOutcome::Ignored);
    let d998 = session.next_deadline().expect("remaining 2ms deadline");
    assert_eq!(d998.at_ms, 1000.0);
    assert!((d998.delay_ms - 2.0).abs() < 1e-6);

    // At 1000ms the one-shot fires once and clears the deadline.
    session.set_test_clock_ms(1000.0);
    assert_eq!(session.wake_deadline(d998.token, 1000), WakeOutcome::Ran);
    mirror.apply(
        &session
            .take_and_acknowledge_delta()
            .expect("delta after one-shot"),
    );
    assert_eq!(mirror.nodes[&status_id].text, "ready");
    assert!(session.next_deadline().is_none());
}

#[test]
fn committed_due_action_still_reports_ran_even_when_sibling_due_action_refuses() {
    let plan = compile_plan(PARTIAL_FAIL_DUAL_TIMER_APP);
    let mut session = Session::boot(
        &plan,
        4,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    session.set_test_clock_ms(0.0);

    let mut mirror = Mirror::default();
    mirror.apply(&session.take_and_acknowledge_delta().expect("initial delta"));
    let first_id = mirror.by_test_id("first").expect("first node");
    assert_eq!(mirror.nodes[&first_id].text, "idle");

    let d1 = session.next_deadline().expect("dual timer deadline");
    session.set_test_clock_ms(100.0);
    let outcome = session.wake_deadline(d1.token, 100);
    assert_eq!(
        outcome,
        WakeOutcome::Ran,
        "partial commit before sibling refusal must still report Ran so Kotlin drains delta & error"
    );
    let delta = session
        .take_and_acknowledge_delta()
        .expect("committed first timer delta must be deliverable");
    mirror.apply(&delta);
    assert_eq!(mirror.nodes[&first_id].text, "committed");
    assert!(
        !session.last_error().is_empty(),
        "sibling refusal must still be surfaced on session.last_error()"
    );
}

#[test]
fn android_deadline_wake_source_contracts_p9_selection_and_line_caps_hold() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let activity =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/ExactActivity.kt"))
            .unwrap();
    let wake =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/clock/DeadlineWake.kt"))
            .unwrap();
    let stub =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/DeadlineWakeStub.kt"))
            .unwrap();
    let native_kt =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/Native.kt")).unwrap();
    let jni_rs = std::fs::read_to_string(root.join("src/jni.rs")).unwrap();
    let build_sh = std::fs::read_to_string(root.join("build.sh")).unwrap();

    assert!(
        activity.lines().count() < 1500,
        "ExactActivity.kt must stay under 1500 lines"
    );
    for needle in [
        "deadlineWake.syncOnOwner(h)",
        "deadlineWake.onPause()",
        "deadlineWake.onResume()",
        "deadlineWake.onDestroy()",
    ] {
        assert!(
            activity.contains(needle),
            "ExactActivity.kt missing lifecycle wiring `{needle}`"
        );
    }
    // Real DeadlineWake carries generation fencing across pause/resume, overflow-safe postAtTime off the UI looper,
    // token-refresh without wait reset when `armedAtMs == atMs`, and refusal handling.
    for needle in [
        "Native.nextDeadline(handle, scratch)",
        "Native.wakeDeadline(h, token, elapsedMs())",
        "Native.setClockPaused(h, true)",
        "Native.setClockPaused(h, false)",
        "lifecycleGen++",
        "isGenerationActive(expectedGen)",
        "if (armedAtMs == atMs && pendingRunnable != null)",
        "computeFireAtUptimeMs",
        "HandlerThread(\"ExactClock\")",
        "OUTCOME_REFUSED",
    ] {
        assert!(
            wake.contains(needle),
            "clock/DeadlineWake.kt missing contract `{needle}`"
        );
    }
    // P9 stub carries zero Handler imports or Native calls for plans where `never_wakes(plan)` is true.
    assert!(!stub.contains("android.os.Handler"));
    assert!(!stub.contains("Native."));
    assert!(build_sh.contains("--has-clock"));
    assert!(build_sh.contains("--cfg exact_clock"));
    assert!(build_sh.contains("DeadlineWakeStub.kt"));
    assert!(build_sh.contains("clock/DeadlineWake.kt"));
    assert!(native_kt.contains("fun nextDeadline(handle: Long, out2: DoubleArray): Long"));
    assert!(
        native_kt.contains("fun wakeDeadline(handle: Long, token: Long, loaderNowMs: Long): Int")
    );
    assert!(native_kt.contains("fun setClockPaused(handle: Long, paused: Boolean)"));
    assert!(jni_rs.contains("Java_exact_android_Native_nextDeadline"));
    assert!(jni_rs.contains("Java_exact_android_Native_wakeDeadline"));
    assert!(jni_rs.contains("Java_exact_android_Native_setClockPaused"));
}
