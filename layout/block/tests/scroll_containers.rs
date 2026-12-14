//! Scroll geometry across the registered solvers.
mod common;

use common::*;
use exact_layout::*;

fn rect(x: i32, y: i32, width: i32, height: i32) -> LayoutRect {
    LayoutRect {
        x: px(x),
        y: px(y),
        width: px(width),
        height: px(height),
    }
}

#[test]
fn posted_gutters_leave_the_border_box_and_resize_the_scrollport() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        let mut tree = SimpleTree::default();
        let style = BoxStyle {
            display,
            overflow: [Overflow::Visible, Overflow::Auto],
            padding: [5., 8., 10., 7.].map(LengthValue::Px),
            border: LayoutSides {
                top: px(2),
                right: px(4),
                bottom: px(6),
                left: px(3),
            },
            ..sized(120., 100.)
        };
        let root = tree.insert(None, style.clone());
        let item = tree.insert(
            Some(root),
            BoxStyle {
                size: [LengthValue::Percent(1.), LengthValue::Px(160.)],
                margin: [0., 0., 12., 0.].map(LengthValue::Px),
                ..block()
            },
        );
        let mut job = session(tree);
        job.start(root, space(500), solver).unwrap();
        let accepted = finish(&mut job, 1);
        let before = job.arena().get(accepted.root);
        assert_eq!(before.scroll.as_deref().unwrap().port, rect(3, 2, 135, 115));

        let guttered = BoxStyle {
            scrollbar_gutter: LayoutSides {
                top: px(1),
                right: px(11),
                bottom: px(9),
                left: px(2),
            },
            ..style
        };
        assert_eq!(
            job.write(move |tree| tree.set_style(root, guttered)),
            WriteDisposition::Applied
        );
        job.start(root, space(500), solver).unwrap();
        assert!(matches!(job.step(&mut Budget::new(1)), Poll::Yielded));
        job.cancel();
        assert_eq!(job.accepted_root(), Some(accepted.root));

        job.start(root, space(500), solver).unwrap();
        let settled = finish(&mut job, 1);
        let after = job.arena().get(settled.root);
        let scroll = after.scroll.clone().unwrap();
        assert_eq!(after.size, before.size, "{display:?}");
        assert_eq!(after.border, before.border);
        assert_eq!(scroll.port, rect(5, 3, 122, 105), "{display:?}");
        assert_eq!(scroll.overflow, rect(0, 0, 122, 187), "{display:?}");
        let child = after.children.get(0).unwrap();
        let fragment = job.arena().get(child.fragment);
        assert_eq!(fragment.node, item);
        assert_eq!(fragment.size.width, px(107), "{display:?}");
        assert_eq!([child.offset.x, child.offset.y], [px(12), px(8)]);
        assert!(settled.receipt.ops.iter().any(|op| matches!(
            op, ReceiptOp::Update { key: (node, 0), geometry }
                if *node == root && geometry.scroll.as_deref() == Some(scroll.as_ref())
        )));
    }
}

#[test]
fn a_scroll_items_automatic_minimum_is_zero_and_clip_keeps_content_minimum() {
    use Overflow::{Clip, Hidden, Visible};
    for (display, solver) in [(Display::Flex, Solver::Flex), (Display::Grid, Solver::Grid)] {
        for (overflow, width) in [
            ([Hidden, Visible], 80),
            ([Clip, Visible], 180),
            ([Hidden, Clip], 80),
            ([Clip, Hidden], 180),
        ] {
            let mut tree = SimpleTree::default();
            let parent = tree.insert(
                None,
                BoxStyle {
                    display,
                    ..sized(80., 60.)
                },
            );
            let item = tree.insert(
                Some(parent),
                BoxStyle {
                    overflow,
                    ..block()
                },
            );
            tree.insert(Some(item), sized(180., 20.));
            let mut job = session(tree);
            job.start(parent, space(80), solver).unwrap();
            let placed = finish(&mut job, 1);
            let parent = job.arena().get(placed.root);
            let item = job.arena().get(parent.children.get(0).unwrap().fragment);
            assert_eq!(item.size.width, px(width), "{display:?} {overflow:?}");
            if overflow[0] == Hidden {
                assert_eq!(item.scroll.as_deref().unwrap().overflow.width, px(180));
                assert_eq!(parent.overflow.width, px(80));
            } else if overflow[1] == Hidden {
                assert_eq!(item.scroll.as_deref().unwrap().port.width, px(180));
            } else {
                assert!(item.scroll.is_none());
            }
        }
    }
}

#[test]
fn a_refused_update_leaves_the_accepted_scroll_geometry() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            overflow: [Overflow::Auto; 2],
            ..sized(70., 90.)
        },
    );
    let child = tree.insert(Some(root), sized(100., 120.));
    let releases = LayoutReleases::default();
    let mut job = releases.job(
        1,
        1,
        tree,
        SolverRegistry::new(exact_layout_block::block_factory),
    );
    let accepted = run(&mut job, root, 70, 1);
    let scroll = job.arena().get(accepted.root).scroll.clone();
    assert_eq!(
        job.write(move |tree| {
            let mut style = tree.style(root).clone();
            style.scrollbar_gutter.right = px(13);
            tree.set_style(root, style);
            tree.set_style(
                child,
                BoxStyle {
                    display: Display::Flex,
                    ..sized(100., 120.)
                },
            );
        }),
        WriteDisposition::Applied
    );
    job.start(root, space(70), Solver::Block).unwrap();
    let mut budget = Budget::new(40);
    assert!(matches!(
        job.step(&mut budget),
        Poll::Refused(LayoutRefusal::UnlinkedSolver("flex"))
    ));
    assert_eq!(job.accepted_root(), Some(accepted.root));
    assert_eq!(job.arena().get(accepted.root).scroll, scroll);
}

#[test]
/// Content alignment opens no start side: content placed before the start
/// edge, and a positioned box farther out, are unreachable (the pinned
/// browser's `scroll-content-alignment` controls).
fn alignment_opens_no_start_side_and_farther_positioned_boxes_stay_unreachable() {
    for (direction, child_x, beyond, extent_x) in [
        (FlexDirection::Row, -60, -150., 0),
        (FlexDirection::RowReverse, 0, 190., 0),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: Display::Flex,
                overflow: [Overflow::Auto; 2],
                flex_direction: direction,
                justify_content: JustifyContent::FlexEnd,
                ..sized(100., 50.)
            },
        );
        tree.insert(
            Some(root),
            BoxStyle {
                flex_shrink: 0.,
                ..sized(160., 10.)
            },
        );
        tree.insert(
            Some(root),
            BoxStyle {
                position: Position::Absolute,
                inset: [
                    LengthValue::Auto,
                    LengthValue::Auto,
                    LengthValue::Auto,
                    LengthValue::Px(beyond),
                ],
                ..sized(20., 10.)
            },
        );
        let mut job = session(tree);
        job.start(root, space(100), Solver::Flex).unwrap();
        let placed = finish(&mut job, 1);
        let f = job.arena().get(placed.root);
        assert_eq!(f.children.get(0).unwrap().offset.x, px(child_x));
        assert_eq!(
            f.scroll.as_deref().unwrap().overflow,
            rect(extent_x, 0, 100, 50)
        );
    }
}

#[test]
fn a_positioned_box_before_block_start_cannot_extend_inline_scroll() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for (top, width) in [(-40., 100), (-5., 170)] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display,
                    position: Position::Relative,
                    overflow: [Overflow::Auto; 2],
                    ..sized(100., 70.)
                },
            );
            tree.insert(
                Some(root),
                BoxStyle {
                    position: Position::Absolute,
                    inset: [
                        LengthValue::Px(top),
                        LengthValue::Auto,
                        LengthValue::Auto,
                        LengthValue::Px(150.),
                    ],
                    ..sized(20., 20.)
                },
            );
            let mut job = session(tree);
            job.start(root, space(100), solver).unwrap();
            let placed = finish(&mut job, 1);
            let f = job.arena().get(placed.root);
            assert_eq!(f.children.get(0).unwrap().offset.y, px(top as i32));
            assert_eq!(
                f.scroll.as_deref().unwrap().overflow,
                rect(0, 0, width, 70),
                "{display:?} {top}"
            );
        }
    }
}

/// A scrolling grid item's posted gutter belongs to its border-box floor, as
/// the item's own box counts it (CSS Overflow 3 §3, CSS Grid 2 §6.6).
#[test]
fn a_scrolling_grid_items_gutter_is_in_its_track_floor() {
    for (direction, gutter, padding) in [
        (Direction::Ltr, 15, 5),
        (Direction::Ltr, 0, 5),
        (Direction::Rtl, 15, 0),
    ] {
        for sizing in [BoxSizing::ContentBox, BoxSizing::BorderBox] {
            let mut tree = SimpleTree::default();
            let writing = Writing {
                direction,
                ..Default::default()
            };
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Grid,
                    writing,
                    grid: GridStyle {
                        columns: vec![GridTrackSize::Auto; 2],
                        rows: vec![GridTrackSize::Auto],
                    },
                    justify_content: JustifyContent::Start,
                    ..sized(4., 4.)
                },
            );
            let mut style = BoxStyle {
                overflow: [Overflow::Auto; 2],
                box_sizing: sizing,
                writing,
                padding: [0., padding as f32, 0., padding as f32].map(LengthValue::Px),
                ..block()
            };
            if direction == Direction::Rtl {
                style.scrollbar_gutter.left = px(gutter);
            } else {
                style.scrollbar_gutter.right = px(gutter);
            }
            let item = tree.insert(Some(root), style);
            tree.insert(Some(item), sized(30., 30.));
            tree.insert(Some(root), sized(0., 0.));
            let mut job = session(tree);
            let mut constraint = space(4);
            constraint.writing = writing;
            job.start(root, constraint, Solver::Grid).unwrap();
            let placed = finish(&mut job, 1);
            let f = job.arena().get(placed.root);
            let child = job.arena().get(f.children.get(0).unwrap().fragment);
            assert_eq!(child.node, item);
            let floor = px(gutter + 2 * padding);
            assert_eq!(child.size.width, floor, "{direction:?} {sizing:?} {gutter}");
            assert_eq!(child.scroll.as_deref().unwrap().port.width, px(2 * padding));
            // The first track is as wide as the item's border-box floor.
            let next = f.children.get(1).unwrap().offset.x;
            let track_end = if direction == Direction::Rtl {
                px(4) - next
            } else {
                next
            };
            assert_eq!(track_end, floor, "{direction:?} {sizing:?} {gutter}");
        }
    }
}

/// A posted gutter changes no solver's transfer through a preferred aspect
/// ratio: a content-box length includes the gutter (CSS Sizing 4 §5).
#[test]
fn a_gutter_leaves_the_ratio_transfer_of_every_solver_unchanged() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for sizing in [BoxSizing::ContentBox, BoxSizing::BorderBox] {
            for (gutter, padding) in [(0, 0), (10, 0), (10, 6)] {
                let mut tree = SimpleTree::default();
                let mut style = BoxStyle {
                    display,
                    overflow: [Overflow::Auto; 2],
                    box_sizing: sizing,
                    aspect_ratio: Some(AspectRatio::new(1., 1.)),
                    size: [LengthValue::Px(100.), LengthValue::Auto],
                    padding: [padding as f32; 4].map(LengthValue::Px),
                    ..block()
                };
                style.scrollbar_gutter.right = px(gutter);
                let root = tree.insert(None, style);
                let mut job = session(tree);
                job.start(root, space(500), solver).unwrap();
                let placed = finish(&mut job, 1);
                let f = job.arena().get(placed.root);
                let (width, height) = match sizing {
                    BoxSizing::ContentBox => (100 + 2 * padding, 100 + 2 * padding),
                    BoxSizing::BorderBox => (100, 100),
                };
                assert_eq!(
                    (f.size.width, f.size.height),
                    (px(width), px(height)),
                    "{display:?} {sizing:?} {gutter} {padding}"
                );
            }
        }
    }
}

/// A scrolling grid item's ratio transfers its block size to the same
/// inline contribution with or without a gutter.
#[test]
fn a_scrolling_grid_items_ratio_includes_its_gutter() {
    for gutter in [0, 10] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: Display::Grid,
                grid: GridStyle {
                    columns: vec![GridTrackSize::Auto, GridTrackSize::Auto],
                    rows: vec![GridTrackSize::Length(LengthValue::Px(50.))],
                },
                justify_content: JustifyContent::Start,
                ..sized(300., 50.)
            },
        );
        let mut style = BoxStyle {
            overflow: [Overflow::Auto; 2],
            aspect_ratio: Some(AspectRatio::new(1., 1.)),
            size: [LengthValue::Auto, LengthValue::Px(50.)],
            ..block()
        };
        style.scrollbar_gutter.right = px(gutter);
        tree.insert(Some(root), style);
        tree.insert(Some(root), sized(0., 0.));
        let mut job = session(tree);
        job.start(root, space(300), Solver::Grid).unwrap();
        let placed = finish(&mut job, 1);
        let f = job.arena().get(placed.root);
        let item = job.arena().get(f.children.get(0).unwrap().fragment);
        assert_eq!(item.size.width, px(50), "{gutter}");
        assert_eq!(f.children.get(1).unwrap().offset.x, px(50), "{gutter}");
    }
}

/// Empty tracks are part of a scrolling grid's scrollable overflow, with
/// their alignment and the end padding (CSS Grid 2 §5.3).
#[test]
fn empty_grid_tracks_extend_scrollable_overflow() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (align, start) in [(JustifyContent::Start, 0), (JustifyContent::End, 1)] {
            let mut tree = SimpleTree::default();
            let writing = Writing {
                direction,
                ..Default::default()
            };
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Grid,
                    writing,
                    overflow: [Overflow::Auto; 2],
                    justify_content: align,
                    padding: [0., 7., 0., 7.].map(LengthValue::Px),
                    grid: GridStyle {
                        columns: vec![GridTrackSize::Length(LengthValue::Px(300.))],
                        rows: vec![GridTrackSize::Length(LengthValue::Px(150.))],
                    },
                    ..sized(100., 100.)
                },
            );
            let mut constraint = space(114);
            constraint.writing = writing;
            let mut job = session(tree);
            job.start(root, constraint, Solver::Grid).unwrap();
            let placed = finish(&mut job, 1);
            let scroll = *job.arena().get(placed.root).scroll.as_deref().unwrap();
            // End alignment overflows the start side, which stays unreachable
            // (the pinned browser's `scroll-content-alignment` controls). The
            // end padding follows the tracks on the end side only.
            let (x, width) = match (direction, start) {
                (Direction::Ltr, 0) => (0, 314),
                (Direction::Ltr, _) => (0, 114),
                (_, 0) => (-200, 314),
                _ => (0, 114),
            };
            assert_eq!(
                (
                    scroll.overflow.x,
                    scroll.overflow.width,
                    scroll.overflow.height
                ),
                (px(x), px(width), px(150)),
                "{direction:?} {align:?}"
            );
        }
    }
}

/// A relatively positioned in-flow box wholly before the reachable start
/// edge of one axis extends neither axis; its flow box still places the end
/// padding (CSS Overflow 3 §2.2). The start side of a reversed axis is its end.
#[test]
fn an_unreachable_in_flow_box_extends_neither_axis() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for (shift, height) in [(-20., 104), (-5., 160), (20., 160)] {
                let rtl = direction == Direction::Rtl;
                // Toward the unreachable side: left in LTR, right in RTL.
                let left = if rtl { -shift } else { shift };
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display,
                        writing,
                        overflow: [Overflow::Auto; 2],
                        padding: [0., 0., 4., 0.].map(LengthValue::Px),
                        ..sized(100., 100.)
                    },
                );
                tree.insert(
                    Some(root),
                    BoxStyle {
                        position: Position::Relative,
                        writing,
                        inset: [
                            LengthValue::Px(150.),
                            LengthValue::Auto,
                            LengthValue::Auto,
                            LengthValue::Px(left),
                        ],
                        flex_shrink: 0.,
                        ..sized(10., 10.)
                    },
                );
                let mut constraint = space(100);
                constraint.writing = writing;
                let mut job = session(tree);
                job.start(root, constraint, solver).unwrap();
                let placed = finish(&mut job, 1);
                let scroll = *job.arena().get(placed.root).scroll.as_deref().unwrap();
                assert_eq!(
                    (scroll.overflow.width, scroll.overflow.height),
                    (px(100), px(height)),
                    "{display:?} {direction:?} {shift}"
                );
            }
        }
    }
}

#[test]
fn positioned_zero_area_boxes_only_contribute_their_nonempty_overflow() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for position in [Position::Absolute, Position::Relative] {
            for (width, height, has_descendant, bottom) in [
                (20., 0., false, 30),
                (0., 8., false, 30),
                (-10., 8., false, 30),
                (0., 0., true, 71),
                (20., 8., false, 68),
            ] {
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display,
                        position: Position::Relative,
                        overflow: [Overflow::Hidden; 2],
                        ..sized(50., 30.)
                    },
                );
                let item = tree.insert(
                    Some(root),
                    BoxStyle {
                        position,
                        inset: [
                            LengthValue::Px(60.),
                            LengthValue::Auto,
                            LengthValue::Auto,
                            LengthValue::Auto,
                        ],
                        ..sized(width, height)
                    },
                );
                if has_descendant {
                    tree.insert(Some(item), sized(14., 11.));
                }
                let mut job = session(tree);
                job.start(root, space(50), solver).unwrap();
                let placed = finish(&mut job, 1);
                let fragment = job.arena().get(placed.root);
                assert_eq!(
                    fragment.children.get(0).unwrap().offset.y,
                    px(60),
                    "{display:?} {position:?}"
                );
                assert_eq!(
                    fragment.scroll.as_deref().unwrap().overflow.height,
                    px(bottom),
                    "{display:?} {position:?} {width} {height} {has_descendant}"
                );
            }
        }
    }
}

#[test]
fn a_short_line_scrolls_to_the_font_content_edge() {
    for (line_height, expected) in [(0, 10), (8, 14), (20, 20), (30, 30)] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                overflow: [Overflow::Hidden; 2],
                ..sized(70., 0.)
            },
        );
        let child = tree.insert(Some(root), block());
        tree.set_text(child, "X".into());
        tree.set_text_style(
            child,
            TextStyle {
                font: FontStyle {
                    size: 20.,
                    ..Default::default()
                },
                line_height: Some(px(line_height)),
                ..Default::default()
            },
        );
        let mut job = session(tree);
        let page = run(&mut job, root, 70, 1);
        let root = job.arena().get(page.root);
        let child = job.arena().get(root.children.get(0).unwrap().fragment);
        assert_eq!(child.size.height, px(line_height));
        assert_eq!(
            root.scroll.as_deref().unwrap().overflow.height,
            px(expected)
        );
    }
}

#[test]
fn relative_percentage_insets_use_the_containing_blocks_definite_height() {
    for (display, solver, axis, wrap) in [
        (
            Display::Block,
            Solver::Block,
            FlexDirection::Row,
            FlexWrap::Nowrap,
        ),
        (
            Display::Grid,
            Solver::Grid,
            FlexDirection::Row,
            FlexWrap::Nowrap,
        ),
        (
            Display::Flex,
            Solver::Flex,
            FlexDirection::Row,
            FlexWrap::Nowrap,
        ),
        (
            Display::Flex,
            Solver::Flex,
            FlexDirection::RowReverse,
            FlexWrap::WrapReverse,
        ),
        (
            Display::Flex,
            Solver::Flex,
            FlexDirection::ColumnReverse,
            FlexWrap::Wrap,
        ),
    ] {
        for height in [LengthValue::Auto, LengthValue::Px(60.)] {
            let make = |inset| {
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display,
                        position: Position::Relative,
                        size: [LengthValue::Px(80.), height],
                        flex_direction: axis,
                        flex_wrap: wrap,
                        ..block()
                    },
                );
                tree.insert(
                    Some(root),
                    BoxStyle {
                        position: Position::Relative,
                        inset,
                        ..sized(40., 20.)
                    },
                );
                let mut job = session(tree);
                job.start(root, space(80), solver).unwrap();
                let accepted = finish(&mut job, 1);
                job.arena()
                    .get(accepted.root)
                    .children
                    .get(0)
                    .unwrap()
                    .offset
            };
            let auto = [LengthValue::Auto; 4];
            let base = make(auto);
            let basis = if height == LengthValue::Auto {
                if solver == Solver::Grid {
                    20
                } else {
                    0
                }
            } else {
                60
            };
            for (side, sign) in [(0, 1), (2, -1)] {
                let mut inset = auto;
                inset[side] = LengthValue::Percent(0.25);
                inset[3] = LengthValue::Percent(0.25);
                let shifted = make(inset);
                assert_eq!(shifted.x - base.x, px(20), "{display:?} {axis:?}");
                assert_eq!(
                    shifted.y - base.y,
                    px(sign * basis / 4),
                    "{display:?} {height:?} {axis:?} {side}"
                );
            }
        }
    }
}

#[test]
fn only_definite_block_sizes_supply_a_percentage_basis() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for definite in [true, false] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle { display, ..block() });
            let child = tree.insert(
                Some(root),
                BoxStyle {
                    size: [LengthValue::Px(30.), LengthValue::Percent(0.5)],
                    ..block()
                },
            );
            tree.insert(Some(child), sized(10., 8.));
            let mut job = session(tree);
            let mut constraint = space(90);
            constraint.fixed[1] = Some((px(80), Definite(definite)));
            job.start(root, constraint, solver).unwrap();
            let page = finish(&mut job, 1);
            let root = job.arena().get(page.root);
            let size = job.arena().get(root.children.get(0).unwrap().fragment).size;
            let expected = if definite || solver == Solver::Grid {
                40
            } else {
                8
            };
            assert_eq!(size.height, px(expected), "{display:?} {definite}");
        }
    }
}

#[test]
fn an_inline_box_uses_the_same_relative_percentage_basis_as_a_block() {
    for definite in [false, true] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.insert(
            Some(root),
            BoxStyle {
                display: Display::InlineBlock,
                position: Position::Relative,
                inset: [
                    LengthValue::Percent(0.25),
                    LengthValue::Auto,
                    LengthValue::Px(-2.),
                    LengthValue::Auto,
                ],
                ..sized(15., 20.)
            },
        );
        let mut job = session(tree);
        let mut offer = space(80);
        offer.fixed[1] = Some((px(60), Definite(definite)));
        job.start(root, offer, Solver::Block).unwrap();
        let accepted = finish(&mut job, 1);
        let root = job.arena().get(accepted.root);
        let item = root.children.get(0).unwrap();
        assert_eq!(item.offset.y, px(if definite { 15 } else { 2 }));
    }
}

#[test]
fn an_overlong_line_starts_at_the_logical_start_edge() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for width in [0, 24] {
            for overflow in [Overflow::Visible, Overflow::Hidden] {
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        writing,
                        ..sized(100., 50.)
                    },
                );
                let child = tree.insert(
                    Some(root),
                    BoxStyle {
                        writing,
                        overflow: [overflow; 2],
                        ..sized(width as f32, 20.)
                    },
                );
                tree.set_text(child, "XXXX".into());
                tree.set_text_style(
                    child,
                    TextStyle {
                        text_align: TextAlign::Center,
                        ..Default::default()
                    },
                );
                let mut job = session(tree);
                let mut offer = space(100);
                offer.writing = writing;
                job.start(root, offer, Solver::Block).unwrap();
                let page = finish(&mut job, 1);
                let root = job.arena().get(page.root);
                let child = job.arena().get(root.children.get(0).unwrap().fragment);
                let left = if direction == Direction::Rtl {
                    width - 64
                } else {
                    0
                };
                assert_eq!(line_summaries(job.arena(), &child)[0].1, px(left));
                assert_eq!(child.overflow.x, px(left));
                assert_eq!(child.overflow.width, px(64));
                if overflow == Overflow::Hidden {
                    assert_eq!(
                        child.scroll.as_deref().unwrap().overflow,
                        rect(left, 0, 64, 20)
                    );
                }
            }
        }
    }
}

#[test]
fn flex_end_padding_follows_items_only_for_a_scroll_container() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for axis in [FlexDirection::Column, FlexDirection::ColumnReverse] {
            for overflow in [Overflow::Visible, Overflow::Hidden, Overflow::Clip] {
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display: Display::Flex,
                        writing,
                        flex_direction: axis,
                        overflow: [overflow; 2],
                        padding: [5., 6., 7., 8.].map(LengthValue::Px),
                        ..sized(100., 0.)
                    },
                );
                tree.insert(
                    Some(root),
                    BoxStyle {
                        writing,
                        flex_shrink: 0.,
                        ..sized(50., 80.)
                    },
                );
                let mut job = session(tree);
                let mut offer = space(114);
                offer.writing = writing;
                job.start(root, offer, Solver::Flex).unwrap();
                let page = finish(&mut job, 1);
                let f = job.arena().get(page.root);
                let reverse = axis == FlexDirection::ColumnReverse;
                let y = if reverse { -75 } else { 5 };
                assert_eq!(f.children.get(0).unwrap().offset.y, px(y));
                if overflow == Overflow::Hidden {
                    let start = if reverse { -80 } else { 0 };
                    assert_eq!(
                        f.scroll.as_deref().unwrap().overflow,
                        rect(0, start, 114, 92)
                    );
                } else {
                    let bounds = if reverse {
                        rect(0, -75, 114, 87)
                    } else {
                        rect(0, 0, 114, 85)
                    };
                    assert_eq!(f.overflow, bounds, "{direction:?} {axis:?} {overflow:?}");
                }
            }
        }
    }
}

#[test]
fn grid_static_alignment_uses_grid_area_only_for_its_own_positioned_boxes() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for contains in [false, true] {
            for lines in [false, true] {
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display: Display::Block,
                        position: Position::Relative,
                        ..Default::default()
                    },
                );
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let grid = tree.insert(
                    Some(root),
                    BoxStyle {
                        writing,
                        border: LayoutSides {
                            top: px(2),
                            right: px(2),
                            bottom: px(2),
                            left: px(2),
                        },
                        padding: [5., 8., 3., 6.].map(LengthValue::Px),
                        position: if contains {
                            Position::Relative
                        } else {
                            Position::Static
                        },
                        size: [LengthValue::Px(100.), LengthValue::Px(50.)],
                        display: Display::Grid,
                        grid: GridStyle {
                            columns: [30., 40.]
                                .map(|n| GridTrackSize::Length(LengthValue::Px(n)))
                                .into(),
                            rows: vec![GridTrackSize::Length(LengthValue::Px(20.))],
                        },
                        ..Default::default()
                    },
                );
                let mut item = BoxStyle {
                    writing,
                    position: Position::Absolute,
                    size: [LengthValue::Px(20.), LengthValue::Px(10.)],
                    ..Default::default()
                };
                if lines {
                    item.grid_item.placement = [
                        [GridLine::Line(2), GridLine::Line(3)],
                        [GridLine::Line(1), GridLine::Line(2)],
                    ];
                }
                let item = tree.insert(Some(grid), item);
                let releases = LayoutReleases::default();
                let mut job = releases.job(1, 1, tree, registry());
                job.start(root, space(150), Solver::Block).unwrap();
                let id = finish(&mut job, 1).root;
                let root = job.arena().get(id);
                let cb = if contains {
                    job.arena().get(root.children.get(0).unwrap().fragment)
                } else {
                    root
                };
                let offset = cb
                    .children
                    .iter()
                    .find(|p| job.arena().get(p.fragment).node == item)
                    .unwrap()
                    .offset;
                let (x, y) = match (direction, contains, lines) {
                    (Direction::Ltr, false, _) => (8, 7),
                    (Direction::Rtl, false, _) => (88, 7),
                    (Direction::Ltr, true, false) => (2, 2),
                    (Direction::Rtl, true, false) => (96, 2),
                    (Direction::Ltr, true, true) => (38, 7),
                    (Direction::Rtl, true, true) => (58, 7),
                };
                assert_eq!(
                    offset,
                    LayoutPoint { x: px(x), y: px(y) },
                    "{direction:?} {contains} {lines}"
                );
            }
        }
    }
}

#[test]
fn block_overflow_keeps_zero_area_flow_only_for_scrolling_padding() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for overflow in [Overflow::Visible, Overflow::Hidden, Overflow::Clip] {
            for height in [0, 4] {
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        writing,
                        overflow: [overflow; 2],
                        padding: [0., 3., 0., 5.].map(LengthValue::Px),
                        ..sized(0., 30.)
                    },
                );
                tree.insert(
                    Some(root),
                    BoxStyle {
                        writing,
                        margin: [0., 7., 0., 11.].map(LengthValue::Px),
                        ..sized(50., height as f32)
                    },
                );
                let mut job = session(tree);
                let mut offer = space(100);
                offer.writing = writing;
                job.start(root, offer, Solver::Block).unwrap();
                let page = finish(&mut job, 1);
                let f = job.arena().get(page.root);
                let expected = match (overflow, direction, height) {
                    (Overflow::Hidden, Direction::Ltr, _) => rect(0, 0, 76, 30),
                    (Overflow::Hidden, Direction::Rtl, _) => rect(-68, 0, 76, 30),
                    (_, _, 0) => rect(0, 0, 8, 30),
                    (_, Direction::Ltr, _) => rect(0, 0, 66, 30),
                    (_, Direction::Rtl, _) => rect(-52, 0, 60, 30),
                };
                assert_eq!(f.overflow, expected, "{direction:?} {overflow:?} {height}");
                if let Some(scroll) = f.scroll.as_deref() {
                    assert_eq!(scroll.overflow, expected);
                }
            }
        }
    }
}

#[test]
fn a_scrolling_fragment_publishes_only_reachable_overflow() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for position in [Position::Relative, Position::Absolute] {
                let writing = Writing {
                    direction,
                    ..Default::default()
                };
                let mut tree = SimpleTree::default();
                let root = tree.insert(
                    None,
                    BoxStyle {
                        display,
                        writing,
                        position: Position::Relative,
                        overflow: [Overflow::Hidden; 2],
                        ..sized(50., 30.)
                    },
                );
                let left = if direction == Direction::Ltr {
                    -75.
                } else {
                    75.
                };
                tree.insert(
                    Some(root),
                    BoxStyle {
                        writing,
                        position,
                        inset: [
                            LengthValue::Px(60.),
                            LengthValue::Auto,
                            LengthValue::Auto,
                            LengthValue::Px(left),
                        ],
                        ..sized(20., 10.)
                    },
                );
                let mut job = session(tree);
                let mut offer = space(50);
                offer.writing = writing;
                job.start(root, offer, solver).unwrap();
                let page = finish(&mut job, 1);
                let f = job.arena().get(page.root);
                assert_eq!(f.children.get(0).unwrap().offset.y, px(60));
                assert_eq!(
                    f.scroll.as_deref().unwrap().overflow,
                    rect(0, 0, 50, 30),
                    "{display:?} {direction:?} {position:?}"
                );
                assert_eq!(
                    f.overflow,
                    rect(0, 0, 50, 30),
                    "{display:?} {direction:?} {position:?}"
                );
            }
        }
    }
}

/// A right-to-left scroller's scrolling area ends at its right padding edge
/// and extends left over a wider child: its origin, where scrolling starts,
/// is that edge (CSSOM View, the rtl-overflowing-children controls compare
/// the extent and the children at the initial position).
#[test]
fn a_right_to_left_scroller_starts_at_its_right_padding_edge() {
    right_to_left_origin(false);
    #[cfg(debug_assertions)]
    right_to_left_origin(true);
}

/// Seeded: a frame that reads the scrollable overflow from the left padding
/// edge, as a left-to-right one does.
fn right_to_left_origin(seeded: bool) {
    let writing = Writing {
        direction: Direction::Rtl,
        ..Default::default()
    };
    for (child, margin_left, padding) in [(260., 0., 0.), (201., 20., 7.), (300., -15., 13.)] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                writing,
                overflow: [Overflow::Hidden; 2],
                padding: [0., padding, 0., 3.].map(LengthValue::Px),
                ..sized(200., 60.)
            },
        );
        tree.insert(
            Some(root),
            BoxStyle {
                writing,
                margin: [0., 0., 0., margin_left].map(LengthValue::Px),
                ..sized(child, 30.)
            },
        );
        let mut constraint = space(400);
        constraint.writing = writing;
        #[allow(unused_mut)]
        let mut registry = registry();
        #[cfg(debug_assertions)]
        if seeded {
            registry = registry.with_configured_factory(|q| {
                (q.solver == Solver::Block).then(|| {
                    let frame = exact_layout_block::BlockFrame::new(&q.kind)
                        .omitting(exact_layout_block::BlockRule::RightToLeftOverflow);
                    Ok(Box::new(frame) as Box<dyn SolverFrame>)
                })
            });
        }
        let releases = LayoutReleases::default();
        let mut job = releases.job(1, 1, tree, registry);
        job.start(root, constraint, Solver::Block).unwrap();
        let placed = finish(&mut job, 1);
        let scroll = *job.arena().get(placed.root).scroll.as_deref().unwrap();
        let port = scroll.port.width;
        // The over-constrained child keeps its right edge at the content
        // box's and overflows to the left; the area's extent, its margins
        // included, is compared with the browser's by the
        // rtl-overflowing-children controls.
        let origin = scroll.overflow.x + scroll.overflow.width == port && scroll.overflow.x < px(0);
        assert_eq!(origin, !seeded, "{child} {margin_left} {padding}");
    }
}
