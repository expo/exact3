use exact_apple_images::ImageScene;
use exact_apple_session::{CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Metrics, Platform, Question, Reply, Verdict, Viewport,
};
use exact_scene_images::{Chrome, Side};

struct Measure;
impl Platform for Measure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size * 0.5).min(width),
            height: size,
            baseline: size,
        }
    }
}

#[test]
fn the_paging_companion_keeps_its_late_nested_scroll_target() {
    let plan =
        contract::compile_path(&super::root().join("apple/tool/tests/nested_paging/app.contract"))
            .unwrap()
            .encode();
    let mut engine =
        exact_apple_session::core_engine(&plan, 7, Box::new(Measure), DEFAULT_VIEWPORT).unwrap();
    engine.open("/records").unwrap();
    assert_eq!(
        engine.resize(Viewport {
            width: 402.0,
            height: 874.0,
            font: 17.0
        }),
        Verdict::Accepted
    );
    let mut image = ImageScene::new(7).unwrap();
    let present = |engine: &mut CoreEngine, image: &mut ImageScene| {
        let revision = image.take(engine).unwrap().unwrap();
        let h = revision.header;
        assert_eq!(
            image.acknowledge(engine, Acknowledgement::new(7, h.revision, h.generation)),
            Verdict::Accepted
        );
        revision
    };
    present(&mut engine, &mut image);
    let mut seeded = image.producer.snapshot().clone();
    let [first] = engine.take_work().try_into().ok().unwrap();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"records":[{"key":1,"title":"A"},{"key":2,"title":"B"}],"done":false}"#.to_vec(),
    };
    assert_eq!(engine.deliver(&first.capability, reply), Verdict::Accepted);
    let mut revision = present(&mut engine, &mut image);
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "records".into(),
    }) else {
        panic!("engine must keep the mounted list");
    };
    let shown = image.producer.snapshot();
    let entry = shown.entries().last().unwrap().0.node;
    let scroller = shown.item(node).unwrap().node;
    assert!(!shown.inert(node));
    let live = image.project_live(&engine).unwrap().unwrap();
    let retained = shown.row::<Chrome>(entry).unwrap().0.scroll;
    let rebuilt = Chrome::of(&live.sides)[&u64::from(entry)].0.scroll;
    eprintln!("revision={} entry={entry} list={node} generation={} flags={} retained={retained} rebuilt={rebuilt}",
        shown.header.revision,scroller.generation,scroller.flags);
    assert_eq!(
        rebuilt, node,
        "the named scroll target exists in a fresh scene"
    );
    let check = |retained| {
        if retained == rebuilt {
            Ok(())
        } else {
            Err(format!(
                "the delta left the route's chrome target stale: {retained} instead of {rebuilt}"
            ))
        }
    };
    check(retained).unwrap();
    assert_eq!(
        revision
            .chrome
            .iter()
            .filter(|row| row.node == entry)
            .count(),
        1
    );
    revision.chrome.retain(|row| row.node != entry);
    seeded.apply(&revision).unwrap();
    let refusal = check(seeded.row::<Chrome>(entry).unwrap().0.scroll).unwrap_err();
    assert_eq!(
        refusal,
        format!("the delta left the route's chrome target stale: 0 instead of {node}")
    );
    eprintln!("omitted chrome update refused: {refusal}");
}
