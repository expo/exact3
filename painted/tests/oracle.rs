mod support;
use exact_painted::{Accessible, Read};
use exact_scene::*;
use support::*;

fn check_snapshot(s: &Snapshot, output: &Read) -> Result<(), String> {
    let order = s.paint_order();
    let covered: Vec<u32> = order
        .iter()
        .copied()
        .filter(|&n| s.navigation_covered(n))
        .collect();
    if output.covered != covered {
        return Err("covered nodes differ".into());
    }
    let owner = |node: u32| -> Option<u32> {
        let mut at = s.parent(node);
        let mut owner = None;
        while let Some(p) = at {
            if Kind::of(s.item(p)?.node.kind)?.drawn_by_role() {
                owner = Some(p);
            }
            at = s.parent(p);
        }
        owner
    };
    let owned: Vec<_> = order
        .iter()
        .copied()
        .filter(|n| !covered.contains(n))
        .filter_map(|n| owner(n).map(|c| (n, c)))
        .collect();
    if output.owned != owned {
        return Err("control-owned nodes differ".into());
    }
    let expected_display: Vec<u32> = order
        .into_iter()
        .filter(|n| !covered.contains(n) && owner(*n).is_none())
        .collect();
    if output.display.iter().map(|d| d.node).collect::<Vec<_>>() != expected_display {
        return Err("paint order differs".into());
    }
    for d in &output.display {
        if d.rectangle != s.window_frame(d.node).unwrap() {
            return Err(format!("frame differs for {}", d.node));
        }
        if d.paint != s.row::<Paint>(d.node).map(|(p, _)| *p) {
            return Err(format!("paint row differs for {}", d.node));
        }
        let rec = s.item(d.node).unwrap().node;
        let kind = Kind::of(rec.kind).unwrap();
        let expected_role = kind.drawn_by_role().then_some(exact_painted::RoleDrawing {
            role: kind.role(),
            flags: rec.flags,
        });
        if d.drawn_by_role != expected_role {
            return Err(format!("role drawing differs for {}", d.node));
        }
        if d.heading != s.row::<Heading>(d.node).map(|(h, _)| *h) {
            return Err("heading text style differs".into());
        }
    }
    Ok(())
}

fn check_accessible(s: &Snapshot, nodes: &[Accessible]) -> Result<(), String> {
    for a in nodes {
        let role = s.role(a.node).unwrap();
        if a.role != role {
            return Err("accessible role differs".into());
        }
        if a.level != s.row::<Heading>(a.node).map(|(h, _)| h.level) {
            return Err("heading level differs".into());
        }
        let name = s.content_name(a.node).unwrap();
        if a.name != name {
            return Err("accessible name differs".into());
        }
        if a.platform_name != (role == Role::Button && name.is_empty()) {
            return Err("platform name mark differs".into());
        }
        check_accessible(s, &a.children)?;
    }
    Ok(())
}

#[test]
fn order_rectangles_and_paint_equal_the_scene() {
    for path in [
        "contract/corpus/z-index.contract",
        "contract/corpus/sticky.contract",
    ] {
        let mut r = boot(path);
        for _ in 0..4 {
            let s = r.snapshot();
            check_snapshot(s, &exact_painted::read(s).unwrap()).unwrap();
            if path.contains("z-index") {
                press(&mut r, "advance");
            }
        }
    }
    let r = source("component Paint\n  view\n    box width=100 height=50 background-color=\"light-dark(#123456, #abcdef)\" border=\"2px solid #aabbcc\" border-radius=\"10% 8px 3px 0\"\n      text \"Ink\" color=\"#ff0000\" font-size=18\n");
    let s = r.snapshot();
    let out = exact_painted::read(s).unwrap();
    check_snapshot(s, &out).unwrap();
    assert!(out.display[0].paint.is_some());
}

#[test]
fn notes_names_roles_order_and_bounds_hold_across_navigation() {
    let mut r = boot("apps/notes/app.contract");
    reply(&mut r, "list", "notes.json");
    for detail in [false, true] {
        if detail {
            press(&mut r, "row-2");
            reply(&mut r, "detail", "note-2.json");
        }
        let s = r.snapshot();
        let forest = exact_painted::read_accessibility(s).unwrap();
        check_accessible(s, &forest).unwrap();
        let drawing = exact_painted::read(s).unwrap();
        check_snapshot(s, &drawing).unwrap();
        if detail {
            assert!(!drawing.covered.is_empty());
        }
    }
}

#[test]
fn seeded_child_order_is_refused() {
    let mut r = boot("contract/corpus/z-index.contract");
    press(&mut r, "advance");
    press(&mut r, "advance");
    let s = r.snapshot();
    let mut output = exact_painted::read(s).unwrap();
    check_snapshot(s, &output).unwrap();
    let preorder = s.all_reading_order();
    output
        .display
        .sort_by_key(|d| preorder.iter().position(|&n| n == d.node).unwrap());
    assert!(check_snapshot(s, &output)
        .unwrap_err()
        .contains("paint order"));
}

#[test]
fn seeded_missing_ancestor_offsets_is_refused() {
    let r = source("component Offset\n  view\n    box padding=12\n      box padding=7\n        text \"Offset\"\n");
    let s = r.snapshot();
    let mut output = exact_painted::read(s).unwrap();
    check_snapshot(s, &output).unwrap();
    for d in &mut output.display {
        let n = s.item(d.node).unwrap().node;
        d.rectangle = (n.x, n.y, n.width, n.height);
    }
    assert!(check_snapshot(s, &output).unwrap_err().contains("frame"));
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
    let raised = r.find("raised");
    let s = r.snapshot();
    check_snapshot(s, &exact_painted::read(s).unwrap()).unwrap();
    assert_eq!(s.hit(50., 50., &|_| (0., 0.)), Some(raised));
}

#[test]
fn covered_button_entry_keeps_its_content_name() {
    let r = source("component Entry\n  view\n    button appearance=\"none\" width=100 height=100\n      text \"Entry\"\n");
    let mut t = r.snapshot().tables();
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
    check_snapshot(&s, &covered).unwrap();
    check_accessible(&s, &covered.accessibility).unwrap();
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
fn border_styles_resolve_widths_and_colours() {
    for style in ["solid", "inset", "dotted", "dashed", "none", "hidden"] {
        let r = source(&format!("component Border\n  view\n    box width=100 height=50 border-style=\"{style}\" border-color=\"light-dark(#123456, #abcdef)\"\n"));
        let s = r.snapshot();
        let output = exact_painted::read(s).unwrap();
        check_snapshot(s, &output).unwrap();
        assert_eq!(
            output.display[0].paint.is_some(),
            !matches!(style, "none" | "hidden")
        );
    }
}

#[test]
fn transparent_background_costs_no_row_or_layer() {
    let revision = |style: &str| {
        let r = source(&format!(
            "component Empty\n  view\n    box width=100 height=50 {style}\n"
        ));
        r.last_revision.clone().unwrap()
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
    let s = r.snapshot();
    let mut output = exact_painted::read(s).unwrap();
    check_snapshot(s, &output).unwrap();
    assert!(output.display.iter().any(|d| d.paint.is_some()));
    for d in &mut output.display {
        d.paint = None;
    }
    assert!(
        check_snapshot(s, &output)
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
fn seeded_missing_background_row_is_refused() {
    missing_paint_row("background-color=\"#123456\"");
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
    let s = r.snapshot();
    let output = exact_painted::read(s).unwrap();
    assert_eq!(output.display.len(), 1);
    assert_eq!(output.display[0].text.as_deref(), Some("Save"));
    assert_eq!(output.owned.len(), 1);
    assert_eq!(output.owned[0].1, output.display[0].node);
    assert!(output.display_text().contains("owned="));
    check_snapshot(s, &output).unwrap();
}

fn native_control_snapshot(kind: Kind) -> Snapshot {
    let tables = Tables {
        roots: vec![1],
        items: vec![Item {
            node: Node::new(1, 1, kind as u32, kind.flags() | flag::DISABLED, 0., 0., 100., 34.),
            children: vec![],
        }],
        ..Tables::default()
    };
    let mut s = Snapshot::default();
    s.apply(&Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap())
        .unwrap();
    s
}

#[test]
fn native_controls_are_marked_for_role_drawing() {
    for kind in [Kind::Button, Kind::Field] {
        let s = native_control_snapshot(kind);
        let output = exact_painted::read(&s).unwrap();
        let mark = output.display[0].drawn_by_role.unwrap();
        assert_ne!(mark.flags & flag::DISABLED, 0);
        assert!(output.display[0].paint.is_none());
        check_snapshot(&s, &output).unwrap();
    }
}

#[test]
fn seeded_unmarked_native_control_is_refused() {
    let s = native_control_snapshot(Kind::Button);
    let mut output = exact_painted::read(&s).unwrap();
    check_snapshot(&s, &output).unwrap();
    assert!(output.display[0].drawn_by_role.take().is_some());
    assert!(check_snapshot(&s, &output).unwrap_err().contains("role drawing"));
}

#[test]
fn seeded_wrong_role_state_is_refused() {
    let s = native_control_snapshot(Kind::Button);
    let mut output = exact_painted::read(&s).unwrap();
    check_snapshot(&s, &output).unwrap();
    output.display[0].drawn_by_role.as_mut().unwrap().flags &= !flag::DISABLED;
    assert!(check_snapshot(&s, &output).unwrap_err().contains("role drawing"));
}

#[test]
fn seeded_missing_platform_name_mark_is_refused() {
    let s = native_control_snapshot(Kind::Button);
    let mut output = exact_painted::read(&s).unwrap();
    check_accessible(&s, &output.accessibility).unwrap();
    output.accessibility[0].platform_name = false;
    assert!(check_accessible(&s, &output.accessibility)
        .unwrap_err()
        .contains("platform name"));
}

#[test]
fn seeded_empty_text_frame_is_refused() {
    let r = source("component Placement\n  view\n    text \"Placed\"\n");
    let s = r.snapshot();
    exact_painted::read(s).unwrap();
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
    let before = exact_painted::read(r.snapshot()).unwrap();
    let mut t = r.snapshot().tables();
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
    check_snapshot(&s, &output).unwrap();
    output.display = before.display;
    assert!(check_snapshot(&s, &output)
        .unwrap_err()
        .contains("paint order"));
    output.display.clear();
    output.covered.clear();
    assert!(check_snapshot(&s, &output)
        .unwrap_err()
        .contains("covered nodes"));
}

#[test]
fn seeded_owned_label_omitted_silently_is_refused() {
    let r = source("component Native\n  view\n    button\n      text \"Save\"\n");
    let s = r.snapshot();
    let mut output = exact_painted::read(s).unwrap();
    check_snapshot(s, &output).unwrap();
    output.owned.clear();
    assert!(check_snapshot(s, &output)
        .unwrap_err()
        .contains("control-owned"));
}

#[test]
fn the_whole_control_face_is_owned_through_nested_nodes() {
    let r = source(
        "component Native\n  view\n    button aria-label=\"Accessible\"\n      text \"Face\"\n",
    );
    for kind in [Kind::Box, Kind::Button] {
        let mut tables = r.snapshot().tables();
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
fn headings_use_the_level_default_style_and_authored_overrides() {
    for level in 1..=6 {
        for authored in ["", "font-size=19 font-weight=500"] {
            let r = source(&format!("component Title\n  view\n    text \"Title\" role=\"heading\" aria-level={level} {authored}\n"));
            let s = r.snapshot();
            let output = exact_painted::read(s).unwrap();
            check_snapshot(s, &output).unwrap();
            check_accessible(s, &output.accessibility).unwrap();
            assert!(output
                .accessibility_text()
                .contains(&format!("level={level}")));
        }
    }
}

#[test]
fn seeded_heading_semantics_and_style_are_refused() {
    let r = source("component Title\n  view\n    h2 \"Title\"\n");
    let s = r.snapshot();
    let original = exact_painted::read(s).unwrap();
    check_snapshot(s, &original).unwrap();
    check_accessible(s, &original.accessibility).unwrap();
    let mut output = original.clone();
    output.accessibility[0].level = Some(6);
    assert_eq!(
        check_accessible(s, &output.accessibility).unwrap_err(),
        "heading level differs"
    );
    let mut output = original.clone();
    output.display[0].heading.as_mut().unwrap().weight = 100;
    assert_eq!(
        check_snapshot(s, &output).unwrap_err(),
        "heading text style differs"
    );
    let mut output = original;
    output.display[0].heading = None;
    assert_eq!(
        check_snapshot(s, &output).unwrap_err(),
        "heading text style differs"
    );
}
