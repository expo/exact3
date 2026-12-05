use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebRunner as Runner};
use exact_scene_images::*;
use exact_scene_schema::dom::Offer;

fn scene(source: &str) -> Tables {
    let plan = contract::compile(source).unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    walk(runner.kernel(), &Facts { access: Some(access::read), ..Facts::default() }).unwrap()
}
fn agree(
    tables: Tables,
    source: &str,
    kind: u32,
    fit: u32,
    tint: bool,
    label: &str,
) -> Result<(), String> {
    let mut snapshot = Snapshot::default();
    let revision = Producer::new(1, 1)?.next(tables)?.ok_or("missing revision")?;
    snapshot.apply(&revision)?;
    let id = snapshot.reading_order()[0];
    if snapshot.item(id).unwrap().node.kind != Kind::Image as u32 {
        return Err("image kind".into());
    }
    let (ImageSource { node: _, kind: actual, source_offset: _, source_count: _ }, value) =
        snapshot.row::<ImageSource>(id).ok_or("missing source")?;
    if value != source || *actual != kind {
        return Err("image source".into());
    }
    let style = snapshot.row::<ImageStyle>(id).map(|(r, _)| *r).unwrap_or_default();
    let ImageStyle { node: _, fit: actual_fit, tint: actual_tint, light, dark } = style;
    if actual_fit != fit {
        return Err("object_fit".into());
    }
    if actual_tint != u32::from(tint) || (tint && (light != 0xff0000ff || dark != 0xff0000ff)) {
        return Err("tint_color".into());
    }
    if snapshot.content_name(id).as_deref() != Some(label) {
        return Err("label".into());
    }
    Ok(())
}
#[test]
fn image_sources_fit_tint_and_label_reach_the_scene() {
    for (source, kind, resolved) in [
        ("https://example.test/photo.png", 0, "https://example.test/photo.png"),
        ("sample.png", 1, "sample.png"),
        ("symbol:sf/star.fill", 2, "star.fill"),
        ("symbol:home", 2, "house"),
    ] {
        for (i, fit) in ["fill", "contain", "cover", "none", "scale-down"].iter().enumerate() {
            let ink = if kind == 2 { "color" } else { "-exact-tint-color" };
            let t = scene(&format!("component App\n  view\n    image \"{source}\" width=80 height=40 aria-label=\"Landscape\" object-fit=\"{fit}\" {ink}=\"red\"\n"));
            agree(t, resolved, kind, i as u32 + 1, true, "Landscape").unwrap();
        }
    }
    let t = scene("component App\n  view\n    image \"sample.png\" width=80 height=40\n");
    assert!(t.sides.imagery.is_empty() && t.sides.labels.is_empty());
    agree(t, "sample.png", 1, 0, false, "").unwrap();
}
#[test]
fn seeded_missing_source_swapped_fit_lost_tint_and_label_are_refused() {
    let t = scene("component App\n  view\n    image \"sample.png\" width=80 height=40 aria-label=\"Landscape\" object-fit=\"cover\" -exact-tint-color=\"red\"\n");
    let check = |t| agree(t, "sample.png", 1, 3, true, "Landscape");
    check(t.clone()).unwrap();
    for seed in ["source", "fit", "tint", "label"] {
        let mut t = t.clone();
        let id = t.roots[0] as u64;
        match seed {
            "source" => {
                t.sides.images.remove(&id);
            }
            "fit" => t.sides.imagery.get_mut(&id).unwrap().0.fit = 2,
            "tint" => t.sides.imagery.get_mut(&id).unwrap().0.tint = 0,
            "label" => {
                t.sides.labels.remove(&id);
            }
            _ => unreachable!(),
        }
        assert!(check(t).is_err(), "{seed} escaped acceptance");
    }
}
#[test]
fn source_change_and_authored_style_removal_are_sparse_changes() {
    let mut producer = Producer::new(1, 1).unwrap();
    let mut consumer = Snapshot::default();
    for (source, styles) in [
        ("first.png", "object-fit=\"cover\" -exact-tint-color=\"red\""),
        ("second.png", "object-fit=\"contain\""),
        ("second.png", ""),
    ] {
        let t = scene(&format!(
            "component App\n  view\n    image \"{source}\" width=80 height=40 {styles}\n"
        ));
        let r = producer.next(t.clone()).unwrap().unwrap();
        consumer.apply(&r).unwrap();
        assert_eq!(consumer.tables(), t);
        producer
            .acknowledge(&Acknowledgement {
                session: 1,
                generation: 1,
                revision: r.header.revision,
            })
            .unwrap();
    }
    assert!(consumer.tables().sides.imagery.is_empty());
}

#[test]
fn an_unnamed_hidden_image_publishes_one_accessibility_row() {
    let t = scene("component App\n  view\n    image \"sample.png\" alt=\"\" aria-hidden=true\n");
    let id = t.roots[0];
    let row = &t.sides.roles[&u64::from(id)].0;
    assert_eq!(row.role, Role::None as u32);
    assert_ne!(row.state & state::HIDDEN, 0);
}
