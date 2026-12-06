//! Seeded: a scroll container that also folds each placed child into its
//! discarded overflow rectangle does uncounted duplicate work unless the
//! fold is counted. The scroll work law refuses it at two sizes.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// After each step, folds every newly placed child a second time into the
/// rectangle a scroll container discards.
struct Duplicate {
    frame: BlockFrame,
    folded: usize,
}

impl SolverFrame for Duplicate {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        let held = budget.remaining.saturating_sub(1);
        budget.remaining -= held;
        let step = self.frame.step(ctx, budget);
        // Publication takes the children; nothing is left to fold then.
        for at in self.folded..self.frame.flow.children.len() {
            let child = *self.frame.flow.children.get(at).unwrap();
            let r = ctx.arena.get(child.fragment).overflow;
            self.frame.flow.include_overflow(r, child.offset);
        }
        self.folded = self.folded.max(self.frame.flow.children.len());
        budget.layout_work.scroll_rectangles +=
            core::mem::take(&mut self.frame.flow.unused_overflow_folds);
        budget.remaining += held;
        step
    }
}

fn visits(n: usize, seeded: bool) -> u32 {
    let mut tree = SimpleTree::default();
    let px = |v: f32| LengthValue::Px(v);
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            overflow: [Overflow::Hidden; 2],
            size: [px(200.), px(20.)],
            ..Default::default()
        },
    );
    for _ in 0..n {
        let child = BoxStyle {
            display: Display::Block,
            size: [px(2.), px(1.)],
            ..Default::default()
        };
        tree.insert(Some(root), child);
    }
    let registry = SolverRegistry::new(block_factory).with_configured_factory(move |q| {
        let frame = BlockFrame::new(&q.kind);
        (q.solver == Solver::Block && seeded && q.node.index == 0)
            .then(|| Ok(Box::new(Duplicate { frame, folded: 0 }) as Box<dyn SolverFrame>))
    });
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    let available = [
        Available::Definite(U::from_raw(200 * 64)),
        Available::MaxContent,
    ];
    job.start(
        root,
        ConstraintSpace::root(available, EnvRevision(1)),
        Solver::Block,
    )
    .unwrap();
    let mut visits = 0;
    loop {
        let mut budget = Budget::new(8);
        let poll = job.step(&mut budget);
        visits += budget.layout_work.scroll_rectangles;
        match poll {
            Poll::Done(_) => return visits,
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
}

/// Two rectangles per in-flow child (its visual and its flow contribution),
/// and a third, counted, when the child is also folded where it is discarded.
#[test]
fn a_fold_into_the_discarded_rectangle_is_counted_as_scroll_work() {
    for n in [8, 64] {
        assert_eq!(visits(n, false), 2 * n as u32);
        let seeded = visits(n, true);
        assert_eq!(seeded, 3 * n as u32);
        assert!(seeded > 2 * n as u32);
    }
}
