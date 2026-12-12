use super::{host, received, sample, Engine, Snapshot, Verdict, VIEWPORT};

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
