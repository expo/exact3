//! A leaf reports each distinct question through the job's session-owned shaping boundary.
use super::*;
use exact_layout_flex::register_flex;

struct Leaf {
    kind: QuestionKind,
    reported: bool,
}
fn leaf(_: NodeKey, kind: &QuestionKind) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(Leaf {
        kind: kind.clone(),
        reported: false,
    }))
}
impl SolverFrame for Leaf {
    fn step(&mut self, ctx: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        if !self.reported {
            self.reported = true;
            let paragraph: std::rc::Rc<str> = format!("{:?}", self.kind).into();
            return FrameStep::Shape(vec![(
                ctx.node,
                ShapeInput {
                    paragraph,
                    target: 0..0,
                    context: 0..0,
                    font: FontId(0),
                    features: FeatureSetId(0),
                    level: BidiLevel(0),
                    script: Script(0),
                    lang: Lang(0),
                    metric_revision: u64::from(ctx.node.index),
                },
            )]);
        }
        let answer = match &self.kind {
            QuestionKind::Intrinsic(_) => FrameAnswer::Intrinsic(MinMaxSizes {
                min_content: px(40.),
                max_content: px(80.),
            }),
            QuestionKind::Layout(s) | QuestionKind::Measure(s) => {
                let size = LayoutSize {
                    width: s.fixed[0].map_or(px(80.), |p| p.0),
                    height: s.fixed[1].map_or(px(25.), |p| p.0),
                };
                FrameAnswer::Layout(ctx.arena.insert(Fragment {
                    node: ctx.node,
                    key: ctx.key.unwrap(),
                    size,
                    baselines: Baselines {
                        first: Some(px(10.)),
                        last: Some(px(15.)),
                    },
                    proof: HeightProof::Unproved,
                    ..Default::default()
                }))
            }
        };
        FrameStep::Finish(answer)
    }
}
fn observe(
    t: SimpleTree,
    root: NodeKey,
    registry: SolverRegistry,
    solver: Solver,
    space: ConstraintSpace,
) -> (CanonicalTree, Vec<String>) {
    let mut job = LayoutJob::new(1, 1, t, registry);
    job.start(root, space, solver).unwrap();
    let mut requests = Vec::new();
    loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::Done(a) => return (canonicalize_fragment_tree(job.arena(), a.root), requests),
            Poll::NeedsShaping(b) => {
                for (ticket, input) in b.requests {
                    requests.push(input.paragraph.to_string());
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    }
}
fn registry() -> SolverRegistry {
    let mut r = SolverRegistry::new(leaf);
    register_flex(&mut r);
    r
}
#[test]
fn eight_levels_bound_leaf_questions_and_propagate_proof() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, container());
    let mut n = root;
    for _ in 1..8 {
        n = t.insert(
            Some(n),
            BoxStyle {
                display: Display::Flex,
                ..Default::default()
            },
        );
    }
    t.insert(
        Some(n),
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let (result, requests) = observe(
        t,
        root,
        registry(),
        Solver::Flex,
        ConstraintSpace::default(),
    );
    let counts = |prefix: &str| requests.iter().filter(|r| r.starts_with(prefix)).count();
    assert!(counts("Layout") > 0);
    assert!(counts("Layout") + counts("Measure") <= 4, "{requests:#?}");
    assert_eq!(counts("Intrinsic"), 1, "{requests:#?}");
    assert_eq!(
        result.fragments[result.root.0 as usize].proof,
        HeightProof::Unproved
    );
}
#[test]
fn automatic_minimum_question_is_deferred_only_for_a_safe_base() {
    for (width, basis, expected_query, expected_width) in [
        (100., LengthValue::Auto, false, 60.),
        (30., LengthValue::Auto, true, 40.),
        (100., LengthValue::Px(20.), true, 40.),
    ] {
        let mut parent = container();
        parent.size[0] = LengthValue::Px(width);
        let child = BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(60.), LengthValue::Px(20.)],
            flex_basis: basis,
            ..Default::default()
        };
        let (t, root) = flat(parent, &[child]);
        let (result, requests) = observe(
            t,
            root,
            registry(),
            Solver::Flex,
            ConstraintSpace::default(),
        );
        assert_eq!(
            requests.iter().any(|r| r.starts_with("Intrinsic")),
            expected_query
        );
        assert_eq!(children(&result)[0].1.width, px(expected_width));
    }
}
#[test]
fn negative_space_reuses_the_base_answer() {
    for width in [50., 120.] {
        let parent = BoxStyle {
            size: [LengthValue::Px(width), LengthValue::Px(50.)],
            ..container()
        };
        let child = BoxStyle {
            display: Display::Block,
            flex_grow: 1.,
            flex_basis: LengthValue::Auto,
            ..item(0.)
        };
        let (t, root) = flat(parent, &[child]);
        let (result, requests) = observe(
            t,
            root,
            registry(),
            Solver::Flex,
            ConstraintSpace::default(),
        );
        assert_eq!(requests.len(), 2, "{requests:#?}");
        assert_eq!(
            requests.iter().filter(|r| r.starts_with("Layout")).count(),
            1
        );
        assert_eq!(children(&result)[0].1.width, px(width));
    }
}
struct IntrinsicRoot(bool);
impl SolverFrame for IntrinsicRoot {
    fn step(&mut self, ctx: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        if !self.0 {
            self.0 = true;
            let node = ctx.tree.children(ctx.node)[0];
            return FrameStep::Ask(Question {
                node,
                solver: Solver::Flex,
                kind: QuestionKind::Intrinsic(IntrinsicInput {
                    epoch: ctx.tree.epoch(node),
                    ..Default::default()
                }),
            });
        }
        let Some(Ok(FrameAnswer::Intrinsic(s))) = ctx.child else {
            panic!("expected intrinsic answer")
        };
        FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size: LayoutSize {
                width: s.min_content,
                height: s.max_content,
            },
            ..Default::default()
        })))
    }
}
#[test]
fn intrinsic_questions_combine_min_and_max_separately() {
    for (wrap, expected) in [
        (FlexWrap::Wrap, [40., 165.]),
        (FlexWrap::Nowrap, [85., 165.]),
    ] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, BoxStyle::default());
        let parent = t.insert(
            Some(root),
            BoxStyle {
                display: Display::Flex,
                flex_wrap: wrap,
                gap: [LengthValue::Px(5.); 2],
                ..Default::default()
            },
        );
        for _ in 0..2 {
            t.insert(
                Some(parent),
                BoxStyle {
                    display: Display::Block,
                    flex_grow: 1.,
                    ..Default::default()
                },
            );
        }
        let mut r = registry();
        r.table = |_, _| Ok(Box::new(IntrinsicRoot(false)));
        let (result, requests) = observe(t, root, r, Solver::Table, ConstraintSpace::default());
        assert_eq!(requests.len(), 2);
        assert_eq!(
            result.fragments[result.root.0 as usize].size,
            LayoutSize {
                width: px(expected[0]),
                height: px(expected[1])
            }
        );
    }
}

#[test]
fn automatic_minimum_uses_the_replaced_item_size_suggestion() {
    for (replaced, expected) in [(false, 60.), (true, 40.)] {
        let parent = BoxStyle {
            size: [LengthValue::Px(30.), LengthValue::Auto],
            ..container()
        };
        let child = BoxStyle {
            display: Display::Block,
            aspect_ratio: Some(2.),
            size: [LengthValue::Auto, LengthValue::Px(30.)],
            ..Default::default()
        };
        let (t, root) = flat(parent, &[child]);
        let mut r = registry();
        if replaced {
            r.flex = |_, q| {
                Ok(Box::new(exact_layout_flex::FlexFrame::with_replaced_items(
                    q,
                    |tree, n| tree.style(n).display == Display::Block,
                )))
            };
        }
        let (result, _) = observe(t, root, r, Solver::Flex, ConstraintSpace::default());
        assert_eq!(children(&result)[0].1.width, px(expected));
    }
}

#[test]
fn alignment_uses_the_childs_reported_baseline() {
    let (mut t, root) = flat(
        BoxStyle {
            align_items: AlignItems::Baseline,
            ..container()
        },
        &[],
    );
    t.insert(
        Some(root),
        BoxStyle {
            display: Display::Block,
            ..item(20.)
        },
    );
    t.insert(
        Some(root),
        BoxStyle {
            size: [LengthValue::Auto, LengthValue::Px(20.)],
            ..item(20.)
        },
    );
    let (result, _) = observe(
        t,
        root,
        registry(),
        Solver::Flex,
        ConstraintSpace::default(),
    );
    let boxes = children(&result);
    assert_eq!(boxes[0].0.y, px(10.));
    assert_eq!(boxes[1].0.y, px(0.));
    assert_eq!(
        result.fragments[result.root.0 as usize].baselines.first,
        Some(px(20.))
    );
}

#[test]
fn an_inline_flex_measured_under_min_content_uses_the_min_content_base() {
    for (offer, expected) in [
        (Available::MinContent, 40.),
        (Available::MaxContent, 80.),
        (Available::Definite(px(60.)), 60.),
    ] {
        let parent = BoxStyle {
            display: Display::InlineFlex,
            align_items: AlignItems::FlexStart,
            ..Default::default()
        };
        let (tree, root) = flat(
            parent,
            &[BoxStyle {
                display: Display::Block,
                flex_shrink: 1.,
                ..Default::default()
            }],
        );
        let space = ConstraintSpace {
            available: [offer, Available::MaxContent],
            ..Default::default()
        };
        let (result, _) = observe(tree, root, registry(), Solver::Flex, space);
        assert_eq!(
            result.fragments[result.root.0 as usize].size.width,
            px(expected)
        );
    }
}
