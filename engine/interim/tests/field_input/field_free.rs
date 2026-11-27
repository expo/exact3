use super::*;
use exact_engine_images::Imaged;
use exact_scene::{Observed, Phase};

const SOURCE: &str = r#"component App
  view
    text "Home" testId="home"
"#;

#[test]
fn a_superseded_input_only_observation_keeps_its_verdict_beside_change() {
    const FIELDS: &str = r#"component App
  state saved = ""
  action save(value: string)
    saved = value
  view
    column
      input input=save testId="field" aria-label="Field"
"#;
    for wrapped in [false, true] {
        for neighbor in ["", "      input change=save aria-label=\"Other\"\n"] {
            let source = format!("{FIELDS}{neighbor}");
            let mut image = Imaged::new(engine(&source, RECEIPTS), 7).unwrap();
            let revision = image.take_revision().unwrap().unwrap();
            let h = revision.header;
            assert_eq!(
                image.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
            let Answered::Node(Some(node)) = image
                .sync(Question::Find {
                    test_id: "field".into(),
                })
                .unwrap()
            else {
                panic!("missing Input-only field");
            };
            let generation = revision
                .nodes
                .iter()
                .find(|row| row.node == node)
                .unwrap()
                .generation;
            let record = Observation {
                session: h.session,
                revision: h.revision,
                generation: h.generation,
                node,
                node_generation: generation,
                kind: Observed::Value as u32,
                phase: Phase::Completed as u32,
                value_count: 1,
                ..Observation::default()
            };
            let verdict = if wrapped {
                image
                    .engine
                    .post_observation(ShownInput::observation(record, vec![b'x'], false))
            } else {
                image.engine.post(Event::Observed {
                    record,
                    value: vec![b'x'],
                })
            };
            assert_eq!(verdict, Verdict::Queued);
            let Imaged { scene, mut engine } = image;
            drop(scene);
            let before = engine.turns(0).len();
            assert_eq!(
                engine.run(),
                Verdict::StaleGeneration,
                "neighbor={neighbor:?}, wrapped={wrapped}"
            );
            assert_eq!(engine.turns(0).len(), before);
            assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"\""]);
        }
    }
}

#[test]
fn a_field_free_publisher_keeps_the_observation_verdicts() {
    for (source, id, routed) in [
        (SOURCE, "home", false),
        (
            include_str!("../fixtures/opaque_router.contract"),
            "home",
            true,
        ),
    ] {
        let plan = contract::compile(source).unwrap().encode();
        for image in [false, true] {
            let dispatch = if routed && !image {
                Verdict::CommitRefused
            } else {
                Verdict::Dropped
            };
            check(&plan, id, image, routed, dispatch);
        }
    }
}

fn check(plan: &[u8], id: &str, image: bool, routed: bool, dispatch: Verdict) {
    let mut links = Links::CORE;
    if routed {
        links.router = Some(exact_engine_interim::checked_router);
    }
    let mut core = EngineUnderTest::from_captured_plan::<false>(
        plan,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Linked(links, WALK),
    )
    .unwrap();
    core.open("/").unwrap();
    let Answered::Node(Some(node)) = core.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("missing {id}");
    };
    let (mut image, mut ordinary) = if image {
        (Some(Imaged::new(core, 7).unwrap()), None)
    } else {
        (None, Some(core))
    };
    let (header, generation) = if let Some(image) = &mut image {
        let revision = image.take_revision().unwrap().unwrap();
        let h = revision.header;
        assert_eq!(
            image.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
        (
            Acknowledgement::new(h.session, h.revision, h.generation),
            revision
                .nodes
                .iter()
                .find(|row| row.node == node)
                .unwrap()
                .generation,
        )
    } else {
        let h = publish(ordinary.as_mut().unwrap(), &mut Snapshot::default());
        (
            Acknowledgement::new(h.header.session, h.header.revision, h.header.generation),
            h.nodes
                .iter()
                .find(|row| row.node == node)
                .unwrap()
                .generation,
        )
    };
    let event = |kind: Observed| Event::Observed {
        record: Observation {
            session: header.session,
            generation: header.generation,
            revision: header.revision,
            node,
            node_generation: generation,
            interaction: 1,
            kind: kind as u32,
            phase: Phase::Completed as u32,
            value_offset: 0,
            value_count: 1,
        },
        value: b"x".to_vec(),
    };
    {
        let engine = image
            .as_mut()
            .map(|image| &mut image.engine)
            .or(ordinary.as_mut())
            .unwrap();
        let identity = engine.shown_identity();
        assert_eq!(
            engine.post_shown(
                identity,
                header.revision,
                generation,
                event(Observed::Value)
            ),
            Verdict::AppRefused
        );
        assert_eq!(
            engine.post_shown(
                identity,
                header.revision,
                generation + 1,
                event(Observed::Composition)
            ),
            Verdict::Dropped
        );
    }
    for kind in [Observed::Value, Observed::Composition] {
        {
            let engine = image
                .as_mut()
                .map(|image| &mut image.engine)
                .or(ordinary.as_mut())
                .unwrap();
            let queued = if kind == Observed::Value {
                engine.post(event(kind))
            } else {
                let identity = engine.shown_identity();
                engine.post_shown(identity, header.revision, generation, event(kind))
            };
            assert_eq!(queued, Verdict::Queued);
        }
        let result = if let Some(image) = &mut image {
            image.run()
        } else {
            ordinary.as_mut().unwrap().run()
        };
        assert_eq!(
            result,
            dispatch,
            "{kind:?}, routed {routed}, image {}",
            image.is_some()
        );
    }
    if routed {
        let engine = image
            .as_ref()
            .map(|image| &image.engine)
            .or(ordinary.as_ref())
            .unwrap();
        assert_eq!(engine.state(&["presses".into()]).unwrap(), ["0"]);
    }
}
