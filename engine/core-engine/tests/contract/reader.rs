use super::*;

#[test]
fn reader_policy_and_height_follow_the_shown_frame() {
    use exact_scene::Target;
    let plan = contract::compile(
        "component App:\n  view:\n    iframe \"/message.html\" sandbox=\"\" width=240\n",
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 12, host(VIEWPORT)).unwrap();
    let mut scene = Snapshot::default();
    engine.open("/").unwrap();
    let shown = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    let node = scene.tables().roots[0];
    let row = scene.item(node).unwrap().node;
    let target = Target::new(scene.header.revision, node, row.generation);
    let resource = engine.webview_policy(12, target).unwrap();
    assert_eq!(resource, 1);
    assert_eq!(engine.webview_policy(13, target), None);
    for stale in [
        Target::new(target.revision, node, row.generation + 1),
        Target::new(0, node, row.generation),
    ] {
        assert_eq!(engine.webview_policy(12, stale), None);
        assert!(!engine.webview_size(12, stale, resource, 240., 600.));
    }
    assert!(!engine.webview_size(12, target, resource + 1, 240., 600.));
    assert!(!engine.webview_size(12, target, resource, 140., 600.));
    assert!(!engine.webview_size(12, target, resource, 240., f32::NAN));
    assert!(engine.take_revision().unwrap().is_none());
    for height in [410., 92.] {
        assert!(engine.webview_size(12, target, resource, 240., height));
        let shown = received(&mut engine, &mut scene);
        assert_eq!(scene.item(node).unwrap().node.height, height);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}
