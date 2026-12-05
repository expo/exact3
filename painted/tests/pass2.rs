mod support;
use exact_scene::*;
use support::*;
#[test]
fn a_scroll_descendant_carries_its_clip() {
    let runner = source("component Clipped\n  view\n    column\n      scroll width=100 height=50\n        text \"Inside\"\n      text \"Sibling\"\n");
    let output = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
    let inside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Inside"))
        .unwrap();
    assert_eq!(
        inside.clip,
        exact_painted::Clip::Rectangle((0., 0., 100., 50.))
    );
}

fn check_clips(
    kernel: &exact_engine_api::host_seams::web_runtime::WebDom,
    output: &exact_painted::Read,
) -> Result<(), String> {
    use exact_painted::Clip;
    use exact_scene_schema::NodeType;
    use exact_style_api::{BorderStyle, Overflow, StyleId};
    for item in &output.display {
        let mut at = kernel.node(item.node).unwrap().parent;
        let mut bounds = Vec::new();
        while let Some(parent) = at {
            let n = kernel.node(parent).unwrap();
            if matches!(n.node_type, NodeType::ScrollView | NodeType::List) {
                let style = n.style;
                let y = if !style.mask.has(StyleId::OverflowY) {
                    Overflow::Auto
                } else {
                    style.overflow_y
                };
                let x = style.overflow_x;
                let clips = [x.computed(y), y.computed(x)].map(|v| v != Overflow::Visible);
                assert_eq!(
                    clips[0], clips[1],
                    "one-axis fixture must be refused before reading"
                );
                if clips[0] {
                    // Reference: runner geometry intersection's padding_box rule,
                    // inset the kernel border box by borders except none and hidden.
                    let border = |width, style| match style {
                        BorderStyle::None | BorderStyle::Hidden => 0.,
                        _ => width,
                    };
                    let left = border(style.border_width_left, style.border_style_left);
                    let top = border(style.border_width_top, style.border_style_top);
                    let right = border(style.border_width_right, style.border_style_right);
                    let bottom = border(style.border_width_bottom, style.border_style_bottom);
                    let mut f = n.frame;
                    f.x += left;
                    f.y += top;
                    f.width = (f.width - left - right).max(0.);
                    f.height = (f.height - top - bottom).max(0.);
                    bounds.push(f);
                }
            }
            at = n.parent;
        }
        let expected = if bounds.is_empty() {
            Clip::Unclipped
        } else {
            let left = bounds.iter().map(|f| f.x).fold(f32::NEG_INFINITY, f32::max);
            let top = bounds.iter().map(|f| f.y).fold(f32::NEG_INFINITY, f32::max);
            let right = bounds
                .iter()
                .map(|f| f.x + f.width)
                .fold(f32::INFINITY, f32::min);
            let bottom = bounds
                .iter()
                .map(|f| f.y + f.height)
                .fold(f32::INFINITY, f32::min);
            Clip::Rectangle((left, top, (right - left).max(0.), (bottom - top).max(0.)))
        };
        if item.clip != expected {
            return Err(format!("clip differs for {}", item.node));
        }
    }
    Ok(())
}

#[test]
fn scroll_fixture_keeps_items_outside_their_clip() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../contract/corpus/scroll.contract");
    let input = std::fs::read_to_string(path).unwrap();
    let mut runner = source(&input);
    let s = snapshot(runner.kernel(), &[]);
    let output = exact_painted::read(&s).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    assert_eq!(s.tables().sides.clips.len(), 1);
    let outside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Row 39"))
        .unwrap();
    let exact_painted::Clip::Rectangle((_, y, _, h)) = outside.clip else {
        panic!("clip")
    };
    assert!(outside.rectangle.1 >= y + h);
    assert!(
        output
            .display
            .iter()
            .find(|d| d.text.as_deref() == Some("Below 0"))
            .unwrap()
            .clip
            == exact_painted::Clip::Unclipped
    );
    press(&mut runner, "above");
    let after = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
    assert_eq!(after, output, "scrollTop intent is not an observed offset");
}

const NESTED: &str = "component Nested\n  view\n    column padding=12\n      scroll width=100 height=50\n        column padding=20\n          scroll width=100 height=80\n            text \"Nested\"\n      text \"Sibling\"\n";

#[test]
fn nested_clips_intersect_and_do_not_reach_siblings() {
    let runner = source(NESTED);
    let output = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    let nested = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Nested"))
        .unwrap();
    assert_eq!(
        nested.clip,
        exact_painted::Clip::Rectangle((32., 32., 80., 30.))
    );
}

#[test]
fn seeded_clip_applied_to_a_sibling_is_refused() {
    let runner = source(NESTED);
    let mut output = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    let clip = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Nested"))
        .unwrap()
        .clip;
    let sibling = output
        .display
        .iter_mut()
        .find(|d| d.text.as_deref() == Some("Sibling"))
        .unwrap();
    sibling.clip = clip;
    assert!(check_clips(runner.kernel(), &output)
        .unwrap_err()
        .contains("clip differs"));
}

fn fresh(tables: Tables) -> Snapshot {
    let mut s = Snapshot::default();
    s.apply(&Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap())
        .unwrap();
    s
}
fn same(a: &Snapshot, b: &Snapshot) -> Result<(), &'static str> {
    let mut a = exact_painted::read(a).unwrap();
    let mut b = exact_painted::read(b).unwrap();
    a.revision = 0;
    b.revision = 0;
    if a == b {
        Ok(())
    } else {
        Err("output differs from a whole snapshot")
    }
}
fn clip_change() -> (Snapshot, Revision, Tables) {
    let runner = source(NESTED);
    let mut tables = walk(runner.kernel(), &Facts::default()).unwrap();
    let mut producer = Producer::new(1, 1).unwrap();
    let first = producer.next(tables.clone()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    producer
        .acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    tables.sides.clips.values_mut().next().unwrap().0.height = 40.;
    (s, producer.next(tables.clone()).unwrap().unwrap(), tables)
}
#[test]
fn clip_only_changes_use_the_keyed_rule() {
    let (mut s, change, tables) = clip_change();
    assert_eq!(change.header.tables, 1 << Table::ClipRect as u32);
    assert!(change.nodes.is_empty() && change.removals.is_empty());
    assert_eq!(change.clips.len(), 1);
    s.apply(&change).unwrap();
    same(&s, &fresh(tables.clone())).unwrap();
    let mut producer = Producer::new(1, 1).unwrap();
    let first = producer.next(tables.clone()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    producer
        .acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    let mut removed = tables;
    removed.sides.clips.clear();
    let change = producer.next(removed.clone()).unwrap().unwrap();
    assert_eq!(change.removals.len(), 2);
    assert_eq!(change.header.tables, 1 << Table::ClipRect as u32);
    s.apply(&change).unwrap();
    same(&s, &fresh(removed)).unwrap();
}
#[test]
fn seeded_clip_dropped_on_a_change_is_refused() {
    let (s, mut change, tables) = clip_change();
    let mut normal = s.clone();
    normal.apply(&change).unwrap();
    let expected = fresh(tables);
    same(&normal, &expected).unwrap();
    change.clips.clear();
    let mut broken = s;
    broken.apply(&change).unwrap();
    assert_eq!(
        same(&broken, &expected),
        Err("output differs from a whole snapshot")
    );
}
#[test]
fn seeded_unused_clip_grows_hello_and_is_refused() {
    let runner = boot("apps/hello/app.contract");
    let mut r = Producer::new(1, 1)
        .unwrap()
        .publish(runner.kernel(), &Facts::default())
        .unwrap()
        .unwrap();
    let ceiling = |r: &Revision| {
        if r.size() <= 115 {
            Ok(())
        } else {
            Err("hello snapshot grows")
        }
    };
    ceiling(&r).unwrap();
    assert!(r.clips.is_empty());
    r.clips
        .push(ClipRect::new(r.nodes[0].node, 0., 0., 390., 844.));
    assert_eq!(ceiling(&r), Err("hello snapshot grows"));
    let empty = source("component Empty\n  view\n    scroll width=100 height=50\n");
    assert!(walk(empty.kernel(), &Facts::default())
        .unwrap()
        .sides
        .clips
        .is_empty());
}
#[test]
fn clip_record_is_appended_without_changing_existing_records() {
    assert_eq!(std::mem::size_of::<ClipRect>(), 20);
    assert_eq!(Table::ClipRect as u32, 11);
    assert_eq!(std::mem::size_of::<Node>(), 40);
    assert!(C_HEADER.contains("ExactSceneClipRect"));
    assert!(SWIFT.contains("var clips: UnsafeBufferPointer<ExactSceneClipRect>"));
}

#[test]
fn smallest_forma_dial_input_keeps_the_diagnostic() {
    // Inheritance is admitted; a dial still has to move a token.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forma-dial/app.contract");
    let error = contract::compile_path(&path).unwrap_err();
    assert_eq!(error.id, "forma-dial-inert");
    assert_eq!(
        error.message,
        "`a` moves no token; every dial moves at least one (D4)"
    );
    contract::compile(&std::fs::read_to_string(&path).unwrap()).unwrap();
    contract::compile_path(&path.parent().unwrap().join("literal/app.contract")).unwrap();
}

#[test]
fn long_notes_list_keeps_offscreen_rows_with_their_clip() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
    let input = std::fs::read_to_string(&path).unwrap();
    let input = input.replace(
        "column position=\"absolute\" inset=0 testId=\"list\"",
        "scroll position=\"absolute\" inset=0 testId=\"list\"",
    );
    let mut runner = start(contract::compile_path_source(&path, &input).unwrap());
    let request = runner.take_requests().remove(0);
    let body = format!(
        "[{}]",
        (1..=80)
            .map(|id| format!("{{\"id\":{id},\"title\":\"Note {id}\"}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    runner
        .fulfill(
            request.ticket,
            exact_engine_api::host_seams::request::Outcome::Response(
                exact_engine_api::host_seams::request::Response {
                    status: 200,
                    headers: vec![],
                    body: body.into_bytes(),
                },
            ),
        )
        .unwrap();
    layout(&mut runner);
    let s = snapshot(runner.kernel(), &[]);
    let output = exact_painted::read(&s).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    let last = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Note 80"))
        .unwrap();
    let exact_painted::Clip::Rectangle((_, y, _, height)) = last.clip else {
        panic!("scroll clip")
    };
    assert!(last.rectangle.1 >= y + height);
    assert_eq!(s.tables().sides.clips.len(), 1);
    let mut producer = Producer::new(1, 1).unwrap();
    let first = producer
        .publish(runner.kernel(), &Facts::default())
        .unwrap()
        .unwrap();
    let mut applied = Snapshot::default();
    applied.apply(&first).unwrap();
    producer
        .acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    for (width, height) in [(320., 568.), (390., 844.)] {
        for root in runner.roots() {
            runner
                .kernel_mut()
                .compute_layout(
                    root,
                    exact_scene_schema::dom::Offer::definite(width, height),
                )
                .unwrap();
        }
        let tables = walk(runner.kernel(), &Facts::default()).unwrap();
        let change = producer
            .publish(runner.kernel(), &Facts::default())
            .unwrap()
            .unwrap();
        applied.apply(&change).unwrap();
        same(&applied, &fresh(tables)).unwrap();
        check_clips(runner.kernel(), &exact_painted::read(&applied).unwrap()).unwrap();
        producer
            .acknowledge(&Acknowledgement::new(1, change.header.revision, 1))
            .unwrap();
    }
}

#[test]
fn native_labels_have_no_kernel_placement_at_any_control_size() {
    for (size, width, height, align) in [
        ("small", 90, 34, "left"),
        ("medium", 180, 50, "center"),
        ("large", 300, 80, "right"),
    ] {
        let runner = source(&format!("component Native\n  view\n    button width={width} height={height} -exact-control-size=\"{size}\" text-align=\"{align}\"\n      text \"Label\"\n"));
        let kernel = runner.kernel();
        let label = kernel.node(kernel.roots()[0]).unwrap().children()[0];
        let frame = kernel.node(label).unwrap().frame;
        assert_eq!((frame.width, frame.height), (0., 0.));
        let output = exact_painted::read(&snapshot(kernel, &[])).unwrap();
        assert_eq!(output.owned, vec![(label, kernel.roots()[0])]);
        assert_eq!(output.display[0].text.as_deref(), Some("Label"));
        assert_eq!(output.display[0].rectangle.2, width as f32);
        assert_eq!(output.display[0].rectangle.3, height as f32);
    }
}

#[test]
fn disjoint_ancestor_clips_remain_an_empty_rectangle() {
    let runner = source("component EmptyClip\n  view\n    scroll width=100 height=50\n      column padding=120\n        scroll width=50 height=50\n          text \"Outside\"\n");
    let output = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    let outside = output
        .display
        .iter()
        .find(|d| d.text.as_deref() == Some("Outside"))
        .unwrap();
    assert_eq!(
        outside.clip,
        exact_painted::Clip::Rectangle((120., 120., 0., 0.))
    );
}

#[test]
fn a_sink_without_clips_refuses_them_by_name() {
    use exact_engine_api::host_seams::web_runtime::{DomOp as Op, WebDom as Kernel};
    use exact_scene_schema::dom::Offer;
    use exact_scene_schema::NodeType;
    let mut kernel = Kernel::with_monospace();
    kernel
        .commit(&[
            Op::CreateView {
                id: 1,
                node_type: NodeType::ScrollView,
            },
            Op::CreateView {
                id: 2,
                node_type: NodeType::View,
            },
            Op::SetChildren {
                id: 1,
                children: vec![2],
            },
            Op::AttachRoot { id: 1 },
        ])
        .unwrap();
    kernel
        .compute_layout(1, Offer::definite(100., 50.))
        .unwrap();
    let error = Revision::after(&kernel, 1, 0).unwrap_err();
    assert!(
        error.contains("ClipRect") && error.contains("producer"),
        "{error}"
    );
}

#[test]
fn bordered_scroll_clips_to_the_padding_box() {
    for style in ["solid", "none", "hidden"] {
        let runner = source(&BORDERED.replace(
            "border-left-style=\"solid\"",
            &format!("border-left-style=\"{style}\""),
        ));
        let output = exact_painted::read(&snapshot(runner.kernel(), &[])).unwrap();
        check_clips(runner.kernel(), &output).unwrap();
    }
}

#[test]
fn seeded_border_box_clip_is_refused() {
    let runner = source(BORDERED);
    let mut tables = walk(runner.kernel(), &Facts::default()).unwrap();
    let clip = tables.sides.clips.values_mut().next().unwrap();
    let node = clip.0.node;
    let f = runner.kernel().node(node).unwrap().frame;
    clip.0 = ClipRect::new(node, 0., 0., f.width, f.height);
    let output = exact_painted::read(&fresh(tables)).unwrap();
    assert!(check_clips(runner.kernel(), &output)
        .unwrap_err()
        .contains("clip differs"));
}

#[test]
fn visible_scroll_does_not_clip_its_outside_child() {
    let runner = source("component Open\n  view\n    scroll width=100 height=50 overflow=\"visible\"\n      box width=200 height=100 flex-shrink=0\n");
    let s = snapshot(runner.kernel(), &[]);
    assert!(s.tables().sides.clips.is_empty());
    let output = exact_painted::read(&s).unwrap();
    check_clips(runner.kernel(), &output).unwrap();
    assert!(output.display.iter().any(|d| d.rectangle.2 > 100.));
}

#[test]
fn one_open_axis_is_refused_by_node() {
    for overflow in ["visible clip", "clip visible"] {
        let runner = source(&format!("component OneAxis\n  view\n    scroll width=100 height=50 overflow=\"{overflow}\"\n      box width=200 height=100\n"));
        let id = runner.roots()[0];
        let error = walk(runner.kernel(), &Facts::default()).unwrap_err();
        assert!(
            error.contains(&format!("node {id}")) && error.contains("one-axis"),
            "{error}"
        );
    }
}
