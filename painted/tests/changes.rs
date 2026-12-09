mod support;
// Extend the scene's existing fresh-walk property and its real slice driver.
#[rustfmt::skip]
#[path = "../../scene/tests/changes.rs"]
mod scene_changes;
use exact_painted::Read;
use exact_scene::*;
use support::*;

fn output(s: &Snapshot) -> Result<Read, String> {
    exact_painted::read(s).map(|mut out| {
        out.revision = 0;
        out
    })
}
fn fresh(t: Tables) -> Snapshot {
    let mut s = Snapshot::default();
    s.apply(&Producer::new(1, 1).unwrap().next(t).unwrap().unwrap())
        .unwrap();
    s
}
fn same(s: &Snapshot, t: Tables) -> Result<(), String> {
    let fresh = fresh(t);
    if exact_painted::read_accessibility(s) == exact_painted::read_accessibility(&fresh)
        && output(s) == output(&fresh)
    {
        Ok(())
    } else {
        Err("reader output differs from a whole snapshot".into())
    }
}
#[test]
fn every_notes_slice_change_reads_like_a_whole_snapshot() {
    let checked = scene_changes::notes(scene_changes::Seed::Unseeded);
    assert_eq!(checked.refused, None);
    let mut p = Producer::new(1, 1).unwrap();
    let mut s = Snapshot::default();
    for t in checked.applied {
        if let Some(r) = p.next(t.clone()).unwrap() {
            s.apply(&r).unwrap();
            same(&s, t).unwrap();
            p.acknowledge(&Acknowledgement::new(1, r.header.revision, 1))
                .unwrap();
        }
    }
}
const PAINT:&str="component Paint\n  state red = false\n  action change\n    red = !red\n  view\n    button appearance=\"none\" press=change testId=\"change\"\n      box width=30 height=20 background-color=(red ? \"#ff0000\" : \"#0000ff\")\n        text \"Change\"\n";
fn paint_change() -> (Snapshot, Revision, Tables) {
    let mut r = source(PAINT);
    let mut p = Producer::new(1, 1).unwrap();
    let first = p.publish(r.kernel(), &Facts::default()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    p.acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    press(&mut r, "change");
    let tables = walk(r.kernel(), &Facts::default()).unwrap();
    (
        s,
        p.publish(r.kernel(), &Facts::default()).unwrap().unwrap(),
        tables,
    )
}
#[test]
fn a_paint_only_change_changes_only_its_table() {
    let (mut s, r, t) = paint_change();
    assert_eq!(r.header.tables, 1 << Table::Paint as u32);
    assert_eq!(r.paints.len(), 1);
    assert!(r.nodes.is_empty() && r.removals.is_empty());
    s.apply(&r).unwrap();
    same(&s, t).unwrap();
}
#[test]
fn seeded_paint_row_dropped_on_a_change_is_refused() {
    let (s, mut r, t) = paint_change();
    let mut normal = s.clone();
    normal.apply(&r).unwrap();
    same(&normal, t.clone()).unwrap();
    r.paints.clear();
    let mut mutated = s;
    mutated.apply(&r).unwrap();
    assert!(same(&mutated, t).unwrap_err().contains("whole snapshot"));
}
#[test]
fn seeded_covered_entry_reported_reachable_is_refused() {
    let mut r = boot("apps/notes/app.contract");
    reply(&mut r, "list", "notes.json");
    press(&mut r, "row-2");
    let visits = r.visits();
    reply(&mut r, "detail", "note-2.json");
    let s = snapshot(r.kernel(), &visits);
    let mut accessibility = exact_painted::read_accessibility(&s).unwrap();
    check_gates(r.kernel(), &visits, &accessibility).unwrap();
    fn seed(nodes: &mut [exact_painted::Accessible]) -> usize {
        let mut changed = 0;
        for n in nodes {
            if !n.reachable {
                n.reachable = true;
                changed += 1;
            }
            changed += seed(&mut n.children);
        }
        changed
    }
    assert!(seed(&mut accessibility) > 0);
    assert!(check_gates(r.kernel(), &visits, &accessibility)
        .unwrap_err()
        .contains("covered"));
}
#[test]
fn seeded_unused_paint_row_grows_hello_and_is_refused() {
    let r = boot("apps/hello/app.contract");
    let mut revision = Producer::new(1, 1)
        .unwrap()
        .publish(r.kernel(), &Facts::default())
        .unwrap()
        .unwrap();
    let check = |r: &Revision| {
        if r.size() <= 115 {
            Ok(())
        } else {
            Err("hello snapshot grows")
        }
    };
    check(&revision).unwrap();
    assert!(
        revision.paints.is_empty() && revision.stacking.is_empty() && revision.colours.is_empty()
    );
    revision.paints.push(Paint::new(
        r.roots()[0],
        0,
        0,
        0.,
        0,
        0,
        0.,
        0,
        0,
        0.,
        0,
        0,
        0.,
        0,
        0,
        0.,
        0.,
        0.,
        0.,
        0.,
        0.,
        0.,
        0.,
    ));
    assert_eq!(check(&revision), Err("hello snapshot grows"));
}
#[test]
fn generated_boundary_exposes_sparse_arrays() {
    let r = source(PAINT);
    let revision = Producer::new(1, 1)
        .unwrap()
        .publish(r.kernel(), &Facts::default())
        .unwrap()
        .unwrap();
    assert_eq!(revision.array(Array::Paints).1, 1);
    assert_eq!(revision.array(Array::Stacking).1, revision.stacking.len());
    assert_eq!(revision.array(Array::Colours).1, revision.colours.len());
    assert_eq!(
        revision.array(Array::Paints).0,
        revision.paints.as_ptr().cast()
    );
    assert!(C_HEADER.contains("int64_t rank;"));
    assert!(SWIFT.contains("var stacking: UnsafeBufferPointer<ExactScenePaintOrder>"));
    assert_eq!(std::mem::size_of::<Paint>(), 92);
    assert_eq!(std::mem::size_of::<PaintOrder>(), 24);
    assert_eq!(std::mem::size_of::<TextColour>(), 12);
}

#[test]
fn paint_removal_and_text_colour_changes_use_the_same_keyed_rule() {
    let mut r=source("component Paint\n  state on = true\n  action change\n    on = !on\n  view\n    button appearance=\"none\" testId=\"change\" press=change\n      box width=30 height=20 background-color=(on ? \"#ff0000\" : \"#00000000\")\n        text \"Change\" color=(on ? \"#ff0000\" : \"#0000ff\")\n");
    let mut p = Producer::new(1, 1).unwrap();
    let first = p.publish(r.kernel(), &Facts::default()).unwrap().unwrap();
    let mut s = Snapshot::default();
    s.apply(&first).unwrap();
    let painted = first.paints[0].node;
    assert_eq!(s.tier(painted, Host::Painted), Some(Tier::Layer));
    assert_eq!(s.tier(painted, Host::Uikit), Some(Tier::View));
    p.acknowledge(&Acknowledgement::new(1, first.header.revision, 1))
        .unwrap();
    press(&mut r, "change");
    let change = p.publish(r.kernel(), &Facts::default()).unwrap().unwrap();
    assert_eq!(
        change.header.tables,
        (1 << Table::Paint as u32) | (1 << Table::TextColour as u32)
    );
    assert_eq!(change.removals.len(), 1);
    assert_eq!(
        (change.removals[0].table, change.removals[0].key),
        (Table::Paint as u32, u64::from(painted))
    );
    assert_eq!(change.colours.len(), 1);
    s.apply(&change).unwrap();
    same(&s, walk(r.kernel(), &Facts::default()).unwrap()).unwrap();
    assert_eq!(s.tier(painted, Host::Painted), Some(Tier::Nothing));
}

#[test]
fn missing_revision_clips_and_unsupported_colours_refuse_with_a_fix() {
    assert!(exact_painted::read(&Snapshot::default())
        .unwrap_err()
        .contains("apply a whole snapshot"));
    let r = boot("apps/hello/app.contract");
    let read = exact_painted::read(&snapshot(r.kernel(), &[])).unwrap();
    read.require_clips().unwrap();
    assert_eq!(read.display_text(), read.clone().display_text());
    let mut wide_kernel = exact_kernel::Kernel::with_monospace();
    let mut wide_style = exact_kernel::StyleProps::default();
    wide_style.background_color =
        Some(exact_kernel::style::ColorValue::parse_light_dark("color(display-p3 1 0 0)").unwrap());
    wide_style.mask.set(exact_kernel::StyleId::BackgroundColor);
    wide_kernel
        .apply(
            1,
            1,
            &[
                exact_kernel::Op::CreateView {
                    id: 1,
                    node_type: exact_kernel::NodeType::View,
                },
                exact_kernel::Op::SetStyle {
                    id: 1,
                    patch: Box::new(wide_style),
                },
                exact_kernel::Op::AttachRoot { id: 1 },
            ],
        )
        .unwrap();
    let error = Producer::new(1, 1)
        .unwrap()
        .publish(&wide_kernel, &Facts::default())
        .unwrap_err();
    assert!(error.contains("add its colour record"));
    for text in [
        "text \"Ink\" color=\"#123456\"",
        "box background-color=\"#123456\"",
        "box position=\"relative\" z-index=2",
    ] {
        let r = source(&format!("component Core\n  view\n    {text}\n"));
        assert!(Revision::after(r.kernel(), 1, 0)
            .unwrap_err()
            .contains("publish through a producer"));
    }
}

#[test]
fn stacking_and_text_colour_each_change_only_their_own_table() {
    for (box_style, text_style, table) in [
        (
            "position=\"relative\" z-index=(on ? 2 : 1)",
            "",
            Table::PaintOrder,
        ),
        (
            "",
            "color=(on ? \"#ff0000\" : \"#0000ff\")",
            Table::TextColour,
        ),
    ] {
        let mut runner = source(&format!("component Side\n  state on = true\n  action change\n    on = !on\n  view\n    button appearance=\"none\" press=change testId=\"change\"\n      box width=30 height=20 {box_style}\n        text \"Change\" {text_style}\n"));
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
        press(&mut runner, "change");
        let change = producer
            .publish(runner.kernel(), &Facts::default())
            .unwrap()
            .unwrap();
        assert_eq!(change.header.tables, 1 << table as u32);
        assert!(change.nodes.is_empty() && change.removals.is_empty());
        applied.apply(&change).unwrap();
        same(&applied, walk(runner.kernel(), &Facts::default()).unwrap()).unwrap();
    }
}

#[test]
fn every_notes_screen_is_drawable() {
    let checked = scene_changes::notes(scene_changes::Seed::Unseeded);
    assert_eq!(checked.refused, None);
    for tables in checked.applied {
        let s = fresh(tables);
        let read = exact_painted::read(&s).unwrap();
        for node in s.paint_order() {
            let categories = usize::from(read.covered.contains(&node))
                + usize::from(read.display.iter().any(|d| d.node == node))
                + usize::from(read.owned.iter().any(|&(n, _)| n == node));
            assert_eq!(
                categories, 1,
                "node {node} must be drawn, covered or control-owned"
            );
        }
        for &(_, owner) in &read.owned {
            assert!(read
                .display
                .iter()
                .any(|d| d.node == owner && d.drawn_by_role.is_some()));
        }
        for item in read.display.iter().filter(|d| d.text.is_some()) {
            let mut root = item.node;
            while let Some(parent) = s.parent(root) {
                root = parent;
            }
            let (rx, ry, rw, rh) = s.window_frame(root).unwrap();
            let (x, y, w, h) = item.rectangle;
            assert!(w > 0. && h > 0. && x >= rx && y >= ry && x + w <= rx + rw && y + h <= ry + rh);
        }
    }
}

#[test]
fn a_drawing_reader_refuses_the_role_but_the_accessibility_reader_can_read_it() {
    let app = source("component App\n  view\n    text \"Label\" color=\"CanvasText\"\n");
    let tables = walk(app.kernel(), &Facts::default()).unwrap();
    let snapshot = fresh(tables.clone());
    let expected = "painted does not present platform colour role `CanvasText` for color (node 1)";
    let refusal = exact_painted::read(&snapshot).unwrap_err();
    assert!(refusal.contains(expected), "{refusal}");
    println!("{refusal}");
    assert_eq!(
        exact_painted::read_accessibility(&snapshot).unwrap().len(),
        1
    );
    let mut seeded = tables;
    seeded.sides.colour_roles.clear();
    assert!(exact_painted::read(&fresh(seeded)).is_ok());
}
