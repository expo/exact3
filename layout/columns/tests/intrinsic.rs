//! A multi-column container's intrinsic sizes, asked by its parent, in a
//! session that also measures the container's content: the content's own
//! measurement has an identity apart from the container's answer, so no
//! probe order returns one for the other.
use exact_layout::*;
use std::num::NonZeroU16;

/// A shrink-to-fit container with two zero-gap columns and 40 px of content.
fn job() -> (LayoutSession, NodeKey) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            position: Position::Relative,
            ..BoxStyle::default()
        },
    );
    let mut style = BoxStyle {
        display: Display::Block,
        position: Position::Absolute,
        ..BoxStyle::default()
    };
    style.column_style_mut().count = NonZeroU16::new(2);
    style.column_style_mut().gap = LengthValue::Px(0.);
    let columns = tree.insert(Some(root), style);
    tree.insert(
        Some(columns),
        BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(40.), LengthValue::Px(10.)],
            ..BoxStyle::default()
        },
    );
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_columns::register_columns(&mut registry);
    let registry = registry.with_configured_factory(move |q| {
        (q.node == root).then(|| {
            Ok(Box::new(Probes {
                columns,
                asked: 0,
                layout: exact_layout_block::BlockFrame::new(&q.kind),
            }) as Box<dyn SolverFrame>)
        })
    });
    (
        LayoutReleases::default().into_job(1, 1, tree, registry),
        root,
    )
}

// Ask both variants on the same node before the real root lays it out.
// The inner content probe ignores both bounds and the preferred size.
struct Probes {
    columns: NodeKey,
    asked: usize,
    layout: exact_layout_block::BlockFrame,
}

impl SolverFrame for Probes {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        // A fresh environment makes the first probe in each order cold.
        let order = [(0, false), (0, true), (1, true), (1, false)];
        if self.asked > 0 && self.asked <= order.len() {
            let width = LayoutUnit::from_raw(80 * 64);
            assert_eq!(
                ctx.child.take(),
                Some(Ok(FrameAnswer::Intrinsic(MinMaxSizes {
                    min_content: width,
                    max_content: width
                }))),
                "probe {} in {order:?}",
                self.asked
            );
        }
        if let Some(&(env, ignore)) = order.get(self.asked) {
            self.asked += 1;
            return FrameStep::Ask(Question {
                node: self.columns,
                solver: Solver::Block,
                kind: QuestionKind::Intrinsic(IntrinsicInput {
                    env: EnvRevision(env),
                    ignore_preferred_inline_size: ignore,
                    ignore_inline_bounds: ignore,
                    ..Default::default()
                }),
            });
        }
        self.asked = order.len() + 1;
        self.layout.step(ctx, budget)
    }
}

/// The container's width.
fn width(job: &mut LayoutJob, root: NodeKey) -> LayoutUnit {
    let offer = [400., 400.].map(|v| Available::Definite(LayoutUnit::from_raw(v as i32 * 64)));
    let space = ConstraintSpace::root(offer, EnvRevision(0));
    job.start(root, space, Solver::Block).unwrap();
    for _ in 0..4096 {
        match job.step(&mut Budget::new(64)) {
            Poll::Done(layout) => {
                let fragment = job.arena().get(layout.root);
                let item = fragment.children.get(0).unwrap().fragment;
                return job.arena().get(item).size.width;
            }
            Poll::Yielded => (),
            other => panic!("{other:?}"),
        }
    }
    panic!("layout did not finish");
}

/// Two zero-gap columns of 40 px content are 80 px wide, on the first
/// layout and on a second one in the same session that finds the first's
/// answers cached.
#[test]
fn the_content_measurement_and_the_container_answer_are_cached_apart() {
    let (mut job, root) = job();
    let expected = LayoutUnit::from_raw(80 * 64);
    assert_eq!(width(&mut job, root), expected);
    assert_eq!(width(&mut job, root), expected);
}

/// A cold intrinsic probe inspects each immediate child at most once for
/// spanning. Yielding does not restart the scan. The seed discards the
/// continuation after its first inspection and must exceed that bound.
#[test]
fn intrinsic_admission_visits_children_once_across_yields() {
    for count in [8, 64] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        for _ in 0..count {
            tree.insert(Some(root), BoxStyle::default());
        }
        let arena = FragmentArena::default();
        let mut ctx = StepContext {
            prior: None,
            tree: &tree,
            arena: &arena,
            node: root,
            key: None,
            child: None,
            child_proof: None,
            provisional: None,
            shaping: &[],
            inline_cache: None,
        };
        let frame = || {
            exact_layout_columns::columns_factory(
                root,
                &QuestionKind::Intrinsic(Default::default()),
            )
            .unwrap()
        };
        for restart in [false, true] {
            let began = std::time::Instant::now();
            let mut probe = frame();
            let mut visits = 0;
            loop {
                let mut budget = Budget::new(1);
                let step = probe.step(&mut ctx, &mut budget);
                visits += budget.spent;
                match step {
                    FrameStep::Ask(q) => {
                        assert_eq!(q.solver, Solver::Block);
                        break;
                    }
                    FrameStep::Continue => assert_eq!(budget.spent, 1),
                    _ => panic!("unexpected column admission step"),
                }
                if restart && visits == 1 {
                    probe = frame();
                }
                assert!(visits <= count + 1, "scan failed to resume");
            }
            println!(
                "{count} children, restart {restart}: {visits} visits in {:?}",
                began.elapsed()
            );
            assert_eq!(visits, count + u32::from(restart));
            assert_eq!(visits <= count, !restart);
        }
    }
}
