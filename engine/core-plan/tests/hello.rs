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
    let rects = layout(&plan);
    assert_eq!((rects[0].width, rects[1].width), (108 * 64, 100 * 64));
    let border = layout(&compile(
        &source.replace("padding=4", "padding=4 box-sizing=\"border-box\""),
    ));
    assert_eq!((border[0].width, border[1].width), (100 * 64, 92 * 64));
    let supported = compile(&source.replace(" padding=4", ""));
    let rects = layout(&supported);
    assert_eq!((rects[0].width, rects[1].width), (100 * 64, 100 * 64));
}

#[test]
fn a_line_that_can_shrink_is_refused_and_an_automatic_column_is_not() {
    let missing = |source: &str| {
        exact_core_plan::admit(&compile(source))
            .unwrap()
            .missing
            .contains_key("layout.flex-shrink")
    };
    let row =
        "component App\n  view\n    row width=100\n      view width=80\n      view width=80\n";
    assert!(missing(row));
    assert!(!missing(&row.replace("width=100", "width=160")));
    let column = "component App\n  view\n    column\n      view height=80\n      view height=80\n";
    assert!(!missing(column));
    assert!(missing(&column.replace("column", "column height=100")));
    // A row's stretch can give an automatic column a definite height.
    assert!(missing(
        "component App\n  view\n    row height=100\n      column\n        view height=80\n        view height=80\n"
    ));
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
    for (align, intrinsic, definite) in [
        (
            " align-items=\"center\"",
            (30, (10, 10), (0, 30)),
            (40, (15, 10), (5, 30)),
        ),
        (
            " align-items=\"end\"",
            (30, (20, 10), (0, 30)),
            (40, (30, 10), (10, 30)),
        ),
        ("", (30, (0, 30), (0, 30)), (40, (0, 40), (0, 30))),
    ] {
        assert_eq!(geometry(&row(align)), intrinsic);
        assert_eq!(geometry(&row(&format!("{align} height=40"))), definite);
    }
    assert_eq!(
        geometry(&row(" align-items=\"start\"")),
        (30, (0, 10), (0, 30))
    );
    let tall = row(" flex-direction=\"row\" align-items=\"center\" height=320");
    assert_eq!(geometry(&tall), (320, (155, 10), (145, 30)));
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
fn written_bit_belongs_to_the_winning_color_binding() {
    use exact_core::style_ir::StylePropId;
    let mut plan = compile("component App\n  view\n    text \"Color\" color=\"#224466\"\n");
    let index = plan
        .bindings
        .iter()
        .position(|b| b.kind == exact_plan::BindingKind::Style)
        .unwrap();
    for written in [false, true] {
        plan.bindings.to_mut()[index].written = written;
        let s = boot(&plan, 1, Default::default()).unwrap();
        let style = s
            .core()
            .computed_style(s.reader().node_at(0).unwrap().id)
            .unwrap();
        assert_eq!(style.color, 0x224466ff);
        assert_eq!(style.written(StylePropId::COLOR), written);
    }
}

#[test]
fn a_dynamic_duplicate_style_requires_ordered_winners() {
    let mut p =
        compile("component App\n  state ink = \"#102030\"\n  view\n    text \"value\" color=ink\n");
    let node = p.node(exact_plan::NodesId(0));
    let mut bindings: Vec<_> = node.bindings.iter().map(|id| p.binding(id)).collect();
    let style = *bindings
        .iter()
        .find(|b| b.kind == exact_plan::BindingKind::Style && b.written)
        .unwrap();
    bindings.push(style);
    let start = p.bindings.len() as u32;
    p.nodes.to_mut()[0].bindings = exact_plan::BindingsRange {
        start,
        len: bindings.len() as u32,
    };
    p.bindings.to_mut().extend(bindings);
    let p = Plan::decode(&p.encode()).unwrap();
    assert_eq!(
        admit(&p)
            .unwrap()
            .missing
            .get("style-binding.duplicate-computed"),
        Some(&1)
    );
    assert!(boot(&p, 1, Default::default())
        .err()
        .unwrap()
        .contains("duplicate-computed"));
}

#[test]
fn a_font_percentage_the_compiler_refuses_stays_a_wire_admission_gap() {
    let p = compile(
        r#"component App
  view
    text "relative" font-size="0.5em"
"#,
    );
    assert!(admit(&p).unwrap().missing.is_empty());
    let mut encoded = p.encode();
    let offsets: Vec<_> = encoded
        .windows(5)
        .enumerate()
        .filter_map(|(i, b)| (b == b"0.5em").then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1);
    let index = offsets[0];
    encoded[index..index + 5].copy_from_slice(b"50.0%");
    let altered = Plan::decode(&encoded).unwrap();
    assert_eq!(
        admit(&altered)
            .unwrap()
            .missing
            .get("value.style.font_size"),
        Some(&1)
    );
}
