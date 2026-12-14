//! A reversed steering input moves the first body the wrong way for one tick.
//! A correction hides it from a comparison of the two final worlds.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_drift::{
    interactive::{Args, Drift, IDENTITY},
    SEED,
};
use exact_game_playtest::{handle_json_line, NoopAdapter, PlaytestSession};
use serde_json::{json, Value};

#[test]
fn seeded_lost_drag_names_the_capability_and_which_run_kept_it() {
    use exact_game_core::{Player, PointerPhase, ViewId};

    let mut session =
        PlaytestSession::<Drift, _>::new(Args::default(), SEED, IDENTITY, NoopAdapter).unwrap();
    session.save_checkpoint("root").unwrap();
    let mut record = |cancel_drag| {
        session.restore_checkpoint("root").unwrap();
        let mut pointer = |view, phase| {
            session
                .pointer(Player(0), ViewId(view), phase, 2.0, 3.0, [64, 64], 1.0)
                .unwrap();
        };
        pointer(0, PointerPhase::Down);
        if cancel_drag {
            pointer(1, PointerPhase::Down);
            pointer(1, PointerPhase::Up);
        }
        session.step(1).unwrap();
        session.export_capsule_bytes().unwrap()
    };
    let (held, lost) = (record(false), record(true));
    for (a, b, expected) in [
        (&held, &lost, "present against absent"),
        (&lost, &held, "absent against present"),
    ] {
        let diff = session.compare_capsule_bytes(a, b).unwrap();
        assert_eq!(diff.first_divergence_tick, Some(0));
        let detail = diff.detail.unwrap();
        assert!(
            detail.contains("drift.drag") && detail.contains(expected),
            "{detail}"
        );
    }
}

#[test]
fn seeded_pointer_anchor_reports_both_positions_for_an_ignored_player() {
    use exact_game_core::{Player, PointerPhase, ViewId};

    let mut session =
        PlaytestSession::<Drift, _>::new(Args::default(), SEED, IDENTITY, NoopAdapter).unwrap();
    session.save_checkpoint("root").unwrap();
    session.step(1).unwrap();
    let idle = session.export_capsule_bytes().unwrap();
    let mut record = |x| {
        session.restore_checkpoint("root").unwrap();
        session
            .pointer(
                Player(1),
                ViewId(0),
                PointerPhase::Down,
                x,
                3.0,
                [64, 64],
                1.0,
            )
            .unwrap();
        session.step(1).unwrap();
        session.export_capsule_bytes().unwrap()
    };
    let (baseline, candidate) = (record(2.0), record(5.0));
    let report = session
        .compare_capsule_bytes(&baseline, &candidate)
        .unwrap();
    assert_eq!(report.first_divergence_tick, Some(0));
    let detail = report.detail.unwrap();
    assert!(
        detail.contains("ContactAnchor") && detail.contains("Player(1)"),
        "{detail}"
    );
    assert!(
        detail.contains("[128, 192]") && detail.contains("[320, 192]"),
        "{detail}"
    );
    // A missing contact has no corresponding anchor to compare.
    let added = session.compare_capsule_bytes(&idle, &candidate).unwrap();
    assert_eq!(added.first_divergence_tick, Some(0));
    let detail = added.detail.unwrap();
    assert!(
        detail.contains("Baseline absent")
            && detail.contains("candidate player 1")
            && detail.contains("Down")
            && detail.contains("[320, 192]"),
        "{detail}"
    );
}

#[test]
fn seeded_sibling_checkpoint_exports_its_own_turn() {
    let mut session =
        PlaytestSession::<Drift, _>::new(Args::default(), SEED, IDENTITY, NoopAdapter).unwrap();
    session.save_checkpoint("root").unwrap();
    session.press(exact_game_core::Player(0), "right").unwrap();
    let right = session.step(1).unwrap().world_hash;
    session.save_checkpoint("right").unwrap();
    let expected = session.export_capsule_bytes().unwrap();

    session.restore_checkpoint("root").unwrap();
    session.press(exact_game_core::Player(0), "left").unwrap();
    assert_ne!(session.step(1).unwrap().world_hash, right);
    let left = session.export_capsule_bytes().unwrap();
    session.restore_checkpoint("right").unwrap();
    let restored = session.export_capsule_bytes().unwrap();
    let report = session.compare_capsule_bytes(&left, &restored).unwrap();
    assert_eq!(report.first_divergence_tick, Some(0));
    assert_eq!(report.final_hash, right);
    assert!(restored == expected);
}

#[test]
fn seeded_reversed_steering_is_located_even_after_the_worlds_rejoin() {
    let args = Args {
        bodies: 4,
        rest: true,
        ..Args::default()
    };
    let mut session = PlaytestSession::<Drift, _>::new(args, SEED, IDENTITY, NoopAdapter).unwrap();
    let mut run = |request: Value| {
        let reply = handle_json_line(&mut session, &request.to_string());
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        reply["data"].clone()
    };
    run(json!({"op":"step", "ticks":4}));
    run(json!({"op":"checkpoint", "name":"turn"}));
    let mut record = |actions: [&str; 2]| {
        run(json!({"op":"restore", "name":"turn"}));
        for action in actions {
            run(json!({"op":"input", "kind":"press", "action":action}));
            run(json!({"op":"step", "ticks":1}));
            run(json!({"op":"input", "kind":"release", "action":action}));
        }
        // Let both buffered presses expire after their 60-tick window.
        let end = run(json!({"op":"step", "ticks":64}));
        let export = run(json!({"op":"export_capsule"}));
        (end["world_hash"].clone(), export["capsule_b64"].clone())
    };
    let (expected, baseline) = record(["right", "left"]);
    let (actual, buggy) = record(["left", "right"]);
    assert_eq!(expected, actual);

    run(json!({"op":"restore", "name":"turn"}));
    let replay = run(json!({"op":"replay_capsule", "capsule_b64":buggy}));
    assert_eq!(replay["matched"], true);
    assert_eq!(replay["final_hash"], actual);
    let diff = run(json!({
        "op":"replay_capsule", "capsule_b64":buggy, "baseline_capsule_b64":baseline
    }));
    assert_eq!(diff["matched"], false, "{diff}");
    assert_eq!(diff["first_divergence_tick"], "4");
    assert_eq!(diff["end_tick"], "70");
    assert_eq!(diff["final_hash"], actual);
    assert_eq!(diff["baseline_hash"], expected);
    assert_eq!(
        diff["detail"],
        "component `Transform` of entity 0v0, field `0.translation.x`: -15.25 against -15.75"
    );
    assert_eq!(session.tick().0, 4);
}
