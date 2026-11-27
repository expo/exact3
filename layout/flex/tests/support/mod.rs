use exact_layout::*;

pub fn px(v: f32) -> LayoutUnit {
    LayoutUnit::from_f32(v, Rounding::Trunc).unwrap()
}

pub fn container() -> BoxStyle {
    BoxStyle {
        display: Display::Flex,
        size: [LengthValue::Px(100.), LengthValue::Auto],
        ..Default::default()
    }
}

pub fn item(basis: f32) -> BoxStyle {
    BoxStyle {
        display: Display::Flex,
        flex_basis: LengthValue::Px(basis),
        size: [LengthValue::Auto, LengthValue::Px(10.)],
        min_size: [LengthValue::Px(0.); 2],
        ..Default::default()
    }
}

pub fn run(
    tree: SimpleTree,
    root: NodeKey,
    space: ConstraintSpace,
    factory: SolverFactory,
    slice: u32,
) -> (CanonicalTree, usize) {
    run_with(tree, root, space, factory, |job| {
        job.step(&mut Budget::new(slice))
    })
}

pub fn run_with(
    tree: SimpleTree,
    root: NodeKey,
    space: ConstraintSpace,
    factory: SolverFactory,
    mut step: impl FnMut(&mut LayoutJob) -> Poll,
) -> (CanonicalTree, usize) {
    let mut registry = SolverRegistry::new(|_, _| Err(LayoutRefusal::UnlinkedSolver("block")));
    registry.flex = factory;
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, space, Solver::Flex).unwrap();
    for yields in 0..100_000 {
        match step(&mut job) {
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::Done(answer) => {
                return (canonicalize_fragment_tree(job.arena(), answer.root), yields)
            }
            Poll::NeedsShaping(_) => panic!("unexpected shaping request"),
        }
    }
    panic!("solver did not finish")
}

pub fn flat(parent: BoxStyle, children: &[BoxStyle]) -> (SimpleTree, NodeKey) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, parent);
    for child in children {
        tree.insert(Some(root), child.clone());
    }
    (tree, root)
}
