use exact_layout::*;

struct Parent {
    stage: u8,
}
struct Child {
    intrinsic: bool,
}
fn factory(node: NodeKey, q: &QuestionKind) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    if node.index == 0 {
        Ok(Box::new(Parent { stage: 0 }))
    } else {
        Ok(Box::new(Child {
            intrinsic: matches!(q, QuestionKind::Intrinsic(_)),
        }))
    }
}
impl SolverFrame for Child {
    fn step(&mut self, c: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        let width = LayoutUnit::from_raw(c.tree.text(c.node).len() as i32);
        let answer = if self.intrinsic {
            FrameAnswer::Intrinsic(MinMaxSizes {
                min_content: width,
                max_content: width,
            })
        } else {
            FrameAnswer::Layout(
                c.arena.insert(Fragment {
                    node: c.node,
                    key: c.key.unwrap(),
                    size: LayoutSize {
                        width,
                        height: width,
                    },
                    proof: HeightProof::Measured,
                    provisional: c
                        .tree
                        .text(c.node)
                        .is_empty()
                        .then_some(EstimateRevision(7)),
                    ..Default::default()
                }),
            )
        };
        FrameStep::Finish(answer)
    }
}
impl SolverFrame for Parent {
    fn step(&mut self, c: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        let leaf = c.tree.children(c.node)[0];
        self.stage += 1;
        let ask = |kind| {
            FrameStep::Ask(Question {
                node: leaf,
                solver: Solver::Flex,
                kind,
            })
        };
        match self.stage {
            1 => ask(QuestionKind::Intrinsic(IntrinsicInput {
                epoch: c.tree.epoch(leaf),
                ..Default::default()
            })),
            2 => {
                assert!(matches!(c.child, Some(Ok(FrameAnswer::Intrinsic(_)))));
                ask(QuestionKind::Measure(ConstraintSpace::default()))
            }
            3 => {
                assert_eq!(c.child_proof, Some(HeightProof::Measured));
                ask(QuestionKind::Layout(ConstraintSpace::default()))
            }
            _ => {
                let Some(Ok(FrameAnswer::Layout(id))) = c.child else {
                    panic!("child layout missing")
                };
                assert_eq!(c.child_proof, Some(HeightProof::Measured));
                let f = c.arena.get(id);
                FrameStep::Finish(FrameAnswer::Layout(
                    c.arena.insert(Fragment {
                        node: c.node,
                        key: c.key.unwrap(),
                        size: f.size,
                        children: vec![PlacedChild {
                            fragment: id,
                            offset: LayoutPoint::default(),
                        }]
                        .into(),
                        proof: f.proof,
                        ..Default::default()
                    }),
                ))
            }
        }
    }
}
fn setup() -> (LayoutJob, NodeKey, NodeKey) {
    let mut t = SimpleTree::default();
    let root = t.insert(None, BoxStyle::default());
    let child = t.insert(Some(root), BoxStyle::default());
    let mut registry = SolverRegistry::new(factory);
    registry.flex = factory;
    (LayoutJob::new(42, 0, t, registry), root, child)
}
fn finish(j: &mut LayoutJob) -> FragmentId {
    for _ in 0..64 {
        if let Poll::Done(a) = j.step(&mut Budget::new(1)) {
            return a.root;
        }
    }
    panic!("nested job did not finish")
}
#[test]
fn nested_questions_propagate_estimates_and_replay_the_final_child_proof() {
    let (mut j, root, child) = setup();
    let space = ConstraintSpace::default();
    j.start(root, space.clone(), Solver::Block).unwrap();
    let first = finish(&mut j);
    assert_eq!(j.arena().get(first).provisional, Some(EstimateRevision(7)));
    j.start(root, space.clone(), Solver::Block).unwrap();
    assert_ne!(first, finish(&mut j));
    assert_eq!(
        j.write(move |t| t.set_text(child, "ready".into())),
        WriteDisposition::Applied
    );
    j.start(root, space.clone(), Solver::Block).unwrap();
    let settled = finish(&mut j);
    assert_eq!(j.arena().get(settled).provisional, None);
    let child_id = j.arena().get(settled).children.get(0).unwrap().fragment;
    assert_eq!(j.write(move |t| t.touch(root)), WriteDisposition::Applied);
    j.start(root, space, Solver::Block).unwrap();
    let next = finish(&mut j);
    let hit = j.arena().get(next);
    assert_eq!(hit.children.get(0).unwrap().fragment, child_id);
    assert_eq!(hit.proof, HeightProof::Measured);
}
#[test]
fn a_write_at_each_checkpoint_restarts_to_the_same_final_tree() {
    let (mut fresh, root, child) = setup();
    assert_eq!(
        fresh.write(move |t| t.set_text(child, "final".into())),
        WriteDisposition::Applied
    );
    fresh
        .start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let r = finish(&mut fresh);
    let expected = canonicalize_fragment_tree(fresh.arena(), r);
    for checkpoint in 0..9 {
        let (mut j, root, child) = setup();
        j.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        for _ in 0..checkpoint {
            if matches!(j.step(&mut Budget::new(1)), Poll::Done(_)) {
                break;
            }
        }
        let before = j.accepted_root();
        assert_eq!(
            j.write(move |t| t.set_text(child, "final".into())),
            WriteDisposition::Applied
        );
        assert_eq!(j.accepted_root(), before);
        j.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        let r = finish(&mut j);
        assert_eq!(expected, canonicalize_fragment_tree(j.arena(), r));
    }
}

#[test]
fn cache_hits_require_the_solver_that_answered_each_question() {
    struct Probe {
        child: NodeKey,
        kind: QuestionKind,
        stage: usize,
    }
    impl SolverFrame for Probe {
        fn step(&mut self, _: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
            self.stage += 1;
            let solver = match self.stage {
                1 => Solver::Flex,
                2 => Solver::Grid,
                _ => panic!("grid reused the flex answer for {:?}", self.kind),
            };
            FrameStep::Ask(Question {
                node: self.child,
                solver,
                kind: self.kind.clone(),
            })
        }
    }
    for kind in [
        QuestionKind::Layout(Default::default()),
        QuestionKind::Measure(Default::default()),
        QuestionKind::Intrinsic(Default::default()),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, Default::default());
        let child = tree.insert(Some(root), Default::default());
        tree.set_text(child, "x".into());
        let mut registry = SolverRegistry::new(factory).with_configured_factory(move |q| {
            (q.node == root).then(|| {
                Ok(Box::new(Probe {
                    child,
                    kind: kind.clone(),
                    stage: 0,
                }) as Box<dyn SolverFrame>)
            })
        });
        registry.flex = factory;
        let mut job = LayoutJob::new(1, 1, tree, registry);
        job.start(root, Default::default(), Solver::Block).unwrap();
        assert!(matches!(
            job.step(&mut Budget::new(64)),
            Poll::Refused(LayoutRefusal::UnlinkedSolver("grid"))
        ));
        assert!(job.accepted_root().is_none());
    }
}

#[path = "support/pair.rs"]
mod pair;
use pair::Pair;

#[test]
fn two_tree_stores_answer_the_same_documents_and_charge_the_same_work() {
    fn answer<T: LayoutTree>(tree: T, root: NodeKey) -> (Vec<u8>, u32) {
        let mut registry = SolverRegistry::new(factory);
        registry.flex = factory;
        let mut job = LayoutJob::new(42, 0, tree, registry);
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        let mut cost = 0;
        loop {
            let mut budget = Budget::new(5);
            let result = job.step(&mut budget);
            cost += budget.spent;
            match result {
                Poll::Done(a) => {
                    return (
                        canonicalize_fragment_tree(job.arena(), a.root).to_bytes(),
                        cost,
                    )
                }
                Poll::Yielded => (),
                other => panic!("{other:?}"),
            }
        }
    }
    for source in ["", "short", "a longer paragraph"] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let child = tree.insert(Some(root), BoxStyle::default());
        tree.set_text(child, source.into());
        let pair = |text: &str| Pair::new([root, child], Default::default(), text, tree.turn());
        let mut immutable = LayoutJob::new(42, 0, pair(source), SolverRegistry::new(factory));
        assert_eq!(
            immutable.write(|_| panic!("a read-only store was mutated")),
            WriteDisposition::ReadOnly
        );
        let good = answer(pair(source), root);
        let wrong = answer(pair(&format!("{source}!")), root);
        assert_eq!(good, answer(tree, root));
        assert_ne!(
            good.0, wrong.0,
            "a store reading a different child string must disagree"
        );
    }
}
