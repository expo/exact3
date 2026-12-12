//! Tests for `LLP 1226.003 D1`: reusable `run_stdio_jsonl`, canonical `export_capsule`
//! + same-identity `replay_capsule`, `LLP 1183.009`/`1183.008.000` `verify_held_save`,
//!   and geometry-backed `exact-game-id-pass` `pick_pixel`.
use exact_game_core::{
    Data, Game, Identity, Input as SimInput, Owner, Present, Read, Registration, Settings, Sim,
    ViewId, World,
};
use exact_game_data::OrderedMap;
use exact_game_id_pass::{IdDrawItem, IdScene, IdVertex, ProducerIdTable};
use exact_game_playtest::{
    base64_encode, handle_json_line, run_stdio_jsonl, FactValue, NoopAdapter, PlaytestAdapter,
    PlaytestSession, ReloadOutcome,
};
use exact_game_replay::Recorder;
use std::io::Cursor;

#[derive(Clone, Copy, Default, Data)]
struct CounterArgs {
    start: u32,
}

#[derive(Clone, Copy, Default, Data)]
struct Counter {
    value: u32,
}

exact_game_core::components! {
    resources: [Counter],
}

struct CounterGame<const PANIC: bool = false>;

impl<const PANIC: bool> Game for CounterGame<PANIC> {
    type Args = CounterArgs;

    fn registration() -> Registration {
        Registration::new().list(list())
    }

    fn setup(w: &mut World, args: &Self::Args) {
        w.insert_resource(Counter { value: args.start });
    }

    fn tick(w: &mut World, input: &SimInput, _: &Self::Args) {
        assert!(!PANIC || w.tick().0 != 5, "seeded replay panic");
        let mut add = 1u32;
        if input.player(exact_game_core::Player(0)).pressed("boost") {
            add += 10;
        }
        w.resource_mut::<Counter>().value += add;
    }

    fn present(_: &Read<'_>, _: &mut Present<'_>, _: &Settings) {}
}

#[derive(Clone, Default)]
struct CounterAdapter;

impl PlaytestAdapter<CounterGame> for CounterAdapter {
    fn observe_facts(&self, read: &Read<'_>, out: &mut OrderedMap<String, FactValue>) {
        out.insert(
            "value".into(),
            FactValue::Int(i64::from(read.resource::<Counter>().value)),
        );
    }

    fn build_id_scene(
        &self,
        _read: &Read<'_>,
        _view: ViewId,
    ) -> Option<(IdScene, ProducerIdTable)> {
        let mut table = ProducerIdTable::new();
        table.reserve_producer("counter", 1, 16).ok()?;
        let id = table
            .register(
                "counter",
                Owner::Instance {
                    scope: (1, 0),
                    key: vec![1].into(),
                },
                true,
            )
            .ok()?;
        // Full right-half opaque quad covering NDC x in [0, 1], y in [-1, 1] -> pixels x in [8, 16).
        let scene = IdScene {
            width: 16,
            height: 16,
            items: vec![IdDrawItem {
                id,
                mvp: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
                alpha_mask: None,
                vertices: vec![
                    IdVertex {
                        position: [0.0, -1.0, 0.2],
                        uv: [0.0, 0.0],
                    },
                    IdVertex {
                        position: [1.0, -1.0, 0.2],
                        uv: [1.0, 0.0],
                    },
                    IdVertex {
                        position: [1.0, 1.0, 0.2],
                        uv: [1.0, 1.0],
                    },
                    IdVertex {
                        position: [0.0, 1.0, 0.2],
                        uv: [0.0, 1.0],
                    },
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
            }],
        };
        Some((scene, table))
    }
}

fn id_v1() -> Identity {
    Identity {
        logic: 0x1226_0003_0001,
        content: 1,
    }
}

fn id_v2() -> Identity {
    Identity {
        logic: 0x1226_0003_0002,
        content: 1,
    }
}

#[test]
fn run_stdio_jsonl_streams_capsule_replay_verify_held_save_and_pick_pixel() {
    let mut session = PlaytestSession::<CounterGame, _>::new(
        CounterArgs { start: 5 },
        7,
        id_v1(),
        CounterAdapter,
    )
    .unwrap();

    let script = concat!(
        "{\"op\":\"observe\",\"mask\":[\"facts\"]}\n",
        "{\"op\":\"input\",\"kind\":\"press\",\"action\":\"boost\"}\n",
        "{\"op\":\"step\",\"ticks\":3}\n",
        "{\"op\":\"export_capsule\"}\n",
        "{\"op\":\"pick_pixel\",\"x\":12,\"y\":8}\n",
        "{\"op\":\"pick_pixel\",\"x\":2,\"y\":8}\n",
    );
    let mut out = Vec::new();
    run_stdio_jsonl(&mut session, Cursor::new(script.as_bytes()), &mut out).unwrap();
    let lines: Vec<String> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines.len(), 6);
    assert!(lines[0].contains("\"ok\":true") && lines[0].contains("\"value\":5"));
    assert!(lines[2].contains("\"ok\":true"));
    assert!(lines[3].contains("\"capsule_b64\":\""));
    assert!(lines[4].contains("\"id\":1") && lines[4].contains("\"producer\":\"counter\""));
    assert!(lines[5].contains("\"id\":null"));

    // Extract capsule_b64 and replay it on a fresh same-identity session.
    let start = lines[3].find("\"capsule_b64\":\"").unwrap() + "\"capsule_b64\":\"".len();
    let end = lines[3][start..].find('"').unwrap() + start;
    let capsule_b64 = &lines[3][start..end];

    let mut same = PlaytestSession::<CounterGame, _>::new(
        CounterArgs { start: 5 },
        7,
        id_v1(),
        CounterAdapter,
    )
    .unwrap();
    let replay_reply = handle_json_line(
        &mut same,
        &format!("{{\"op\":\"replay_capsule\",\"capsule_b64\":\"{capsule_b64}\"}}"),
    );
    assert!(
        replay_reply.contains("\"ok\":true") && replay_reply.contains("\"matched\":true"),
        "{replay_reply}"
    );

    // W1 seeded check: replaying capsule against a mismatched build identity is refused cleanly.
    let mut other = PlaytestSession::<CounterGame, _>::new(
        CounterArgs { start: 5 },
        7,
        id_v2(),
        CounterAdapter,
    )
    .unwrap();
    let mismatch_reply = handle_json_line(
        &mut other,
        &format!("{{\"op\":\"replay_capsule\",\"capsule_b64\":\"{capsule_b64}\"}}"),
    );
    assert!(
        mismatch_reply.contains("\"ok\":false") && mismatch_reply.contains("verify_held_save"),
        "{mismatch_reply}"
    );
}

#[test]
#[cfg(debug_assertions)]
fn seeded_export_refuses_to_drop_an_unrecordable_input() {
    let mut session =
        PlaytestSession::<CounterGame, _>::new(CounterArgs::default(), 7, id_v1(), CounterAdapter)
            .unwrap();
    session
        .message(exact_game_core::Player(0), "exact.dev/test", vec![])
        .unwrap();
    session.step(1).unwrap();
    let before = session.save_bytes();
    let reply = handle_json_line(&mut session, r#"{"op":"export_capsule"}"#);
    assert!(
        reply.contains("E0761"),
        "export silently omitted a development command"
    );
    assert!(reply.contains(r#""may_have_applied":false"#));
    assert_eq!(session.save_bytes(), before);
}

#[test]
fn seeded_replay_reports_the_failed_tick_and_the_state_it_reached() {
    let args = CounterArgs::default();
    let mut sim = Sim::new::<CounterGame>(args, 7, id_v1()).unwrap();
    let mut recorder = Recorder::start(&sim, 1).unwrap();
    for tick in 0..6 {
        sim.step(1);
        if tick == 3 {
            // The recorded run writes a value that its input cannot reproduce.
            sim.edit(|w| w.resource_mut::<Counter>().value = 99);
        }
        recorder.observe(&sim).unwrap();
    }
    let capsule = recorder.finish().unwrap();
    let mut session =
        PlaytestSession::<CounterGame, _>::new(args, 7, id_v1(), CounterAdapter).unwrap();
    let bytes = capsule.encode();
    let report = session.replay_capsule_bytes(&bytes).unwrap();
    assert!(!report.matched);
    assert_eq!(report.first_divergence_tick, Some(3));
    assert_eq!(report.end_tick, 4);
    assert_eq!(report.final_hash, session.step(4).unwrap().world_hash);
    let detail = report.detail.unwrap();
    assert!(detail.contains("tick 3"), "{detail}");
    assert!(detail.contains(&format!("{:#018x}", capsule.records()[3].hash.unwrap())));
    // Identical chains cannot turn an unreproducible pair into a match.
    let error = session.compare_capsule_bytes(&bytes, &bytes).unwrap_err();
    assert!(error.to_string().contains("baseline failed replay"));
}

#[test]
fn seeded_replay_panic_does_not_compare_digests_across_checkpoints() {
    let args = CounterArgs::default();
    let mut sim = Sim::new::<CounterGame>(args, 7, id_v1()).unwrap();
    sim.step(3);
    let start = sim.hash();
    let mut recorder = Recorder::start(&sim, 3).unwrap();
    for _ in 0..3 {
        sim.step(1);
        recorder.observe(&sim).unwrap();
    }
    let bytes = recorder.finish().unwrap().encode();
    let session =
        PlaytestSession::<CounterGame<true>, _>::new(args, 7, id_v1(), NoopAdapter).unwrap();
    let report = session.replay_capsule_bytes(&bytes).unwrap();
    assert_eq!(report.first_divergence_tick, Some(5));
    assert_eq!((report.end_tick, report.final_hash), (3, start));
    let detail = report.detail.unwrap();
    assert!(
        detail.contains("E0980") && !detail.contains("emitted"),
        "{detail}"
    );
}

#[test]
fn seeded_capsule_comparison_checks_each_span_and_rejects_an_unfinished_tick() {
    let args = CounterArgs::default();
    let mut session =
        PlaytestSession::<CounterGame, _>::new(args, 7, id_v1(), CounterAdapter).unwrap();
    session.step(2).unwrap();
    let bytes = session.export_capsule_bytes().unwrap();
    session.set_max_step_budget(1).unwrap();
    let refused = session.compare_capsule_bytes(&bytes, &bytes).unwrap_err();
    assert_eq!(refused.code(), "budget_exceeded");
    // The single-run replay API still accepts a recording made across several steps.
    assert!(session.replay_capsule_bytes(&bytes).unwrap().matched);
    let sim = Sim::new::<CounterGame>(args, 7, id_v1()).unwrap();
    let crash = Recorder::start(&sim, 1)
        .unwrap()
        .crashed()
        .unwrap()
        .encode();
    let refused = session.compare_capsule_bytes(&crash, &crash).unwrap_err();
    assert!(refused.to_string().contains("step_pending"));
}

#[test]
fn seeded_saved_input_difference_keeps_the_changed_action_suffix() {
    let mut session =
        PlaytestSession::<CounterGame, _>::new(CounterArgs::default(), 7, id_v1(), CounterAdapter)
            .unwrap();
    session.save_checkpoint("start").unwrap();
    let mut record = |side| {
        session.restore_checkpoint("start").unwrap();
        session
            .press(
                exact_game_core::Player(0),
                format!("{}{side}", "x".repeat(1100)),
            )
            .unwrap();
        session.step(1).unwrap();
        session.export_capsule_bytes().unwrap()
    };
    let (baseline, candidate) = (record("left"), record("right"));
    let report = session
        .compare_capsule_bytes(&baseline, &candidate)
        .unwrap();
    assert_eq!(report.first_divergence_tick, Some(0));
    let detail = report.detail.unwrap();
    assert!(detail.len() <= 4096, "{} bytes", detail.len());
    let (_, saved) = detail
        .split_once(". Saved Input")
        .expect("saved held actions");
    assert!(
        saved.contains("left") && saved.contains("right"),
        "{detail}"
    );
}

#[test]
fn seeded_capsule_comparison_explains_input_only_changes_and_refuses_bad_baselines() {
    let mut session =
        PlaytestSession::<CounterGame, _>::new(CounterArgs::default(), 7, id_v1(), CounterAdapter)
            .unwrap();
    session.save_checkpoint("start").unwrap();
    let mut record = |action: &str, ticks| {
        session.restore_checkpoint("start").unwrap();
        for _ in 0..200 {
            session
                .release(exact_game_core::Player(0), "common")
                .unwrap();
        }
        let padding = "雪".repeat(400);
        session
            .release(
                exact_game_core::Player(0),
                format!("{padding}{action}{padding}"),
            )
            .unwrap();
        session.step(ticks).unwrap();
        base64_encode(&session.export_capsule_bytes().unwrap())
    };
    let baseline = record("left", 2);
    let candidate = record("right", 2);
    let longer = record("right", 3);
    let before = session.save_bytes();
    let mut compare = |against: &str| {
        handle_json_line(
            &mut session,
            &format!(
                r#"{{"op":"replay_capsule","capsule_b64":"{candidate}","baseline_capsule_b64":"{against}"}}"#
            ),
        )
    };
    let same = compare(&candidate);
    assert!(same.contains(r#""matched":true"#) && same.contains(r#""first_divergence_tick":null"#));
    let changed = compare(&baseline);
    assert!(changed.len() <= 4096, "{} bytes", changed.len());
    assert!(changed.contains("event 200") && !changed.contains("common"));
    assert!(
        changed.contains(r#""first_divergence_tick":"0""#),
        "{changed}"
    );
    assert!(
        changed.contains("left") && changed.contains("right"),
        "{changed}"
    );
    for (bad, reason) in [
        (&longer[..], "equal tick ranges"),
        ("AAAA", "invalid capsule"),
    ] {
        let reply = compare(bad);
        assert!(
            reply.contains(r#""ok":false"#) && reply.contains(reason),
            "{reply}"
        );
        assert!(reply.contains(r#""may_have_applied":false"#));
    }
    assert_eq!(session.save_bytes(), before);
}

#[test]
fn seeded_verify_held_save_classifies_continued_and_restarted_with_refusal_detail() {
    let mut v1 = PlaytestSession::<CounterGame, _>::new(
        CounterArgs { start: 10 },
        7,
        id_v1(),
        CounterAdapter,
    )
    .unwrap();
    v1.step(4).unwrap();
    let held_save = v1.save_bytes();
    let exported = handle_json_line(&mut v1, r#"{"op":"export_save"}"#);
    assert!(exported.contains(&format!(r#""world_hash":"{:#018x}""#, v1.world_hash())));
    assert!(exported.contains(&base64_encode(&held_save)));

    // Same identity -> Continued with identical world hash.
    let continued = v1
        .verify_held_save(&held_save, 2, &[], None)
        .expect("continued check succeeds");
    assert_eq!(continued.outcome, ReloadOutcome::Continued);
    assert!(continued.refusal.is_none());
    assert!(!continued.identity_changed);

    // Different identity with no declared migration -> Restarted with refusal detail (`O10`/`O11`).
    let mut v2 = PlaytestSession::<CounterGame, _>::new(
        CounterArgs { start: 10 },
        7,
        id_v2(),
        CounterAdapter,
    )
    .unwrap();
    let restarted = v2
        .verify_held_save(&held_save, 2, &[], Some(&continued.candidate_save))
        .expect("restarted check succeeds");
    assert_eq!(restarted.outcome, ReloadOutcome::Restarted);
    assert!(restarted.refusal.is_some());
    assert!(restarted.identity_changed);

    // Corrupted save bytes -> cleanly Restarted with refusal detail, never panics.
    let corrupt_b64 = base64_encode(b"not-a-valid-exact-save");
    let reply = handle_json_line(
        &mut v2,
        &format!("{{\"op\":\"verify_held_save\",\"save_b64\":\"{corrupt_b64}\",\"ticks\":1}}"),
    );
    assert!(
        reply.contains("\"ok\":true") && reply.contains("\"outcome\":\"restarted\""),
        "{reply}"
    );
}
