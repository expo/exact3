mod common;

use common::*;
use exact_layout::*;

#[test]
fn grid_auto_inline_size_fits_content_before_self_alignment() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (width, text, align, automatic_margin, expected_width, start) in [
            (40, "X", AlignSelf::Center, false, 16, 12),
            (40, "", AlignSelf::End, false, 0, 40),
            (40, "X X", AlignSelf::Start, true, 40, 0),
            (40, "XXXX", AlignSelf::Center, false, 64, 0),
            (40, "X", AlignSelf::Stretch, true, 16, 24),
        ] {
            let writing = Writing {
                direction,
                ..Default::default()
            };
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Grid,
                    writing,
                    grid: GridStyle {
                        columns: vec![GridTrackSize::Length(LengthValue::Px(width as f32))],
                        rows: vec![GridTrackSize::Length(LengthValue::Px(40.))],
                    },
                    ..sized(width as f32, 40.)
                },
            );
            let mut item = BoxStyle {
                writing,
                grid_item: GridItemStyle {
                    justify_self: GridAlignment::Safe(align),
                    ..Default::default()
                },
                ..block()
            };
            if automatic_margin {
                item.margin[if direction == Direction::Rtl { 1 } else { 3 }] = LengthValue::Auto;
            }
            let child = tree.insert(Some(root), item);
            tree.set_text(child, text.into());
            let mut job = session(tree);
            let mut offer = space(width);
            offer.writing = writing;
            job.start(root, offer, Solver::Grid).unwrap();
            let accepted = finish(&mut job, 1);
            let root = job.arena().get(accepted.root);
            let placed = root.children.get(0).unwrap();
            let item = job.arena().get(placed.fragment);
            assert_eq!(
                item.size.width,
                px(expected_width),
                "{direction:?} {text:?} {align:?}"
            );
            let x = if direction == Direction::Ltr {
                start
            } else {
                width - expected_width - start
            };
            assert_eq!(placed.offset.x, px(x), "{direction:?} {text:?} {align:?}");
        }
    }
}

#[test]
fn a_fitted_grid_item_honors_its_inline_bounds_before_measuring_rows() {
    for axis in [FlexDirection::Column, FlexDirection::ColumnReverse] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: Display::Grid,
                grid: GridStyle {
                    columns: vec![GridTrackSize::Length(LengthValue::Px(300.))],
                    rows: vec![GridTrackSize::MaxContent],
                },
                ..Default::default()
            },
        );
        let item = tree.insert(
            Some(root),
            BoxStyle {
                display: Display::Flex,
                flex_direction: axis,
                min_size: [LengthValue::Px(100.), LengthValue::Auto],
                max_size: [LengthValue::Px(90.), LengthValue::Auto],
                grid_item: GridItemStyle {
                    justify_self: GridAlignment::Standard(AlignSelf::Start),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        tree.insert(
            Some(item),
            BoxStyle {
                size: [LengthValue::Percent(1.), LengthValue::Auto],
                aspect_ratio: Some(AspectRatio::new(1., 1.)),
                ..block()
            },
        );
        let mut job = session(tree);
        job.start(root, space(300), Solver::Grid).unwrap();
        let accepted = finish(&mut job, 1);
        let root = job.arena().get(accepted.root);
        let item = job.arena().get(root.children.get(0).unwrap().fragment);
        assert_eq!(
            item.size,
            LayoutSize {
                width: px(100),
                height: px(100)
            },
            "{axis:?}"
        );
        assert_eq!(root.size.height, px(100));
    }
}

#[cfg(debug_assertions)]
#[test]
fn fit_content_asks_once_per_measurement_and_publication() {
    use std::time::Instant;

    struct RepeatIntrinsic {
        inner: exact_layout_grid::GridFrame,
        repeat: Option<Question>,
    }

    impl SolverFrame for RepeatIntrinsic {
        fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
            if let Some(question) = self.repeat.take() {
                return FrameStep::Ask(question);
            }
            let next = self.inner.step(ctx, budget);
            if let FrameStep::Ask(question) = &next {
                if matches!(question.kind, QuestionKind::Intrinsic(_)) {
                    self.repeat = Some(question.clone());
                }
            }
            next
        }
    }

    // Child questions an item asks, a phase: an intrinsic column asks its
    // contribution (one); row sizing asks the fit and the layout (two), which
    // publication reuses without repeating either question.
    for (column, per_item) in [
        (GridTrackSize::Length(LengthValue::Px(32.)), 2),
        (GridTrackSize::Auto, 3),
    ] {
        for n in [8, 64] {
            for seeded in [false, true] {
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display: Display::Grid,
                        grid: GridStyle {
                            columns: vec![column.clone()],
                            rows: vec![],
                        },
                        ..Default::default()
                    },
                );
                let item = BoxStyle {
                    grid_item: GridItemStyle {
                        justify_self: GridAlignment::Standard(AlignSelf::End),
                        ..Default::default()
                    },
                    ..block()
                };
                let first = tree.insert(Some(root), item.clone());
                for _ in 1..n {
                    tree.insert(Some(root), item.clone());
                }

                let mut solvers = registry();
                if seeded {
                    solvers.grid = |_, kind| {
                        Ok(Box::new(RepeatIntrinsic {
                            inner: exact_layout_grid::GridFrame::new(kind),
                            repeat: None,
                        }))
                    };
                }
                let releases = LayoutReleases::default();
                let mut job = releases.job(1, 1, tree, solvers);
                for publication in ["cold", "edit", "cached"] {
                    if publication == "edit" {
                        let mut item = item.clone();
                        item.size[1] = LengthValue::Px(2.);
                        assert_eq!(
                            job.write(move |tree| tree.set_style(first, item)),
                            WriteDisposition::Applied
                        );
                    }
                    let start = Instant::now();
                    let mut questions = 0;
                    job.start(root, space(32), Solver::Grid).unwrap();
                    let page = loop {
                        let mut budget = Budget::new(1);
                        let poll = job.step(&mut budget);
                        questions += budget.layout_work.child_questions;
                        match poll {
                            Poll::Yielded => assert_eq!(budget.spent, 1),
                            Poll::Done(page) => break page,
                            _ => panic!("unexpected grid result {poll:?}"),
                        }
                    };
                    let f = job.arena().get(page.root);
                    assert_eq!(f.size.height, px(if publication == "cold" { 0 } else { 2 }));
                    assert_eq!(f.children.iter().count(), n as usize);
                    println!(
                        "{column:?} {publication} {n}, seed {seeded}: {questions} questions, {:?}",
                        start.elapsed()
                    );
                    let bound = if publication == "cached" {
                        0
                    } else {
                        per_item * n
                    };
                    assert_eq!(questions <= bound, !seeded || publication == "cached");
                }
            }
        }
    }
}
