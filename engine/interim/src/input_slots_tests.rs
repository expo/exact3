use super::*;
use exact_engine_api::reply_authority::{Comparison, ReplyEpoch};

const TARGET: u64 = 7;

#[test]
#[cfg(exact_canvas_draw)]
fn canvas_input_flags_survive_a_refused_drawing_only_publication() {
    use exact_scene::flag;

    let source = r#"component App
  state hot = false
  action hover(entered: bool)
    hot = entered
  view
    column
      input readonly=true testId="owner" aria-label="Read only"
      text "Hover" hover=hover testId="hover"
      canvas surface=tile width=40 height=40
"#;
    let plan = contract::compile(source).unwrap().encode();
    let core = || {
        Calling::<CapturedInputs<false, true>>::from_plan_inputs::<false>(
            &plan,
            TARGET,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap()
    };
    let mask = flag::FIELDPOLICY | flag::FIELDREADONLY | flag::NATIVEHOVER;
    for omit in [false, true] {
        let mut engine =
            Drawing::new(core(), DrawSession::new(TARGET).advance(), &["tile"], 1.).unwrap();
        engine.install_field_policy();
        engine.install_hover_receiver();
        engine.open("/").unwrap();
        let initial = engine.take_canvas_revision().unwrap().unwrap();
        let cold = initial
            .scene
            .nodes
            .iter()
            .filter(|node| node.flags & mask != 0)
            .map(|node| (node.node, node.flags & mask))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(cold.len(), 2);
        assert!(cold.values().any(|&flags| flags == flag::NATIVEHOVER));
        assert!(cold
            .values()
            .any(|&flags| flags == flag::FIELDPOLICY | flag::FIELDREADONLY));
        assert_eq!(
            engine.acknowledge_canvas(&initial.acknowledgement),
            Verdict::Accepted
        );
        let [draw] = engine.take_draws().unwrap().try_into().ok().unwrap();
        assert_eq!(
            engine.deliver(
                &draw.capability,
                Reply::Drawn(Ok(DrawList {
                    lists: vec![],
                    wants_frame: false,
                })),
            ),
            Verdict::Accepted
        );
        let delta = engine.take_canvas_revision().unwrap().unwrap();
        assert_eq!(delta.scene.header.whole, 0);
        assert_eq!(delta.scene.header.tables, 0);
        assert_eq!(delta.drawings.len(), 1);
        assert_eq!(
            engine.refuse_canvas(&delta.acknowledgement),
            Verdict::Accepted
        );
        assert_eq!(
            engine.acknowledge_canvas(&delta.acknowledgement),
            Verdict::OutOfOrder
        );
        if omit {
            engine.input_slots = Default::default();
        }
        let repaired = engine.take_canvas_revision().unwrap().unwrap();
        assert_eq!(repaired.scene.header.whole, 1);
        let mut snapshot = exact_scene::Snapshot::default();
        snapshot.apply(&repaired.scene).unwrap();
        let rebuilt = cold
            .keys()
            .map(|&node| (node, snapshot.item(node).unwrap().node.flags & mask))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            rebuilt == cold,
            !omit,
            "recovered input flags {rebuilt:?}, cold flags {cold:?}"
        );
    }
}

fn reader_subject(retained: usize) -> (Captured, ShownIdentity, Target) {
    let bytes = contract::compile(&format!(
        r#"component App
  state count = 0
  state visible = true
  state off = false
  state inert = false
  state pointer = true
  action hearKey(value: string)
    count = count + 1
  action hearHover(entered: bool)
    count = count + 1
  action remove
    visible = false
  action disable
    off = true
  action putAside
    inert = true
  action ignorePointer
    pointer = false
  view
    column
      button "Remove" press=remove testId="remove"
      button "Disable" press=disable testId="disable"
      button "Inert" press=putAside testId="inert"
      button "Ignore pointer" press=ignorePointer testId="ignore-pointer"
      text "Hover" hover=hearHover pointer-events=(pointer ? "auto" : "none") testId="hover"
      column inert=inert
        if visible
          input type="password" keydown=hearKey hover=hearHover disabled=off testId="owner" aria-label="owner"
        input testId="unread" aria-label="unread"
      for row in range({retained}) key=row
        text `${{row}}`
"#,
    ))
    .unwrap()
    .encode();
    let mut engine = Captured::from_captured_plan::<false>(
        &bytes,
        TARGET,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.install_field_policy();
    engine.install_key_receiver();
    engine.install_hover_receiver();
    engine.open("/").unwrap();
    let shown = engine.take_revision().unwrap().unwrap();
    let h = shown.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let target = find_target(&mut engine, "owner");
    let identity = engine.shown_identity();
    (engine, identity, target)
}

fn find_target(engine: &mut Captured, id: &str) -> Target {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() }) else {
        panic!("missing {id}");
    };
    let shown = engine.scene.snapshot();
    Target::new(
        shown.header.revision,
        node,
        shown.item(node).unwrap().node.generation,
    )
}

fn fire(
    engine: &mut Captured,
    identity: ShownIdentity,
    target: Target,
    kind: NativeEvent,
) -> Verdict {
    let verdict = engine.post_shown(
        identity,
        target.revision,
        target.generation,
        Event::Native {
            target,
            kind,
            request: 0,
            value: if kind == NativeEvent::Key {
                "a\nKeyA\nfalse\nfalse".into()
            } else {
                String::new()
            },
        },
    );
    if verdict == Verdict::Queued {
        engine.run()
    } else {
        verdict
    }
}

fn change(engine: &mut Captured, id: &str) {
    let node = find_target(engine, id).node;
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
}

enum Fault {
    Session,
    Generation,
    Construction,
    Target(Seed),
}

fn refuse(kind: NativeEvent, fault: &Fault, omit: bool) -> (Verdict, usize) {
    let (mut engine, mut identity, mut target) = reader_subject(8);
    let omitted = match fault {
        Fault::Session => {
            identity.construction.session += 1;
            Some(Comparison::Session)
        }
        Fault::Generation => {
            identity.construction.generation += 1;
            Some(Comparison::Generation)
        }
        Fault::Construction => {
            identity.construction.stamp = ReplyEpoch::default().construction(TARGET).stamp;
            Some(Comparison::Stamp)
        }
        Fault::Target(seed) => {
            match seed {
                Seed::ReaderRevision => target.revision += 1,
                Seed::ReaderGeneration => target.generation += 1,
                Seed::ReaderLive => change(&mut engine, "remove"),
                Seed::ReaderDisabled => change(&mut engine, "disable"),
                Seed::ReaderInert => change(&mut engine, "inert"),
                Seed::ReaderCovered => engine
                    .runner
                    .as_mut()
                    .unwrap()
                    .kernel_mut()
                    .set_host_cover(target.node, Some(exact_kernel::HostCover::Whole))
                    .unwrap(),
                Seed::ReaderHandler => target = find_target(&mut engine, "unread"),
                _ => unreachable!("named reader comparison"),
            }
            if omit {
                engine.seed_native(*seed);
            }
            None
        }
    };
    if omit {
        engine.replies.as_mut().unwrap().omit = omitted;
    }
    let before = engine.turns(0).len();
    let verdict = fire(&mut engine, identity, target, kind);
    (verdict, engine.turns(0).len() - before)
}

#[test]
fn captured_key_and_hover_refuse_each_bad_identity_and_eligibility() {
    for kind in [
        NativeEvent::Key,
        NativeEvent::HoverEnter,
        NativeEvent::HoverLeave,
    ] {
        for (fault, expected) in [
            (Fault::Session, Verdict::WrongSession),
            (Fault::Generation, Verdict::StaleGeneration),
            (Fault::Construction, Verdict::StaleGeneration),
            (Fault::Target(Seed::ReaderRevision), Verdict::Dropped),
            (Fault::Target(Seed::ReaderGeneration), Verdict::Dropped),
            (Fault::Target(Seed::ReaderLive), Verdict::Dropped),
            (Fault::Target(Seed::ReaderDisabled), Verdict::Dropped),
            (Fault::Target(Seed::ReaderInert), Verdict::Dropped),
            (Fault::Target(Seed::ReaderCovered), Verdict::Dropped),
            (Fault::Target(Seed::ReaderHandler), Verdict::Dropped),
        ] {
            assert_eq!(refuse(kind, &fault, false), (expected, 0));
            let (verdict, turns) = refuse(kind, &fault, true);
            assert_eq!(
                turns, 1,
                "{kind:?}, {expected:?}: the seed reached dispatch ({verdict:?})"
            );
            eprintln!("{kind:?} {expected:?}: correct 0 turns, omission {turns} ({verdict:?})");
        }
    }
}

#[test]
fn queued_hover_reads_the_live_pointer_gate() {
    for rows in [8, 64] {
        for kind in [NativeEvent::HoverEnter, NativeEvent::HoverLeave] {
            for omit in [false, true] {
                let (mut engine, identity, _) = reader_subject(rows);
                let target = find_target(&mut engine, "hover");
                let button = find_target(&mut engine, "ignore-pointer");
                engine.input_slots.allow_blocked_hover = omit;
                assert_eq!(
                    engine.post(Event::Press { node: button.node }),
                    Verdict::Queued
                );
                assert_eq!(
                    engine.post_shown(
                        identity,
                        target.revision,
                        target.generation,
                        Event::Native {
                            target,
                            kind,
                            request: 0,
                            value: String::new(),
                        },
                    ),
                    Verdict::Queued
                );
                assert_eq!(engine.run(), Verdict::Accepted);
                let started = std::time::Instant::now();
                let verdict = engine.run();
                let delivered = engine.turns(2).len();
                assert_eq!(
                    (verdict, delivered),
                    if omit {
                        (Verdict::Accepted, 1)
                    } else {
                        (Verdict::Dropped, 0)
                    }
                );
                eprintln!(
                    "{rows} retained rows, {kind:?}, omit={omit}: {delivered} turns in {:?}",
                    started.elapsed()
                );
            }
        }
    }
}

#[test]
fn reader_admission_does_not_walk_retained_nodes() {
    for rows in [8, 64] {
        for kind in [
            NativeEvent::Key,
            NativeEvent::HoverEnter,
            NativeEvent::HoverLeave,
        ] {
            let accept = |seed| {
                let (mut engine, identity, target) = reader_subject(rows);
                engine.seed_native(seed);
                let started = std::time::Instant::now();
                assert_eq!(fire(&mut engine, identity, target, kind), Verdict::Accepted);
                let counts = engine.input_slots.reader_fallback;
                assert_eq!(engine.turns(0).len(), 2);
                eprintln!("{rows} retained rows, {kind:?}, {seed:?}: {counts:?} walks and temporary revisions, 1 turn, {:?}", started.elapsed());
                if counts != [0, 0] {
                    return Err(
                        "matching visits must use the retained publication without rebuilding",
                    );
                }
                Ok(())
            };
            assert_eq!(accept(Seed::None), Ok(()));
            assert_eq!(
                accept(Seed::ReaderWalk),
                Err("matching visits must use the retained publication without rebuilding")
            );
        }
    }
}

fn key(target: Target, value: String) -> Event {
    Event::Native {
        target,
        kind: NativeEvent::Key,
        request: 0,
        value,
    }
}

#[test]
fn captured_key_bounds_utf8_before_queueing() {
    let record = "é".repeat(128);
    assert_eq!(record.len(), MAX_NATIVE_KEY_BYTES);
    for (seed, expected) in [
        (Seed::None, Verdict::AppRefused),
        (Seed::KeyLength, Verdict::Queued),
    ] {
        let (mut engine, identity, target) = reader_subject(8);
        engine.seed_native(seed);
        let oversized = key(target, format!("{record}x"));
        assert_eq!(
            engine.post_shown(identity, target.revision, target.generation, oversized),
            expected,
            "257 bytes must be refused at posting unless the bound is seeded out",
        );
        if seed == Seed::KeyLength {
            continue;
        }
        assert_eq!(engine.run(), Verdict::Idle);
        assert_eq!(engine.turns(0).len(), 1);
        assert_eq!(
            engine.post_shown(
                identity,
                target.revision,
                target.generation,
                key(target, record.clone())
            ),
            Verdict::Queued,
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.turns(0).len(), 2);
    }
}

#[test]
fn key_payload_is_absent_from_turn_trace() {
    let secret = "private-chord";
    let record = |seed| {
        let (mut engine, identity, target) = reader_subject(8);
        engine.seed_native(seed);
        let input = key(target, format!("{secret}\nKeyA\nfalse\nfalse"));
        assert_eq!(
            engine.post_shown(identity, target.revision, target.generation, input),
            Verdict::Queued,
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.turns(0).len(), 2);
        engine.turns(1).pop().unwrap()
    };
    let payload_absent = |turn: &Turn| {
        matches!(
            &turn.cause,
            Cause::Event(Event::Native { kind: NativeEvent::Key, value, .. }) if value.is_empty()
        ) && !format!("{turn:?}").contains(secret)
    };
    assert!(
        payload_absent(&record(Seed::None)),
        "the recorded key retained its input"
    );
    assert!(
        !payload_absent(&record(Seed::KeyRecord)),
        "the trace check must detect a retained key"
    );
}

fn secure_record_subject() -> (Captured, ShownIdentity, Target) {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state saved = "initial"
  state doomed = 0
  state divisor = 0
  state revealed = false
  state visible = true
  action save(value: string)
    saved = value
  action reveal
    revealed = true
  action refuse
    saved = "refused"
    doomed = 1 / divisor
  action remove
    visible = false
  action reset
    saved = "reset"
  action clear
    saved = "clear"
  view
    column
      if visible
        input type=(revealed ? "text" : "password") value=saved input=save keydown=save testId="owner" aria-label="Owner"
      button "Reveal" press=reveal testId="reveal"
      button "Refuse" press=refuse testId="refuse"
      button "Remove" press=remove testId="remove"
      button "Reset" press=reset testId="reset"
      button "Clear" press=clear testId="clear"
"#,
    )
    .unwrap();
    let mut engine = Captured::from_captured_app(&source, TARGET).unwrap();
    engine.install_field_policy();
    engine.install_key_receiver();
    engine.open("/").unwrap();
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let target = find_target(&mut engine, "owner");
    let identity = engine.shown_identity();
    (engine, identity, target)
}

#[test]
fn secure_record_masks_queued_input_across_a_reveal() {
    let secret = "sample-secret";
    for (use_key, forget_shown) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut engine, identity, target) = secure_record_subject();
        let reveal = find_target(&mut engine, "reveal");
        assert_eq!(
            engine.post(Event::Press { node: reveal.node }),
            Verdict::Queued
        );
        let input = if use_key {
            key(target, format!("{secret}\nKeyA\nfalse\nfalse"))
        } else {
            Event::Text {
                node: target.node,
                text: secret.into(),
            }
        };
        assert_eq!(
            engine.post_shown(identity, target.revision, target.generation, input),
            Verdict::Queued
        );
        if forget_shown {
            engine.forget_shown_privacy();
        }
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.run(), Verdict::Accepted);
        let turn = &engine.turns(2)[0];
        assert_eq!(turn.writes[0].value == "\"•••\"", !forget_shown);
        assert_eq!(format!("{turn:?}").contains(secret), forget_shown);
    }
}

#[test]
fn secure_record_boundary_for_a_later_app_write() {
    let secret = "sample-secret";
    for use_key in [false, true] {
        let (mut engine, identity, target) = secure_record_subject();
        let input = if use_key {
            key(target, format!("{secret}\nKeyA\nfalse\nfalse"))
        } else {
            Event::Text {
                node: target.node,
                text: secret.into(),
            }
        };
        assert_eq!(
            engine.post_shown(identity, target.revision, target.generation, input),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.turns(1)[0].writes[0].value, "\"•••\"");
        let refused = find_target(&mut engine, "refuse");
        assert_eq!(
            engine.post(Event::Press { node: refused.node }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::CommitRefused);
        assert!(engine.turns(2)[0].writes.is_empty());
        change(&mut engine, "reset");
        let reset = &engine.turns(3)[0];
        assert_eq!(reset.writes[0].value, "\"reset\"");
        let old = &engine.detail(reset.index).unwrap().old;
        println!("plaintext under the capture boundary; decision pending: {old:?}");
        change(&mut engine, "clear");
        assert_eq!(engine.detail(4).unwrap().old, [Some("\"reset\"".into())]);
    }
}

#[test]
fn aborting_a_queued_secure_edit_leaves_the_next_record_public() {
    for use_key in [false, true] {
        let (mut engine, identity, target) = secure_record_subject();
        let remove = find_target(&mut engine, "remove");
        let reset = find_target(&mut engine, "reset");
        let input = if use_key {
            key(target, "sample-secret\nKeyA\nfalse\nfalse".into())
        } else {
            Event::Text {
                node: target.node,
                text: "sample-secret".into(),
            }
        };
        assert_eq!(
            engine.post(Event::Press { node: remove.node }),
            Verdict::Queued
        );
        assert_eq!(
            engine.post_shown(identity, target.revision, target.generation, input),
            Verdict::Queued
        );
        assert_eq!(
            engine.post(Event::Press { node: reset.node }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.run(), Verdict::Dropped);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.run(), Verdict::Idle);
        let turns = engine.turns(0);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[2].writes[0].value, "\"reset\"");
        assert_eq!(engine.detail(2).unwrap().old, [Some("\"initial\"".into())]);
    }
}

#[test]
fn captured_text_reaches_a_change_only_reader() {
    let bytes = contract::compile(
        r#"component App
  state value = "A"
  action finish(draft: string)
    value = draft
  view
    input value=value change=finish testId="owner" aria-label="Owner"
"#,
    )
    .unwrap()
    .encode();
    let open = || {
        let mut engine = Captured::from_captured_plan::<false>(
            &bytes,
            TARGET,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        engine.install_field_policy();
        engine.open("/").unwrap();
        let h = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        engine
    };
    let mut engine = open();
    let target = find_target(&mut engine, "owner");
    let identity = engine.shown_identity();
    let input = Event::Text {
        node: target.node,
        text: "B".into(),
    };
    assert_eq!(
        engine.post_shown(identity, target.revision, target.generation, input.clone()),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.runner.as_ref().unwrap().slot("value"),
        Some(&Value::str("B"))
    );
    assert_eq!(engine.turns(0).len(), 2);
    let mut engine = open();
    engine.shown_identity();
    assert_eq!(find_target(&mut engine, "owner"), target);
    let turns = engine.turns(0).len();
    assert_eq!(
        engine.post_shown(identity, target.revision, target.generation, input),
        Verdict::StaleGeneration
    );
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.turns(0).len(), turns);
}

#[test]
fn queued_readers_resolve_an_outlet_change_without_a_new_visit() {
    let bytes = contract::compile(
        r#"routes nav
  home "/"
    detail "/detail"
component App
  state separate = true
  state heard = 0
  action show
    nav = push(nav, "/detail")
  action cover
    separate = false
  action key(name: string)
    heard = heard + 1
  action hover(entered: bool)
    heard = heard + 1
  view
    main navigationBack="back"
      button "Show" press=show testId="show"
      button "Cover" press=cover testId="cover"
      for e in stack(nav) key=e.id
        if e.name == "home"
          column navigationKey=`${e.id}`
            input keydown=key hover=hover testId="owner" aria-label="Owner"
        else if separate
          column navigationBack="back"
            column navigationKey=`${e.id}`
              text "Detail"
        else
          column navigationKey=`${e.id}`
            text "Detail"
"#,
    )
    .unwrap()
    .encode();
    for kind in [
        NativeEvent::Key,
        NativeEvent::HoverEnter,
        NativeEvent::HoverLeave,
    ] {
        let mut engine = Captured::from_captured_plan::<false>(
            &bytes,
            TARGET,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        engine.install_key_receiver();
        engine.install_hover_receiver();
        engine.open("/").unwrap();
        let publish = |engine: &mut Captured| {
            let h = engine.take_revision().unwrap().unwrap().header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        };
        publish(&mut engine);
        change(&mut engine, "show");
        publish(&mut engine);
        let target = find_target(&mut engine, "owner");
        assert!(!engine.scene.snapshot().inert(target.node));
        let visits = engine.at.visits.clone();
        assert_eq!(visits.len(), 2);
        let cover = find_target(&mut engine, "cover");
        let owner = engine.shown_identity();
        assert_eq!(
            engine.post_shown(
                owner,
                cover.revision,
                cover.generation,
                Event::Press { node: cover.node }
            ),
            Verdict::Queued
        );
        let input = Event::Native {
            target,
            kind,
            request: 0,
            value: if kind == NativeEvent::Key {
                "a".into()
            } else {
                String::new()
            },
        };
        assert_eq!(
            engine.post_shown(owner, target.revision, target.generation, input),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.at.visits, visits);
        let kernel = engine.runner.as_ref().unwrap().kernel();
        assert_eq!(
            kernel.node(target.node).unwrap().key.generation,
            target.generation
        );
        assert!(
            !engine.scene.snapshot().inert(target.node),
            "there was no intervening publication"
        );
        let mut fresh = exact_scene::Producer::new(TARGET, 1).unwrap();
        fresh
            .publish(kernel, &engine.at.scene_facts())
            .unwrap()
            .unwrap();
        assert!(
            fresh.snapshot().inert(target.node),
            "the outlet now covers the original node"
        );
        let turns = engine.turns(0).len();
        let before = engine.input_slots.reader_fallback;
        assert_eq!(engine.run(), Verdict::Dropped, "{kind:?}");
        assert_eq!(engine.turns(0).len(), turns);
        assert_eq!(
            engine.input_slots.reader_fallback,
            [before[0] + 1, before[1] + 1],
            "the live outlet change must use one walk and one temporary revision"
        );
    }
}

#[path = "input_privacy_tests.rs"]
mod privacy;

#[test]
fn ordinary_change_draft_survives_an_unrelated_publication_in_the_record() {
    let bytes = contract::compile(
        r#"component App
  state value = "A"
  state count = 0
  action finish(draft: string)
    value = draft
  action tick
    count = count + 1
  view
    column
      input value=value change=finish testId="owner" aria-label="Owner"
      button "Tick" press=tick testId="tick"
      text `${count}`
"#,
    )
    .unwrap()
    .encode();
    let mut engine = Captured::from_captured_plan::<false>(
        &bytes,
        TARGET,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    let publish = |engine: &mut Captured| {
        let h = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        h.revision
    };
    publish(&mut engine);
    let owner = find_target(&mut engine, "owner");
    let shown = engine.shown_identity();
    change(&mut engine, "tick");
    assert!(publish(&mut engine) > owner.revision);
    assert_eq!(
        find_target(&mut engine, "owner").generation,
        owner.generation
    );
    let input = Event::Text {
        node: owner.node,
        text: "B".into(),
    };
    assert_eq!(
        engine.post_shown(shown, owner.revision, owner.generation, input.clone()),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["value".into(), "count".into()]).unwrap(),
        ["\"B\"", "1"]
    );
    let turn = &engine.turns(2)[0];
    assert_eq!(
        (&turn.cause, turn.writes[0].value.as_str()),
        (
            &Cause::Event(Event::Shown {
                revision: owner.revision,
                generation: owner.generation,
                input: Box::new(input),
            }),
            "\"B\""
        ),
        "an unrelated publication must keep the ordinary cause and write public"
    );
}

#[test]
fn field_submit_reuses_the_publication_when_visits_match() {
    for rows in [8, 64] {
        let source = format!(
            r#"component App
  state heard = 0
  action submit
    heard = heard + 1
  view
    column
      input submit=submit testId="owner" aria-label="Owner"
      for row in range({rows}) key=row
        text `${{row}}`
"#
        );
        let bytes = contract::compile(&source).unwrap().encode();
        for seed in [Seed::None, Seed::ReaderWalk] {
            let mut engine = Captured::from_captured_plan::<false>(
                &bytes,
                TARGET,
                Box::new(Fixed),
                DEFAULT_VIEWPORT,
                Links::ALL,
            )
            .unwrap();
            engine.install_field_policy();
            engine.install_field_submit();
            engine.open("/").unwrap();
            let h = engine.take_revision().unwrap().unwrap().header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
            let field = find_target(&mut engine, "owner");
            let identity = engine.shown_identity();
            engine.seed_native(seed);
            assert_eq!(
                engine.post_shown(
                    identity,
                    field.revision,
                    field.generation,
                    Event::Submit { target: field },
                ),
                Verdict::Queued
            );
            let start = std::time::Instant::now();
            assert_eq!(engine.run(), Verdict::Accepted);
            let elapsed = start.elapsed();
            assert_eq!(engine.turns(0).len(), 2, "one accepted input turn");
            assert_eq!(engine.state(&["heard".into()]).unwrap(), ["1"]);
            let counts = engine.input_slots.reader_fallback;
            let accepted = (counts == [0, 0])
                .then_some(())
                .ok_or("matching visits use the retained publication");
            assert_eq!(
                accepted,
                if seed == Seed::None {
                    Ok(())
                } else {
                    assert_eq!(counts, [1, 1]);
                    Err("matching visits use the retained publication")
                }
            );
            eprintln!("{rows} retained rows, {seed:?}: {counts:?} walks and temporary revisions, one turn in {elapsed:?}");
        }
    }
}

#[test]
#[ignore = "trusted Text has no mount generation when the same wire id is reissued"]
fn raw_text_dispatch_does_not_reach_a_reused_wire_id() {
    use exact_kernel::{NodeType, Op};
    let bytes = contract::compile(
        r#"component App
  state draft = "initial"
  action edit(value: string)
    draft = value
  view
    column
      input value=draft input=edit testId="owner" aria-label="Owner"
"#,
    )
    .unwrap()
    .encode();
    let mut engine = Captured::from_captured_plan::<false>(
        &bytes,
        TARGET,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let old = find_target(&mut engine, "owner");
    assert_eq!(
        engine.post(Event::Text {
            node: old.node,
            text: "typed".into()
        }),
        Verdict::Queued
    );
    let kernel = engine.runner.as_mut().unwrap().kernel_mut();
    let parent = kernel.node(old.node).unwrap().parent.unwrap();
    kernel
        .apply(
            1,
            100,
            &[
                Op::DestroyView { id: old.node },
                Op::CreateView {
                    id: old.node,
                    node_type: NodeType::TextInput,
                },
                Op::SetChildren {
                    id: parent,
                    children: vec![old.node],
                },
            ],
        )
        .unwrap();
    let new = Target::new(
        old.revision,
        old.node,
        kernel.node(old.node).unwrap().key.generation,
    );
    assert_ne!(new.generation, old.generation);
    assert!(!engine.field_edit_queued(old));
    assert!(engine.field_edit_queued(new));
    let verdict = engine.run();
    assert_eq!(
        (verdict, engine.state(&["draft".into()]).unwrap()),
        (Verdict::Dropped, vec!["\"initial\"".to_owned()]),
        "raw Text must leave the replacement's value alone"
    );
}

#[cfg(debug_assertions)]
#[test]
fn routed_native_readers_keep_the_ancestry_read_bound() {
    let mut readings = None;
    for rows in [8, 512] {
        let source = format!(
            r#"routes nav
  home "/"
  sheet "/sheet"
component App
  state heard = 0
  action show
    nav = push(nav, "/sheet")
  action key(value: string)
    heard = heard + 1
  action hover(entered: bool)
    heard = heard + 1
  action submit
    heard = heard + 1
  view
    main navigationBack="back"
      button "Show" press=show testId="show"
      for entry in stack(nav) key=entry.id
        if entry.name == "home"
          column navigationKey=`${{entry.id}}`
            for row in range({rows}) key=row
              text `${{row}}`
        else
          column navigationBack="back"
            column navigationKey=`${{entry.id}}` navigationPresentation="modal"
              input keydown=key hover=hover submit=submit testId="owner" aria-label="Owner"
"#,
        );
        let mut engine = Captured::from_captured_plan::<false>(
            &contract::compile(&source).unwrap().encode(),
            TARGET,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        engine.install_field_policy();
        engine.install_key_receiver();
        engine.install_hover_receiver();
        engine.install_field_submit();
        engine.open("/").unwrap();
        let Ok(Answered::Node(Some(show))) = engine.sync(Question::Find {
            test_id: "show".into(),
        }) else {
            panic!("missing sheet driver")
        };
        assert_eq!(engine.post(Event::Press { node: show }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let h = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        assert_eq!(engine.at.visits.len(), 2);
        let target = find_target(&mut engine, "owner");
        let identity = engine.shown_identity();
        let native = |kind, value: &str| Event::Native {
            target,
            kind,
            request: 0,
            value: value.into(),
        };
        let mut run = |label, event, seed| {
            engine.seed_native(seed);
            engine.input_slots.live_reads.set([0; 3]);
            let start = std::time::Instant::now();
            assert_eq!(
                engine.post_shown(identity, target.revision, target.generation, event),
                Verdict::Queued
            );
            assert_eq!(engine.run(), Verdict::Accepted);
            assert_eq!(engine.input_slots.reader_fallback, [0, 0]);
            let reads = engine.input_slots.live_reads.get()[0];
            eprintln!(
                "{rows} rows {label}: {reads} live target reads in {:?}",
                start.elapsed()
            );
            reads
        };
        let counts = [
            run("key", native(NativeEvent::Key, "a"), Seed::None),
            run("hover", native(NativeEvent::HoverEnter, ""), Seed::None),
            run("Return", Event::Submit { target }, Seed::None),
        ];
        assert_eq!(*readings.get_or_insert(counts), counts);
        // Four records on the target-to-root path, with two lookups each plus three parent reads.
        assert_eq!(counts, [14, 15, 14]);
        let seeded = run(
            "coverage seed",
            native(NativeEvent::Key, "a"),
            Seed::RebuildReaderCoverage,
        );
        assert!(
            seeded > counts[0],
            "{seeded} must exceed the key's ancestry bound"
        );
        assert_eq!(engine.state(&["heard".into()]).unwrap(), ["4"]);
    }
}
