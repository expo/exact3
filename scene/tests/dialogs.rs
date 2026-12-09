#![cfg(exact_native)]
use exact_scene::*;
#[test]
fn dialog_fixture_carries_shape_parts_and_invokers() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/apple-alerts/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    let mut kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    for root in kernel.roots() {
        kernel.compute_layout(root, exact_kernel::Offer::definite(390., 844.)).unwrap();
    }
    let pressed = |id: u32| {
        kernel.node(id).is_some_and(|n| {
            matches!(n.props.str(exact_kernel::PropId::TestId), Some("keep" | "remove" | "widen"))
        })
    };
    let t = walk(&kernel, &Facts { pressed: Some(&pressed), ..Facts::default() }).unwrap();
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
        let kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
        let error = walk(&kernel, &Facts::default()).unwrap_err();
        assert!(error.contains("popover commands are not presented by UIKit"), "{error}");
    }
}
