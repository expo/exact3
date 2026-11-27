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
    j.write(move |t| t.set_text(child, "ready".into()));
    j.start(root, space.clone(), Solver::Block).unwrap();
    let settled = finish(&mut j);
    assert_eq!(j.arena().get(settled).provisional, None);
    let child_id = j.arena().get(settled).children.get(0).unwrap().fragment;
    j.write(move |t| t.touch(root));
    j.start(root, space, Solver::Block).unwrap();
    let next = finish(&mut j);
    let hit = j.arena().get(next);
    assert_eq!(hit.children.get(0).unwrap().fragment, child_id);
    assert_eq!(hit.proof, HeightProof::Measured);
}
#[test]
fn a_write_at_each_checkpoint_restarts_to_the_same_final_tree() {
    let (mut fresh, root, child) = setup();
    fresh.write(move |t| t.set_text(child, "final".into()));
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
        j.write(move |t| t.set_text(child, "final".into()));
        assert_eq!(j.accepted_root(), before);
        j.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        let r = finish(&mut j);
        assert_eq!(expected, canonicalize_fragment_tree(j.arena(), r));
    }
}
