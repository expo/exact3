use super::{host, received, sample, Engine, Event, Snapshot, Verdict, VIEWPORT};
use exact_engine_api::{Cause, ScrollMotion};

#[test]
fn zero_row_insets_preserve_geometry_across_resize_and_append() {
    let plan = contract::compile(
        r#"component App:
  state count = 3
  state padded = false
  action add:
    count = 4
  action toggle:
    padded = !padded
  view:
    column:
      list listStyle="none" width="100%" height=40 overflow-y="auto":
        for i in range(count) key=i:
          view padding-top=(padded ? "4px" : "0%") padding-bottom="0%" margin-top="0%" margin-bottom="0%":
            view height=24
      button "Add" press=add
      button "Toggle" press=toggle
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(101.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, width, count, height, maximum| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let list = scene.item(root.children[0]).unwrap();
        assert_eq!(list.node.width, width);
        assert_eq!(list.children.len(), count);
        for (i, &id) in list.children.iter().enumerate() {
            let row = &scene.item(id).unwrap().node;
            assert_eq!((row.y, row.height), (i as f32 * height, height));
        }
        let end = Event::Scroll {
            node: list.node.node,
            motion: ScrollMotion::End,
            position: None,
        };
        assert_eq!(engine.post(end), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let Cause::Event(Event::Scroll {
            position: Some(pos),
            ..
        }) = engine.turns(0).last().unwrap().cause
        else {
            panic!("missing scroll position");
        };
        assert_eq!((pos.offset, pos.maximum), (maximum, maximum));
        (root.children[1], root.children[2])
    };
    check(&mut engine, 101., 3, 24., 32.);
    assert_eq!(engine.resize(sample(217.)), Verdict::Accepted);
    let (add, toggle) = check(&mut engine, 217., 3, 24., 32.);
    for (node, height, maximum) in [(add, 24., 56.), (toggle, 28., 72.), (toggle, 24., 56.)] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&mut engine, 217., 4, height, maximum);
    }
}

#[test]
fn eager_percentage_height_updates_the_scene_and_scroll_range() {
    let plan = contract::compile(
        r#"component App:
  state full = true
  action toggle:
    full = !full
  view:
    view:
      button "Toggle" press=toggle
      list listStyle="none" height=48 width=120 overflow-y="auto":
        view height=(full ? "64px" : "64.015625px"):
          view height="100%"
        view height=(full ? 100 : 80):
          view height=(full ? "70%" : "50%")
        for i in range(2) key=i:
          view height=(full ? "100%" : (i > 0 ? "16px" : "0%"))
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut button = None;
    for (basis, part, heights, maximum) in [
        (64., 70., [48., 48.], 212.),
        (64.015625, 40., [0., 16.], 112.015625),
        (64., 70., [48., 48.], 212.),
    ] {
        if let Some(node) = button {
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        }
        let ack = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        button = Some(root.children[0]);
        let list = scene.item(root.children[1]).unwrap();
        let first = scene.item(list.children[0]).unwrap();
        assert_eq!(first.node.height, basis);
        assert_eq!(scene.item(first.children[0]).unwrap().node.height, basis);
        let nested = scene.item(list.children[1]).unwrap();
        assert_eq!(scene.item(nested.children[0]).unwrap().node.height, part);
        assert_eq!(list.children.len(), 4);
        for (&row, height) in list.children[2..].iter().zip(heights) {
            assert_eq!(scene.item(row).unwrap().node.height, height);
        }
        let end = Event::Scroll {
            node: list.node.node,
            motion: ScrollMotion::End,
            position: None,
        };
        assert_eq!(engine.post(end), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let Cause::Event(Event::Scroll {
            position: Some(pos),
            ..
        }) = engine.turns(0).last().unwrap().cause
        else {
            panic!("missing scroll position");
        };
        assert_eq!((pos.offset, pos.maximum), (maximum, maximum));
    }
}
