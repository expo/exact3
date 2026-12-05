use super::*;
use exact_scene::FieldHints;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub(super) enum Held {
    ConcealedText,
    ConcealedKey(bool),
    ConcealedObservation(bool),
    RevealedText,
    RevealedKey,
    RevealedObservation(Observed, Phase, bool),
    KeyOnlyText(bool),
    KeyOnlyObservation(bool),
    LegacyText,
    LegacyBeforeReveal(bool),
}

pub(super) const REPORTS: &[Held] = &[
    Held::ConcealedText,
    Held::ConcealedKey(false),
    Held::ConcealedKey(true),
    Held::ConcealedObservation(false),
    Held::ConcealedObservation(true),
    Held::RevealedText,
    Held::RevealedKey,
    Held::RevealedObservation(Observed::Composition, Phase::Completed, false),
    Held::RevealedObservation(Observed::Composition, Phase::Cancelled, false),
    Held::RevealedObservation(Observed::Composition, Phase::Completed, true),
    Held::RevealedObservation(Observed::Value, Phase::Completed, false),
    Held::KeyOnlyText(false),
    Held::KeyOnlyText(true),
    Held::KeyOnlyObservation(false),
    Held::KeyOnlyObservation(true),
    Held::LegacyText,
    Held::LegacyBeforeReveal(false),
    Held::LegacyBeforeReveal(true),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mutation {
    None,
    NoDelivery,
    NoHostBit,
    NoKeyOnlyPosting,
    NoLegacyStamp,
}

fn observation(editor: Target, kind: Observed, phase: Phase) -> Observation {
    let mut record = Observation::new(
        TARGET,
        editor.revision,
        1,
        editor.node,
        editor.generation,
        7,
        kind as u32,
        phase as u32,
    );
    record.value_count = SECRET.len() as u32;
    record
}

fn raw_observation(editor: Target, kind: Observed, phase: Phase) -> Event {
    Event::Observed {
        record: observation(editor, kind, phase),
        value: SECRET.as_bytes().into(),
    }
}

pub(super) fn run(
    held: Held,
    mutation: Mutation,
    rows: usize,
    mapped: bool,
) -> Vec<(u64, Surface, String)> {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    let initially_plain = matches!(
        held,
        Held::ConcealedText | Held::ConcealedKey(_) | Held::ConcealedObservation(_)
    );
    std::fs::write(
        &source,
        format!(
            r#"component App
  state saved = "old"
  state revealed = {initially_plain}
  action save(value: string)
    saved = value
  action toggle
    revealed = !revealed
  view
    column
      input type=(revealed ? "text" : "password") value=saved input=save keydown=save testId="editor" aria-label="Editor"
      button "Toggle" press=toggle testId="toggle"
      for row in range({rows}) key=row
        text `${{row}}`
"#,
        ),
    )
    .unwrap();
    let mut engine = Captured::from_captured_app(&source, TARGET).unwrap();
    if !matches!(
        held,
        Held::ConcealedKey(false) | Held::KeyOnlyText(_) | Held::KeyOnlyObservation(_)
    ) {
        engine.install_field_policy();
    }
    engine.install_key_receiver();
    engine.open("/").unwrap();
    publish(&mut engine);
    if !mapped {
        engine.map = None;
    }
    let captured = find_target(&mut engine, "editor");
    let toggle = find_target(&mut engine, "toggle").node;
    let shown = engine.shown_identity();
    engine.seed_native(match mutation {
        Mutation::NoDelivery => Seed::ForgetDeliveryPrivacy,
        Mutation::NoKeyOnlyPosting => Seed::CaptureRequiresText,
        Mutation::NoLegacyStamp => Seed::ForgetLegacyPrivacy,
        Mutation::None | Mutation::NoHostBit => Seed::None,
    });
    let secure = |engine: &Captured| {
        engine
            .scene
            .snapshot()
            .row::<FieldHints>(captured.node)
            .unwrap()
            .0
            .secure
            != 0
    };
    assert_eq!(secure(&engine), !initially_plain);
    let press = |engine: &mut Captured| {
        assert_eq!(engine.post(Event::Press { node: toggle }), Verdict::Queued);
    };
    let advance = |engine: &mut Captured, publish_change: bool| {
        assert_eq!(engine.run(), Verdict::Accepted);
        if !publish_change {
            return captured;
        }
        publish(engine);
        let snapshot = engine.scene.snapshot();
        let live = Target::new(
            snapshot.header.revision,
            captured.node,
            snapshot.item(captured.node).unwrap().node.generation,
        );
        assert_eq!(live.generation, captured.generation);
        assert!(live.revision > captured.revision);
        assert_eq!(secure(engine), initially_plain);
        live
    };
    let text = || Event::Text {
        node: captured.node,
        text: SECRET.into(),
    };
    let key_payload = || format!("{SECRET}\nKeyA\nfalse\nfalse");
    let capture_bit = mutation != Mutation::NoHostBit;
    let enqueue_shown = |engine: &mut Captured, target: Target, input: ShownInput| {
        assert_eq!(
            engine.post_shown(shown, target.revision, target.generation, input),
            Verdict::Queued
        );
    };
    let started = Instant::now();
    let mut expected = Verdict::Accepted;
    let mut saved = SECRET;
    let counts = match held {
        Held::ConcealedText | Held::ConcealedKey(_) => {
            press(&mut engine);
            let input = match held {
                Held::ConcealedText => ShownInput::text(captured.node, SECRET.into(), false),
                _ => key(captured, key_payload()).into(),
            };
            enqueue_shown(&mut engine, captured, input);
            advance(&mut engine, true);
            [1, 1, 1]
        }
        Held::ConcealedObservation(present) => {
            press(&mut engine);
            assert_eq!(
                engine.post(raw_observation(captured, Observed::Value, Phase::Completed)),
                Verdict::Queued
            );
            advance(&mut engine, present);
            if present {
                expected = Verdict::Dropped;
                saved = "old";
            }
            [2, 1, 1]
        }
        Held::RevealedText | Held::RevealedKey => {
            press(&mut engine);
            advance(&mut engine, true);
            let input = match held {
                Held::RevealedText => ShownInput::text(captured.node, SECRET.into(), capture_bit),
                _ => ShownInput::key(captured, key_payload(), capture_bit),
            };
            enqueue_shown(&mut engine, captured, input);
            [0, 0, 0]
        }
        Held::RevealedObservation(kind, phase, stale) => {
            assert_eq!(
                engine.post(raw_observation(
                    captured,
                    Observed::Composition,
                    Phase::Began
                )),
                Verdict::Queued
            );
            assert_eq!(engine.run(), Verdict::Accepted);
            press(&mut engine);
            let live = advance(&mut engine, true);
            let editor = if stale { captured } else { live };
            assert_eq!(
                engine.post_observation(ShownInput::observation(
                    observation(editor, kind, phase),
                    SECRET.as_bytes().into(),
                    capture_bit,
                )),
                Verdict::Queued
            );
            if stale {
                expected = Verdict::Dropped;
            }
            if stale || phase == Phase::Cancelled {
                saved = "old";
            }
            [1, 1, 0]
        }
        Held::KeyOnlyText(reveal) | Held::KeyOnlyObservation(reveal) => {
            if reveal {
                press(&mut engine);
            }
            let event = match held {
                Held::KeyOnlyText(_) => text(),
                _ => raw_observation(captured, Observed::Value, Phase::Completed),
            };
            assert_eq!(engine.post(event), Verdict::Queued);
            if reveal {
                advance(&mut engine, true);
                if matches!(held, Held::KeyOnlyObservation(_)) {
                    expected = Verdict::Dropped;
                    saved = "old";
                }
            }
            [1, 1, 0]
        }
        Held::LegacyText => {
            engine.posted().push_back(text());
            [1, 1, 0]
        }
        Held::LegacyBeforeReveal(replace) => {
            press(&mut engine);
            if replace {
                press(&mut engine);
                engine.posted()[1] = text();
            } else {
                engine.posted().push_back(text());
            }
            advance(&mut engine, true);
            [1, 1, 0]
        }
    };
    let start = engine.turns.len();
    assert_eq!(engine.run(), expected, "{held:?}");
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{saved}\"")]
    );
    let reads = engine.input_slots.capture_reads;
    let cells = turn_cells(&engine, start);
    println!(
        "{held:?}/{mutation:?}, retained={rows}, reads={reads:?}, {:?}: {expected:?} {cells:?}",
        started.elapsed()
    );
    if mutation == Mutation::None {
        assert_eq!(reads, counts);
        assert!(cells.iter().all(|(turn, _, _)| *turn == start as u64));
        let turn = engine.export_turn(engine.turns[start].as_ref().unwrap());
        match turn.cause {
            Cause::Event(Event::Observed { record, ref value }) => {
                assert_eq!((record.value_offset, record.value_count), (0, 0));
                assert!(value.is_empty());
            }
            Cause::Event(Event::Native { ref value, .. }) => assert!(value.is_empty()),
            Cause::Event(Event::Text { ref text, .. }) => assert!(text.is_empty()),
            Cause::Event(Event::Shown { ref input, .. }) => {
                assert!(matches!(&**input, Event::Text { text, .. } if text.is_empty()));
            }
            _ => panic!("private input retains its event kind"),
        }
        if saved == SECRET {
            assert_eq!(turn.writes[0].value, "\"•••\"");
            if mapped {
                assert_eq!(
                    engine.detail(turn.index).unwrap().old,
                    [Some("\"•••\"".into())]
                );
            }
        } else {
            assert!(turn.writes.is_empty());
        }
    }
    cells
}

#[test]
fn private_held_inputs_are_bounded_with_and_without_the_development_map() {
    for rows in [8, 64] {
        for &held in REPORTS {
            let cells = run(held, Mutation::None, rows, rows == 8);
            assert!(
                cells
                    .iter()
                    .all(|(_, surface, reply)| !leaks(*surface, reply)),
                "{held:?}/{rows} exposes private input"
            );
        }
    }
}

#[test]
fn each_held_input_repair_has_a_rejected_seed() {
    for (held, mutation) in [
        (Held::ConcealedText, Mutation::NoDelivery),
        (Held::ConcealedKey(false), Mutation::NoDelivery),
        (Held::ConcealedKey(true), Mutation::NoDelivery),
        (Held::ConcealedObservation(false), Mutation::NoDelivery),
        (Held::ConcealedObservation(true), Mutation::NoDelivery),
        (Held::RevealedText, Mutation::NoHostBit),
        (Held::RevealedKey, Mutation::NoHostBit),
        (
            Held::RevealedObservation(Observed::Composition, Phase::Completed, false),
            Mutation::NoHostBit,
        ),
        (
            Held::RevealedObservation(Observed::Composition, Phase::Cancelled, false),
            Mutation::NoHostBit,
        ),
        (
            Held::RevealedObservation(Observed::Composition, Phase::Completed, true),
            Mutation::NoHostBit,
        ),
        (
            Held::RevealedObservation(Observed::Value, Phase::Completed, false),
            Mutation::NoHostBit,
        ),
        (Held::KeyOnlyText(true), Mutation::NoKeyOnlyPosting),
        (Held::KeyOnlyObservation(true), Mutation::NoKeyOnlyPosting),
        (Held::LegacyBeforeReveal(false), Mutation::NoLegacyStamp),
        (Held::LegacyBeforeReveal(true), Mutation::NoLegacyStamp),
    ] {
        let cells = run(held, mutation, 0, true);
        assert!(
            cells
                .iter()
                .any(|(_, surface, reply)| leaks(*surface, reply)),
            "{held:?}/{mutation:?} was accepted by the leak check"
        );
    }
}

#[test]
fn fieldless_observations_clear_the_dropped_cause() {
    for rows in [8, 64] {
        let plan = contract::compile(&format!(
            r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button "Add" press=add testId="add"
      for row in range({rows}) key=row
        text `${{row}}`
"#
        ))
        .unwrap()
        .encode();
        for force_lookup in [false, true] {
            let mut engine = Captured::from_captured_plan::<false>(
                &plan,
                TARGET,
                Box::new(Fixed),
                DEFAULT_VIEWPORT,
                Links::ALL,
            )
            .unwrap();
            if force_lookup {
                engine.install_field_privacy();
                engine.input_slots.capture_live_type = true;
            }
            engine.open("/").unwrap();
            publish(&mut engine);
            let button = find_target(&mut engine, "add");
            let missing = Target::new(button.revision, u32::MAX, button.generation);
            let started = Instant::now();
            assert_eq!(
                engine.post(raw_observation(missing, Observed::Value, Phase::Completed)),
                Verdict::Queued
            );
            assert_eq!(engine.run(), Verdict::Dropped);
            let reads = engine.input_slots.capture_reads;
            println!("fieldless observation, retained={rows}, force={force_lookup}, reads={reads:?}, {:?}", started.elapsed());
            assert_eq!(reads, [1 + usize::from(force_lookup), 0, 0]);
            let index = engine.turns.len() - 1;
            assert!(turn_cells(&engine, index)
                .iter()
                .all(|(_, surface, reply)| !leaks(*surface, reply)));
            let Cause::Event(Event::Observed { record, value }) =
                &engine.turns[index].as_ref().unwrap().cause
            else {
                panic!("a dropped observation retains its kind");
            };
            assert_eq!((record.value_offset, record.value_count), (0, 0));
            assert!(value.is_empty());
            assert_eq!(engine.state(&["count".into()]).unwrap(), ["0"]);
        }
    }
}

#[test]
fn a_capture_bit_stays_with_one_observation_in_an_ordinary_queue() {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state saved = "old"
  action save(value: string)
    saved = value
  view
    input value=saved input=save testId="editor" aria-label="Editor"
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&source, TARGET).unwrap();
    engine.open("/").unwrap();
    let header = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "editor".into(),
    }) else {
        panic!("mounted editor");
    };
    let snapshot = engine.scene.snapshot();
    let target = Target::new(
        header.revision,
        node,
        snapshot.item(node).unwrap().node.generation,
    );
    let wrapper = |target, kind| {
        ShownInput::observation(
            observation(target, kind, Phase::Completed),
            SECRET.as_bytes().into(),
            true,
        )
    };
    let start = engine.turns.len();
    assert_eq!(
        engine.post_observation(wrapper(target, Observed::Focus)),
        Verdict::AppRefused
    );
    assert!(engine.posted_is_empty());
    assert_eq!(engine.turns.len(), start);
    assert_eq!(
        engine.post_observation(wrapper(target, Observed::Value)),
        Verdict::Queued
    );
    let carried = engine.take_posted().unwrap();
    let mut public = observation(target, Observed::Value, Phase::Completed);
    public.value_count = 6;
    assert_eq!(
        engine.post(Event::Observed {
            record: public,
            value: b"public".to_vec()
        }),
        Verdict::Queued
    );
    assert!(engine.restore_posted(carried).is_ok());
    assert_eq!(engine.run(), Verdict::Accepted);
    let cells = turn_cells(&engine, start);
    assert!(cells
        .iter()
        .all(|(_, surface, reply)| !leaks(*surface, reply)));
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let last = engine.turns(0).pop().unwrap();
    assert!(
        matches!(last.cause, Cause::Event(Event::Observed { value, .. }) if value == b"public")
    );
    assert_eq!(last.writes[0].value, "\"public\"");
    assert!(engine.posted_is_empty());
    engine.input_slots.stamp_count_reads.set(0);
    assert_eq!(
        engine.post(Event::Observed {
            record: public,
            value: b"public".to_vec(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.input_slots.stamp_count_reads.get(), 0);
}

#[test]
fn a_legacy_edit_is_classified_before_a_new_publication() {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    std::fs::write(
        &source,
        r#"routes nav
  home "/"
    editor "/editor"
component App
  state saved = "old"
  action save(value: string)
    saved = value
  view
    input type=(top(nav).name == "home" ? "password" : "text") value=saved input=save testId="editor" aria-label="Editor"
"#,
    )
    .unwrap();
    for skip_stamp in [false, true] {
        let mut engine = Captured::from_captured_app(&source, TARGET).unwrap();
        engine.install_field_policy();
        engine.open("/").unwrap();
        publish(&mut engine);
        let target = find_target(&mut engine, "editor");
        engine.posted().push_back(Event::Text {
            node: target.node,
            text: SECRET.into(),
        });
        assert_eq!(engine.open("/editor").unwrap(), "/editor");
        if skip_stamp {
            // Seed a publisher that omits checking the legacy borrow.
            let h = engine.next_scene_revision(None).unwrap().unwrap().header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        } else {
            publish(&mut engine);
        }
        let snapshot = engine.scene.snapshot();
        assert_eq!(
            snapshot.item(target.node).unwrap().node.generation,
            target.generation
        );
        assert_eq!(snapshot.row::<FieldHints>(target.node).unwrap().0.secure, 0);
        let start = engine.turns.len();
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(
            engine.state(&["saved".into()]).unwrap(),
            [format!("\"{SECRET}\"")]
        );
        assert_eq!(
            turn_cells(&engine, start)
                .iter()
                .any(|(_, surface, reply)| leaks(*surface, reply)),
            skip_stamp
        );
    }
}

#[path = "input_privacy_sequence_tests.rs"]
mod sequences;
