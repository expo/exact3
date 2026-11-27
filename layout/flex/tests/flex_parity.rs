#![forbid(unsafe_code)]

mod support;
use exact_layout::*;
use exact_layout_flex::flex_factory;
use support::*;

fn solve(style: BoxStyle, items: &[BoxStyle]) -> CanonicalTree {
    let (tree, root) = flat(style, items);
    run(tree, root, ConstraintSpace::default(), flex_factory, 1).0
}

fn children(t: &CanonicalTree) -> Vec<(LayoutPoint, LayoutSize)> {
    t.fragments[t.root.0 as usize]
        .children
        .iter()
        .map(|c| (c.offset, t.fragments[c.fragment.0 as usize].size))
        .collect()
}

#[test]
fn two_fractional_items_fit_on_one_line() {
    let parent = BoxStyle {
        flex_wrap: FlexWrap::Wrap,
        ..container()
    };
    let child = BoxStyle {
        flex_shrink: 0.,
        ..item(50.01)
    };
    let result = children(&solve(parent, &[child.clone(), child]));
    assert_eq!(result[0].1.width.raw(), 3200);
    assert_eq!(
        result[1].0,
        LayoutPoint {
            x: px(50.),
            y: px(0.)
        }
    );
}

#[test]
fn freeze_and_redistribute() {
    let child = BoxStyle {
        flex_grow: 1.,
        ..item(20.)
    };
    let mut first = child.clone();
    first.max_size[0] = LengthValue::Px(30.);
    let result = children(&solve(container(), &[first, child]));
    assert_eq!([result[0].1.width, result[1].1.width], [px(30.), px(70.)]);
}

#[test]
fn image_clamps_transferred_height_once() {
    let child = BoxStyle {
        aspect_ratio: Some(200. / 656.),
        size: [LengthValue::Px(200.), LengthValue::Auto],
        flex_basis: LengthValue::Auto,
        flex_shrink: 0.,
        max_size: [LengthValue::Auto, LengthValue::Px(130.)],
        ..item(0.)
    };
    let result = solve(
        BoxStyle {
            size: [LengthValue::Px(200.), LengthValue::Auto],
            align_items: AlignItems::FlexStart,
            ..container()
        },
        &[child],
    );
    assert_eq!(
        children(&result)[0].1,
        LayoutSize {
            width: px(200.),
            height: LayoutUnit::from_raw(8320)
        }
    );
    assert_eq!(
        result.fragments[result.root.0 as usize].size.height,
        px(130.)
    );
}

#[test]
fn fractional_grow_and_scaled_shrink() {
    let child = BoxStyle {
        flex_grow: 0.5,
        ..item(0.)
    };
    assert_eq!(children(&solve(container(), &[child]))[0].1.width, px(50.));
    let parent = BoxStyle {
        size: [LengthValue::Px(60.), LengthValue::Auto],
        ..container()
    };
    let result = children(&solve(parent, &[item(80.), item(40.)]));
    assert_eq!([result[0].1.width, result[1].1.width], [px(40.), px(20.)]);
}

#[test]
fn stable_order_and_reverse_wrap() {
    let parent = BoxStyle {
        flex_wrap: FlexWrap::WrapReverse,
        flex_direction: FlexDirection::RowReverse,
        ..container()
    };
    let first = BoxStyle {
        order: 1,
        ..item(45.)
    };
    let last = BoxStyle {
        order: -1,
        ..item(60.)
    };
    let result = solve(parent, &[first.clone(), first, last]);
    let root = &result.fragments[result.root.0 as usize];
    let placed: Vec<_> = root
        .children
        .iter()
        .map(|c| {
            (
                result.fragments[c.fragment.0 as usize].node.index,
                c.offset.x,
                c.offset.y,
            )
        })
        .collect();
    assert_eq!(
        placed,
        [
            (3, px(40.), px(10.)),
            (1, px(55.), px(0.)),
            (2, px(10.), px(0.))
        ]
    );
}

#[test]
fn auto_margins_precede_alignment() {
    let parent = BoxStyle {
        size: [LengthValue::Px(100.), LengthValue::Px(50.)],
        justify_content: JustifyContent::Center,
        ..container()
    };
    let mut child = item(20.);
    child.margin[3] = LengthValue::Auto;
    child.margin[0] = LengthValue::Auto;
    let result = children(&solve(parent, &[child, item(10.)]));
    assert_eq!(
        result[0].0,
        LayoutPoint {
            x: px(70.),
            y: px(40.)
        }
    );
    assert_eq!(result[1].0.x, px(90.));
}

#[test]
fn synthesized_baselines_share_an_offset() {
    let parent = BoxStyle {
        align_items: AlignItems::Baseline,
        ..container()
    };
    let mut tall = item(10.);
    tall.size[1] = LengthValue::Px(25.);
    let tree = solve(parent, &[item(10.), tall]);
    let boxes = children(&tree);
    assert_eq!([boxes[0].0.y, boxes[1].0.y], [px(15.), px(0.)]);
    assert_eq!(
        tree.fragments[tree.root.0 as usize].baselines.first,
        Some(px(25.))
    );
}

#[test]
fn calc_percent_box_edges_and_static_position() {
    let mut tree = SimpleTree::default();
    let calc = tree.calc.insert(CalcExpression {
        px: 2.5,
        fraction: 0.25,
    });
    let root = tree.insert(
        None,
        BoxStyle {
            padding: [LengthValue::Px(3.); 4],
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..container()
        },
    );
    tree.insert(
        Some(root),
        BoxStyle {
            box_sizing: BoxSizing::BorderBox,
            flex_basis: LengthValue::Calc(calc),
            padding: [LengthValue::Percent(0.01); 4],
            ..item(0.)
        },
    );
    let absolute = tree.insert(
        Some(root),
        BoxStyle {
            position: Position::Absolute,
            size: [LengthValue::Px(20.), LengthValue::Px(4.)],
            ..item(0.)
        },
    );
    let result = run(tree, root, ConstraintSpace::default(), flex_factory, 1).0;
    let f = &result.fragments[result.root.0 as usize];
    assert_eq!(children(&result)[0].1.width, px(27.5));
    assert_eq!(f.size.width, px(106.));
    assert_eq!(
        f.out_of_flow.as_ref(),
        [OutOfFlow {
            node: absolute,
            static_position: LayoutPoint {
                x: px(43.),
                y: px(6.)
            }
        }]
    );
}

#[test]
fn every_slice_matches_uninterrupted_layout() {
    let parent = BoxStyle {
        flex_wrap: FlexWrap::Wrap,
        gap: [LengthValue::Px(1.); 2],
        ..container()
    };
    let items: Vec<_> = (0..45)
        .map(|n| BoxStyle {
            flex_grow: 1.,
            max_size: [LengthValue::Px(11. + n as f32), LengthValue::Auto],
            ..item(9.)
        })
        .collect();
    let build = || flat(parent.clone(), &items);
    let (t, root) = build();
    let (sliced, yields) = run(t, root, ConstraintSpace::default(), flex_factory, 1);
    assert!(yields > items.len() * 8);
    let (t, root) = build();
    assert_eq!(
        sliced,
        run(t, root, ConstraintSpace::default(), flex_factory, u32::MAX).0
    );
}

#[path = "support/captures.rs"]
mod captures;

#[path = "support/questions.rs"]
mod questions;

#[test]
fn negative_border_box_base_can_hit_the_zero_content_floor() {
    let padded = BoxStyle {
        box_sizing: BoxSizing::BorderBox,
        padding: [
            LengthValue::Px(0.),
            LengthValue::Px(30.),
            LengthValue::Px(0.),
            LengthValue::Px(30.),
        ],
        flex_grow: 1.,
        ..item(0.)
    };
    let other = BoxStyle {
        flex_grow: 1.,
        ..item(0.)
    };
    for factory in [flex_factory, exact_layout_flex::general_flex_factory] {
        let (tree, root) = flat(container(), &[padded.clone(), other.clone()]);
        let result = run(tree, root, ConstraintSpace::default(), factory, 1).0;
        let boxes = children(&result);
        assert_eq!([boxes[0].1.width, boxes[1].1.width], [px(60.), px(40.)]);
    }
}

#[test]
fn nested_column_clamps_image_at_130() {
    let mut t = SimpleTree::default();
    let root = t.insert(
        None,
        BoxStyle {
            size: [LengthValue::Px(400.), LengthValue::Auto],
            align_items: AlignItems::FlexStart,
            ..container()
        },
    );
    let col = t.insert(
        Some(root),
        BoxStyle {
            size: [LengthValue::Px(200.), LengthValue::Auto],
            flex_direction: FlexDirection::Column,
            ..container()
        },
    );
    let image = t.insert(
        Some(col),
        BoxStyle {
            display: Display::Flex,
            aspect_ratio: Some(200. / 656.),
            max_size: [LengthValue::Auto, LengthValue::Px(130.)],
            ..Default::default()
        },
    );
    let result = run(t, root, ConstraintSpace::default(), flex_factory, 1).0;
    for key in [col, image] {
        let f = result.fragments.iter().find(|f| f.node == key).unwrap();
        assert_eq!(
            f.size,
            LayoutSize {
                width: px(200.),
                height: LayoutUnit::from_raw(8320)
            }
        );
    }
}

#[test]
fn published_tree_includes_negative_overflow_and_replays_height_proof() {
    let parent = BoxStyle {
        size: [LengthValue::Px(60.), LengthValue::Px(20.)],
        flex_direction: FlexDirection::RowReverse,
        ..container()
    };
    let child = BoxStyle {
        flex_shrink: 0.,
        ..item(80.)
    };
    let (t, root) = flat(parent, &[child]);
    let mut r = SolverRegistry::new(|_, _| Err(LayoutRefusal::UnlinkedSolver("block")));
    exact_layout_flex::register_flex(&mut r);
    let mut job = LayoutJob::new(1, 1, t, r);
    let mut ids = vec![];
    for _ in 0..2 {
        job.start(root, ConstraintSpace::default(), Solver::Flex)
            .unwrap();
        let Poll::Done(done) = job.step(&mut Budget::new(u32::MAX)) else {
            panic!("layout incomplete")
        };
        let f = job.arena().get(done.root);
        assert_eq!(f.proof, HeightProof::Definite);
        assert_eq!(
            f.overflow,
            LayoutRect {
                x: px(-20.),
                y: px(0.),
                width: px(80.),
                height: px(20.)
            }
        );
        ids.push(done.root);
    }
    assert_eq!(ids[0], ids[1]);
}

#[test]
fn scrollable_extent_includes_the_end_margin_and_padding() {
    let parent = BoxStyle {
        padding: [LengthValue::Px(4.); 4],
        overflow: [Overflow::Auto; 2],
        ..container()
    };
    let mut child = BoxStyle {
        flex_shrink: 0.,
        ..item(120.)
    };
    child.margin[1] = LengthValue::Px(10.);
    let result = solve(parent, &[child]);
    let f = &result.fragments[result.root.0 as usize];
    assert_eq!(f.size.width, px(108.));
    assert_eq!(f.overflow.width, px(138.));
}
