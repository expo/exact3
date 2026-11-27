use exact_layout::*;
fn pos(i: i64) -> [LayoutPos; 2] {
    [LayoutPos::from_raw(i), LayoutPos::from_raw(-i)]
}
fn key(i: u32) -> NodeKey {
    NodeKey {
        index: i,
        generation: 1,
    }
}
fn publication(_: &FragmentArena, _: &ConstraintSpace) -> Vec<PublishedBox> {
    [(0, None), (1, Some(0)), (2, Some(1)), (3, Some(0))]
        .map(|(i, parent)| PublishedBox {
            parent,
            origin: pos(i64::from(i) * 93 - 87),
            fragment: Fragment {
                node: key(i),
                size: LayoutSize {
                    width: LayoutUnit::from_raw(i as i32),
                    height: LayoutUnit::ZERO,
                },
                ..Default::default()
            },
        })
        .into()
}
#[test]
fn interim_answers_only_a_root_and_recomposes_the_publication() {
    let arena = FragmentArena::default();
    let env = EnvRevision(2);
    let space = ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(10000)),
            Available::MaxContent,
        ],
        env,
    );
    let start = |node, space| InterimJob::new(&arena, None, key(0), node, space, env, publication);
    assert!(matches!(
        start(key(1), space.clone()),
        Err(LayoutRefusal::UnsupportedSpace)
    ));
    assert!(matches!(
        start(
            key(0),
            ConstraintSpace {
                incoming_break: Some(BreakTokenId(0)),
                ..space.clone()
            }
        ),
        Err(LayoutRefusal::UnsupportedSpace)
    ));
    let mut job = start(key(0), space).unwrap();
    assert!(matches!(job.step(&mut Budget::new(0)), Poll::Yielded));
    let Poll::Done(done) = job.step(&mut Budget::new(1)) else {
        panic!("root interim did not finish")
    };
    let root = arena.get(done.root);
    assert_eq!(
        root.children
            .iter()
            .map(|c| arena.get(c.fragment).node.index)
            .collect::<Vec<_>>(),
        [1, 3]
    );
    let expected = |root| {
        let boxes = absolute_boxes(&arena, root, pos(-87));
        (0..4).all(|i| {
            boxes[&(key(i), 0)].0 == pos(i64::from(i) * 93 - 87)
                && boxes[&(key(i), 0)].1.size.width.raw() == i as i32
        })
    };
    assert!(expected(done.root));
    let mut moved = *root.children.get(0).unwrap();
    moved.offset.x = moved.offset.x + LayoutUnit::from_raw(1);
    let seeded = arena.insert(Fragment {
        children: root.children.replace(0, moved),
        ..root.as_ref().clone()
    });
    assert!(!expected(seeded));
}

#[test]
fn unchanged_interim_publication_returns_the_accepted_tree() {
    let a = FragmentArena::default();
    let root = key(0);
    let space = ConstraintSpace::root([Available::MaxContent; 2], EnvRevision(0));
    let mut first = InterimJob::new(
        &a,
        None,
        root,
        root,
        space.clone(),
        EnvRevision(0),
        publication,
    )
    .unwrap();
    let Poll::Done(first) = first.step(&mut Budget::new(1)) else {
        panic!()
    };
    let mut repeat = InterimJob::new(
        &a,
        Some(first.root),
        root,
        root,
        space,
        EnvRevision(0),
        publication,
    )
    .unwrap();
    let Poll::Done(second) = repeat.step(&mut Budget::new(1)) else {
        panic!()
    };
    assert_eq!(first.root, second.root);
    assert!(second.receipt.ops.is_empty());
}
