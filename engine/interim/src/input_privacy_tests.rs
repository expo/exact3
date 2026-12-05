use super::*;

use exact_scene::{Observed, Phase};

const SECRET: &str = "q7Z";

#[derive(Clone, Copy, Debug)]
enum Input {
    Text,
    RawText,
    RefusedText,
    EqualAssignment,
    LateMap,
    Observation(Observed, Phase),
    StaleObservation,
    DroppedObservation,
    Key,
    #[cfg(exact_canvas_draw)]
    CanvasInputOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timing {
    Secure,
    RevealQueued,
    RevealPublished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Cause,
    Old,
    New,
    Refusal,
}

fn subject(input: Input, rows: usize) -> (Captured, ShownIdentity, Target) {
    subject_with_field_policy(input, rows, true)
}

fn subject_with_field_policy(
    input: Input,
    rows: usize,
    field_policy: bool,
) -> (Captured, ShownIdentity, Target) {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    let initial = if matches!(input, Input::EqualAssignment) {
        SECRET
    } else {
        "initial"
    };
    let refused = if matches!(input, Input::RefusedText) {
        "    divided = 1 / divisor\n"
    } else {
        ""
    };
    std::fs::write(
        &source,
        format!(
            r#"component App
  state saved = "{initial}"
  state revealed = false
  state divided = 0
  state divisor = 0
  action save(value: string)
    saved = value
{refused}  action reveal
    revealed = true
  view
    column
      input type=(revealed ? "text" : "password") value=saved input=save keydown=save testId="editor" aria-label="Editor"
      button "Reveal" press=reveal testId="reveal"
      for row in range({rows}) key=row
        text `${{row}}`
"#,
        ),
    )
    .unwrap();
    let mut engine = Captured::from_captured_app(&source, TARGET).unwrap();
    if field_policy {
        engine.install_field_policy();
    }
    engine.install_key_receiver();
    engine.open("/").unwrap();
    publish(&mut engine);
    let editor = find_target(&mut engine, "editor");
    let shown = engine.shown_identity();
    (engine, shown, editor)
}

fn publish(engine: &mut Captured) {
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
}

#[test]
fn seeded_composition_without_the_construction_stamp_runs_the_old_handler() {
    use exact_engine_api::reply_authority::Comparison;

    let (mut engine, mut identity, field) = subject(Input::Text, 0);
    let (_, foreign, _) = subject(Input::Text, 0);
    identity.construction.stamp = foreign.construction.stamp;
    let h = engine.scene.snapshot().header;
    let mut record = Observation::new(
        h.session,
        field.revision,
        h.generation,
        field.node,
        field.generation,
        1,
        Observed::Composition as u32,
        Phase::Completed as u32,
    );
    record.value_count = 4;
    let post = |engine: &mut Captured| {
        engine.post_shown(
            identity,
            field.revision,
            field.generation,
            ShownInput::observation(record, b"late".to_vec(), true),
        )
    };
    let slots = ["saved".into()];
    assert_eq!(post(&mut engine), Verdict::StaleGeneration);
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.state(&slots).unwrap(), ["\"initial\""]);

    engine.replies.as_deref_mut().unwrap().omit = Some(Comparison::Stamp);
    assert_eq!(post(&mut engine), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.state(&slots).unwrap(), ["\"late\""]);
    let turn = engine.turns(0).pop().unwrap();
    assert!(!serde_json::to_string(&turn).unwrap().contains("late"));
}

fn sample(input: Input, timing: Timing, forget_privacy: bool) -> Vec<(u64, Surface, String)> {
    #[cfg(exact_canvas_draw)]
    if matches!(input, Input::CanvasInputOnly) {
        return canvas_input_only(timing);
    }

    let (mut engine, shown, editor) = subject(input, 0);
    let session = engine.scene.session();
    if matches!(input, Input::LateMap) {
        engine.map = None;
    }
    let start = engine.turns(0).len();
    let text = Event::Text {
        node: editor.node,
        text: SECRET.into(),
    };
    if timing != Timing::Secure {
        let node = find_target(&mut engine, "reveal").node;
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    }
    let observed = |kind: exact_scene::Observed, phase: exact_scene::Phase| {
        let mut record = Observation::new(
            session,
            editor.revision,
            if matches!(input, Input::StaleObservation) {
                2
            } else {
                1
            },
            editor.node,
            editor.generation,
            0,
            kind as u32,
            phase as u32,
        );
        record.value_count =
            SECRET.len() as u32 + u32::from(matches!(input, Input::DroppedObservation));
        Event::Observed {
            record,
            value: SECRET.as_bytes().to_vec(),
        }
    };
    let queued = match input {
        Input::Observation(kind, phase) => engine.post(observed(kind, phase)),
        Input::StaleObservation | Input::DroppedObservation => {
            engine.post(observed(Observed::Value, Phase::Completed))
        }
        Input::RawText => engine.post(text),
        Input::Text => engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            ShownInput::text(editor.node, SECRET.into(), false),
        ),
        #[cfg(exact_canvas_draw)]
        Input::CanvasInputOnly => unreachable!("the Canvas product uses the ordinary queue"),
        Input::Key => engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            key(editor, format!("{SECRET}\nKeyA\nfalse\nfalse")),
        ),
        _ => engine.post_shown(shown, editor.revision, editor.generation, text),
    };
    assert_eq!(queued, Verdict::Queued, "{input:?}");
    let carried = engine.take_posted().unwrap();
    assert!(engine.restore_posted(carried).is_ok());
    if forget_privacy {
        engine.forget_shown_privacy();
    }

    if timing != Timing::Secure {
        assert_eq!(engine.run(), Verdict::Accepted, "{input:?} reveal");
    }
    if timing == Timing::RevealPublished {
        publish(&mut engine);
    }
    let expected_verdict = match input {
        Input::RefusedText => Verdict::CommitRefused,
        Input::StaleObservation => Verdict::StaleGeneration,
        Input::DroppedObservation => Verdict::Dropped,
        Input::Observation(..) if timing == Timing::RevealPublished => Verdict::Dropped,
        _ => Verdict::Accepted,
    };
    assert_eq!(engine.run(), expected_verdict, "{input:?}/{timing:?}");
    let saved = engine.state(&["saved".into()]).unwrap();
    let writes_value = match input {
        Input::Observation(Observed::Value, phase) => match phase {
            Phase::Began | Phase::Changed | Phase::Completed => true,
            Phase::Cancelled => false,
        },
        Input::Observation(Observed::Composition, phase) => match phase {
            Phase::Completed => true,
            Phase::Began | Phase::Changed | Phase::Cancelled => false,
        },
        Input::Observation(Observed::Focus | Observed::Navigation | Observed::Scroll, _) => {
            unreachable!("these observations carry no field text")
        }
        #[cfg(exact_canvas_images)]
        Input::Observation(Observed::NaturalSize, _) => {
            unreachable!("natural sizes carry no field text")
        }
        _ => true,
    };
    let expected = if writes_value && expected_verdict == Verdict::Accepted {
        SECRET
    } else {
        "initial"
    };
    assert_eq!(saved, [format!("\"{expected}\"")], "{input:?}/{timing:?}");
    turn_cells(&engine, start)
}

fn turn_cells<S: Answering>(engine: &Interim<S>, start: usize) -> Vec<(u64, Surface, String)> {
    assert!((start as u64) < engine.next_turn_index());
    engine
        .posted_turns(start as u64)
        .iter()
        .flat_map(|turn| {
            let detail = engine.detail(turn.index);
            [
                (
                    turn.index,
                    Surface::Cause,
                    match &turn.cause {
                        Cause::Event(event) => serde_json::to_string(event).unwrap(),
                        Cause::Open(_)
                        | Cause::Deliver(_)
                        | Cause::Edit(_)
                        | Cause::ClockFired(_) => String::new(),
                    },
                ),
                (
                    turn.index,
                    Surface::Old,
                    serde_json::to_string(&detail.map(|d| &d.old)).unwrap(),
                ),
                (
                    turn.index,
                    Surface::New,
                    serde_json::to_string(&turn.writes).unwrap(),
                ),
                (
                    turn.index,
                    Surface::Refusal,
                    serde_json::to_string(&detail.and_then(|d| d.refusal.as_ref())).unwrap(),
                ),
            ]
        })
        .collect()
}

fn leaks(surface: Surface, reply: &str) -> bool {
    fn has_pair(bytes: &[u8]) -> bool {
        bytes
            .windows(2)
            .any(|pair| SECRET.as_bytes().windows(2).any(|sample| sample == pair))
    }

    fn observation_bytes(event: &Event) -> &[u8] {
        match event {
            Event::Observed { value, .. } => value,
            Event::Shown { input, .. } => observation_bytes(input),
            _ => &[],
        }
    }

    has_pair(reply.as_bytes())
        || (surface == Surface::Cause
            && serde_json::from_str::<Event>(reply)
                .is_ok_and(|event| has_pair(observation_bytes(&event))))
}

#[test]
fn secure_value_privacy_matrix() {
    let mut failures = Vec::new();
    let mut cells = 0;
    let mut rows = 0;
    let observations = Observed::SPELLINGS
        .split_whitespace()
        .map(|name| Observed::named(name).expect("generated observation spelling"))
        .filter(|kind| match kind {
            Observed::Value | Observed::Composition => true,
            Observed::Focus | Observed::Navigation | Observed::Scroll => false,
            #[cfg(exact_canvas_images)]
            Observed::NaturalSize => false,
        })
        .flat_map(|kind| {
            Phase::SPELLINGS.split_whitespace().map(move |name| {
                Input::Observation(kind, Phase::named(name).expect("generated phase spelling"))
            })
        });
    for input in [
        Input::Text,
        Input::RawText,
        Input::RefusedText,
        Input::EqualAssignment,
        Input::LateMap,
        Input::StaleObservation,
        Input::DroppedObservation,
        Input::Key,
        #[cfg(exact_canvas_draw)]
        Input::CanvasInputOnly,
    ]
    .into_iter()
    .chain(observations)
    {
        for timing in [
            Timing::Secure,
            Timing::RevealQueued,
            Timing::RevealPublished,
        ] {
            rows += 1;
            for (turn, surface, reply) in sample(input, timing, false) {
                let cell = format!("{input:?}/{timing:?}/{turn}/{surface:?}");
                let leaked = leaks(surface, &reply);
                println!("{cell} {}", if leaked { "LEAK" } else { "clear" });
                cells += 1;
                if leaked {
                    failures.push(cell);
                }
            }
        }
    }
    for &input in held::REPORTS {
        rows += 1;
        for (turn, surface, reply) in held::run(input, held::Mutation::None, 0, true) {
            cells += 1;
            if leaks(surface, &reply) {
                failures.push(format!("{input:?}/{turn}/{surface:?}"));
            }
        }
    }
    println!(
        "{rows} rows, {}/{} engine capture cells leak",
        failures.len(),
        cells
    );
    assert!(
        failures.is_empty(),
        "{}/{} cells leak: {}",
        failures.len(),
        cells,
        failures.join(", ")
    );
    for rows in [8, 64] {
        for field_policy in [false, true] {
            stale_node_observation(Seed::None, rows, field_policy);
        }
    }
    secure_key_receiver(Seed::None);
}

#[test]
fn privacy_matrix_recognizes_text_and_observation_seeds() {
    for pair in SECRET.as_bytes().windows(2) {
        let text = serde_json::to_string(std::str::from_utf8(pair).unwrap()).unwrap();
        for surface in [Surface::Cause, Surface::Old, Surface::New, Surface::Refusal] {
            assert!(!leaks(surface, "\"•••\""));
            assert!(leaks(surface, &text), "{surface:?}");
        }
        let record = Observation::new(
            1,
            1,
            1,
            1,
            1,
            1,
            Observed::Value as u32,
            Phase::Completed as u32,
        );
        let cause = serde_json::to_string(&Event::Observed {
            record,
            value: pair.into(),
        })
        .unwrap();
        assert!(leaks(Surface::Cause, &cause));
    }
}

#[test]
fn deferred_secure_change_posted_after_reveal_keeps_text_out_of_the_turn() {
    deferred_secure_change(false);
}

#[test]
#[should_panic(expected = "accepted deferred edit exposed [Cause, New]")]
fn seeded_queue_without_capture_privacy_exposes_deferred_text() {
    deferred_secure_change(true);
}

fn deferred_secure_change(forget_privacy: bool) {
    let plan = contract::compile(r#"component App
  state saved = ""
  state revealed = false
  action finish(value: string)
    saved = value
  action reveal
    revealed = true
  view
    column
      input type=(revealed ? "text" : "password") value=saved change=finish testId="editor" aria-label="Editor"
      button "Reveal" press=reveal testId="reveal"
"#).unwrap().encode();
    let mut engine = Captured::from_captured_plan::<false>(
        &plan,
        TARGET,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    publish(&mut engine);
    let editor = find_target(&mut engine, "editor");
    let identity = engine.shown_identity();
    assert!(engine
        .scene
        .snapshot()
        .row::<exact_scene::FieldHints>(editor.node)
        .is_some_and(|(hint, _)| hint.secure != 0));
    let reveal = find_target(&mut engine, "reveal");
    assert_eq!(
        engine.post_shown(
            identity,
            reveal.revision,
            reveal.generation,
            Event::Press { node: reveal.node }
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    publish(&mut engine);
    let current = find_target(&mut engine, "editor");
    assert!(current.revision > editor.revision);
    assert_eq!(current.generation, editor.generation);
    assert!(engine
        .scene
        .snapshot()
        .row::<exact_scene::FieldHints>(editor.node)
        .is_some_and(|(hint, _)| hint.secure == 0));
    let start = engine.turns(0).len();
    assert_eq!(
        engine.post_shown(
            identity,
            editor.revision,
            editor.generation + 1,
            ShownInput::text(editor.node, SECRET.into(), true),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Dropped);
    assert_eq!(engine.turns(0).len(), start);
    assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"\""]);
    let edit = ShownInput::text(editor.node, SECRET.into(), true);
    let reads = engine.input_slots.capture_reads;
    assert_eq!(
        engine.post_shown(identity, editor.revision, editor.generation, edit),
        Verdict::Queued
    );
    assert_eq!(engine.input_slots.capture_reads, reads);
    let carried = engine.take_posted().unwrap();
    assert!(engine.restore_posted(carried).is_ok());
    if forget_privacy {
        engine.forget_shown_privacy();
    }
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
    assert!(
        engine
            .detail(engine.turns(0).last().unwrap().index)
            .is_none(),
        "exercise the turn without a source map"
    );
    let exposed: Vec<_> = turn_cells(&engine, start)
        .into_iter()
        .filter_map(|(_, surface, json)| leaks(surface, &json).then_some(surface))
        .collect();
    assert!(
        exposed.is_empty(),
        "accepted deferred edit exposed {exposed:?}"
    );
    assert_eq!(
        engine.post_shown(
            identity,
            current.revision,
            current.generation,
            ShownInput::text(current.node, "public edit".into(), false),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let turn = engine.turns(0).pop().unwrap();
    assert!(serde_json::to_string(&turn.cause)
        .unwrap()
        .contains("public edit"));
    assert_eq!(turn.writes[0].value, "\"public edit\"");
}

#[test]
#[ignore = "covered by the hourly native privacy matrix"]
fn stale_node_generation_keeps_observation_bytes_out_of_the_cause() {
    stale_node_observation(Seed::None, 0, true);
}

#[test]
#[should_panic(expected = "dropped observation exposed [(Value, Cause), (Composition, Cause)]")]
fn seeded_live_type_only_exposes_stale_field_observations() {
    stale_node_observation(Seed::LiveObservationOnly, 0, true);
}

fn stale_node_observation(seed: Seed, rows: usize, field_policy: bool) {
    let mut exposed = Vec::new();
    let mut causes = Vec::new();
    for kind in [Observed::Value, Observed::Composition] {
        let (mut engine, _, editor) =
            subject_with_field_policy(Input::StaleObservation, rows, field_policy);
        engine.seed_native(seed);
        let start = engine.turns(0).len();
        let mut record = Observation::new(
            engine.scene.session(),
            editor.revision,
            1,
            editor.node,
            editor.generation + 1,
            0,
            kind as u32,
            Phase::Completed as u32,
        );
        record.value_count = SECRET.len() as u32;
        let started = std::time::Instant::now();
        assert_eq!(
            engine.post(Event::Observed {
                record,
                value: SECRET.as_bytes().to_vec(),
            }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped, "{kind:?}");
        let counts = engine.input_slots.capture_reads;
        eprintln!(
            "{rows} retained rows, {kind:?}, field policy {field_policy}: node, hint and live mount reads {counts:?}, {:?}",
            started.elapsed()
        );
        assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"initial\""]);
        for (_, surface, cell) in turn_cells(&engine, start) {
            if leaks(surface, &cell) {
                exposed.push((kind, surface));
            }
        }
        causes.push((kind, engine.turns(0).pop().unwrap().cause, counts));
    }
    assert!(
        exposed.is_empty(),
        "dropped observation exposed {exposed:?}"
    );
    for (kind, cause, counts) in causes {
        assert_eq!(counts, [2, 0, 0]);
        let Cause::Event(Event::Observed { record, value }) = cause else {
            panic!("a dropped observation still records its kind");
        };
        assert_eq!(record.kind, kind as u32);
        assert_eq!((record.value_offset, record.value_count), (0, 0));
        assert!(value.is_empty());
    }
}

#[test]
#[ignore = "covered by the hourly native privacy matrix"]
fn key_receiver_alone_keeps_secure_writes_out_of_the_record() {
    secure_key_receiver(Seed::None);
}

#[test]
#[should_panic(expected = "key-only selection exposed [New]")]
fn seeded_text_only_privacy_exposes_secure_key_writes() {
    secure_key_receiver(Seed::TextOnlyPrivacy);
}

fn secure_key_receiver(seed: Seed) {
    let (mut engine, shown, editor) = subject_with_field_policy(Input::Key, 0, false);
    engine.seed_native(seed);
    let start = engine.turns(0).len();
    assert_eq!(
        engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            key(editor, format!("{SECRET}\nKeyA\nfalse\nfalse")),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
    let exposed: Vec<_> = turn_cells(&engine, start)
        .into_iter()
        .filter_map(|(_, surface, cell)| leaks(surface, &cell).then_some(surface))
        .collect();
    assert!(exposed.is_empty(), "key-only selection exposed {exposed:?}");
}

#[test]
#[ignore = "awaited: installing the development map after earlier turns preserves the global detail index"]
fn late_development_map_indexes_details_by_the_recorded_turn() {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state count = 0
  action increment
    count = count + 1
  view
    button "Increment" press=increment testId="increment"
"#,
    )
    .unwrap();
    let (plan, map) = contract::compile_path_mapped(&source).unwrap();
    let plan = plan.encode();
    let sites = map.development_table(&plan, app.path()).unwrap();
    let mut engine = Captured::from_captured_plan::<false>(
        &plan,
        TARGET,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.open("/").unwrap();
    publish(&mut engine);
    let node = find_target(&mut engine, "increment").node;
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let unmapped = engine.turns(0).last().unwrap().index;
    assert!(engine.detail(unmapped).is_none());
    engine.development_sites(&sites).unwrap();
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let turns = engine.turns(0);
    let mapped = turns.last().unwrap();
    assert_eq!(mapped.index, unmapped + 1);
    assert!(mapped.writes[0].source.is_some(), "map is installed");
    assert_eq!(
        engine
            .detail(mapped.index)
            .and_then(|detail| detail.handler.as_deref()),
        Some("increment"),
        "turn {} has a development map",
        mapped.index
    );
    assert!(
        engine.detail(unmapped).is_none(),
        "turn {unmapped} preceded the map"
    );
}

#[cfg(exact_canvas_draw)]
fn canvas_input_only(timing: Timing) -> Vec<(u64, Surface, String)> {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(
        &path,
        r#"component App
  state saved = "initial"
  state revealed = false
  action save(value: string)
    saved = value
  action reveal
    revealed = true
  view
    column
      canvas surface=tile width=40 height=40
      input type=(revealed ? "text" : "password") value=saved input=save testId="editor" aria-label="Editor"
      button "Reveal" press=reveal testId="reveal"
"#,
    )
    .unwrap();
    let compiled = build::Compiled::new(&path).unwrap();
    let core = Calling::<Declared>(Interim::compiled_with_source(&compiled, TARGET).unwrap());
    let mut engine = Drawing::new(core, DrawSession::new(TARGET).advance(), &["tile"], 1.).unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    let revision = engine.take_canvas_revision().unwrap().unwrap();
    assert_eq!(
        engine.acknowledge_canvas(&revision.acknowledgement),
        Verdict::Accepted
    );
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&revision.scene).unwrap();
    let target = |engine: &mut Drawing<Declared>, id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("missing {id}");
        };
        Target::new(
            snapshot.header.revision,
            node,
            snapshot.item(node).unwrap().node.generation,
        )
    };
    let editor = target(&mut engine, "editor");
    let reveal = target(&mut engine, "reveal").node;
    if timing != Timing::Secure {
        assert_eq!(engine.post(Event::Press { node: reveal }), Verdict::Queued);
    }
    assert_eq!(
        engine.post(Event::Shown {
            revision: editor.revision,
            generation: editor.generation,
            input: Box::new(Event::Text {
                node: editor.node,
                text: SECRET.into()
            }),
        }),
        Verdict::Queued
    );
    if timing != Timing::Secure {
        assert_eq!(engine.run(), Verdict::Accepted);
    }
    if timing == Timing::RevealPublished {
        let revealed = engine.take_canvas_revision().unwrap().unwrap();
        assert_eq!(
            engine.acknowledge_canvas(&revealed.acknowledgement),
            Verdict::Accepted
        );
    }
    let (verdict, value) = if timing == Timing::RevealPublished {
        (Verdict::Dropped, "initial")
    } else {
        (Verdict::Accepted, SECRET)
    };
    assert_eq!(engine.run(), verdict);
    assert_eq!(
        engine.runner.as_ref().unwrap().slot("saved"),
        Some(&Value::str(value))
    );
    turn_cells(&engine, 1)
}

#[test]
fn privacy_matrix_detects_a_lost_capture_bit() {
    let observed = |forget| {
        sample(Input::Text, Timing::RevealQueued, forget)
            .into_iter()
            .filter_map(|(_, surface, reply)| {
                ([Surface::Cause, Surface::New].contains(&surface) && leaks(surface, &reply))
                    .then_some(surface)
            })
            .collect::<Vec<_>>()
    };
    assert!(observed(false).is_empty());
    assert_eq!(observed(true), [Surface::Cause, Surface::New]);
}

#[test]
fn captured_field_reads_one_node_and_one_hint() {
    for rows in [8, 64] {
        for input in [Input::Text, Input::Key] {
            for seed in [Seed::None, Seed::CaptureAgain] {
                let (mut engine, shown, field) =
                    subject_with_field_policy(input, rows, matches!(input, Input::Text));
                engine.seed_native(seed);
                let event = match input {
                    Input::Key => key(field, format!("{SECRET}\nKeyA\nfalse\nfalse")),
                    _ => Event::Text {
                        node: field.node,
                        text: SECRET.into(),
                    },
                };
                let start = std::time::Instant::now();
                assert_eq!(
                    engine.post_shown(shown, field.revision, field.generation, event),
                    Verdict::Queued
                );
                assert_eq!(engine.run(), Verdict::Accepted);
                let counts = engine.input_slots.capture_reads;
                eprintln!(
                    "{rows} retained rows, {input:?}, {seed:?}: node, hint and live mount reads {counts:?}, {:?}",
                    start.elapsed()
                );
                assert_eq!(counts == [1, 1, 0], seed == Seed::None);
            }
        }
    }
}

#[test]
fn legacy_posted_refuses_a_secure_edit_without_changing_it() {
    for (captured, forget) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut engine, shown, target) = subject(Input::Text, 0);
        let event = Event::Text {
            node: target.node,
            text: SECRET.into(),
        };
        let posted = if captured {
            engine.post_shown(shown, target.revision, target.generation, event)
        } else {
            engine.post(event)
        };
        assert_eq!(posted, Verdict::Queued);
        if forget {
            engine.forget_shown_privacy();
        }
        let carried = engine.take_posted().unwrap();
        assert_eq!(carried.len(), 1);
        assert!(carried.posted_field_edit(target));
        assert!(!carried.posted_field_edit(Target::new(
            target.revision,
            target.node + 1,
            target.generation
        )));
        assert!(engine.restore_posted(carried).is_ok());
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.posted().len()));
        assert_eq!(
            read.is_err(),
            captured || !forget,
            "the legacy queue cannot expose a captured or secure edit"
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let turn = serde_json::to_string(&engine.turns(1)).unwrap();
        assert!(!turn.contains(SECRET));
        assert_eq!(
            engine.state(&["saved".into()]).unwrap(),
            [format!("\"{SECRET}\"")]
        );
    }
}

#[test]
fn legacy_accessor_refuses_replacing_a_captured_press_with_password_text() {
    let (mut engine, shown, target) = subject(Input::Text, 0);
    let button = find_target(&mut engine, "reveal");
    assert_eq!(
        engine.post_shown(
            shown,
            button.revision,
            button.generation,
            Event::Press { node: button.node }
        ),
        Verdict::Queued
    );
    let borrow = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        engine.posted()[0] = Event::Shown {
            revision: target.revision,
            generation: target.generation,
            input: Box::new(Event::Text {
                node: target.node,
                text: SECRET.into(),
            }),
        };
    }));
    assert!(borrow.is_err());
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into(), "revealed".into()]).unwrap(),
        ["\"initial\"", "true"]
    );
}

#[test]
fn transfer_across_field_policy_installation_preserves_a_secure_edit() {
    let app = tempfile::tempdir().unwrap();
    let source = app.path().join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state saved = "initial"
  action save(value: string)
    saved = value
  action press
    saved = "pressed"
  view
    column
      input type="password" value=saved input=save keydown=save testId="editor" aria-label="Editor"
      button "Press" press=press testId="press"
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&source, TARGET).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(press)) = engine
        .sync(Question::Find {
            test_id: "press".into(),
        })
        .unwrap()
    else {
        panic!("button is mounted");
    };
    assert_eq!(engine.post(Event::Press { node: press }), Verdict::Queued);
    let carried = engine.take_posted().unwrap();
    assert!(carried.stamps.entries.is_empty());
    engine.install_field_policy();
    let revision = engine.take_revision().unwrap().unwrap();
    let header = revision.header;
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "editor".into(),
        })
        .unwrap()
    else {
        panic!("password field is mounted");
    };
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
    assert_eq!(
        engine.post(Event::Text {
            node,
            text: SECRET.into()
        }),
        Verdict::Queued
    );
    assert!(engine.restore_posted(carried).is_ok());
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"pressed\""]);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
    assert!(turn_cells(&engine, 1)
        .iter()
        .all(|(_, surface, record)| !leaks(*surface, record)));
}

#[path = "input_privacy_held_tests.rs"]
mod held;
