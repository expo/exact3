use exact_layout::*;
pub fn run(registry: SolverRegistry, containers: &[Display]) {
    let mut tree = SimpleTree::default();
    let mut parent = None;
    let root = tree.insert(
        parent,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    parent = Some(root);
    for &display in containers {
        parent = Some(tree.insert(
            parent,
            BoxStyle {
                display,
                ..Default::default()
            },
        ));
    }
    let leaf = tree.insert(
        parent,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    tree.set_text(leaf, "small layout".into());
    let mut job = LayoutJob::new(1, 1, tree, registry);
    let width = LayoutUnit::from_raw(160 * 64);
    job.start(
        root,
        ConstraintSpace::root(
            [Available::Definite(width), Available::MaxContent],
            EnvRevision(0),
        ),
        Solver::Block,
    )
    .unwrap();
    loop {
        match job.step(&mut Budget::new(64)) {
            Poll::Done(a) => {
                let f = job.arena().get(a.root);
                println!("{} × {} px", f.size.width.to_f64(), f.size.height.to_f64());
                break;
            }
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    }
}
