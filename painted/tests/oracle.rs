mod support;
use exact_engine_api::{Answered, Engine, Event, Question, Reply, Viewport};
use exact_kernel::{generated::StyleId, Kernel, PropId};
use exact_painted::{Accessible, Read};
use exact_scene::*;
use support::*;

fn oracle_order(k: &Kernel) -> Vec<u32> {
    let ranks: std::collections::BTreeMap<_, _> = k.paint_order().into_iter().collect();
    fn descend(
        k: &Kernel,
        ranks: &std::collections::BTreeMap<u32, exact_kernel::paint_order::Placed>,
        id: u32,
        out: &mut Vec<u32>,
    ) {
        let n = k.node(id).unwrap();
        if n.is_inline_run() {
            return;
        }
        out.push(id);
        let mut children = n.children();
        children.sort_by_key(|c| ranks[c].rank);
        for c in children {
            descend(k, ranks, c, out);
        }
    }
    let mut out = vec![];
    for root in k.roots() {
        descend(k, &ranks, root, &mut out);
    }
    out
}
fn check(k: &Kernel, output: &Read) -> Result<(), String> {
    check_covered(k, output, &[])
}
fn owner(k: &Kernel, node: u32) -> Option<u32> {
    let mut at = k.node(node).unwrap().parent;
    let mut owner = None;
    while let Some(id) = at {
        let n = k.node(id).unwrap();
        if exact_kernel::ControlKind::of(n.node_type, n.props).is_some()
            || n.node_type == exact_kernel::NodeType::TextInput
        {
            owner = Some(id);
        }
        at = n.parent;
    }
    owner
}
fn check_covered(k: &Kernel, output: &Read, covered: &[u32]) -> Result<(), String> {
    let order = oracle_order(k);
    if output.covered
        != order
            .iter()
            .copied()
            .filter(|n| covered.contains(n))
            .collect::<Vec<_>>()
    {
        return Err("covered nodes differ".into());
    }
    let owned: Vec<_> = order
        .iter()
        .copied()
        .filter(|n| !covered.contains(n))
        .filter_map(|n| owner(k, n).map(|control| (n, control)))
        .collect();
    if output.owned != owned {
        return Err("control-owned nodes differ".into());
    }
    if output.display.iter().map(|d| d.node).collect::<Vec<_>>()
        != order
            .into_iter()
            .filter(|n| !covered.contains(n) && owner(k, *n).is_none())
            .collect::<Vec<_>>()
    {
        return Err("paint order differs from the kernel".into());
    }
    check_roles(k, output)?;
    for d in &output.display {
        let n = k.node(d.node).unwrap();
        if d.rectangle != (n.frame.x, n.frame.y, n.frame.width, n.frame.height) {
            return Err(format!("frame differs for {}", n.id));
        }
        let s = n.style;
        let env = k.env_of(n.id);
        let bg = if s.background_color.is_some() || s.mask.has(StyleId::BackgroundColor) {
            s.background_color.unwrap_or_else(|| n.text_color())
        } else {
            exact_kernel::ColorValue::default()
        };
        let radii = [
            &s.border_radius_top_left,
            &s.border_radius_top_right,
            &s.border_radius_bottom_right,
            &s.border_radius_bottom_left,
        ]
        .map(|r| {
            (
                r.at_basis(&env, n.frame.width).max(0.),
                r.at_basis(&env, n.frame.height).max(0.),
            )
        });
        let widths = s.border_widths_in(&env);
        let expected = [false, true]
            .into_iter()
            .any(|dark| bg.resolve(dark).a() > 0)
            || widths.iter().any(|&w| w > 0.)
            || radii.iter().any(|&(x, y)| x > 0. || y > 0.);
        if d.paint.is_some() != expected {
            return Err(format!("paint row presence differs for {}", n.id));
        }
        if let Some(p) = d.paint {
            if (p.background_light, p.background_dark) != (bg.resolve(false).0, bg.resolve(true).0)
            {
                return Err("background differs".into());
            }
            if [p.top, p.right, p.bottom, p.left] != widths {
                return Err("border widths differ".into());
            }
            let colours = [
                (p.top_light, p.top_dark),
                (p.right_light, p.right_dark),
                (p.bottom_light, p.bottom_dark),
                (p.left_light, p.left_dark),
            ];
            for ((width, c), got) in s
                .border_widths_in(&env)
                .into_iter()
                .zip(s.border_colors(n.text_color()))
                .zip(colours)
            {
                let expected = if width > 0. {
                    (c.resolve(false).0, c.resolve(true).0)
                } else {
                    (0, 0)
                };
                if got != expected {
                    return Err("border colour differs".into());
                }
            }
            if [
                (p.top_left_x, p.top_left_y),
                (p.top_right_x, p.top_right_y),
                (p.bottom_right_x, p.bottom_right_y),
                (p.bottom_left_x, p.bottom_left_y),
            ] != radii
            {
                return Err("radii differ".into());
            }
        }
        match (n.props.heading(), d.heading) {
            (None, None) => {}
            (Some(level), Some(h))
                if i64::from(h.level) == level
                    && h.size == n.text_style().font_size
                    && h.weight == u32::from(n.text_style().font_weight) => {}
            _ => return Err("heading text style differs".into()),
        }
        let kind = kind_of(
            n.node_type,
            exact_kernel::ControlKind::of(n.node_type, n.props),
        )
        .unwrap();
        let textual = matches!(kind, Kind::Text | Kind::Field);
        let mut at = Some(n);
        let mut colour_authored = false;
        let mut size_authored = false;
        while let Some(p) = at {
            colour_authored |= p.style.mask.has(StyleId::TextColor);
            size_authored |= p.style.mask.has(StyleId::FontSize);
            at = p.parent.and_then(|p| k.node(p));
        }
        let expected_colour = (textual && colour_authored).then(|| {
            (
                n.text_color().resolve(false).0,
                n.text_color().resolve(true).0,
            )
        });
        if d.colour.map(|r| (r.light, r.dark)) != expected_colour {
            return Err("text colour differs".into());
        }
        let expected_size = (textual && size_authored).then(|| n.text_style().font_size);
        if d.font.map(|r| r.size) != expected_size {
            return Err("font size differs".into());
        }
        let text = match kind {
            Kind::Text => n
                .text_runs()
                .iter()
                .map(|r| r.text.as_ref())
                .collect::<String>(),
            Kind::Field => n.props.str(PropId::Value).unwrap_or_default().to_owned(),
            Kind::Button => {
                fn labels(k: &Kernel, id: u32, out: &mut Vec<String>) {
                    let n = k.node(id).unwrap();
                    if n.node_type == exact_kernel::NodeType::Text {
                        out.push(n.text_runs().iter().map(|r| r.text.as_ref()).collect());
                    }
                    for child in n.children() {
                        labels(k, child, out);
                    }
                }
                let mut out = Vec::new();
                labels(k, n.id, &mut out);
                out.join(" ")
            }
            _ => String::new(),
        };
        if d.text.as_deref() != (!text.is_empty()).then_some(text.as_str()) {
            return Err("text differs".into());
        }
    }
    Ok(())
}
fn check_roles(k: &Kernel, output: &Read) -> Result<(), String> {
    for d in &output.display {
        let n = k.node(d.node).unwrap();
        let role = if exact_kernel::ControlKind::of(n.node_type, n.props)
            == Some(exact_kernel::ControlKind::Button)
        {
            Some(Role::Button)
        } else if n.node_type == exact_kernel::NodeType::TextInput {
            Some(Role::Textbox)
        } else {
            None
        };
        let expected = role.map(|role| {
            let mut flags = flag::FOCUSABLE
                | if role == Role::Button {
                    flag::PRESSABLE
                } else {
                    flag::EDITABLE
                };
            if n.props.bool(PropId::Focusable) == Some(false) {
                flags &= !flag::FOCUSABLE;
            }
            if n.props.bool(PropId::Disabled) == Some(true) {
                flags |= flag::DISABLED;
            }
            exact_painted::RoleDrawing { role, flags }
        });
        if d.drawn_by_role != expected {
            return Err(format!("role drawing differs for {}", n.id));
        }
    }
    Ok(())
}
fn names(k: &Kernel, nodes: &[Accessible]) -> Result<(), String> {
    for a in nodes {
        let n = k.node(a.node).unwrap();
        let kind = kind_of(
            n.node_type,
            exact_kernel::ControlKind::of(n.node_type, n.props),
        )
        .unwrap();
        let role = n
            .props
            .str(PropId::AccessibilityRole)
            .map(|r| Role::authored(r).unwrap().unwrap())
            .unwrap_or(kind.role());
        if a.level.map(i64::from) != n.props.heading() {
            return Err("heading level differs".into());
        }
        if a.role != role {
            return Err("accessible role differs".into());
        }
        let mut children = n.children();
        children.retain(|&c| !k.node(c).unwrap().is_inline_run());
        if a.children.iter().map(|c| c.node).collect::<Vec<_>>() != children {
            return Err("accessible children differ".into());
        }
        fn texts(k: &Kernel, id: u32, out: &mut Vec<String>) {
            let n = k.node(id).unwrap();
            if n.is_inline_run() {
                return;
            }
            let text = if n.node_type == exact_kernel::NodeType::Text {
                n.text_runs()
                    .iter()
                    .map(|r| r.text.as_ref())
                    .collect::<String>()
            } else {
                n.props.str(PropId::Value).unwrap_or_default().into()
            };
            if !text.is_empty() {
                out.push(text);
            }
            for c in n.children() {
                texts(k, c, out);
            }
        }
        let name = n
            .props
            .str(PropId::AccessibilityLabel)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let mut out = vec![];
                if role.from_content() {
                    texts(k, n.id, &mut out);
                }
                out.join(" ")
            });
        if a.name != name {
            return Err("accessible name differs".into());
        }
        if a.platform_name != (role == Role::Button && name.is_empty()) {
            return Err("platform name mark differs".into());
        }
        names(k, &a.children)?;
    }
    Ok(())
}
#[test]
fn order_rectangles_and_paint_equal_the_kernel() {
    for path in [
        "contract/corpus/z-index.contract",
        "contract/corpus/sticky.contract",
    ] {
        let mut r = paint_fixture(path);
        for _ in 0..4 {
            let s = snapshot(r.kernel(), &[]);
            check(r.kernel(), &exact_painted::read(&s).unwrap()).unwrap();
            if path.contains("z-index") {
                press(&mut r, "advance");
            }
        }
    }
    let r=source("component Paint\n  view\n    box width=100 height=50 background-color=\"light-dark(#123456, #abcdef)\" border=\"2px solid #aabbcc\" border-radius=\"10% 8px 3px 0\"\n      text \"Ink\" color=\"#ff0000\" font-size=18\n");
    check(
        r.kernel(),
        &exact_painted::read(&snapshot(r.kernel(), &[])).unwrap(),
    )
    .unwrap();
}
#[test]
fn notes_names_roles_order_and_bounds_have_goldens() {
    let mut r = boot("apps/notes/app.contract");
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let plan = contract::compile_path(&app.join("app.contract")).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(
        plan,
        1,
        exact_core_engine::HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    engine.open("/").unwrap();
    let mut applied = Snapshot::default();
    let mut visits = r.take_router_change().unwrap().visits;
    reply(&mut r, "list", "notes.json");
    for (file, detail) in [("list", false), ("detail", true)] {
        if detail {
            press(&mut r, "row-2");
            visits = r.take_router_change().unwrap().visits;
            reply(&mut r, "detail", "note-2.json");
        }
        if detail {
            let Answered::Node(Some(node)) = engine
                .sync(Question::Find {
                    test_id: "row-2".into(),
                })
                .unwrap()
            else {
                panic!("row is present")
            };
            engine.post(Event::Press { node });
            engine.run();
        }
        let target = if detail { "detail" } else { "list" };
        let work = engine
            .take_work()
            .into_iter()
            .find(|w| w.target == target)
            .unwrap();
        let data = if detail { "note-2.json" } else { "notes.json" };
        engine.deliver(
            &work.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: std::fs::read(app.join("data").join(data)).unwrap(),
            },
        );
        let revision = engine.take_revision().unwrap().unwrap();
        applied.apply(&revision).unwrap();
        engine.acknowledge(Acknowledgement::new(
            revision.header.session,
            revision.header.revision,
            revision.header.generation,
        ));
        fn same_frame(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
            const EPS: f32 = 1.0 / 64.0 + 1e-4;
            (a.0 - b.0).abs() <= EPS
                && (a.1 - b.1).abs() <= EPS
                && (a.2 - b.2).abs() <= EPS
                && (a.3 - b.3).abs() <= EPS
        }
        fn same_accessible(a: &[Accessible], b: &[Accessible]) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| {
                    x.role == y.role
                        && x.level == y.level
                        && x.name == y.name
                        && x.platform_name == y.platform_name
                        && x.takes_input == y.takes_input
                        && x.reachable == y.reachable
                        && same_frame(x.frame, y.frame)
                        && same_accessible(&x.children, &y.children)
                })
        }
        let forest = exact_painted::read_accessibility(&applied).unwrap();
        let oracle = snapshot(r.kernel(), &visits);
        let oracle_forest = exact_painted::read_accessibility(&oracle).unwrap();
        assert!(
            same_accessible(&forest, &oracle_forest),
            "core forest differs from kernel oracle:\ncore: {forest:#?}\noracle: {oracle_forest:#?}"
        );
        names(r.kernel(), &oracle_forest).unwrap();
        check_gates(r.kernel(), &visits, &oracle_forest).unwrap();
        let drawing = exact_painted::read(&applied).unwrap();
        let whole = exact_painted::read(&oracle).unwrap();
        assert_eq!(drawing.display.len(), whole.display.len());
        assert_eq!(drawing.covered.len(), whole.covered.len());
        assert_eq!(drawing.owned.len(), whole.owned.len());
        for (a, b) in drawing.display.iter().zip(&whole.display) {
            assert_eq!(a.text, b.text);
            assert_eq!(
                a.paint.map(|mut p| {
                    p.node = 0;
                    p
                }),
                b.paint.map(|mut p| {
                    p.node = 0;
                    p
                })
            );
            assert_eq!(
                a.font.map(|mut f| {
                    f.node = 0;
                    f
                }),
                b.font.map(|mut f| {
                    f.node = 0;
                    f
                })
            );
            assert_eq!(
                a.heading.map(|mut h| {
                    h.node = 0;
                    h
                }),
                b.heading.map(|mut h| {
                    h.node = 0;
                    h
                })
            );
            assert_eq!(
                a.colour.map(|mut c| {
                    c.node = 0;
                    c
                }),
                b.colour.map(|mut c| {
                    c.node = 0;
                    c
                })
            );
            assert_eq!(a.drawn_by_role, b.drawn_by_role);
            assert!(
                same_frame(a.rectangle, b.rectangle),
                "display frame differs: core={:?} oracle={:?}",
                a.rectangle,
                b.rectangle
            );
        }
        check_covered(
            r.kernel(),
            &whole,
            &oracle
                .all_reading_order()
                .into_iter()
                .filter(|&n| oracle.inert(n))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let output = Read {
            revision: oracle.header.revision,
            accessibility: oracle_forest,
            display: vec![],
            covered: vec![],
            owned: vec![],
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/golden/{file}.txt"));
        if std::env::var_os("PAINTED_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, output.accessibility_text()).unwrap();
        }
        assert_eq!(
            output.accessibility_text(),
            std::fs::read_to_string(path).unwrap()
        );
    }
}
#[test]
fn seeded_child_order_is_refused() {
    let mut r = paint_fixture("contract/corpus/z-index.contract");
    press(&mut r, "advance");
    press(&mut r, "advance");
    let s = snapshot(r.kernel(), &[]);
    let mut output = exact_painted::read(&s).unwrap();
    check(r.kernel(), &output).unwrap();
    let preorder = s.all_reading_order();
    output
        .display
        .sort_by_key(|d| preorder.iter().position(|&n| n == d.node).unwrap());
    assert!(check(r.kernel(), &output)
        .unwrap_err()
        .contains("paint order"));
}
#[test]
fn seeded_missing_ancestor_offsets_is_refused() {
    let r=source("component Offset\n  view\n    box padding=12\n      box padding=7\n        text \"Offset\"\n");
    let s = snapshot(r.kernel(), &[]);
    let mut output = exact_painted::read(&s).unwrap();
    check(r.kernel(), &output).unwrap();
    for d in &mut output.display {
        let n = s.item(d.node).unwrap().node;
        d.rectangle = (n.x, n.y, n.width, n.height);
    }
    assert!(check(r.kernel(), &output).unwrap_err().contains("frame"));
}
#[test]
fn forma_starter_compiles_after_its_dials_inherit() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/forma-starter/app.contract");
    let plan = contract::compile_path(&path).unwrap();
    assert!(!plan.nodes.is_empty());
}

#[test]
fn raised_earlier_button_takes_the_painted_hit() {
    let r = source("component Overlap\n  view\n    box position=\"relative\" width=100 height=100\n      button appearance=\"none\" position=\"absolute\" width=100 height=100 z-index=2 testId=\"raised\"\n        text \"A\"\n      button appearance=\"none\" position=\"absolute\" width=100 height=100 z-index=1\n        text \"B\"\n");
    let k = r.kernel();
    let raised = k
        .node_by_key(k.find_first_by_test_id("raised").unwrap())
        .unwrap()
        .id;
    let s = snapshot(k, &[]);
    check(k, &exact_painted::read(&s).unwrap()).unwrap();
    // Probe the kernel's resolved order and window frames, independently of the snapshot.
    let top = oracle_order(k).into_iter().rev().find(|&id| {
        let n = k.node(id).unwrap();
        let f = n.frame;
        n.node_type == exact_kernel::NodeType::Pressable
            && 50. >= f.x
            && 50. < f.x + f.width
            && 50. >= f.y
            && 50. < f.y + f.height
    });
    assert_eq!(top, Some(raised));
    assert_eq!(s.hit(50., 50., &|_| (0., 0.)), top);
}

#[test]
fn covered_button_entry_keeps_its_content_name() {
    let r = source("component Entry\n  view\n    button appearance=\"none\" width=100 height=100\n      text \"Entry\"\n");
    let mut t = walk(r.kernel(), &Facts::default()).unwrap();
    let node = t.roots[0];
    t.sides
        .entries
        .insert(1, (Entry::new(1, node, node, 0, 0, 0, 0, 0), "/".into()));
    let mut p = Producer::new(1, 1).unwrap();
    let mut s = Snapshot::default();
    s.apply(&p.next(t.clone()).unwrap().unwrap()).unwrap();
    let first = exact_painted::read(&s).unwrap();
    assert_eq!(first.accessibility[0].name, "Entry");
    assert!(first.accessibility[0].reachable && first.accessibility[0].takes_input);
    p.acknowledge(&Acknowledgement::new(1, s.header.revision, 1))
        .unwrap();
    t.sides
        .entries
        .insert(2, (Entry::new(2, 0, 0, 1, 0, 0, 0, 0), "/next".into()));
    s.apply(&p.next(t).unwrap().unwrap()).unwrap();
    let covered = exact_painted::read(&s).unwrap();
    assert!(
        covered.display.is_empty(),
        "covered content must await a transition"
    );
    check_covered(r.kernel(), &covered, &oracle_order(r.kernel())).unwrap();
    names(r.kernel(), &covered.accessibility).unwrap();
    let a = &covered.accessibility[0];
    assert_eq!(a.name, "Entry");
    assert!(!a.reachable && !a.takes_input && !s.reading_order().contains(&node));
    assert_eq!(s.hit(50., 50., &|_| (0., 0.)), None);
    assert!(s
        .resolve(&Target::new(
            s.header.revision,
            node,
            s.item(node).unwrap().node.generation
        ))
        .is_err());
}

#[test]
fn style_only_border_uses_the_kernel_medium_width() {
    let r = source("component Border\n  view\n    box width=100 height=50 border-top-style=\"solid\" border-top-color=\"#123456\"\n");
    let n = r.kernel().node(r.roots()[0]).unwrap();
    assert_eq!(
        n.style.border_style_top,
        exact_kernel::generated::BorderStyle::Solid
    );
    assert!(!n.style.mask.has(StyleId::BorderWidthTop));
    assert_eq!(
        n.style.border_widths_in(&r.kernel().env_of(n.id)),
        [3., 0., 0., 0.]
    );
    check(
        r.kernel(),
        &exact_painted::read(&snapshot(r.kernel(), &[])).unwrap(),
    )
    .unwrap();
}

#[test]
fn border_styles_resolve_widths_and_colours_before_the_oracle() {
    for style in ["solid", "inset", "dotted", "dashed", "none", "hidden"] {
        let r = source(&format!("component Border\n  view\n    box width=100 height=50 border-style=\"{style}\" border-color=\"light-dark(#123456, #abcdef)\"\n"));
        let output = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
        check(r.kernel(), &output).unwrap();
        assert_eq!(
            output.display[0].paint.is_some(),
            !matches!(style, "none" | "hidden")
        );
    }
}

#[test]
fn core_snapshot_refuses_a_style_only_border() {
    for side in ["top", "right", "bottom", "left"] {
        let r = source(&format!(
            "component Border\n  view\n    box border-{side}-style=\"solid\"\n"
        ));
        assert!(Revision::after(r.kernel(), 1, 0)
            .unwrap_err()
            .contains("publish through a producer"));
    }
}

#[test]
fn transparent_background_costs_no_row_or_layer() {
    let revision = |style: &str| {
        let r = source(&format!(
            "component Empty\n  view\n    box width=100 height=50 {style}\n"
        ));
        Producer::new(1, 1)
            .unwrap()
            .publish(r.kernel(), &Facts::default())
            .unwrap()
            .unwrap()
    };
    let plain = revision("");
    for colour in ["#ff000000", "light-dark(#ff000000, #00ff0000)"] {
        let transparent = revision(&format!("background-color=\"{colour}\""));
        assert_eq!(transparent.size(), plain.size());
        assert!(transparent.paints.is_empty());
        let mut s = Snapshot::default();
        s.apply(&transparent).unwrap();
        assert_eq!(
            s.tier(transparent.nodes[0].node, Host::Painted),
            Some(Tier::Nothing)
        );
    }
    for colour in [
        "light-dark(#ff000000, #00ff00)",
        "light-dark(#ff0000, #00ff0000)",
    ] {
        assert_eq!(
            revision(&format!("background-color=\"{colour}\""))
                .paints
                .len(),
            1
        );
    }
}

fn missing_paint_row(style: &str) {
    let r = source(&format!(
        "component Paint\n  view\n    box width=100 height=50 color=\"#123456\" {style}\n"
    ));
    let s = snapshot(r.kernel(), &[]);
    let mut output = exact_painted::read(&s).unwrap();
    check(r.kernel(), &output).unwrap();
    assert!(output.display.iter().any(|d| d.paint.is_some()));
    for d in &mut output.display {
        d.paint = None;
    }
    assert!(
        check(r.kernel(), &output)
            .unwrap_err()
            .contains("paint row"),
        "{style}"
    );
}
#[test]
fn seeded_missing_radius_row_is_refused() {
    missing_paint_row("border-radius=8");
}
#[test]
fn seeded_missing_currentcolor_row_is_refused() {
    missing_paint_row("background-color=\"currentcolor\"");
}
#[test]
fn seeded_missing_style_only_border_row_is_refused() {
    missing_paint_row("border-top-style=\"solid\"");
}

#[test]
fn empty_button_name_is_refused_before_the_platform() {
    let error =
        contract::compile("component Symbol\n  view\n    button width=40 height=34\n").unwrap_err();
    assert_eq!(error.id, "lower-control-unnamed");
    assert!(error.message.contains("aria-label"));
}

#[test]
fn native_label_is_drawn_by_its_control() {
    let r = source("component Native\n  view\n    button width=390\n      text \"Save\"\n");
    let s = snapshot(r.kernel(), &[]);
    let output = exact_painted::read(&s).unwrap();
    assert_eq!(output.display.len(), 1);
    assert_eq!(output.display[0].text.as_deref(), Some("Save"));
    assert_eq!(output.owned.len(), 1);
    assert_eq!(output.owned[0].1, output.display[0].node);
    assert!(output.display_text().contains("owned="));
    check(r.kernel(), &output).unwrap();
}

#[test]
fn native_controls_are_marked_for_role_drawing() {
    for kind in [
        exact_kernel::NodeType::Control,
        exact_kernel::NodeType::TextInput,
    ] {
        let k = native_control(kind);
        let output = exact_painted::read(&snapshot(&k, &[])).unwrap();
        let mark = output.display[0].drawn_by_role.unwrap();
        assert_ne!(mark.flags & flag::DISABLED, 0);
        assert!(output.display[0].paint.is_none());
        check(&k, &output).unwrap();
    }
}

fn native_control(kind: exact_kernel::NodeType) -> Kernel {
    use exact_kernel::{Op, StyleProps, StyleValue};
    let mut k = Kernel::with_monospace();
    let mut style = StyleProps::default();
    style
        .set_dynamic(StyleId::Width, &StyleValue::Number(100.))
        .unwrap();
    style
        .set_dynamic(StyleId::Height, &StyleValue::Number(34.))
        .unwrap();
    k.apply(
        0,
        1,
        &[
            Op::CreateView {
                id: 1,
                node_type: kind,
            },
            Op::SetProp {
                id: 1,
                prop: PropId::Type,
                value: "button".into(),
            },
            Op::SetProp {
                id: 1,
                prop: PropId::Disabled,
                value: true.into(),
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(style),
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    k.compute_layout(1, exact_kernel::Offer::definite(390., 844.))
        .unwrap();
    k
}

#[test]
fn seeded_unmarked_native_control_is_refused() {
    let k = native_control(exact_kernel::NodeType::Control);
    let mut output = exact_painted::read(&snapshot(&k, &[])).unwrap();
    check(&k, &output).unwrap();
    assert!(output.display[0].drawn_by_role.take().is_some());
    assert!(check(&k, &output).unwrap_err().contains("role drawing"));
}

#[test]
fn seeded_wrong_role_state_is_refused() {
    let k = native_control(exact_kernel::NodeType::Control);
    let mut output = exact_painted::read(&snapshot(&k, &[])).unwrap();
    check(&k, &output).unwrap();
    output.display[0].drawn_by_role.as_mut().unwrap().flags &= !flag::DISABLED;
    assert!(check(&k, &output).unwrap_err().contains("role drawing"));
}

#[test]
fn seeded_missing_platform_name_mark_is_refused() {
    let k = native_control(exact_kernel::NodeType::Control);
    let mut output = exact_painted::read(&snapshot(&k, &[])).unwrap();
    names(&k, &output.accessibility).unwrap();
    output.accessibility[0].platform_name = false;
    assert!(names(&k, &output.accessibility)
        .unwrap_err()
        .contains("platform name"));
}

#[test]
fn seeded_empty_text_frame_is_refused() {
    let r = source("component Placement\n  view\n    text \"Placed\"\n");
    let s = snapshot(r.kernel(), &[]);
    exact_painted::read(&s).unwrap();
    for dimension in [0, 1] {
        let mut t = s.tables();
        if dimension == 0 {
            t.items[0].node.width = 0.;
        } else {
            t.items[0].node.height = 0.;
        }
        let mut broken = Snapshot::default();
        broken
            .apply(&Producer::new(1, 1).unwrap().next(t).unwrap().unwrap())
            .unwrap();
        exact_painted::read_accessibility(&broken).unwrap();
        assert!(exact_painted::read(&broken)
            .unwrap_err()
            .contains("publish text placement"));
    }
}

#[test]
fn seeded_covered_content_drawn_without_a_transition_is_refused() {
    let r = source("component Covered\n  view\n    text \"Covered\"\n");
    let s = snapshot(r.kernel(), &[]);
    let before = exact_painted::read(&s).unwrap();
    let mut t = s.tables();
    let node = t.roots[0];
    t.sides
        .entries
        .insert(1, (Entry::new(1, node, node, 0, 0, 0, 0, 0), "/".into()));
    t.sides
        .entries
        .insert(2, (Entry::new(2, 0, 0, 1, 0, 0, 0, 0), "/next".into()));
    let mut s = Snapshot::default();
    s.apply(&Producer::new(1, 1).unwrap().next(t).unwrap().unwrap())
        .unwrap();
    let mut output = exact_painted::read(&s).unwrap();
    check_covered(r.kernel(), &output, &[node]).unwrap();
    output.display = before.display;
    assert!(check_covered(r.kernel(), &output, &[node])
        .unwrap_err()
        .contains("paint order"));
    output.display.clear();
    output.covered.clear();
    assert!(check_covered(r.kernel(), &output, &[node])
        .unwrap_err()
        .contains("covered nodes"));
}

#[test]
fn seeded_control_label_dropped_from_its_item_is_refused() {
    let r = source("component Native\n  view\n    button width=100\n      text \"Save\"\n");
    let mut output = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
    check(r.kernel(), &output).unwrap();
    output.display[0].text = None;
    assert!(check(r.kernel(), &output)
        .unwrap_err()
        .contains("text differs"));
}

#[test]
fn seeded_owned_label_omitted_silently_is_refused() {
    let r = source("component Native\n  view\n    button\n      text \"Save\"\n");
    let mut output = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
    check(r.kernel(), &output).unwrap();
    output.owned.clear();
    assert!(check(r.kernel(), &output)
        .unwrap_err()
        .contains("control-owned"));
}

#[test]
fn the_whole_control_face_is_owned_through_nested_nodes() {
    let r = source(
        "component Native\n  view\n    button aria-label=\"Accessible\"\n      text \"Face\"\n",
    );
    for kind in [Kind::Box, Kind::Button] {
        let mut tables = walk(r.kernel(), &Facts::default()).unwrap();
        let control = &mut tables.items[0];
        let owner = control.node.node;
        let children = std::mem::replace(&mut control.children, vec![999]);
        let text = children[0];
        tables.items.push(Item {
            node: Node::new(999, 1, kind as u32, kind.flags(), 0., 0., 0., 0.),
            children,
        });
        let mut s = Snapshot::default();
        s.apply(&Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap())
            .unwrap();
        let output = exact_painted::read(&s).unwrap();
        assert_eq!(output.display.len(), 1);
        assert_eq!(output.display[0].text.as_deref(), Some("Face"));
        assert_eq!(output.accessibility[0].name, "Accessible");
        assert_eq!(output.owned, vec![(999, owner), (text, owner)]);
    }
}

#[test]
fn headings_use_the_kernel_level_default_style_and_authored_overrides() {
    for level in 1..=6 {
        for authored in ["", "font-size=19 font-weight=500"] {
            let r = source(&format!("component Title\n  view\n    text \"Title\" role=\"heading\" aria-level={level} {authored}\n"));
            let output = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
            check(r.kernel(), &output).unwrap();
            names(r.kernel(), &output.accessibility).unwrap();
            assert!(output
                .accessibility_text()
                .contains(&format!("level={level}")));
        }
    }
}
#[test]
fn seeded_heading_semantics_and_style_are_refused_by_the_kernel_comparison() {
    let r = source("component Title\n  view\n    h2 \"Title\"\n");
    let original = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
    check(r.kernel(), &original).unwrap();
    names(r.kernel(), &original.accessibility).unwrap();
    let mut output = original.clone();
    output.accessibility[0].level = Some(6);
    assert_eq!(
        names(r.kernel(), &output.accessibility).unwrap_err(),
        "heading level differs"
    );
    let mut output = original.clone();
    output.display[0].heading.as_mut().unwrap().weight = 100;
    assert_eq!(
        check(r.kernel(), &output).unwrap_err(),
        "heading text style differs"
    );
    let mut output = original;
    output.display[0].heading = None;
    assert_eq!(
        check(r.kernel(), &output).unwrap_err(),
        "heading text style differs"
    );
}
