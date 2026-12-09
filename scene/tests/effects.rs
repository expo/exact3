#![cfg(exact_native)]
use exact_scene::*;
#[test]
fn inherited_pointer_eligibility_matches_the_kernel_and_refuses_a_mutated_record() {
    let Effect { node: _, opacity: _, interactive: _, disabled_styled: _ } = Effect::default();
    let SnapPort { node: _, axes: _, mandatory: _, width: _, height: _ } = SnapPort::default();
    let SnapArea { node: _, owner: _, axes: _, x_from: _, x_to: _, y_from: _, y_to: _ } =
        SnapArea::default();
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps/apple-appearance/app.contract"),
    )
    .unwrap();
    let plan = contract::compile(&source).unwrap();
    let mut kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    for root in kernel.roots() {
        kernel.compute_layout(root, exact_kernel::Offer::definite(390., 844.)).unwrap();
    }
    let tables = walk(&kernel, &Facts::default()).unwrap();
    let named = |name| {
        tables
            .items
            .iter()
            .find(|i| {
                kernel.node(i.node.node).unwrap().props.str(exact_kernel::PropId::TestId)
                    == Some(name)
            })
            .unwrap()
            .node
            .node
    };
    let blocked = named("inherited-none");
    let restored = named("restored");
    let transparent = named("transparent-hit");
    let check = |t: Tables| {
        let mut p = Producer::new(1, 1).unwrap();
        let r = p.next(t).unwrap().unwrap();
        let mut s = Snapshot::default();
        s.apply(&r).unwrap();
        !s.takes_input(blocked) && s.takes_input(restored) && s.takes_input(transparent)
    };
    assert!(check(tables.clone()));
    let mut seed = tables.clone();
    seed.sides.effects.get_mut(&u64::from(blocked)).unwrap().0.interactive = 1;
    assert!(!check(seed));
    assert_eq!(tables.sides.snapports.len(), 1);
    assert_eq!(tables.sides.snapareas.len(), 3);
    let ranges: Vec<_> = tables.sides.snapareas.values().map(|(r, _)| (r.x_from, r.x_to)).collect();
    assert!(ranges.contains(&(200., 300.)), "oversized areas retain a free interval: {ranges:?}");
}
