use exact_core_plan::{admit, boot};
use exact_plan::Plan;
use std::path::Path;

#[test]
fn real_hello_publishes_its_text_twice() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let compiled = contract::compile_path(&source).unwrap();
    let plan = Plan::decode(&compiled.encode()).unwrap();
    assert!(admit(&plan).unwrap().missing.is_empty());
    let first = |session_id| {
        let mut session = boot(
            &plan,
            session_id,
            exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64),
        )
        .unwrap();
        let reader = session.reader();
        assert_eq!(reader.len(), 1);
        assert_eq!(reader.node_at(0).unwrap().text, "Hello world");
        let revision = session.take_revision().unwrap();
        (
            revision.base,
            revision.epoch,
            revision.delta.encode().unwrap(),
        )
    };
    assert_eq!(first(1), first(2));
}

#[test]
fn compiled_layout_reaches_the_scene_and_asymmetric_edges_are_named() {
    use exact_core::layout_seam::Constraints;
    let source = "component App\n  view\n    view display=\"flex\" flex-direction=\"column\" height=40 gap=2\n      text \"First\" height=12 font-size=12 color=\"#224466\"\n      text \"Second\" height=16\n";
    let compile = |s| Plan::decode(&contract::compile(s).unwrap().encode()).unwrap();
    let p = compile(source);
    assert_eq!(admit(&p).unwrap().missing, Default::default());
    let session = boot(&p, 1, Constraints::new(320 * 64, 640 * 64)).unwrap();
    let scene = session.reader();
    assert_eq!(scene.len(), 3);
    let root = scene.node_at(0).unwrap();
    let first = scene.node_at(1).unwrap();
    let second = scene.node_at(2).unwrap();
    assert_eq!(first.text, "First");
    assert_eq!(second.text, "Second");
    let layout = first.layout.unwrap();
    assert_eq!(layout.parent, Some(root.id));
    assert_eq!(layout.font_size, 12 * 64);
    assert_eq!(layout.color, 0x224466ff);
    assert_eq!((layout.rect.x, layout.rect.y), (0, 0));
    assert_eq!(
        second.layout.unwrap().rect.y,
        layout.rect.y + layout.rect.height + 2 * 64
    );
    assert_eq!(root.layout.unwrap().rect.height, 40 * 64);
    let asymmetric = compile(&source.replace("gap=2", "gap=2 padding-left=4"));
    assert_eq!(
        admit(&asymmetric)
            .unwrap()
            .missing
            .get("nonuniform.style.padding_left"),
        Some(&1)
    );
    assert!(exact_core_plan::translate(&asymmetric, Constraints::default()).is_err());
}

fn compile(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

fn layout(plan: &Plan) -> Vec<exact_core::layout_seam::Rect> {
    let session = boot(
        plan,
        1,
        exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64),
    )
    .unwrap();
    let scene = session.reader();
    (0..scene.len())
        .map(|i| scene.node_at(i).unwrap().layout.unwrap().rect)
        .collect()
}

#[test]
fn explicit_content_width_with_padding_requires_content_box() {
    let source = "component App\n  view\n    view width=100 padding=4\n      view\n";
    let plan = compile(source);
    let gaps = admit(&plan).unwrap().missing;
    if gaps.is_empty() {
        let rects = layout(&plan);
        panic!(
            "admitted outer={}px and content={}px; format 6 requires 108px and 100px",
            rects[0].width / 64,
            rects[1].width / 64,
        );
    }
    assert_eq!(gaps.get("layout.content-box"), Some(&1));
    let supported = compile(&source.replace(" padding=4", ""));
    let rects = layout(&supported);
    assert_eq!((rects[0].width, rects[1].width), (100 * 64, 100 * 64));
}

#[test]
fn default_shrink_requires_negative_free_space_distribution() {
    let source = "component App\n  view\n    view display=\"flex\" flex-direction=\"row\" align-items=\"start\" width=100\n      view width=80\n      view width=80\n";
    let plan = compile(source);
    let gaps = admit(&plan).unwrap().missing;
    if gaps.is_empty() {
        let rects = layout(&plan);
        panic!(
            "admitted child widths {}px and {}px; format 6 requires 50px each",
            rects[1].width / 64,
            rects[2].width / 64
        );
    }
    assert_eq!(gaps.get("layout.flex-shrink"), Some(&1));
    let supported = compile(&source.replace("width=100", "width=160"));
    let rects = layout(&supported);
    assert_eq!(
        (rects[1].width, rects[2].width, rects[2].x),
        (80 * 64, 80 * 64, 80 * 64)
    );
}

#[test]
fn indefinite_row_alignment_requires_the_flex_line_cross_size() {
    let row = |style: &str| {
        compile(&format!(
            "component App\n  view\n    view display=\"flex\" width=100{style}\n      view width=40\n        view height=10\n      view width=40 height=30\n"
        ))
    };
    let geometry = |plan: &Plan| {
        let rects = layout(plan);
        (
            rects[0].height / 64,
            (rects[1].y / 64, rects[1].height / 64),
            (rects[3].y / 64, rects[3].height / 64),
        )
    };
    let mut dropped = Vec::new();
    for (align, definite) in [
        (" align-items=\"center\"", (40, (15, 10), (5, 30))),
        (" align-items=\"end\"", (40, (30, 10), (10, 30))),
        ("", (40, (0, 40), (0, 30))),
    ] {
        let plan = row(align);
        let missing = admit(&plan).unwrap().missing;
        if missing.is_empty() {
            dropped.push((align, geometry(&plan)));
        } else {
            assert_eq!(missing, [("layout.flex-line-cross-size".into(), 1)].into());
            let error = exact_core_plan::translate(&plan, Default::default()).unwrap_err();
            assert!(error.contains("layout.flex-line-cross-size"), "{error}");
        }
        assert_eq!(geometry(&row(&format!("{align} height=40"))), definite);
    }
    assert!(
        dropped.is_empty(),
        "admitted rows (height, child (y, height), child (y, height)) in px: {dropped:?}"
    );
    assert_eq!(
        geometry(&row(" align-items=\"start\"")),
        (30, (0, 10), (0, 30))
    );
    let percent = row(" flex-direction=\"row\" align-items=\"center\" height=\"50%\"");
    assert_eq!(
        admit(&percent).unwrap().missing,
        [("layout.flex-line-cross-size".into(), 1)].into()
    );
}

#[test]
fn indefinite_rows_admit_alignment_with_no_cross_axis_effect() {
    let source = "component App\n  view\n    view display=\"flex\" width=100\n      view width=40 height=10\n      view width=40 height=30\n";
    assert!(admit(&compile(source)).unwrap().missing.is_empty());
    let center = source.replace("width=100", "width=100 align-items=\"center\"");
    let equal = center.replace("height=30", "height=10");
    assert!(admit(&compile(&equal)).unwrap().missing.is_empty());
    let hidden = center.replace("height=30", "display=\"none\" height=30");
    assert!(admit(&compile(&hidden)).unwrap().missing.is_empty());
}

#[test]
fn gap_separates_flex_children_only() {
    let source = "component App\n  view\n    view gap=4 height=100\n      view height=10\n      view height=10\n";
    let block = layout(&compile(source));
    let flex = layout(&compile(&source.replace(
        "view gap",
        "view display=\"flex\" flex-direction=\"column\" gap",
    )));
    assert_eq!((block[2].y, flex[2].y), (10 * 64, 14 * 64));
}

#[test]
fn layout_depth_boundary_is_admitted_before_boot() {
    let mut plan = compile("component App\n  view\n    view width=100\n      view height=1\n");
    let mut node = plan.nodes.get(0).unwrap();
    plan.nodes.to_mut().truncate(1);
    for count in 2..=129 {
        node.parent = Some(exact_plan::NodesId(count - 2));
        plan.nodes.to_mut().push(node);
        if count == 128 {
            assert!(admit(&plan).unwrap().missing.is_empty());
            assert_eq!(layout(&plan).len(), 128);
        }
    }
    let gaps = admit(&plan).unwrap().missing;
    if gaps.is_empty() {
        let e = boot(
            &plan,
            1,
            exact_core::layout_seam::Constraints::new(640, 640),
        )
        .err();
        panic!("admitted depth 129; boot error {e:?}");
    }
    assert_eq!(gaps.get("layout.depth"), Some(&1));
}

#[test]
fn explicit_color_and_implied_color_have_distinct_admission() {
    let mut plan = compile("component App\n  view\n    text \"Color\" color=\"#224466\"\n");
    let index = plan
        .bindings
        .iter()
        .position(|b| b.kind == exact_plan::BindingKind::Style)
        .unwrap();
    let space = exact_core::layout_seam::Constraints::new(640, 640);
    assert!(exact_core_plan::translate(&plan, space).is_ok());
    assert!(plan.bindings.get(index).unwrap().written);
    plan.bindings.to_mut()[index].written = false;
    assert_eq!(
        admit(&plan).unwrap().missing.get("style-binding.implied"),
        Some(&1)
    );
    assert!(exact_core_plan::translate(&plan, space).is_err());
}
