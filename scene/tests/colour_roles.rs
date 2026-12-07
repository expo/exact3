use exact_kernel::{generated::COLOR_ROLES, Kernel, Offer, Op, StyleId, StyleProps, StyleValue};
use exact_plan::Plan;
use exact_runner::Runner;
use exact_scene_images::*;

fn settled(plan: Plan) -> Runner<()> {
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    runner
}

fn published(kernel: &Kernel) -> Result<Revision, String> {
    Producer::new(1, 1)?.publish(kernel, &Facts::default())?.ok_or("no revision".into())
}

fn carries_background_role(value: &str) -> Result<(), String> {
    let plan = contract::compile(&format!(
        "component App\n  view\n    view width=40 height=20 background-color=\"{value}\"\n"
    ))
    .map_err(|e| e.to_string())?;
    let r = published(settled(plan).kernel())?;
    let expected =
        ColourRoles { node: r.nodes[0].node, background: ColourRole::Fill, ..Default::default() };
    if r.colour_roles != [expected] {
        return Err("the background role did not reach its node".into());
    }
    Ok(())
}

#[test]
fn every_compiler_colour_role_crosses_the_scene_boundary() {
    let mut accepted = 0;
    for (id, role) in COLOR_ROLES.iter().enumerate() {
        let css = if role.name.starts_with(|c: char| c.is_ascii_uppercase()) {
            role.name.to_string()
        } else {
            format!("-exact-{}", role.name)
        };
        let plan = contract::compile(&format!(
            "component App\n  view\n    box width=40 height=20 background-color=\"{css}\"\n"
        ))
        .unwrap();
        let runner = settled(plan);
        let revision = published(runner.kernel()).unwrap();
        let row = &revision.colour_roles[0];
        assert_eq!(row.background as usize, id + 1, "{css}");
        assert_eq!(row.background.name(), role.name);
        assert_eq!(row.node, revision.paints[0].node);
        assert_eq!(
            (revision.paints[0].background_light, revision.paints[0].background_dark),
            (0, 0)
        );
        accepted += 1;
    }
    println!("scene carried {accepted} named colours from Contract");
    assert!(accepted >= 44, "the compiler's role vocabulary fell below 44");
    assert!(ColourRole::of(COLOR_ROLES.len() as u32 + 1).is_none());
}

#[test]
fn every_colour_field_keeps_its_role_and_used_border_shading() {
    let plan = contract::compile(concat!(
        "component App\n  view\n",
        "    column color=\"CanvasText\" background-color=\"-exact-fill\" border-style=\"inset\" border-width=2 ",
        "border-top-color=\"-exact-separator\" border-right-color=\"-exact-secondary-fill\" ",
        "border-bottom-color=\"-exact-tertiary-fill\" border-left-color=\"-exact-quaternary-fill\"\n",
        "      text \"Inherited\"\n",
        "      image \"sample.png\" width=16 height=16 -exact-tint-color=\"AccentColor\"\n",
        "      image \"symbol:home\" width=16 height=16 color=\"-exact-symbol\"\n",
    ))
    .unwrap();
    let runner = settled(plan);
    let revision = published(runner.kernel()).unwrap();
    let mut snapshot = Snapshot::default();
    snapshot.apply(&revision).unwrap();
    let [panel, text, image, symbol] = snapshot.reading_order()[..] else {
        panic!("expected the panel and its three children");
    };
    let roles = |node| &snapshot.row::<ColourRoles>(node).unwrap().0;
    assert_eq!(
        roles(panel).roles().collect::<Vec<_>>(),
        [
            ("background-color", ColourRole::Fill),
            ("border-top-color", ColourRole::Separator),
            ("border-right-color", ColourRole::SecondaryFill),
            ("border-bottom-color", ColourRole::TertiaryFill),
            ("border-left-color", ColourRole::QuaternaryFill),
        ]
    );
    assert_eq!(roles(panel).inset, 0b1111);
    assert_eq!(roles(text).text, ColourRole::CanvasText);
    assert_eq!(roles(image).tint, ColourRole::AccentColor);
    assert_eq!(roles(symbol).symbol_tint, ColourRole::Symbol);
    assert_eq!(snapshot.row::<ImageStyle>(image).unwrap().0.tint, 1);
    assert_eq!(snapshot.row::<ImageStyle>(symbol).unwrap().0.tint, 1);
}

fn paint(id: u32, value: &str) -> Op {
    let mut patch = StyleProps::default();
    patch.set_dynamic(StyleId::BackgroundColor, &StyleValue::Text(value.into())).unwrap();
    Op::SetStyle { id, patch: Box::new(patch) }
}

#[test]
fn role_changes_removal_refusal_and_abort_keep_a_coherent_scene() {
    let plan = contract::compile("component App\n  view\n    box width=40 height=20\n").unwrap();
    let mut runner = settled(plan);
    let kernel = runner.kernel_mut();
    let node = kernel.roots()[0];
    let facts = Facts::default();
    let mut producer = Producer::new(1, 1).unwrap();
    let mut shown = Snapshot::default();
    for (value, expected) in [
        ("red", None),
        ("-exact-fill", Some(ColourRole::Fill)),
        ("AccentColor", Some(ColourRole::AccentColor)),
        ("blue", None),
    ] {
        kernel.apply(0, 0, &[paint(node, value)]).unwrap();
        let revision = producer.publish(kernel, &facts).unwrap().unwrap();
        if expected == Some(ColourRole::AccentColor) {
            assert_eq!(revision.header.tables, 1 << Table::ColourRoles as u32);
        }
        shown.apply(&revision).unwrap();
        producer.acknowledge(&Acknowledgement::new(1, revision.header.revision, 1)).unwrap();
        assert_eq!(shown.row::<ColourRoles>(node).map(|(row, _)| row.background), expected);
        assert_eq!(shown.tables(), walk(kernel, &facts).unwrap());
        assert!(producer.publish(kernel, &facts).unwrap().is_none());
    }
    let was = shown.tables();
    let header = producer.snapshot().header;
    let aborted = [paint(node, "-exact-fill"), Op::SetChildren { id: node, children: vec![node] }];
    assert!(kernel.apply(0, 0, &aborted).is_err());
    assert!(producer.publish(kernel, &facts).unwrap().is_none());
    kernel.apply(0, 0, &[paint(node, "color(display-p3 1 0 0)")]).unwrap();
    let refusal = producer.publish(kernel, &facts).unwrap_err();
    assert!(
        refusal.contains(&format!("node {node} has an unsupported colour for background-color")),
        "{refusal}"
    );
    assert_eq!(producer.snapshot().tables(), was);
    assert_eq!(producer.snapshot().header, header);
    kernel.apply(0, 0, &[paint(node, "-exact-fill")]).unwrap();
    let recovered = producer.publish(kernel, &facts).unwrap().unwrap();
    assert_eq!(recovered.header.revision, header.revision + 1);
    shown.apply(&recovered).unwrap();
    assert_eq!(shown.tables(), walk(kernel, &facts).unwrap());
}

#[test]
fn authored_fill_reaches_its_scene_node() {
    carries_background_role("-exact-fill").unwrap();
}

#[test]
fn seeded_literal_in_place_of_a_role_is_refused() {
    assert_eq!(
        carries_background_role("#808080").unwrap_err(),
        "the background role did not reach its node"
    );
}

#[test]
fn literal_colour_keeps_its_pair_and_omits_the_extension() {
    let plan = contract::compile(concat!(
        "component App\n  view\n",
        "    box background-color=\"light-dark(#abcdef, #102030)\"\n",
        "      text \"ColourRoles -exact-fill\"\n",
    ))
    .unwrap();
    let runner = settled(plan);
    let revision = published(runner.kernel()).unwrap();
    let paint = &revision.paints[0];
    assert_eq!((paint.background_light, paint.background_dark), (0xabcdefff, 0x102030ff));
    assert!(revision.colour_roles.is_empty());
    let encoded = serde_json::to_string(&revision).unwrap();
    assert!(!encoded.contains("\"colour_roles\""), "{encoded}");
    assert_eq!(serde_json::from_str::<Revision>(&encoded).unwrap(), revision);
    assert_eq!(Array::Children as u32, Table::ColourRoles as u32);
    assert_eq!(Array::Removals as u32, Array::Children as u32 + 1);
    assert_eq!(Array::Utf8 as u32, Array::Children as u32 + 2);
    assert_eq!(Array::ColourRoles as u32, Array::Children as u32 + 3);
    assert_eq!(Array::RowTemplates as u32, Array::Children as u32 + 4);
    assert_eq!(Array::RuntimeVectors as u32, Array::Children as u32 + 5);
    assert_eq!(Array::VectorHitTargets as u32, Array::Children as u32 + 6);
    assert_eq!(Array::Replaces as u32, Array::Children as u32 + 7);
    assert!(revision.row_templates.is_empty());
    assert!(revision.runtime_vectors.is_empty());
    assert!(revision.vector_hit_targets.is_empty());
    assert!(!encoded.contains("\"row_templates\""), "{encoded}");
    assert!(!encoded.contains("\"runtime_vectors\""), "{encoded}");
    assert!(!encoded.contains("\"vector_hit_targets\""), "{encoded}");
}
