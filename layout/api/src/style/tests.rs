use super::*;

#[test]
fn box_children_restarts_a_text_scan_after_replacement() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    tree.set_text(root, " ".repeat(16_385));
    let mut children = BoxChildren::new(root);
    assert_eq!(children.step(&tree), Some(None));

    let version = tree.text_identity.get().unwrap().next_version();
    let stored = std::rc::Rc::get_mut(tree.node_mut(root).text.as_mut().unwrap()).unwrap();
    let address = stored.bytes.as_ptr();
    stored.bytes.replace_range(..1, "x");
    stored.version = version;
    assert_eq!(stored.bytes.as_ptr(), address);
    assert_eq!(stored.bytes.len(), 16_385);
    assert_eq!(children.step(&tree), Some(Some(root.anonymous_text())));
}

#[test]
fn box_children_restarts_after_a_dropped_store_reuses_the_text_address() {
    let mut first = SimpleTree::default();
    let root = first.insert(None, BoxStyle::default());
    first.set_text(root, " ".repeat(16_385));
    let address = first.text(root).as_ptr();
    let version = first.text_source(root).1;
    let mut children = BoxChildren::new(root);
    assert_eq!(children.step(&first), Some(None));

    // Transfer the allocation after dropping its store to force address reuse.
    let stored = first.node_mut(root).text.take().unwrap();
    let mut bytes = std::rc::Rc::try_unwrap(stored).ok().unwrap().bytes;
    drop(first);
    bytes.replace_range(..1, "x");
    let mut second = SimpleTree::default();
    assert_eq!(second.insert(None, BoxStyle::default()), root);
    second.set_text(root, bytes);
    assert_eq!(second.text(root).as_ptr(), address);
    assert!(second.text_source(root).1 == version);
    assert_eq!(children.step(&second), Some(Some(root.anonymous_text())));
}

fn assert_scan_restarts_in_another_tree(replacement: String) {
    let mut first = SimpleTree::default();
    let root = first.insert(None, BoxStyle::default());
    first.set_text(root, " ".repeat(16_385));
    let mut second = SimpleTree::default();
    assert_eq!(second.insert(None, BoxStyle::default()), root);
    second.set_text(root, replacement);
    assert!(first.text_source(root).1 == second.text_source(root).1);

    let mut children = BoxChildren::new(root);
    assert_eq!(children.step(&first), Some(None));
    assert_eq!(children.step(&second), Some(Some(root.anonymous_text())));
}

#[test]
fn box_children_restarts_in_a_shorter_text_store() {
    assert_scan_restarts_in_another_tree("x".into());
}

#[test]
fn box_children_does_not_skip_the_prefix_in_an_equal_length_text_store() {
    assert_scan_restarts_in_another_tree(format!("x{}", " ".repeat(16_384)));
}

#[test]
fn rollback_restores_the_text_source_of_a_suspended_scan() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let blank = " ".repeat(16_385);
    tree.set_text(root, blank.clone());
    let mut scan = TextScan::default();
    assert_eq!(scan.step(&tree, root), None);
    let version = tree.text_source(root).1;
    let mut job = crate::LayoutReleases::default().into_job(
        1,
        1,
        tree,
        crate::SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
    );
    job.begin_txn();
    job.txn_set_text(root, "new".into());
    assert!(job.tree().text_source(root).1 != version);
    assert_eq!(job.tree().text(root), "new");
    assert!(job.rollback_txn(&mut crate::Budget::new(1)).is_some());
    assert!(job.tree().text_source(root).1 == version);
    assert_eq!(job.tree().text(root), blank);
    assert_eq!(scan.step(job.tree(), root), Some(false));
}

#[test]
fn vertical_writes_visit_only_the_affected_ancestor_path() {
    for depth in [8, 64] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let mut leaf = root;
        for _ in 0..depth {
            tree.insert(Some(root), BoxStyle::default());
            leaf = tree.insert(Some(leaf), BoxStyle::default());
        }
        assert_eq!(tree.vertical_visits, 0);
        for repeated in [false, true] {
            let mut vertical = tree.style(leaf).clone();
            vertical.writing.mode = WritingMode::SidewaysRl;
            let start = std::time::Instant::now();
            let before = tree.vertical_visits;
            tree.set_style(leaf, vertical.clone());
            if repeated {
                tree.set_style(leaf, BoxStyle::default());
                tree.set_style(leaf, vertical);
            }
            let visits = tree.vertical_visits - before;
            println!(
                "depth {depth}, repeated {repeated}, {visits} ancestor visits, {:?}",
                start.elapsed()
            );
            assert_eq!(tree.unsupported_boxes(root), 1);
            assert_eq!(visits <= depth, !repeated);
            assert_eq!(visits, if repeated { 3 * depth } else { depth });
            tree.set_style(leaf, BoxStyle::default());
        }
    }
}

#[test]
fn authored_lengths_resolve_with_one_rounding_rule() {
    let mut calc = CalcTable::default();
    let pure = calc.insert(CalcExpression {
        px: -0.02,
        ..Default::default()
    });
    let mixed = calc.insert(CalcExpression {
        px: 0.02,
        fraction: 0.5,
        ..Default::default()
    });
    let percent = |s: &str| s.parse::<AuthoredPercentage>().unwrap();
    let decimal = calc.insert(CalcExpression {
        percent: percent("29"),
        ..Default::default()
    });
    let decimal_sum = calc.insert(CalcExpression {
        px: 0.,
        percent: percent("19").checked_add(percent("10.0")).unwrap(),
        ..Default::default()
    });
    let decimal_difference = calc.insert(CalcExpression {
        px: -1.,
        percent: percent("30").checked_add(percent("1").negated()).unwrap(),
        ..Default::default()
    });
    let hundred = Some(LayoutUnit::from_raw(6400));
    let basis = Some(LayoutUnit::from_raw(3));
    let large_basis = Some(LayoutUnit::from_raw(30720));
    let authored = |s: &str| LengthValue::AuthoredPercent(s.parse().unwrap());
    for (value, basis, raw) in [
        (LengthValue::Auto, basis, None),
        (LengthValue::Px(0.02), None, Some(1)),
        (LengthValue::Px(-0.02), basis, Some(-1)),
        (LengthValue::Percent(0.5), None, None),
        (LengthValue::Percent(0.5), basis, Some(1)),
        (LengthValue::Percent(-0.5), basis, Some(-1)),
        (authored("45"), large_basis, Some(13824)),
        (authored("-2.5e1"), basis, Some(0)),
        (authored("-25.00"), large_basis, Some(-7680)),
        (authored("45"), None, None),
        (authored("8e80"), large_basis, Some(i32::MAX)),
        (authored("8e-80"), large_basis, Some(0)),
        (LengthValue::Calc(pure), None, Some(-1)),
        (LengthValue::Calc(mixed), None, None),
        (LengthValue::Calc(mixed), basis, Some(2)),
        (authored("29"), hundred, Some(1856)),
        (LengthValue::Calc(decimal), hundred, Some(1856)),
        (LengthValue::Calc(decimal_sum), hundred, Some(1856)),
        (LengthValue::Calc(decimal_difference), hundred, Some(1792)),
        (authored("-29"), hundred, Some(-1856)),
        (LengthValue::Calc(decimal), Some(LayoutUnit::ZERO), Some(0)),
        (LengthValue::Calc(decimal), None, None),
    ] {
        assert_eq!(
            resolve_length(value, basis, &calc)
                .unwrap()
                .map(LayoutUnit::raw),
            raw
        );
    }
    for value in [
        LengthValue::Px(f32::NAN),
        LengthValue::Percent(f32::NAN),
        LengthValue::Calc(calc.insert(CalcExpression {
            fraction: f64::NAN,
            ..Default::default()
        })),
    ] {
        assert_eq!(
            resolve_length(value, None, &calc),
            Err(UnitDiagnostic::NanInput)
        );
    }
    assert_eq!(
        resolve_length(LengthValue::Px(f32::MAX), None, &calc),
        Ok(Some(LayoutUnit::MAX))
    );
}

#[test]
fn calculated_edges_without_basis_keep_fixed_lengths_at_zero_basis() {
    let mut calc = CalcTable::default();
    let plus = LengthValue::Calc(calc.insert(CalcExpression {
        px: 8.,
        percent: "10".parse().unwrap(),
        ..Default::default()
    }));
    let minus = LengthValue::Calc(calc.insert(CalcExpression {
        px: -8.,
        percent: "10".parse().unwrap(),
        ..Default::default()
    }));
    let max_cmp = LengthValue::Calc(
        calc.insert_value(
            crate::CalcValue::compare(
                crate::CalcFunction::Max,
                vec![
                    CalcExpression {
                        percent: "10".parse().unwrap(),
                        ..Default::default()
                    }
                    .into(),
                    CalcExpression {
                        px: 8.,
                        ..Default::default()
                    }
                    .into(),
                ],
            )
            .unwrap(),
        ),
    );
    let min_cmp = LengthValue::Calc(
        calc.insert_value(
            crate::CalcValue::compare(
                crate::CalcFunction::Min,
                vec![
                    CalcExpression {
                        percent: "10".parse().unwrap(),
                        ..Default::default()
                    }
                    .into(),
                    CalcExpression {
                        px: 8.,
                        ..Default::default()
                    }
                    .into(),
                ],
            )
            .unwrap(),
        ),
    );
    let nan_calc = LengthValue::Calc(calc.insert(CalcExpression {
        fraction: f64::NAN,
        ..Default::default()
    }));
    let eight = LayoutUnit::from_raw(8 * 64);
    let neg_eight = LayoutUnit::from_raw(-8 * 64);
    let zero = LayoutUnit::ZERO;

    // `resolve_length` still reports indefinite (`None`) for sizes and insets with no basis.
    assert_eq!(resolve_length(plus, None, &calc), Ok(None));
    assert_eq!(resolve_length(max_cmp, None, &calc), Ok(None));

    // Edge resolvers (`resolve_nonneg_edges` for padding, `resolve_signed_edges` for margin)
    // evaluate cyclic percentages against 0 during intrinsic sizing (CSS Box Sizing 3 §5.2.1).
    let edges = [plus, minus, max_cmp, min_cmp];
    assert_eq!(
        resolve_nonneg_edges(&edges, None, &calc),
        Ok([eight, zero, eight, zero])
    );
    assert_eq!(
        resolve_signed_edges(&edges, None, &calc),
        Ok([eight, neg_eight, eight, zero])
    );

    // Non-finite calculations still fail closed.
    assert_eq!(
        resolve_nonneg_edges(
            &[
                nan_calc,
                LengthValue::Px(0.),
                LengthValue::Px(0.),
                LengthValue::Px(0.)
            ],
            None,
            &calc
        ),
        Err(UnitDiagnostic::NanInput)
    );
    assert_eq!(
        resolve_signed_edges(
            &[
                nan_calc,
                LengthValue::Px(0.),
                LengthValue::Px(0.),
                LengthValue::Px(0.)
            ],
            None,
            &calc
        ),
        Err(UnitDiagnostic::NanInput)
    );
}

#[test]
fn whole_tree_state_detects_a_missing_refusing_child_bit_and_local_refusal() {
    let mut tree = SimpleTree::default();
    let parent = tree.insert(None, BoxStyle::default());
    let mut style = BoxStyle::default();
    style.writing.mode = WritingMode::SidewaysRl;
    let first = tree.insert(Some(parent), style.clone());
    let second = tree.insert(Some(parent), style);
    let mut job = crate::LayoutReleases::default().into_job(
        1,
        1,
        tree,
        crate::SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
    );
    let snapshot = job.state_text();
    job.begin_txn();
    job.txn_set_style(second, BoxStyle::default());
    assert_eq!(
        job.tree()
            .node(parent)
            .refusing_children
            .indices()
            .collect::<Vec<_>>(),
        [0]
    );
    while job.rollback_txn(&mut crate::Budget::new(1)).is_none() {}
    assert_eq!(job.state_text(), snapshot);

    for key in [first, second] {
        assert_eq!(
            job.tree().subtree_refusal(key),
            Some(LayoutRefusal::UnsupportedWritingMode)
        );
    }
    job.tree.node_mut(parent).refusing_children.set(1, false);
    assert_eq!(
        job.tree().subtree_refusal(parent),
        Some(LayoutRefusal::UnsupportedWritingMode)
    );
    assert_ne!(
        job.state_text(),
        snapshot,
        "the comparison missed a dropped child bit"
    );

    job.tree.node_mut(parent).refusing_children.set(1, true);
    assert_eq!(job.state_text(), snapshot);
    let bits = &mut job.tree.node_mut(parent).refusing_children;
    bits.set_count_for_test(1);
    assert_eq!(bits.indices().collect::<Vec<_>>(), [0, 1]);
    assert_ne!(
        job.state_text(),
        snapshot,
        "the comparison missed a changed refusing child count"
    );
    job.tree
        .node_mut(parent)
        .refusing_children
        .set_count_for_test(2);
    assert_eq!(job.state_text(), snapshot);
    job.tree.node_mut(second).refusal = Some(Box::new(LayoutRefusal::UnsupportedSpace));
    assert_ne!(
        job.state_text(),
        snapshot,
        "the comparison missed a changed local refusal"
    );
}

#[test]
fn rollback_of_a_downward_reparent_keeps_the_former_parent_refusing_bits() {
    for budget in [1, u32::MAX] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let mut vertical = BoxStyle::default();
        vertical.writing.mode = WritingMode::SidewaysRl;
        let moved = tree.insert(Some(root), vertical.clone());
        let middle = tree.insert(Some(root), BoxStyle::default());
        let last = tree.insert(Some(root), vertical);
        let mut job = crate::LayoutReleases::default().into_job(
            1,
            1,
            tree,
            crate::SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
        );
        let snapshot = job.state_text();
        job.begin_txn();
        job.txn_reparent(moved, middle, 0);
        while job.rollback_txn(&mut crate::Budget::new(budget)).is_none() {}
        let refusing = |job: &crate::LayoutJob| {
            let node = job.tree().node(root);
            let indices = node.refusing_children.indices();
            indices.map(|i| node.children[i]).collect::<Vec<_>>()
        };
        assert_eq!(job.tree().children(root), [moved, middle, last]);
        assert_eq!(refusing(&job), [moved, last], "budget {budget}");
        assert_eq!(job.state_text(), snapshot, "budget {budget}");
        job.tree.set_style(moved, BoxStyle::default());
        assert_eq!(refusing(&job), [last]);
        assert_eq!(
            LayoutTree::check_subtree(job.tree(), root),
            Err(LayoutRefusal::UnsupportedWritingMode)
        );
    }
}
