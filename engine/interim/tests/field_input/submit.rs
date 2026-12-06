use super::*;
use exact_scene::flag::FIELDSUBMIT;

pub(super) const SOURCE: &str = r#"component App
  state draft = ""
  state sent = ""
  state calls = 0
  state disabled = false
  state present = true
  action edit(value: string)
    draft = value
  action send
    sent = draft
    draft = ""
    calls = calls + 1
  action disable
    disabled = !disabled
  action replace
    present = !present
  view
    column
      if present
        input value=draft input=edit submit=send disabled=disabled testId="field" aria-label="Draft"
      else
        input value=draft input=edit testId="field" aria-label="Draft"
      textarea value=draft input=edit testId="area" aria-label="Area"
      text `Seen: ${sent}; calls: ${calls}` testId="result"
      button "Send" press=send testId="send"
      button "Disable" press=disable testId="disable"
      button "Replace" press=replace testId="replace"
"#;

pub(super) fn engine_with_submit(
    source: &str,
    publisher: exact_engine_interim::Publish,
) -> EngineUnderTest {
    let mut engine = engine(source, publisher);
    engine.install_field_submit();
    engine
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seed {
    None,
    Unrouted,
    Reordered,
    Advertise,
    Stale,
    Repeat,
}

fn submit(engine: &mut EngineUnderTest, target: Target, seed: Seed) {
    let input = if seed == Seed::Unrouted {
        Event::Press { node: target.node }
    } else {
        Event::Submit { target }
    };
    queue(engine, target, input);
}

fn press(engine: &mut EngineUnderTest, shown: &Snapshot, id: &str) {
    let t = target(engine, shown, id);
    queue(engine, t, Event::Press { node: t.node });
}

pub(super) fn result(engine: &mut EngineUnderTest, shown: &Snapshot) -> String {
    let node = target(engine, shown, "result").node;
    shown.row::<Text>(node).unwrap().1.clone()
}

fn field_value(shown: &Snapshot, field: Target) -> &str {
    shown.row::<Text>(field.node).map_or("", |(_, value)| value)
}

fn submit_once(seed: Seed) {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine_with_submit(SOURCE, publisher);
        let mut shown = Snapshot::default();
        publish(&mut engine, &mut shown);
        let field = target(&mut engine, &shown, "field");
        edit(&mut engine, field, "hi");
        submit(&mut engine, field, seed);
        assert_eq!(engine.run(), Verdict::Accepted);
        let verdict = engine.run();
        publish(&mut engine, &mut shown);
        assert_eq!(
            result(&mut engine, &shown),
            "Seen: hi; calls: 1",
            "the authored submit ran once with the posted text"
        );
        assert_eq!(verdict, Verdict::Accepted);
        assert_eq!(field_value(&shown, field), "");
        assert_eq!(engine.walk().unwrap(), Some(shown.tables()));

        edit(&mut engine, field, "button");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        press(&mut engine, &shown, "send");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        assert_eq!(result(&mut engine, &shown), "Seen: button; calls: 2");
        assert_eq!(field_value(&shown, field), "");
    }
}

#[test]
fn native_return_runs_the_authored_submit() {
    submit_once(Seed::None);
}

#[test]
#[should_panic(expected = "the authored submit ran once with the posted text")]
fn unrouted_return_leaves_the_field_and_model_unchanged() {
    submit_once(Seed::Unrouted);
}

fn submit_flags(seed: Seed) {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine_with_submit(SOURCE, publisher);
        let mut shown = Snapshot::default();
        publish(&mut engine, &mut shown);
        let enabled = target(&mut engine, &shown, "field");
        let area = target(&mut engine, &shown, "area");
        assert!(
            shown.field_accepts_submit(enabled.node),
            "the mounted handler advertises Return"
        );
        assert!(
            !shown.field_accepts_submit(area.node),
            "a multiline field keeps Return"
        );
        press(&mut engine, &shown, "disable");
        submit(&mut engine, enabled, Seed::None);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "a field disabled by an earlier queued turn drops"
        );
        let mut disabled = engine.take_revision().unwrap().unwrap();
        if seed == Seed::Advertise {
            disabled
                .nodes
                .iter_mut()
                .find(|row| row.node == enabled.node)
                .unwrap()
                .flags |= FIELDSUBMIT;
        }
        shown.apply(&disabled).unwrap();
        let h = disabled.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        assert!(
            !shown.field_accepts_submit(enabled.node),
            "a disabled field keeps Return"
        );
        submit(&mut engine, enabled, Seed::None);
        assert_eq!(engine.run(), Verdict::Dropped);
        submit(&mut engine, area, Seed::None);
        assert_eq!(engine.run(), Verdict::Dropped);

        press(&mut engine, &shown, "replace");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        let absent = target(&mut engine, &shown, "field");
        assert!(
            !shown.field_accepts_submit(absent.node),
            "the replacement has no handler"
        );
        submit(&mut engine, absent, Seed::None);
        assert_eq!(engine.run(), Verdict::Dropped);
        assert_eq!(result(&mut engine, &shown), "Seen: ; calls: 0");
        assert!(engine.take_revision().unwrap().is_none());
    }
}

#[test]
fn multiline_field_with_a_submit_handler_still_keeps_return() {
    use exact_plan::{EventKind, Plan};
    // The compiler rejects textarea submit. Supply its handler in the plan to exercise runtime admission.
    let source = SOURCE.replace(
        "textarea value=draft input=edit",
        "textarea value=draft input=edit focus=send",
    );
    let mut plan = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
    let handlers: Vec<_> = plan
        .handlers
        .iter_mut()
        .filter(|h| h.event == EventKind::Focus)
        .collect();
    assert_eq!(handlers.len(), 1);
    for handler in handlers {
        handler.event = EventKind::Submit;
    }
    for publisher in [RECEIPTS, WALK] {
        let mut engine = open_plan(&plan.encode(), publisher, 7);
        engine.install_field_submit();
        let mut shown = Snapshot::default();
        publish(&mut engine, &mut shown);
        let area = target(&mut engine, &shown, "area");
        assert!(
            !shown.field_accepts_submit(area.node),
            "a multiline field keeps Return"
        );
        submit(&mut engine, area, Seed::None);
        assert_eq!(engine.run(), Verdict::Dropped);
        assert_eq!(result(&mut engine, &shown), "Seen: ; calls: 0");
    }
}

#[test]
fn only_enabled_single_line_fields_with_a_mounted_handler_advertise_return() {
    submit_flags(Seed::None);
}

#[test]
#[should_panic(expected = "a disabled field keeps Return")]
fn advertising_the_disabled_handler_fails_the_scene_check() {
    submit_flags(Seed::Advertise);
}

fn burst(seed: Seed) {
    for publisher in [RECEIPTS, WALK] {
        for other_fields in [6, 62] {
            let source = format!(
                "{SOURCE}      for row in range({other_fields}) key=row\n        input value=`Field ${{row}}` input=edit aria-label=\"Other field\"\n"
            );
            let mut engine = engine_with_submit(&source, publisher);
            let mut shown = Snapshot::default();
            publish(&mut engine, &mut shown);
            let field = target(&mut engine, &shown, "field");
            let before = engine.next_turn_index();
            edit(&mut engine, field, "a");
            if seed == Seed::Reordered {
                submit(&mut engine, field, Seed::None);
            }
            edit(&mut engine, field, "ab");
            if seed != Seed::Reordered {
                submit(&mut engine, field, Seed::None);
            }
            if seed == Seed::Repeat {
                submit(&mut engine, field, Seed::None);
            }
            let start = std::time::Instant::now();
            for _ in 0..3 {
                assert_eq!(engine.run(), Verdict::Accepted);
            }
            assert_eq!(engine.run(), Verdict::Idle, "a burst runs just three turns");
            publish(&mut engine, &mut shown);
            assert_eq!(
                result(&mut engine, &shown),
                "Seen: ab; calls: 1",
                "Return reads the preceding edit"
            );
            assert_eq!(field_value(&shown, field), "");
            assert_eq!(engine.next_turn_index() - before, 3);
            assert!(engine.take_revision().unwrap().is_none());
            eprintln!(
                "{} mounted inputs: three turns and one answer in {:?}",
                other_fields + 2,
                start.elapsed()
            );
        }
    }
}

#[test]
fn return_follows_both_text_events() {
    burst(Seed::None);
}

#[test]
#[should_panic(expected = "Return reads the preceding edit")]
fn reordered_return_reads_an_older_edit() {
    burst(Seed::Reordered);
}

#[test]
#[should_panic(expected = "a burst runs just three turns")]
fn repeated_return_exceeds_the_turn_bound() {
    burst(Seed::Repeat);
}

fn retired(seed: Seed) {
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine_with_submit(SOURCE, publisher);
        let mut shown = Snapshot::default();
        publish(&mut engine, &mut shown);
        let old = target(&mut engine, &shown, "field");
        press(&mut engine, &shown, "replace");
        queue(&mut engine, old, Event::Press { node: old.node });
        submit(&mut engine, old, Seed::None);
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        let before = engine.next_turn_index();
        assert_eq!(engine.run(), Verdict::Dropped, "retired press");
        assert_eq!(engine.run(), Verdict::Dropped, "retired submit");
        assert_eq!(engine.next_turn_index(), before);
        assert!(engine.take_revision().unwrap().is_none());

        press(&mut engine, &shown, "replace");
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        let live = target(&mut engine, &shown, "field");
        let stale = Target::new(live.revision, live.node, live.generation.wrapping_add(1));
        submit(
            &mut engine,
            if seed == Seed::Stale { live } else { stale },
            Seed::None,
        );
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "a wrong generation must drop"
        );
        assert!(engine.take_revision().unwrap().is_none());
    }
}

#[test]
fn retired_submit_has_the_stale_press_verdict() {
    retired(Seed::None);
}

#[test]
#[should_panic(expected = "a wrong generation must drop")]
fn replacing_the_stale_generation_dispatches_an_unwanted_submit() {
    retired(Seed::Stale);
}

fn without_submit(seed_unexpected_bit: bool) {
    let mut engine = engine_with_submit(REWRITE, RECEIPTS);
    let mut revision = publish(&mut engine, &mut Snapshot::default());
    if seed_unexpected_bit {
        let field = revision
            .nodes
            .iter_mut()
            .find(|node| node.flags & exact_scene::flag::EDITABLE != 0)
            .unwrap();
        field.flags |= FIELDSUBMIT;
    }
    let bytes = serde_json::to_vec(&revision).unwrap();
    let digest = bytes.iter().fold(0xcbf29ce484222325u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    assert_eq!(
        (bytes.len(), digest),
        (1073, 15_190_012_796_742_784_883),
        "unchanged native scene bytes"
    );
}

#[test]
fn native_field_without_submit_keeps_its_scene_bytes() {
    without_submit(false);
}

#[test]
#[should_panic(expected = "unchanged native scene bytes")]
fn an_unearned_submit_bit_changes_the_scene_bytes() {
    without_submit(true);
}

#[test]
fn commit_refusal_and_publication_abort_preserve_the_presented_field() {
    for publisher in [RECEIPTS, WALK] {
        let source = SOURCE
            .replace(
                "  state calls = 0",
                "  state calls = 0\n  state divisor = 0",
            )
            .replace("    calls = calls + 1", "    calls = calls + 1 / divisor");
        let mut refused = engine_with_submit(&source, publisher);
        let mut shown = Snapshot::default();
        publish(&mut refused, &mut shown);
        let field = target(&mut refused, &shown, "field");
        edit(&mut refused, field, "hi");
        assert_eq!(refused.run(), Verdict::Accepted);
        publish(&mut refused, &mut shown);
        submit(&mut refused, field, Seed::None);
        assert_eq!(refused.run(), Verdict::CommitRefused);
        assert_eq!(result(&mut refused, &shown), "Seen: ; calls: 0");
        assert_eq!(field_value(&shown, field), "hi");
        assert!(refused.take_revision().unwrap().is_none());

        let mut accepted = engine_with_submit(SOURCE, publisher);
        let mut shown = Snapshot::default();
        publish(&mut accepted, &mut shown);
        let field = target(&mut accepted, &shown, "field");
        edit(&mut accepted, field, "hi");
        assert_eq!(accepted.run(), Verdict::Accepted);
        publish(&mut accepted, &mut shown);
        submit(&mut accepted, field, Seed::None);
        assert_eq!(accepted.run(), Verdict::Accepted);
        let aborted = accepted.take_revision().unwrap().unwrap().header;
        assert_eq!(
            accepted.refuse(Acknowledgement::new(
                aborted.session,
                aborted.revision,
                aborted.generation
            )),
            Verdict::Accepted
        );
        assert_eq!(field_value(&shown, field), "hi");
        publish(&mut accepted, &mut shown);
        assert_eq!(result(&mut accepted, &shown), "Seen: hi; calls: 1");
        assert_eq!(field_value(&shown, field), "");
    }
}

#[test]
fn refused_mount_cannot_submit_but_a_surviving_shown_mount_can() {
    let source = SOURCE.replace(
        "input value=draft input=edit testId=\"field\"",
        "input value=draft input=edit submit=send testId=\"field\"",
    ).replace(
        "      textarea",
        "      input value=draft input=edit submit=send testId=\"survivor\" aria-label=\"Survivor\"\n      textarea",
    );
    for publisher in [RECEIPTS, WALK] {
        let mut engine = engine_with_submit(&source, publisher);
        let mut shown = Snapshot::default();
        publish(&mut engine, &mut shown);
        let survivor = target(&mut engine, &shown, "survivor");
        press(&mut engine, &shown, "replace");
        assert_eq!(engine.run(), Verdict::Accepted);
        let revision = engine.take_revision().unwrap().unwrap();
        let h = revision.header;
        let mut refused = shown.clone();
        refused.apply(&revision).unwrap();
        let field = target(&mut engine, &refused, "field");
        assert!(refused.field_accepts_submit(field.node));
        assert_eq!(
            engine.refuse(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        let before = engine.next_turn_index();
        submit(&mut engine, field, Seed::None);
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "refused mount cannot submit"
        );
        assert_eq!(engine.next_turn_index(), before);
        submit(&mut engine, survivor, Seed::None);
        assert_eq!(engine.run(), Verdict::Accepted);
        publish(&mut engine, &mut shown);
        assert_eq!(result(&mut engine, &shown), "Seen: ; calls: 1");
        assert!(shown.field_accepts_submit(field.node));
        submit(&mut engine, field, Seed::None);
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "publishing again cannot admit the refused stamp"
        );
    }
}

#[cfg(exact_canvas_draw)]
fn drawing_submit(replace_scene: bool, acknowledge_paint: bool) {
    use exact_engine_interim::{Calling, Drawing};
    let source = format!("{SOURCE}      canvas surface=rectangle(2) width=20 height=10\n");
    let bytes = contract::compile(&source).unwrap().encode();
    let core = Calling::<CapturedInputs<false, true>>::new(
        &bytes,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Interim::required_links(&bytes).unwrap(),
    )
    .unwrap();
    let mut engine = Drawing::new(core, DrawSession::new(7).advance(), &["rectangle"], 2.).unwrap();
    engine.install_field_policy();
    engine.install_field_submit();
    engine.open("/").unwrap();
    let first = engine.take_canvas_revision().unwrap().unwrap();
    let mut shown = Snapshot::default();
    shown.apply(&first.scene).unwrap();
    assert_eq!(
        engine.acknowledge_canvas(&first.acknowledgement),
        Verdict::Accepted
    );
    let draw = engine.take_draws().unwrap().pop().unwrap();
    assert_eq!(
        engine.deliver(
            &draw.capability,
            Reply::Drawn(Ok(DrawList {
                lists: vec![],
                wants_frame: false
            }))
        ),
        Verdict::Accepted
    );
    let painted = engine.take_canvas_revision().unwrap().unwrap();
    assert!(painted.scene.nodes.is_empty());
    assert!(painted.scene.header.revision > first.scene.header.revision);
    if acknowledge_paint || replace_scene {
        shown.apply(&painted.scene).unwrap();
        assert_eq!(
            engine.acknowledge_canvas(&painted.acknowledgement),
            Verdict::Accepted
        );
    }
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "field".into(),
        })
        .unwrap()
    else {
        panic!("missing field");
    };
    let t = Target::new(
        shown.header.revision,
        node,
        shown.item(node).unwrap().node.generation,
    );
    assert!(shown.field_accepts_submit(node));
    let owner = engine.shown_identity();
    if replace_scene {
        let Answered::Node(Some(toggle)) = engine
            .sync(Question::Find {
                test_id: "send".into(),
            })
            .unwrap()
        else {
            panic!("missing send button");
        };
        assert_eq!(engine.post(Event::Press { node: toggle }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let newer = engine.take_canvas_revision().unwrap().unwrap();
        assert_ne!(
            newer.scene.header.tables, 0,
            "an inner scene revision is issued"
        );
        assert_eq!(
            engine.post_shown(owner, t.revision, t.generation, Event::Submit { target: t }),
            Verdict::Queued
        );
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "replaced inner scene drops Return"
        );
        return;
    }
    assert_eq!(
        engine.post_shown(
            owner,
            t.revision,
            t.generation,
            Event::Text {
                node,
                text: "ab".into()
            }
        ),
        Verdict::Queued
    );
    assert_eq!(
        engine.post_shown(owner, t.revision, t.generation, Event::Submit { target: t }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.run(),
        Verdict::Accepted,
        "Return on the shown stamp follows text"
    );
    if !acknowledge_paint {
        shown.apply(&painted.scene).unwrap();
        assert_eq!(
            engine.acknowledge_canvas(&painted.acknowledgement),
            Verdict::Accepted
        );
    }
    let answer = engine.take_canvas_revision().unwrap().unwrap();
    shown.apply(&answer.scene).unwrap();
    assert_eq!(field_value(&shown, t), "");
    let Answered::Node(Some(result)) = engine
        .sync(Question::Find {
            test_id: "result".into(),
        })
        .unwrap()
    else {
        panic!("missing result");
    };
    assert_eq!(shown.row::<Text>(result).unwrap().1, "Seen: ab; calls: 1");
}

#[cfg(exact_canvas_draw)]
#[test]
fn drawing_publication_translates_the_captured_submit_target() {
    drawing_submit(false, true);
}

#[cfg(exact_canvas_draw)]
#[test]
fn drawing_only_flight_preserves_return_on_the_shown_stamp() {
    drawing_submit(false, false);
}

#[cfg(exact_canvas_draw)]
#[test]
fn drawing_scene_replacement_drops_return_from_the_old_mount() {
    drawing_submit(true, false);
}
