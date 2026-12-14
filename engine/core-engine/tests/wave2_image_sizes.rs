//! Wave 2 regression tests for batched host-reported natural image sizes (LLP 1245).

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn as Column;
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Question, StyledPlatform, Verdict, Viewport,
};
use exact_image_api::ImageSize;
use exact_plan::Plan;
use exact_scene::Snapshot;

const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 640.,
    font: 16.,
};

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        Metrics::new(size, size, size * 0.8)
    }
}

const TWO_IMAGES: &str = r#"component App
  state show_first = true
  state second_url = "https://door.example/second.png"
  action hide_first
    show_first = false
  action swap_second
    second_url = "https://door.example/second-v2.png"
  view
    column align-items="flex-start"
      button press=hide_first testId="hide-first"
        text "Hide first"
      button press=swap_second testId="swap-second"
        text "Swap second"
      if show_first
        image "https://door.example/first.png" testId="first"
      image second_url testId="second"
"#;

fn open_two_images(session: u64) -> (CoreEngine, Snapshot) {
    let plan = Plan::decode(&contract::compile(TWO_IMAGES).unwrap().encode()).unwrap();
    let inputs = HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(Fixed),
        column: Column::Web,
    };
    let mut engine = CoreEngine::new(&plan, session, inputs).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    present(&mut engine, &mut scene);
    (engine, scene)
}

fn present(engine: &mut CoreEngine, scene: &mut Snapshot) {
    while let Some(rev) = engine.take_revision().unwrap() {
        scene.apply(&rev).unwrap();
        let h = rev.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
    }
}

fn find(engine: &mut CoreEngine, test_id: &str) -> u32 {
    match engine
        .sync(Question::Find {
            test_id: test_id.into(),
        })
        .unwrap()
    {
        Answered::Node(Some(node)) => node,
        other => panic!("expected node for {test_id}: {other:?}"),
    }
}

fn press(engine: &mut CoreEngine, test_id: &str) {
    let node = find(engine, test_id);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
}

fn size_report(scene: &Snapshot, node: u32, source: &str, width: f32, height: f32) -> ImageSize {
    let generation = scene.item(node).unwrap().node.generation;
    ImageSize {
        session: scene.header.session,
        revision: scene.header.revision,
        node,
        generation,
        source: source.to_owned(),
        width,
        height,
    }
}

#[test]
fn batched_image_sizes_skip_removed_or_stale_entries_and_apply_live_sibling() {
    let (mut engine, mut scene) = open_two_images(71);
    let first_node = find(&mut engine, "first");
    let second_node = find(&mut engine, "second");
    let stale_first = size_report(
        &scene,
        first_node,
        "https://door.example/first.png",
        100.,
        50.,
    );

    // Remove the first image before its queued natural-size report arrives.
    press(&mut engine, "hide-first");
    present(&mut engine, &mut scene);
    assert!(scene.item(first_node).is_none());

    let live_second = size_report(
        &scene,
        second_node,
        "https://door.example/second.png",
        64.,
        32.,
    );

    // Entry 0 targets a removed node; entry 1 targets a live image node.
    // The batch must skip the stale entry and still apply entry 1.
    assert_eq!(
        engine.image_sizes(&[stale_first.clone(), live_second.clone()]),
        Verdict::Accepted
    );
    present(&mut engine, &mut scene);
    let item = scene.item(second_node).unwrap().node;
    assert_eq!((item.width, item.height), (64., 32.));

    // Repeating the same mixed batch (stale entry + already-applied live entry) is Idle.
    assert_eq!(
        engine.image_sizes(&[stale_first.clone(), live_second.clone()]),
        Verdict::Idle
    );

    // A batch where every entry is stale still returns Dropped.
    assert_eq!(engine.image_sizes(&[stale_first]), Verdict::Dropped);
}

#[test]
fn batched_image_sizes_skip_mismatched_generation_and_changed_source_but_refuse_invalid_dims() {
    let (mut engine, mut scene) = open_two_images(72);
    let first_node = find(&mut engine, "first");
    let second_node = find(&mut engine, "second");

    let mut wrong_gen = size_report(
        &scene,
        first_node,
        "https://door.example/first.png",
        10.,
        10.,
    );
    wrong_gen.generation += 1;

    let stale_source = size_report(
        &scene,
        second_node,
        "https://door.example/second.png",
        12.,
        12.,
    );

    // Swap second's source so `stale_source` is stale while `live_first` is current.
    press(&mut engine, "swap-second");
    present(&mut engine, &mut scene);

    let live_first = size_report(
        &scene,
        first_node,
        "https://door.example/first.png",
        48.,
        24.,
    );

    // Both stale entries (wrong generation + changed source) are skipped; live entry applies.
    assert_eq!(
        engine.image_sizes(&[wrong_gen.clone(), stale_source.clone(), live_first.clone()]),
        Verdict::Accepted
    );
    present(&mut engine, &mut scene);
    let first_item = scene.item(first_node).unwrap().node;
    assert_eq!((first_item.width, first_item.height), (48., 24.));

    // Invalid (non-finite / non-positive) dimensions still fail closed as AppRefused
    // and mutate nothing in the batch.
    let live_second_v2 = size_report(
        &scene,
        second_node,
        "https://door.example/second-v2.png",
        90.,
        45.,
    );
    let bad_nan = ImageSize {
        width: f32::NAN,
        ..live_first.clone()
    };
    let bad_zero = ImageSize {
        height: 0.,
        ..live_first.clone()
    };
    assert_eq!(
        engine.image_sizes(&[live_second_v2.clone(), bad_nan]),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.image_sizes(&[bad_zero, live_second_v2.clone()]),
        Verdict::AppRefused
    );
    assert!(engine.take_revision().unwrap().is_none());
    let second_before = scene.item(second_node).unwrap().node;
    assert_ne!((second_before.width, second_before.height), (90., 45.));

    // WrongSession still fails closed for the entire batch even if another entry is valid.
    let wrong_session = ImageSize {
        session: scene.header.session + 1,
        ..live_first
    };
    assert_eq!(
        engine.image_sizes(&[live_second_v2.clone(), wrong_session]),
        Verdict::WrongSession
    );
    assert!(engine.take_revision().unwrap().is_none());

    // All-stale batch returns Dropped.
    assert_eq!(
        engine.image_sizes(&[wrong_gen, stale_source]),
        Verdict::Dropped
    );

    // Finally applying the valid report alone still succeeds.
    assert_eq!(engine.image_sizes(&[live_second_v2]), Verdict::Accepted);
    present(&mut engine, &mut scene);
    let second_after = scene.item(second_node).unwrap().node;
    assert_eq!((second_after.width, second_after.height), (90., 45.));
}

#[test]
fn a_missing_caption_glyph_clears_only_the_matching_native_face() {
    let plan = contract::compile(
        r#"component App:
  state show = true
  action toggle:
    show = !show
  view:
    column:
      button testId="button" press=toggle:
        image (show ? "symbol:sf/map.fill" : "symbol:sf/exact.unavailable") testId="mark"
        text "Trail"
      image "symbol:sf/exact.unavailable" testId="single"
"#,
    )
    .unwrap();
    let mut engine = CoreEngine::new(
        &plan,
        91,
        HostInputs {
            viewport: VIEWPORT,
            platform: Box::new(Fixed),
            column: Column::Web,
        },
    )
    .unwrap();
    engine.set_native_button_sizing(true);
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    present(&mut engine, &mut scene);
    let id = find(&mut engine, "mark");
    let single = find(&mut engine, "single");
    let good = size_report(&scene, id, "map.fill", 122., 40.);
    assert_eq!(engine.image_sizes(&[good.clone()]), Verdict::Accepted);
    present(&mut engine, &mut scene);
    press(&mut engine, "button");
    present(&mut engine, &mut scene);
    let missing = size_report(&scene, id, "exact.unavailable", 0., 0.);
    let other = size_report(&scene, single, "exact.unavailable", 0., 0.);
    assert_eq!(
        engine.image_sizes(&[missing.clone(), other]),
        Verdict::AppRefused
    );
    assert_eq!(engine.image_sizes(&[missing.clone()]), Verdict::Accepted);
    present(&mut engine, &mut scene);
    assert_eq!(engine.image_sizes(&[missing.clone()]), Verdict::Idle);
    press(&mut engine, "button");
    present(&mut engine, &mut scene);
    assert_eq!(engine.image_sizes(&[good.clone()]), Verdict::Accepted);
    present(&mut engine, &mut scene);
    assert_eq!(engine.image_sizes(&[missing]), Verdict::Dropped);
    assert_eq!(engine.image_sizes(&[good]), Verdict::Idle);
}
