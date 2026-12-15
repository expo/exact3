use super::{host, received, sample, Acknowledgement, Engine, Snapshot, Text, Verdict, VIEWPORT};
use exact_plan::Plan;

#[cfg(exact_typography)]
#[test]
fn shown_hyphens_match_the_paragraph_without_changing_source_offsets() {
    let plan = contract::compile(concat!(
        "component App:\n  view:\n    column:\n",
        "      text \"in\u{ad}side\" hyphens=\"none\"\n",
        "      text \"in\u{ad}side\" hyphens=\"manual\"\n",
        "      text \"in\u{ad}side\"\n",
        "      text hyphens=\"none\":\n        text \"in\u{ad}side\"\n",
    ))
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    received(&mut engine, &mut scene);
    let root = scene.item(scene.tables().roots[0]).unwrap();
    let text = |node| scene.row::<Text>(node).unwrap().1.as_str();
    let ordinary = "in\u{ad}side";
    let unbroken = "in\u{34f}side";
    assert_eq!(text(root.children[0]), unbroken);
    assert_eq!(text(root.children[1]), ordinary);
    assert_eq!(text(root.children[2]), ordinary);
    let inline = scene.item(root.children[3]).unwrap();
    assert_eq!(text(inline.children[0]), unbroken);
}

#[test]
fn hidden_text_keeps_its_measured_space_without_paint_or_accessibility() {
    use exact_engine_api::{Answered, Question};
    let render = |visibility: &str| {
        let plan = contract::compile(&format!(
            r##"component App:
  view:
    column:
      text "Hello world" testId="greeting" aria-label="Greeting" background-color="#ff0000" {visibility}
      text "After"
"##
        ))
        .unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let first = received(&mut engine, &mut scene);
        let initial = scene.tables();
        let root = initial.roots[0];
        let node = initial.items[1].node.node;
        if visibility.is_empty() {
            assert_eq!(scene.name(node).as_deref(), Some("Greeting"));
            assert!(!initial.sides.paints.is_empty());
        } else {
            assert!(scene.inert(node));
            assert!(!scene.reading_order().contains(&node));
            assert_ne!(scene.hit(1., 1., &|_| (0., 0.)), Some(node));
            assert_eq!(scene.name(node).as_deref(), Some(""));
            assert_eq!(
                engine.sync(Question::Text { node }),
                Ok(Answered::Texts(vec![]))
            );
            assert_eq!(
                engine.sync(Question::Text { node: root }),
                Ok(Answered::Texts(vec!["After".into()]))
            );
        }
        assert_eq!(engine.acknowledge(first), Verdict::Accepted);
        assert_eq!(engine.resize(sample(32.)), Verdict::Accepted);
        received(&mut engine, &mut scene);
        [initial, scene.tables()]
    };
    let visible = render("");
    let hidden = render(r#"visibility="hidden""#);
    assert!(visible[1].items[1].node.height > visible[0].items[1].node.height);
    for (bare, suppressed) in visible.iter().zip(hidden) {
        let mut expected = bare.items[1].node;
        expected.kind = exact_scene::Kind::Box as u32;
        expected.flags = exact_scene::flag::AUTHOREDINERT;
        assert_eq!(suppressed.items[1].node, expected);
        assert_eq!(suppressed.items[2], bare.items[2]);
        assert!(expected.height > 0.);
        assert_eq!(suppressed.items[2].node.y, expected.y + expected.height);
        assert!(!suppressed
            .sides
            .texts
            .contains_key(&u64::from(expected.node)));
        assert!(!suppressed
            .sides
            .labels
            .contains_key(&u64::from(expected.node)));
        assert!(suppressed.sides.paints.is_empty());
    }
}

#[test]
fn a_host_presents_hello_and_can_refuse_its_frozen_revision() {
    let hello = include_str!("../../../../apps/hello/app.contract");
    let plan = Plan::decode(&contract::compile(hello).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let header = revision.header;
    let receipt = Acknowledgement::new(header.session, header.revision, header.generation);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.refuse(receipt), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert!(whole.header.revision > header.revision);
    assert_eq!(whole.header.whole, 1);
    assert_eq!(engine.acknowledge(receipt), Verdict::OutOfOrder);
    let mut scene = Snapshot::default();
    scene.apply(&whole).unwrap();
    let node = scene.tables().roots[0];
    assert_eq!(scene.row::<Text>(node).unwrap().1, "Hello world");
}

#[test]
fn mounted_hidden_labels_reserve_space_and_stay_out_of_text_queries() {
    use exact_engine_api::{Answered, Event, Question};
    let source = r#"component App:
  state shown = true
  action toggle:
    shown = !shown
  view:
    column:
      button "Toggle" press=toggle testId="toggle"
      if shown:
        for i in range(2) key=i:
          text `Reserved ${i}` visibility="hidden" height=24 aria-label="Private"
      text "Footer"
"#;
    let mut engine =
        exact_core_engine::CoreEngine::new(&contract::compile(source).unwrap(), 1, host(VIEWPORT))
            .unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut footer_at = Vec::new();
    for mounted in [true, false, true] {
        let ack = received(&mut engine, &mut scene);
        let root = scene.tables().roots[0];
        let children = scene.item(root).unwrap().children.clone();
        assert_eq!(children.len(), if mounted { 4 } else { 2 });
        for &reserved in &children[1..children.len() - 1] {
            assert_eq!(scene.item(reserved).unwrap().node.height, 24.);
            assert!(scene.inert(reserved));
            assert!(scene.row::<Text>(reserved).is_none());
            assert!(!scene.reading_order().contains(&reserved));
            assert_eq!(scene.name(reserved).as_deref(), Some(""));
        }
        let footer = *children.last().unwrap();
        assert_eq!(scene.row::<Text>(footer).unwrap().1, "Footer");
        footer_at.push(scene.item(footer).unwrap().node.y);
        let Ok(Answered::Texts(words)) = engine.sync(Question::Text { node: root }) else {
            panic!("root text query failed")
        };
        assert!(words.iter().any(|s| s == "Footer"));
        assert!(!words.iter().any(|s| s.starts_with("Reserved")));
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        if footer_at.len() < 3 {
            assert_eq!(
                engine.post(Event::Press { node: children[0] }),
                Verdict::Queued
            );
            assert_eq!(engine.run(), Verdict::Accepted);
        }
    }
    assert_eq!(footer_at[0], footer_at[1] + 48.);
    assert_eq!(footer_at[0], footer_at[2]);
}

#[cfg(exact_native)]
#[test]
fn a_controlled_editor_discards_a_refused_edit_and_measures_the_next_key() {
    use super::find;
    use exact_engine_api::Event;
    let plan = contract::compile(r#"component App:
  state keys = ["first"]
  state draft = "one\ntwo"
  action edit(v: string):
    draft = v
    if v == "reject":
      setRootFontSize(3000000)
  action replace:
    keys = ["next"]
  view:
    column align-items="flex-start":
      for k in keys key=k:
        textarea testId=k aria-label="Composer" width=80 font-size=16 field-sizing="content" value=(k == "first" ? draft : "A\nB\nC") input=edit
      text draft testId="accepted"
      text "abcdefghijkl"
      button "Replace" testId="replace" press=replace
"#).unwrap();
    let mut inputs = host(sample(80.));
    inputs.column = exact_core_plan::StyleColumn::Ios;
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, inputs).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let commit = |engine: &mut exact_core_engine::CoreEngine, scene: &mut Snapshot| {
        let ack = received(engine, scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    };
    commit(&mut engine, &mut scene);
    let first = find(&mut engine, "first").unwrap();
    assert_eq!(scene.item(first).unwrap().node.height, 32.);
    assert_eq!(
        engine.post(Event::Text {
            node: first,
            text: "reject".into()
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert!(engine.take_revision().unwrap().is_none());
    let replace = find(&mut engine, "replace").unwrap();
    assert_eq!(engine.post(Event::Press { node: replace }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    commit(&mut engine, &mut scene);
    assert!(find(&mut engine, "first").is_none());
    let next = find(&mut engine, "next").unwrap();
    assert_eq!(scene.item(next).unwrap().node.height, 48.);
    let accepted = find(&mut engine, "accepted").unwrap();
    assert_eq!(scene.row::<Text>(accepted).unwrap().1, "one\ntwo");
    assert_eq!(scene.item(accepted).unwrap().node.y, 48.);
}
