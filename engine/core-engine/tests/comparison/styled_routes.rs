use super::*;

#[test]
fn keyed_route_containers_publish_the_same_subtree_after_navigation_and_edits() {
    use contract_difftest::script::Event::{Tap, Type};
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture");
    for (path, events) in [
        (
            "turn-startup/independent",
            vec![
                Tap("independent-0".into()),
                Tap("independent-1".into()),
                Tap("away".into()),
                Tap("home".into()),
            ],
        ),
        (
            "turn-startup/owned-visit",
            vec![
                Tap("open-a".into()),
                Tap("choose-a".into()),
                Tap("open-b".into()),
            ],
        ),
        (
            "turn-shop/push-retained",
            vec![Type("note-0".into(), "kept".into()), Tap("row-0".into())],
        ),
    ] {
        let p = contract::compile_path(&apps.join(path).join("app.contract")).unwrap();
        let (mut core, mut interim) = pair(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert_eq!(run.class(), 0, "{path} {:?} {:?}", run.other, run.geometry);
        for event in events {
            let results = (
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            );
            assert!(results.0.is_ok(), "{path} {}: {results:?}", event.label());
            assert_eq!(results.0, results.1, "{path} {}", event.label());
            run.checkpoint(&event.label(), &mut core, &mut interim);
            assert_eq!(
                run.class(),
                0,
                "{path} {}: {:?} {:?}",
                event.label(),
                run.other,
                run.geometry
            );
        }
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn image_sources_publish_and_replace_the_selected_image_row() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plan =
        contract::compile_path(&root.join("../../apps/web-fixture/wprops/state.contract")).unwrap();
    if !exact_core_plan::IMAGE_NODES {
        assert!(exact_core_plan::admit(&plan)
            .unwrap()
            .missing
            .contains_key("node.Image"));
        return;
    }
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    for (source, kind, shown) in [
        ("/first.svg", 1, "/first.svg"),
        (
            "https://example.invalid/p.png",
            0,
            "https://example.invalid/p.png",
        ),
        ("symbol:sf/star", 2, "star"),
    ] {
        if source != "/first.svg" {
            let event =
                contract_difftest::script::Event::Type("source-input".into(), source.into());
            for outcome in [
                case_input(&mut core, &event),
                case_input(&mut interim, &event),
            ] {
                assert_eq!(outcome, Ok((Verdict::Queued, Verdict::Accepted)));
            }
            run.checkpoint("source", &mut core, &mut interim);
        }
        let tables = core.scene.tables();
        let (image, value) = tables.sides.images.values().next().unwrap();
        assert_eq!((image.kind, value.as_str()), (kind, shown));
        assert_eq!(tables.sides.images.len(), 1);
        assert_eq!(tables.sides.labels[&u64::from(image.node)].1, "State image");
        assert_eq!(run.class(), 0, "{:?} {:?}", run.other, run.geometry);
    }
}
