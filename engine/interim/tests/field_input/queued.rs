use super::*;
use exact_scene::{Observed, Phase};

#[path = "completion.rs"]
mod completion;
#[path = "field_free.rs"]
mod field_free;

const TWO_FIELDS: &str = r#"component App
  state draft = "initial"
  action edit(value: string)
    draft = value
  view
    column
      input value=draft input=edit testId="field" aria-label="Draft"
      input value=draft input=edit testId="other" aria-label="Other"
"#;

const REMOUNT: &str = r#"component App
  state draft = "initial"
  state visible = true
  state divisor = 0
  state result = 0
  action edit(value: string)
    draft = value
    result = 1 / divisor
  action toggle
    visible = !visible
  view
    column
      if visible
        input value=draft input=edit testId="field" aria-label="Draft"
      button "Toggle" press=toggle testId="toggle"
"#;

fn check_with<const ALWAYS: i8>(engine: &EngineUnderTest, target: Target, expected: bool) {
    let actual = match ALWAYS {
        -1 => engine.field_edit_queued(target),
        0 => false,
        _ => true,
    };
    assert_eq!(actual, expected, "queued edit for the displayed target");
}

fn check(engine: &EngineUnderTest, target: Target, expected: bool) {
    check_with::<-1>(engine, target, expected);
}

fn shown_field(engine: &mut EngineUnderTest) -> (Snapshot, Target) {
    let mut shown = Snapshot::default();
    publish(engine, &mut shown);
    let field = target(engine, &shown, "field");
    (shown, field)
}

fn accepted<const ALWAYS: i8>() {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine(REWRITE, publisher);
        let (mut shown, field) = shown_field(&mut engine);
        edit(&mut engine, field, "mixed");
        edit(&mut engine, field, "newer");
        check_with::<ALWAYS>(&engine, field, true);
        assert_eq!(engine.run(), Verdict::Accepted);
        let answer = engine.take_revision().unwrap().unwrap();
        check_with::<ALWAYS>(&engine, field, true);
        shown.apply(&answer).unwrap();
        assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
        let h = answer.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        check_with::<ALWAYS>(&engine, field, true);
        publish(&mut engine, &mut shown);
        check_with::<ALWAYS>(&engine, field, false);
        assert_eq!(shown.row::<Text>(field.node).unwrap().1, "newer");
    }
}

#[test]
fn accepted_edit_waits_in_the_query_until_the_revision_is_taken() {
    accepted::<-1>();
}

#[test]
#[should_panic(expected = "queued edit for the displayed target")]
fn a_constant_false_query_misses_a_queued_edit() {
    accepted::<0>();
}

#[test]
#[should_panic(expected = "queued edit for the displayed target")]
fn a_constant_true_query_keeps_a_settled_edit() {
    accepted::<1>();
}

#[test]
fn refused_edit_leaves_the_queue_without_a_revision() {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine(REMOUNT, publisher);
        let (shown, field) = shown_field(&mut engine);
        edit(&mut engine, field, "refused");
        check(&engine, field, true);
        assert_eq!(engine.run(), Verdict::CommitRefused);
        check(&engine, field, false);
        assert!(engine.take_revision().unwrap().is_none());
        assert_eq!(shown.row::<Text>(field.node).unwrap().1, "initial");
    }
}

fn after_removal(remount: bool) {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine(REMOUNT, publisher);
        let (mut shown, old) = shown_field(&mut engine);
        let toggle = target(&mut engine, &shown, "toggle");
        for _ in 0..=usize::from(remount) {
            assert_eq!(
                engine.post(Event::Press { node: toggle.node }),
                Verdict::Queued
            );
        }
        edit(&mut engine, old, "stale");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        assert!(shown.item(old.node).is_none());
        check(&engine, old, true);
        if remount {
            assert_eq!(engine.run(), Verdict::Accepted);
            let born = publish(&mut engine, &mut shown);
            let node = born
                .nodes
                .iter()
                .find(|row| row.flags & exact_scene::flag::EDITABLE != 0)
                .unwrap();
            let new = Target::new(born.header.revision, node.node, node.generation);
            assert_ne!(
                old.generation, new.generation,
                "the remount reuses an arena slot"
            );
            check(&engine, old, true);
            check(&engine, new, false);
        }
        assert_eq!(engine.run(), Verdict::Dropped);
        check(&engine, old, false);
        assert!(engine.take_revision().unwrap().is_none());
    }
}

#[test]
fn stale_edit_stays_queued_after_its_field_is_removed() {
    after_removal(false);
}

#[test]
fn a_remount_does_not_inherit_an_old_queued_edit() {
    after_removal(true);
}

#[test]
fn captured_text_names_one_field_and_its_generation() {
    let mut engine = engine(TWO_FIELDS, RECEIPTS);
    let (mut shown, field) = shown_field(&mut engine);
    let other = target(&mut engine, &shown, "other");
    edit(&mut engine, field, "one");
    check(&engine, field, true);
    check(&engine, other, false);
    check(
        &engine,
        Target::new(field.revision, field.node, field.generation + 1),
        false,
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    check(&engine, field, true);
    check(&engine, other, false);
    publish(&mut engine, &mut shown);
    check(&engine, field, false);
}

#[test]
fn clearing_raw_input_clears_the_query() {
    let mut engine = engine(REWRITE, RECEIPTS);
    let (mut shown, field) = shown_field(&mut engine);
    let raw = || Event::Text {
        node: field.node,
        text: "mixed".into(),
    };
    assert_eq!(engine.post(raw()), Verdict::Queued);
    check(&engine, field, true);
    check(
        &engine,
        Target::new(field.revision, field.node, field.generation + 1),
        false,
    );
    drop(engine.take_posted().unwrap());
    check(&engine, field, false);
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.post(raw()), Verdict::Queued);
    check(&engine, field, true);
    assert_eq!(engine.run(), Verdict::Accepted);
    check(&engine, field, true);
    publish(&mut engine, &mut shown);
    check(&engine, field, false);
    assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
}

#[test]
fn reconstruction_has_an_empty_queue() {
    let mut original = engine(REWRITE, RECEIPTS);
    let (_, old) = shown_field(&mut original);
    let prior = original.shown_identity();
    edit(&mut original, old, "pending");
    check(&original, old, true);
    drop(original);

    let mut reloaded = open_session(REWRITE, RECEIPTS, 8);
    let (_, field) = shown_field(&mut reloaded);
    reloaded.shown_identity();
    assert_eq!(
        reloaded.post_shown(
            prior,
            field.revision,
            field.generation,
            Event::Text {
                node: field.node,
                text: "old".into(),
            }
        ),
        Verdict::WrongSession
    );
    check(&reloaded, field, false);
    assert_eq!(reloaded.run(), Verdict::Idle);
}

#[test]
fn ordinary_shown_text_uses_the_recorded_generation() {
    let mut engine = engine(REWRITE, RECEIPTS);
    let (mut shown, field) = shown_field(&mut engine);
    assert_eq!(
        engine.post(Event::Shown {
            revision: field.revision,
            generation: field.generation,
            input: Box::new(Event::Text {
                node: field.node,
                text: "mixed".into()
            }),
        }),
        Verdict::Queued
    );
    check(&engine, field, true);
    assert_eq!(engine.run(), Verdict::Accepted);
    check(&engine, field, true);
    publish(&mut engine, &mut shown);
    check(&engine, field, false);
    assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
}

#[test]
fn observed_edits_wait_but_live_composition_and_cancellation_do_not() {
    for (kind, phase, edit) in [
        (Observed::Value, Phase::Completed, true),
        (Observed::Composition, Phase::Completed, true),
        (Observed::Composition, Phase::Began, false),
        (Observed::Composition, Phase::Changed, false),
        (Observed::Composition, Phase::Cancelled, false),
    ] {
        let mut engine = engine(REWRITE, RECEIPTS);
        let (mut shown, field) = shown_field(&mut engine);
        let value = b"mixed".to_vec();
        let mut record = Observation::new(
            shown.header.session,
            field.revision,
            shown.header.generation,
            field.node,
            field.generation,
            1,
            kind as u32,
            phase as u32,
        );
        record.value_count = value.len() as u32;
        assert_eq!(
            engine.post(Event::Observed { record, value }),
            Verdict::Queued
        );
        check(&engine, field, edit);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&engine, field, edit);
        if edit {
            publish(&mut engine, &mut shown);
            check(&engine, field, false);
            assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
        }
    }
}

#[test]
fn captured_composition_checks_construction_and_target() {
    for publisher in [RECEIPTS, WALK] {
        for retained in [2, 16] {
            let source = format!(
                r#"component App
  state draft = "old"
  state edits = 0
  state visible = true
  action edit(value: string)
    draft = value
    edits = edits + 1
  action hide
    visible = false
  view
    column
      if visible
        input value=draft input=edit testId="field" aria-label="Draft"
      button "Hide" press=hide testId="hide"
      for row in range({retained}) key=row
        text `${{row}}`
"#
            );
            let bytes = contract::compile(&source).unwrap().encode();
            let mut previous = open_plan(&bytes, publisher, 7);
            let (previous_shown, previous_field) = shown_field(&mut previous);
            let previous_authority = previous.shown_identity();
            let mut engine = open_plan(&bytes, publisher, 7);
            let (mut shown, field) = shown_field(&mut engine);
            let authority = engine.shown_identity();
            assert_eq!(previous_field, field);
            assert_eq!(previous_shown.header.generation, shown.header.generation);
            assert_ne!(previous_authority, authority);
            let input = |generation, field: Target, phase, interaction| Event::Observed {
                record: Observation {
                    session: 7,
                    generation,
                    revision: field.revision,
                    node: field.node,
                    node_generation: field.generation,
                    interaction,
                    kind: Observed::Composition as u32,
                    phase: phase as u32,
                    value_offset: 0,
                    value_count: 4,
                },
                value: b"land".to_vec(),
            };
            let generation = shown.header.generation;
            let before = engine.turns(0).len() as u64;
            let start = std::time::Instant::now();
            assert_eq!(
                engine.post_shown(
                    previous_authority,
                    previous_field.revision,
                    previous_field.generation,
                    input(generation, previous_field, Phase::Completed, 1),
                ),
                Verdict::StaleGeneration
            );
            assert_eq!(engine.run(), Verdict::Idle);
            assert!(engine.turns(before).is_empty());
            for (revision, node_generation) in [
                (field.revision + 1, field.generation),
                (field.revision, field.generation + 1),
            ] {
                assert_eq!(
                    engine.post_shown(
                        authority,
                        revision,
                        node_generation,
                        input(generation, field, Phase::Completed, 1),
                    ),
                    Verdict::Dropped
                );
            }
            assert_eq!(engine.run(), Verdict::Idle);

            for (case, publication_generation, verdict) in [
                (field, generation - 1, Verdict::StaleGeneration),
                (
                    Target::new(field.revision, field.node, field.generation + 1),
                    generation,
                    Verdict::Dropped,
                ),
            ] {
                queue(
                    &mut engine,
                    case,
                    input(publication_generation, case, Phase::Completed, 1),
                );
                assert_eq!(engine.run(), verdict);
                assert!(engine.turns(0).last().unwrap().writes.is_empty());
                assert!(engine.take_revision().unwrap().is_none());
            }

            let slots = ["draft".into(), "edits".into()];
            for (phase, interaction) in [
                (Phase::Began, 1),
                (Phase::Changed, 1),
                (Phase::Cancelled, 1),
                (Phase::Began, 2),
                (Phase::Completed, 2),
            ] {
                let from = engine.turns(0).len() as u64;
                queue(
                    &mut engine,
                    field,
                    input(generation, field, phase, interaction),
                );
                assert_eq!(engine.run(), Verdict::Accepted);
                let turns = engine.turns(from);
                assert_eq!(turns.len(), 1);
                if phase == Phase::Completed {
                    assert_eq!(engine.state(&slots).unwrap(), ["\"land\"", "1"]);
                    assert_eq!(turns[0].writes.len(), 2);
                } else {
                    assert_eq!(engine.state(&slots).unwrap(), ["\"old\"", "0"]);
                    assert!(turns[0].writes.is_empty());
                    assert!(engine.take_revision().unwrap().is_none());
                }
            }
            let accepted = publish(&mut engine, &mut shown);
            assert_eq!(accepted.header.revision, field.revision + 1);
            let field = target(&mut engine, &shown, "field");
            let hide = target(&mut engine, &shown, "hide");
            assert_eq!(
                engine.post(Event::Press { node: hide.node }),
                Verdict::Queued
            );
            queue(
                &mut engine,
                field,
                input(generation, field, Phase::Completed, 3),
            );
            assert_eq!(engine.run(), Verdict::Accepted);
            assert_eq!(engine.run(), Verdict::Dropped);
            assert!(engine.turns(0).last().unwrap().writes.is_empty());
            assert_eq!(engine.state(&slots).unwrap(), ["\"land\"", "1"]);
            publish(&mut engine, &mut shown);
            assert!(shown.item(field.node).is_none());
            assert!(engine.take_revision().unwrap().is_none());
            eprintln!(
                "{retained} retained rows: 1 composition write turn and 1 revision in {:?}",
                start.elapsed()
            );
        }
    }
}

#[test]
fn return_waits_for_text_and_is_not_itself_an_edit() {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = submit::engine_with_submit(submit::SOURCE, publisher);
        let (mut shown, field) = shown_field(&mut engine);
        edit(&mut engine, field, "last");
        queue(&mut engine, field, Event::Submit { target: field });
        check(&engine, field, true);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&engine, field, true);
        publish(&mut engine, &mut shown);
        check(&engine, field, false);
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        assert_eq!(submit::result(&mut engine, &shown), "Seen: last; calls: 1");
    }
}

#[test]
fn applied_edit_waits_until_the_host_can_take_its_revision() {
    for publisher in [RECEIPTS, WALK] {
        for refuse in [false, true] {
            let mut engine = engine(REWRITE, publisher);
            let mut shown = Snapshot::default();
            let held = engine.take_revision().unwrap().unwrap();
            shown.apply(&held).unwrap();
            let field = target(&mut engine, &shown, "field");
            edit(&mut engine, field, "mixed");
            check(&engine, field, true);
            assert_eq!(engine.run(), Verdict::Accepted);
            assert!(engine.take_revision().unwrap().is_none());
            assert!(shown.row::<Text>(field.node).is_none());
            check(&engine, field, true);
            let h = held.header;
            let ack = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(
                if refuse {
                    engine.refuse(ack)
                } else {
                    engine.acknowledge(ack)
                },
                Verdict::Accepted
            );
            check(&engine, field, true);
            publish(&mut engine, &mut shown);
            check(&engine, field, false);
            assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
        }
    }
}

#[test]
fn an_edit_equal_to_the_taken_value_settles_without_another_revision() {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine(REWRITE, publisher);
        let (mut shown, field) = shown_field(&mut engine);
        edit(&mut engine, field, "mixed");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        edit(&mut engine, field, "mixed");
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&engine, field, true);
        assert!(engine.take_revision().unwrap().is_none());
        check(&engine, field, false);
        assert_eq!(shown.row::<Text>(field.node).unwrap().1, "MIXED");
    }
}

#[test]
fn another_sessions_observation_never_defers_this_field() {
    let mut engine = engine(REWRITE, RECEIPTS);
    let (shown, field) = shown_field(&mut engine);
    let mut other = open_session(REWRITE, RECEIPTS, 8);
    let (foreign, other_field) = shown_field(&mut other);
    assert_eq!(field, other_field);
    let value = b"mixed".to_vec();
    let mut record = Observation::new(
        foreign.header.session,
        field.revision,
        shown.header.generation,
        field.node,
        field.generation,
        1,
        Observed::Value as u32,
        Phase::Completed as u32,
    );
    record.value_count = value.len() as u32;
    assert_eq!(
        engine.post(Event::Observed { record, value }),
        Verdict::Queued
    );
    check(&engine, field, false);
    assert_eq!(engine.run(), Verdict::WrongSession);
    check(&engine, field, false);
    assert!(engine.take_revision().unwrap().is_none());
}

#[test]
fn raw_text_for_a_retired_wire_node_does_not_edit_a_new_wire_node() {
    let source = REMOUNT.replace("state divisor = 0", "state divisor = 1");
    let mut engine = engine(&source, RECEIPTS);
    let (mut shown, old) = shown_field(&mut engine);
    let toggle = target(&mut engine, &shown, "toggle");
    for event in [
        Event::Press { node: toggle.node },
        Event::Press { node: toggle.node },
        Event::Text {
            node: old.node,
            text: "typed".into(),
        },
    ] {
        assert_eq!(engine.post(event), Verdict::Queued);
    }
    assert_eq!(engine.run(), Verdict::Accepted);
    publish(&mut engine, &mut shown);
    assert!(shown.item(old.node).is_none());
    assert_eq!(engine.run(), Verdict::Accepted);
    let born = publish(&mut engine, &mut shown);
    let field = born
        .nodes
        .iter()
        .find(|row| row.flags & exact_scene::flag::EDITABLE != 0)
        .unwrap();
    let new = Target::new(shown.header.revision, field.node, field.generation);
    assert_ne!(
        old.generation, new.generation,
        "the mount reuses the arena slot"
    );
    assert_ne!(old.node, new.node, "the wire node is fresh");
    check(&engine, old, true);
    check(&engine, new, false);
    assert_eq!(engine.run(), Verdict::CommitRefused);
    check(&engine, old, false);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(shown.row::<Text>(new.node).unwrap().1, "initial");
}
