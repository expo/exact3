use exact_macos::{
    admit_plan,
    build::{compile_app_plan, emit_links, select_for_plan},
    MacosAppConfig,
};
use std::path::Path;

#[test]
fn seeded_popup_is_linked_only_for_a_plan_with_choices() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/select");
    let (plan, _) = compile_app_plan(&app).unwrap();
    admit_plan(&plan, &app, false).unwrap();
    let plain = contract::compile("component App:\n  view:\n    text \"Hi\"\n").unwrap();
    let config = MacosAppConfig::load(&app).unwrap();
    for release in [false, true] {
        for (plan, expected) in [(&plan, true), (&plain, false)] {
            let selected = select_for_plan(plan, &config, release);
            let (_, links) = emit_links(&selected);
            assert_eq!(links.contains("SceneSelectView("), expected);
        }
    }
}

#[test]
fn pickup_choices_keep_distinct_values_and_follow_the_hours() {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::{
        Acknowledgement, Engine, Event, Metrics, StyledPlatform, Verdict, Viewport,
    };
    use exact_scene::{flag, Snapshot, Text};

    struct Measure;
    impl StyledPlatform for Measure {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let chars: usize = r.runs.iter().map(|run| run.text.chars().count()).sum();
            Metrics::new(chars as f32 * 8., 16., 12.)
        }
    }
    let plan = contract::compile(include_str!("select/app.contract")).unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 360.,
            height: 400.,
            font: 16.,
        },
        platform: Box::new(Measure),
        column: exact_core_plan::StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(&plan, 1, host).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let present = |engine: &mut CoreEngine, scene: &mut Snapshot| {
        let revision = engine.take_revision().unwrap().unwrap();
        scene.apply(&revision).unwrap();
        let h = revision.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
    };
    present(&mut engine, &mut scene);
    let named = |label: &str| {
        scene
            .reading_order()
            .into_iter()
            .find(|&id| scene.name(id).as_deref() == Some(label))
            .unwrap()
    };
    let popup = named("Pickup");
    let hours = named("Hours");
    let park = named("park");
    for option in [named("west"), named("east")] {
        assert_eq!(scene.parent(option), Some(popup));
        assert_eq!(scene.row::<Text>(option).unwrap().1, "Library");
    }
    let disabled = |scene: &Snapshot| scene.item(park).unwrap().node.flags & flag::DISABLED != 0;
    assert!(disabled(&scene));
    assert_eq!(engine.post(Event::Press { node: hours }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(&mut engine, &mut scene);
    assert!(!disabled(&scene));
    assert_eq!(scene.row::<Text>(park).unwrap().1, "Park open");
}

#[test]
fn spring_link_destination_and_source_are_independently_opt_in() {
    let config = MacosAppConfig::defaults_for("apple-navigation");
    let drag = r#"draggable=true dataTransfer=DataTransfer(text="Landmark")"#;
    for (attr, dwell, lift) in [
        ("".to_string(), false, false),
        ("springload=true".to_string(), true, false),
        (drag.to_string(), false, true),
        (format!("springload=true {drag}"), true, true),
    ] {
        let plan = contract::compile(&format!(
            "component App:\n  view:\n    link href=\"/items\" {attr}:\n      text \"Items\"\n"
        ))
        .unwrap();
        let selected = select_for_plan(&plan, &config, true);
        let (_, links) = emit_links(&selected);
        assert_eq!(links.contains("NSSpringLoadingDestination"), dwell);
        assert_eq!(links.contains("NSDraggingSource"), lift);
        assert_eq!(links.contains("struct LinkOffer"), lift);
        assert!(!links.contains("as? LinkSource"));
    }
}

#[test]
fn local_drop_loads_without_a_field() {
    let config = MacosAppConfig::defaults_for("apple-navigation");
    let plan = contract::compile(r#"
component App:
  state value = ""
  action accept(e: DragEvent):
    value = e.items.map((it) => it.data).join(",")
  view:
    column:
      link href="/items" draggable=true dataTransfer=DataTransfer(text="Peak", type="x-exact/item", data="42"):
        text "Peak"
      view dropAccept="x-exact/item" drop=accept:
        text value
"#).unwrap();
    let selected = select_for_plan(&plan, &config, true);
    assert!(!selected.field);
    let (_, links) = emit_links(&selected);
    assert!(links.contains("as? LinkSource"));
    assert!(links.contains("registerForDraggedTypes"));
}

#[test]
fn mac_scale_pivot_uses_the_native_transform_and_only_links_when_needed() {
    let config = MacosAppConfig::defaults_for("Cover");
    for (style, expected) in [
        (r#"scale=(small ? 0.5 : 1) transform-origin="0 0""#, true),
        ("scale=1", false),
        (r#"scale=0.5"#, true),
        (r#"translate="10% 5%""#, true),
        ("", false),
    ] {
        let source = format!("component App:\n  state small = true\n  view:\n    view width=180 height=120 {style}\n");
        let plan = contract::compile(&source).unwrap();
        let admission = exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Web)
            .admit_appkit(&plan)
            .unwrap();
        assert!(
            admission.missing.is_empty(),
            "{style}: {:?}",
            admission.missing
        );
        for release in [false, true] {
            let selected = select_for_plan(&plan, &config, release);
            let (_, links) = emit_links(&selected);
            assert_eq!(links.contains("ExactSceneTransform"), expected, "{style}");
            if expected {
                assert!(selected.native_hints);
            }
        }
    }
}
