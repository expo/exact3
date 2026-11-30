#![forbid(unsafe_code)]
//! Block flow registered with inline formatting and without the look-ahead
//! that places a positioned box beside inline content: a plan that lays
//! out text and positions no box links none of that look-ahead.
use exact_layout::*;
fn main() {
    let registry = SolverRegistry::new(exact_layout_block::block_factory_without_places);
    let mut tree = SimpleTree::default();
    let block = || BoxStyle {
        display: Display::Block,
        ..Default::default()
    };
    let root = tree.insert(None, block());
    for text in ["Hello", "text only"] {
        let paragraph = tree.insert(Some(root), block());
        tree.set_text(paragraph, text.into());
    }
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
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
