use exact_layout::*;
fn u(v: i32) -> LayoutUnit {
    LayoutUnit::from_raw(v)
}
#[test]
fn a_new_turn_raises_ancestors_even_when_a_sibling_had_the_largest_epoch() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let left = tree.insert(Some(root), BoxStyle::default());
    let right = tree.insert(Some(root), BoxStyle::default());
    for _ in 0..2 {
        tree.begin_turn();
    }
    tree.touch(right);
    for _ in 2..9 {
        tree.begin_turn();
    }
    tree.touch(left);
    assert_eq!((tree.epoch(left), tree.epoch(right)), (Epoch(9), Epoch(2)));
    let arena = FragmentArena::default();
    let mut cache = NodeCache::new(&arena, root);
    let id = arena.insert(Fragment {
        node: root,
        key: (SpaceId(0), tree.epoch(root)),
        ..Default::default()
    });
    cache.store(Solver::Block, CacheKind::Layout, id);
    tree.begin_turn();
    tree.set_text(right, "edited".into());
    assert_eq!(tree.epoch(root), Epoch(10));
    assert!(cache
        .lookup(
            Solver::Block,
            CacheKind::Layout,
            (SpaceId(0), tree.epoch(root))
        )
        .is_none());
    let sibling_epoch = tree.epoch(left);
    tree.touch(right);
    assert_eq!(tree.epoch(left), sibling_epoch);
}
#[test]
fn removing_dependencies_and_reparenting_updates_only_the_ancestor_counts() {
    let mut tree = SimpleTree::default();
    let calc = tree.calc.insert(CalcExpression {
        px: 4.,
        fraction: 0.5,
        ..Default::default()
    });
    let style = BoxStyle {
        size: [LengthValue::Percent(0.2), LengthValue::Calc(calc)],
        resolved_deps: SubtreeDeps {
            viewport: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let root = tree.insert(None, BoxStyle::default());
    let parent = tree.insert(Some(root), BoxStyle::default());
    let a = tree.insert(Some(root), style.clone());
    let b = tree.insert(Some(parent), style);
    assert_eq!(tree.deps(root).calc, [0, 2]);
    tree.begin_turn();
    tree.set_style(a, BoxStyle::default());
    assert_eq!(tree.deps(root).percentage, [1, 0]);
    tree.reparent(b, root, 0);
    assert_eq!(tree.deps(parent), &SubtreeDeps::default());
    assert_eq!(tree.deps(root).viewport, 1);
    tree.remove(b);
    assert_eq!(tree.deps(root), &SubtreeDeps::default());
    let reused = tree.insert(None, BoxStyle::default());
    assert_eq!(b.index, reused.index);
    assert_ne!(b.generation, reused.generation);
    assert!(!tree.contains(b));
}
#[test]
fn ordinary_sibling_insertion_normalizes_origin_but_active_exclusions_keep_it() {
    let mut spaces = SpaceInterner::default();
    let mut space = ConstraintSpace {
        bfc_offset: Some(LayoutPoint::default()),
        available: [Available::MinContent, Available::Definite(u(30))],
        percent_basis: [Some(u(5)); 2],
        ..Default::default()
    };
    let none = SubtreeDeps::default();
    let a = spaces.intern(&space, &none);
    space.bfc_offset.as_mut().unwrap().y = u(300);
    let b = spaces.intern(&space, &none);
    assert_eq!(a, b);
    assert_eq!(spaces.get(a).unwrap().percent_basis, [None; 2]);
    assert!(!spaces.release(a));
    assert!(spaces.release(b));
    assert!(spaces.get(a).is_none());
    space.exclusions = Some(ExclusionSpaceId(1));
    let active = space.normalize(&none);
    assert_eq!(active.bfc_offset, space.bfc_offset);
    space.exclusions = None;
    assert_eq!(
        space
            .normalize(&SubtreeDeps {
                clearance: 1,
                ..none
            })
            .bfc_offset,
        space.bfc_offset
    );
    let f = Fragmentainer {
        available_block: u(80),
        break_rules: BreakRules(0),
    };
    space.fragmentainer = Some(f);
    space.incoming_break = Some(BreakTokenId(1));
    let first = spaces.intern(&space, &none);
    space.incoming_break = Some(BreakTokenId(2));
    assert_ne!(spaces.intern(&space, &none), first);
}
#[test]
fn independent_cache_slots_replay_proof_and_refuse_provisional_geometry() {
    let a = FragmentArena::default();
    let mut cache = NodeCache::new(&a, NodeKey::default());
    let key = |i| (SpaceId(0), Epoch(i));
    let make = |i, p| {
        a.insert(Fragment {
            key: key(i),
            proof: HeightProof::Measured,
            provisional: p,
            ..Default::default()
        })
    };
    let first = make(1, None);
    cache.store(Solver::Block, CacheKind::Layout, first);
    cache.store(Solver::Block, CacheKind::Layout, make(2, None));
    let measure = make(3, None);
    cache.store(Solver::Block, CacheKind::Measure, measure);
    cache.store(
        Solver::Block,
        CacheKind::Layout,
        make(4, Some(EstimateRevision(1))),
    );
    assert_eq!(cache.lookup(Solver::Block, CacheKind::Layout, key(4)), None);
    let hit = cache
        .lookup(Solver::Block, CacheKind::Layout, key(1))
        .unwrap();
    let replays = |(id, proof)| id == first && proof == a.get(id).proof;
    assert!(replays(hit));
    assert!(!replays((hit.0, HeightProof::Unproved)));
    for i in 5..9 {
        cache.store(Solver::Block, CacheKind::Measure, make(i, None));
    }
    assert_eq!(
        cache.lookup(Solver::Block, CacheKind::Measure, key(3)),
        None
    );
    assert!(cache
        .lookup(Solver::Block, CacheKind::Layout, key(1))
        .is_some());
    for i in 9..12 {
        cache.store(Solver::Block, CacheKind::Layout, make(i, None));
    }
    assert_eq!(cache.lookup(Solver::Block, CacheKind::Layout, key(1)), None);
    assert!(cache
        .lookup(Solver::Block, CacheKind::Layout, key(2))
        .is_some());
    let intrinsic = |i| IntrinsicInput {
        epoch: Epoch(i),
        ..Default::default()
    };
    for i in 0..5 {
        cache.store_intrinsic(
            Solver::Block,
            intrinsic(i),
            MinMaxSizes {
                min_content: u(i as i32),
                max_content: u(80),
            },
        );
    }
    assert_eq!(cache.intrinsic(Solver::Block, intrinsic(0)), None);
    for i in 1..5 {
        assert_eq!(
            cache
                .intrinsic(Solver::Block, intrinsic(i))
                .unwrap()
                .min_content,
            u(i as i32)
        );
    }
}
#[test]
fn installing_shared_children_in_two_arenas_keeps_each_arenas_edges() {
    let a = FragmentArena::default();
    let b = FragmentArena::default();
    let child = a.insert(Fragment::default());
    assert_eq!(b.insert(Fragment::default()), child);
    let list: ChildList = (0..65)
        .map(|_| PlacedChild {
            fragment: child,
            offset: LayoutPoint::default(),
        })
        .collect();
    let first = a.insert(Fragment {
        children: list,
        ..Default::default()
    });
    let second = b.insert(Fragment {
        children: a.get(first).children.clone(),
        ..Default::default()
    });
    a.release(child);
    b.release(child);
    a.release(first);
    while a.release_queue().drain(1) != 0 {}
    assert_eq!(a.fragment_count(), 0);
    assert!(b.contains(child));
    b.release(second);
    while b.release_queue().drain(1) != 0 {}
    assert_eq!(b.fragment_count(), 0);
}
#[test]
fn persistent_chunks_and_bounded_release_protect_shared_children() {
    let a = FragmentArena::default();
    let child = a.insert(Fragment::default());
    let list: ChildList = (0..1025)
        .map(|i| PlacedChild {
            fragment: child,
            offset: LayoutPoint { x: u(i), y: u(0) },
        })
        .collect();
    let mut changed = list.clone();
    for i in [0, 1, 32, 1024] {
        changed.replace(&a, i, *list.get(700).unwrap());
    }
    assert!(!list.chunk_ptr_eq(&changed, 0));
    assert!(!list.chunk_ptr_eq(&changed, 1));
    for chunk in 2..32 {
        assert!(list.chunk_ptr_eq(&changed, chunk))
    }
    assert!(!list.chunk_ptr_eq(&changed, 32));
    assert_eq!(changed.len(), list.iter().count());
    assert!(list.get(1025).is_none());
    let first = a.insert(Fragment {
        children: list,
        ..Default::default()
    });
    let second = a.insert(Fragment {
        children: changed,
        ..Default::default()
    });
    a.release(child);
    a.release(first);
    let mut q = a.release_queue();
    assert_eq!(q.drain(0), 0);
    assert!(a.contains(first));
    while q.drain(3) > 0 {}
    assert!(a.contains(child));
    assert!(!a.contains(first));
    a.release(second);
    assert_eq!(q.drain(1), 1);
    assert!(a.contains(child));
    while q.drain(RELEASE_PER_CHARGE) > 0 {}
    assert!(!a.contains(child));
}
