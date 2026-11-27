use exact_layout::*;

/// A frame that answers with a fixed 40 by 10 box.
struct Fixed;
impl SolverFrame for Fixed {
    fn step(&mut self, ctx: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        let size = LayoutSize {
            width: LayoutUnit::from_raw(40 * 64),
            height: LayoutUnit::from_raw(10 * 64),
        };
        FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            ..Default::default()
        })))
    }
}

pub fn registry() -> SolverRegistry {
    SolverRegistry::new(|_, _| Ok(Box::new(Fixed)))
}

/// Lays out `root` and prints its size.
pub fn run(tree: SimpleTree, root: NodeKey, registry: SolverRegistry) {
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    loop {
        match job.step(&mut Budget::new(64)) {
            Poll::Done(a) => {
                let f = job.arena().get(a.root);
                println!("{} × {} px", f.size.width.to_f64(), f.size.height.to_f64());
                break;
            }
            Poll::Yielded => (),
            poll => panic!("unexpected poll: {poll:?}"),
        }
    }
}
