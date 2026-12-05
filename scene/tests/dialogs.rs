#![cfg(exact_native)]
use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
use exact_scene::*;
use exact_scene_schema::dom::Offer;
#[test]
fn dialog_fixture_carries_shape_parts_and_invokers() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/apple-alerts/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    let mut runner =
        WebRunner::boot(plan, (), WebDom::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    let pressed = |id| runner.handlers_of(id).contains(&exact_plan::EventKind::Press);
    let t = walk(runner.kernel(), &Facts { pressed: Some(&pressed), ..Facts::default() }).unwrap();
    assert_eq!(t.sides.dialogs.len(), 3);
    assert!(t.sides.dialogparts.values().any(|(p, _)| p.style == 1));
    assert!(t.sides.dialogparts.values().any(|(p, _)| p.style == 2));
    assert!(t.sides.invocations.values().any(|(p, _)| p.command == 3));
    for (r, _) in t.sides.dialogs.values() {
        eprintln!(
            "dialog {} kind {} frame {:?}",
            r.node,
            r.kind,
            t.items.iter().find(|i| i.node.node == r.node).unwrap().node
        );
    }
}

#[test]
fn popover_commands_are_refused_by_name() {
    for command in [
        "show-popover",
        "hide-popover",
        "toggle-popover",
        "SHOW-POPOVER",
        "Hide-Popover",
        "Toggle-Popover",
    ] {
        let source=format!("component App\n  view\n    column\n      button commandfor=\"target\" command=\"{command}\"\n        text \"Open\"\n      dialog id=\"target\"\n        text \"Body\"\n");
        let plan = contract::compile(&source).unwrap();
        let runner =
            WebRunner::boot(plan, (), WebDom::with_monospace(), Default::default(), "/").unwrap();
        let error = walk(runner.kernel(), &Facts::default()).unwrap_err();
        assert!(error.contains("popover commands are not presented by UIKit"), "{error}");
    }
}
