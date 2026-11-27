use exact_layout::*;
use std::{cell::Cell, rc::Rc};

fn px(v: i32) -> LayoutUnit {
    LayoutUnit::from_raw(v * 64)
}
fn registry() -> SolverRegistry {
    let mut registry = SolverRegistry::new(|_, _| Err(LayoutRefusal::UnlinkedSolver("block")));
    registry.register_measured_leaves();
    registry
}
fn post(tree: &mut SimpleTree, node: NodeKey, source: Rc<dyn MeasureLeaf>) {
    tree.set_measured_leaf(node, tree.epoch(node), Some(source))
        .unwrap();
}
fn layout(job: &mut LayoutJob, k: NodeKey) -> Result<FragmentId, LayoutRefusal> {
    layout_as(job, k, Solver::Block)
}
fn width(job: &mut LayoutJob, k: NodeKey) -> LayoutUnit {
    let id = layout(job, k).unwrap();
    job.arena().get(id).size.width
}
fn layout_as(job: &mut LayoutJob, k: NodeKey, solver: Solver) -> Result<FragmentId, LayoutRefusal> {
    job.start(k, Default::default(), solver)?;
    loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Done(a) => return Ok(a.root),
            Poll::Refused(e) => return Err(e),
            Poll::Yielded => (),
            Poll::NeedsShaping(_) => panic!("a retained measure requested shaping"),
        }
    }
}

#[test]
fn measured_leaf_rejects_a_malformed_or_refused_snapshot_before_publication() {
    struct Reply(Result<LeafMetrics, LeafFailure>);
    impl MeasureLeaf for Reply {
        fn measure(&self, _: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            self.0
        }
    }
    let metrics = LeafMetrics::fixed([px(12), px(7)]);
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, Default::default());
    post(&mut tree, node, Rc::new(metrics));
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let accepted = layout(&mut job, node).unwrap();
    let mut inverted = metrics;
    inverted.contributions[1].min_content = px(8);
    for (value, failure) in [
        (Ok(inverted), LeafFailure::InvalidReply),
        (
            Ok(LeafMetrics {
                ratio: Some(f64::NAN),
                ..metrics
            }),
            LeafFailure::InvalidReply,
        ),
        (
            Ok(LeafMetrics {
                size: [px(-1), px(1)],
                ..metrics
            }),
            LeafFailure::InvalidReply,
        ),
        (Err(LeafFailure::Unavailable), LeafFailure::Unavailable),
    ] {
        job.write(move |tree| post(tree, node, Rc::new(Reply(value))));
        for _ in 0..2 {
            assert_eq!(layout(&mut job, node), Err(LayoutRefusal::Leaf(failure)));
            assert_eq!(job.accepted_root(), Some(accepted));
        }
    }
    job.write(move |tree| post(tree, node, Rc::new(LeafMetrics::fixed([px(32), px(18)]))));
    job.start(node, Default::default(), Solver::Grid).unwrap();
    job.cancel();
    assert_eq!(job.accepted_root(), Some(accepted));
    let changed = layout(&mut job, node).unwrap();
    assert_eq!(job.arena().get(changed).size.width, px(32));
}

#[test]
fn constrained_snapshot_reads_are_independent_of_retained_nodes() {
    struct Count {
        reads: Rc<Cell<u32>>,
        ignore_width: bool,
    }
    impl MeasureLeaf for Count {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            self.reads.set(self.reads.get() + 1);
            let w = if self.ignore_width {
                px(12)
            } else {
                known[0].unwrap_or(px(12))
            };
            let mut reply = LeafMetrics::fixed([w, known[1].unwrap_or(w + px(5))]);
            reply.baseline = Some(px(4));
            Ok(reply)
        }
    }
    struct Repeat(Count);
    impl MeasureLeaf for Repeat {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            for _ in 0..3 {
                self.0.measure(known)?;
            }
            self.0.measure(known)
        }
    }
    for retained in [8, 64] {
        for (ignore_width, repeat) in [(false, false), (true, false), (false, true)] {
            let mut tree = SimpleTree::default();
            for _ in 0..retained {
                tree.insert(None, Default::default());
            }
            let node = tree.insert(
                None,
                BoxStyle {
                    size: [LengthValue::Px(32.), LengthValue::Auto],
                    ..Default::default()
                },
            );
            let reads = Rc::new(Cell::new(0));
            let counter = Count {
                reads: reads.clone(),
                ignore_width,
            };
            let source: Rc<dyn MeasureLeaf> = if repeat {
                Rc::new(Repeat(counter))
            } else {
                Rc::new(counter)
            };
            post(&mut tree, node, source);
            let mut job = LayoutJob::new(1, 1, tree, registry());
            let start = std::time::Instant::now();
            let result = layout(&mut job, node);
            if ignore_width {
                assert_eq!(result, Err(LayoutRefusal::Leaf(LeafFailure::InvalidReply)));
                continue;
            }
            let root = result.unwrap();
            assert_eq!(job.arena().get(root).size.height, px(37));
            assert_eq!(job.arena().get(root).baselines.first, Some(px(4)));
            let cold = reads.get();
            assert_eq!(
                (1..=3).contains(&cold),
                !repeat,
                "snapshot read bound: {cold}"
            );
            assert_eq!(layout(&mut job, node), Ok(root));
            assert_eq!(reads.get(), cold);
            println!(
                "{retained} retained: {cold} cold reads, 0 warm, {:?}",
                start.elapsed()
            );
        }
    }
}

#[test]
fn an_inline_bound_remeasures_the_block_size_of_host_content() {
    struct Wrapped;
    impl MeasureLeaf for Wrapped {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            let width = known[0].unwrap_or(px(80));
            let height = known[1].unwrap_or(if width >= px(80) { px(10) } else { px(20) });
            Ok(LeafMetrics::fixed([width, height]))
        }
    }
    let mut tree = SimpleTree::default();
    let node = tree.insert(
        None,
        BoxStyle {
            max_size: [LengthValue::Px(40.), LengthValue::Auto],
            ..Default::default()
        },
    );
    post(&mut tree, node, Rc::new(Wrapped));
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let root = layout(&mut job, node).unwrap();
    assert_eq!(
        job.arena().get(root).size,
        LayoutSize {
            width: px(40),
            height: px(20)
        }
    );
}

#[test]
fn cached_leaf_follows_its_current_formatting_context() {
    let mut tree = SimpleTree::default();
    let block = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let flex = tree.insert(
        None,
        BoxStyle {
            display: Display::Flex,
            ..Default::default()
        },
    );
    let node = tree.insert(
        Some(block),
        BoxStyle {
            leaf_sizing: LeafSizing::Block { em: [2, 1] },
            ..Default::default()
        },
    );
    // The host's report does not size a font-relative block: 2 em of 16 px, then 20 px.
    post(
        &mut tree,
        node,
        Rc::new(LeafMetrics::fixed([px(12), px(7)])),
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    for (parent, font, expected) in [
        (block, 16., 80),
        (flex, 16., 32),
        (block, 16., 80),
        (flex, 20., 40),
    ] {
        job.write(move |tree| {
            tree.reparent(node, parent, 0);
            let mut style = TextStyle::default();
            style.font.size = font;
            tree.set_text_style(node, style);
        });
        let mut space = ConstraintSpace::default();
        space.available[0] = Available::Definite(px(80));
        job.start(node, space, Solver::Block).unwrap();
        loop {
            match job.step(&mut Budget::new(1)) {
                Poll::Done(a) => {
                    assert_eq!(job.arena().get(a.root).size.width, px(expected));
                    break;
                }
                Poll::Yielded => (),
                _ => panic!("expected a measured leaf"),
            }
        }
    }
}

#[test]
fn a_leaf_answers_intrinsic_offers_on_both_axes() {
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, BoxStyle::default());
    let mut metrics = LeafMetrics::fixed([px(12), px(20)]);
    metrics.contributions = [
        MinMaxSizes {
            min_content: px(4),
            max_content: px(18),
        },
        MinMaxSizes {
            min_content: px(7),
            max_content: px(29),
        },
    ];
    post(&mut tree, node, Rc::new(metrics));
    let mut job = LayoutJob::new(1, 1, tree, registry());
    use Available::{Definite, MaxContent, MinContent};
    for (available, expected) in [
        ([Definite(px(100)); 2], [12, 20]),
        ([MaxContent, MinContent], [18, 7]),
        ([MinContent, MaxContent], [4, 29]),
    ] {
        let space = ConstraintSpace {
            available,
            ..Default::default()
        };
        job.start(node, space, Solver::Block).unwrap();
        loop {
            match job.step(&mut Budget::new(1)) {
                Poll::Done(a) => {
                    let size = job.arena().get(a.root).size;
                    assert_eq!([size.width, size.height], expected.map(px));
                    break;
                }
                Poll::Yielded => (),
                _ => panic!("expected a measured leaf"),
            }
        }
    }
}

#[test]
fn a_snapshot_describes_only_the_epoch_it_was_measured_at() {
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, BoxStyle::default());
    post(
        &mut tree,
        node,
        Rc::new(LeafMetrics::fixed([px(12), px(7)])),
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    assert_eq!(width(&mut job, node), px(12));
    let before = job.tree().epoch(node);
    // A font change leaves nothing to publish until the host measures again.
    job.write(move |tree| {
        let mut style = TextStyle::default();
        style.font.size = 20.;
        tree.set_text_style(node, style);
    });
    assert_eq!(
        layout(&mut job, node),
        Err(LayoutRefusal::Leaf(LeafFailure::Unavailable))
    );
    let results = Rc::new(std::cell::RefCell::new(vec![]));
    let write = |job: &mut LayoutJob, at: Epoch, width: i32| {
        let results = results.clone();
        job.write(move |tree| {
            let source = Rc::new(LeafMetrics::fixed([px(width), px(9)]));
            results
                .borrow_mut()
                .push(tree.set_measured_leaf(node, at, Some(source)));
        });
    };
    // A measurement of the old font arrives late and is refused.
    write(&mut job, before, 13);
    let current = job.tree().epoch(node);
    assert_ne!(current, before);
    assert_eq!(
        layout(&mut job, node),
        Err(LayoutRefusal::Leaf(LeafFailure::Unavailable))
    );
    write(&mut job, current, 30);
    assert_eq!(width(&mut job, node), px(30));
    // A second post citing the same, now older, epoch cannot replace it.
    write(&mut job, current, 14);
    assert_eq!(width(&mut job, node), px(30));
    assert_eq!(
        *results.borrow(),
        [Err(LeafSuperseded), Ok(()), Err(LeafSuperseded)]
    );
}

#[test]
fn reposting_the_installed_snapshot_keeps_every_cache() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let plain = tree.insert(None, BoxStyle::default());
    let source: Rc<dyn MeasureLeaf> = Rc::new(LeafMetrics::fixed([px(12), px(7)]));
    post(&mut tree, root, source.clone());
    let at = tree.epoch(root);
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let first = layout(&mut job, root).unwrap();
    job.write(move |tree| {
        tree.set_measured_leaf(root, at, Some(source)).unwrap();
        tree.set_measured_leaf(plain, at, None).unwrap();
    });
    assert_eq!(layout(&mut job, root), Ok(first));
    assert_eq!([job.tree().epoch(root), job.tree().epoch(plain)], [at; 2]);
}

#[test]
fn a_leaf_answers_no_question_for_a_solver_that_is_not_linked() {
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, BoxStyle::default());
    post(
        &mut tree,
        node,
        Rc::new(LeafMetrics::fixed([px(12), px(7)])),
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    for solver in [Solver::Columns, Solver::Table, Solver::Shapes] {
        assert!(
            matches!(
                layout_as(&mut job, node, solver),
                Err(LayoutRefusal::UnlinkedSolver(_))
            ),
            "{solver:?}"
        );
    }
    assert!(layout_as(&mut job, node, Solver::Grid).is_ok());
}

#[test]
fn a_min_content_width_is_measured_for_its_own_height() {
    // 80 by 10 on one line; 40 wide at its narrowest, where it wraps to 20.
    struct Wrapping;
    impl MeasureLeaf for Wrapping {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            let width = known[0].unwrap_or(px(80));
            let height = if width < px(80) { px(20) } else { px(10) };
            let mut reply = LeafMetrics::fixed([width, known[1].unwrap_or(height)]);
            reply.contributions[0].min_content = px(40);
            reply.contributions[0].max_content = px(80);
            Ok(reply)
        }
    }
    let mut tree = SimpleTree::default();
    let node = tree.insert(None, BoxStyle::default());
    post(&mut tree, node, Rc::new(Wrapping));
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let space = ConstraintSpace {
        available: [Available::MinContent, Available::Definite(px(100))],
        ..Default::default()
    };
    job.start(node, space, Solver::Block).unwrap();
    let size = loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Done(a) => break job.arena().get(a.root).size,
            Poll::Yielded => (),
            _ => panic!("expected a measured leaf"),
        }
    };
    assert_eq!([size.width, size.height], [px(40), px(20)]);
}
