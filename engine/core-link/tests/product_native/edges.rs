use exact_core::layout_seam::Constraints;
use exact_core_plan::StyleColumn;

#[test]
fn open_edge_publishes_inside_and_outside_a_region() {
    let source = include_str!("../fixtures/open-edge.contract");
    let plan = contract::compile(source).unwrap();
    let generated = exact_core_link::emit(&plan).unwrap();
    if let Some(path) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
        std::fs::write(
            std::path::Path::new(&path).join("open-edge.expr"),
            &generated,
        )
        .unwrap();
    }
    assert_eq!(generated, include_str!("../fixtures/open-edge.expr"));
    let links = include!("../fixtures/open-edge.expr").in_column(StyleColumn::Ios);
    let mut session = exact_core_plan::boot_selected(
        &plan,
        7,
        Constraints::new(320 * 64, 640 * 64),
        "/",
        0.,
        links,
    )
    .unwrap();
    let ordinal = exact_kernel_style::StyleId::BorderWidthTop as u16;
    for (step, expected) in [0.333_f32, 0.334].into_iter().enumerate() {
        if step != 0 {
            session.action(exact_plan::ActionsId(0), &[]).unwrap();
        }
        for index in [0, 1] {
            let row = session.reader().node_at(index).unwrap();
            assert_eq!(
                row.properties.style_choice(ordinal),
                Some(expected.to_bits())
            );
            assert_eq!(
                session
                    .core()
                    .computed_style(row.id)
                    .unwrap()
                    .painted_border(),
                [expected, 0., 0., 0.]
            );
        }
    }

    // An unrelated open size must leave a closed border on its table of choices.
    let closed = source.replace("width=160", "width=thickness").replace(
        "border-top-width=thickness",
        "border-top-width=(show ? 1 : 0)",
    );
    let closed = exact_core_link::emit(&contract::compile(&closed).unwrap()).unwrap();
    assert!(closed.contains("::bind_border("));
    assert!(!closed.contains("::bind_painted_style("));
}
