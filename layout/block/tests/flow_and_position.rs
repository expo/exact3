//! Block flow and positioned boxes against recorded browser geometry.
#![forbid(unsafe_code)]
mod common;
use common::*;
use exact_layout::*;

fn px_f(n: f32) -> LengthValue {
    LengthValue::Px(n)
}

/// Lays out `root` in a container `width` wide and returns each child's
/// offset and size, depth first, the root first.
fn boxes(t: SimpleTree, root: NodeKey, width: i32) -> Vec<(LayoutPoint, LayoutSize)> {
    let mut job = session(t);
    let id = run(&mut job, root, width, 64).root;
    let mut out = vec![];
    let mut stack = vec![(id, LayoutPoint::default())];
    while let Some((id, at)) = stack.pop() {
        let f = job.arena().get(id);
        out.push((at, f.size));
        let children: Vec<_> = f.children.iter().collect();
        for c in children.into_iter().rev() {
            let p = LayoutPoint {
                x: at.x + c.offset.x,
                y: at.y + c.offset.y,
            };
            stack.push((c.fragment, p));
        }
    }
    out
}

fn ratio_block(ratio: f32, edit: impl FnOnce(&mut BoxStyle)) -> BoxStyle {
    let mut s = block();
    s.aspect_ratio = Some(AspectRatio::new(ratio, 1.));
    edit(&mut s);
    s
}

#[test]
fn clipping_limits_overflow_sent_to_the_parent() {
    for (writing, axes, expected) in [
        (Writing::default(), [Overflow::Visible; 2], [96, 72]),
        (Writing::default(), [Overflow::Hidden; 2], [24, 24]),
        (
            Writing::default(),
            [Overflow::Clip, Overflow::Visible],
            [24, 72],
        ),
        (
            Writing {
                direction: Direction::Rtl,
                ..Default::default()
            },
            [Overflow::Hidden; 2],
            [24, 24],
        ),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, sized(24., 24.));
        let clip = tree.insert(
            Some(root),
            BoxStyle {
                writing,
                overflow: axes,
                ..sized(24., 24.)
            },
        );
        tree.insert(Some(clip), sized(96., 72.));
        let mut job = session(tree);
        let root = run(&mut job, root, 24, 1).root;
        let fragment = job.arena().get(root);
        assert_eq!(
            [fragment.overflow.width, fragment.overflow.height],
            expected.map(px),
            "{writing:?} {axes:?}"
        );
        let child = job.arena().get(fragment.children.get(0).unwrap().fragment);
        assert_eq!(child.overflow.height, px(72));
        assert!(child.overflow.width >= px(96));
    }
}

/// A ratio-derived size is a preferred size: its automatic minimum is the
/// content, and the other axis's limits transfer through the ratio.
#[test]
fn ratio_sizes_yield_to_content_and_transfer_limits() {
    // Width 100 and ratio 2 give height 50; content 150 tall grows it,
    // to the maximum when one is set, and not at all when it scrolls.
    let edits: [(Option<fn(&mut BoxStyle)>, i32); 4] = [
        (None, 150),
        (Some(|s| s.max_size[1] = px_f(90.)), 90),
        (Some(|s| s.overflow = [Overflow::Hidden; 2]), 50),
        (Some(|s| s.min_size[1] = px_f(0.)), 50),
    ];
    for (edit, height) in edits {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let b = t.insert(
            Some(root),
            ratio_block(2., |s| {
                s.size[0] = px_f(100.);
                if let Some(edit) = edit {
                    edit(s)
                }
            }),
        );
        t.insert(Some(b), sized(10., 150.));
        assert_eq!(boxes(t, root, 400)[1].1.height, px(height));
    }
    // Height 50 and ratio 1 give width 50; a child 100 wide widens it.
    for (max, width) in [(None, 100), (Some(70.), 70)] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let b = t.insert(
            Some(root),
            ratio_block(1., |s| {
                s.size[1] = px_f(50.);
                if let Some(m) = max {
                    s.max_size[0] = px_f(m)
                }
            }),
        );
        t.insert(Some(b), sized(100., 10.));
        assert_eq!(boxes(t, root, 400)[1].1.width, px(width));
    }
    // A stretched width is limited by the height's limits through the ratio.
    let edits: [(fn(&mut BoxStyle), i32, i32); 2] = [
        (|s| s.max_size[1] = px_f(100.), 100, 100),
        (|s| s.min_size[1] = px_f(300.), 600, 300),
    ];
    for (edit, width, height) in edits {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let ratio = if height == 300 { 2. } else { 1. };
        t.insert(Some(root), ratio_block(ratio, edit));
        let size = boxes(t, root, 400)[1].1;
        assert_eq!((size.width, size.height), (px(width), px(height)));
    }
}

/// A block child's inline margins and direction place it in its container
/// (CSS 2 §10.3.3): auto margins share what is left, never below zero, and
/// a right-to-left container measures from its right edge.
#[test]
fn block_children_take_auto_margins_and_the_container_direction() {
    let auto = LengthValue::Auto;
    let cases: [(Direction, f32, [LengthValue; 2], i32); 7] = [
        (Direction::Ltr, 100., [auto, auto], 150),
        (Direction::Ltr, 100., [auto, px_f(30.)], 270),
        (Direction::Ltr, 100., [px_f(20.), auto], 20),
        (Direction::Ltr, 500., [auto, auto], 0),
        (Direction::Rtl, 100., [px_f(0.), px_f(0.)], 300),
        (Direction::Rtl, 160., [px_f(0.), px_f(0.)], 240),
        (Direction::Rtl, 100., [px_f(10.), auto], 10),
    ];
    for (direction, width, [left, right], x) in cases {
        let mut t = SimpleTree::default();
        let mut c = block();
        c.writing.direction = direction;
        let root = t.insert(None, c);
        let mut child = sized(width, 10.);
        child.margin[3] = left;
        child.margin[1] = right;
        t.insert(Some(root), child);
        let at = boxes(t, root, 400)[1].0;
        assert_eq!(at.x, px(x), "{direction:?} {width} {left:?} {right:?}");
    }
    // A child wider than a right-to-left container overflows to the left.
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut c = sized(100., 30.);
    c.writing.direction = Direction::Rtl;
    let c = t.insert(Some(root), c);
    t.insert(Some(c), sized(160., 20.));
    assert_eq!(boxes(t, root, 200)[2].0.x, px(-60));
}

fn absolute(edit: impl FnOnce(&mut BoxStyle)) -> BoxStyle {
    let mut s = block();
    s.position = Position::Absolute;
    edit(&mut s);
    s
}

/// A box with auto insets sits at its static position, which is the
/// inline-start edge of its parent's content box in the parent's direction
/// (CSS Positioned Layout 3 §4.2); shrink-to-fit offers the space from that
/// edge to the containing block's far edge.
#[test]
fn static_position_follows_the_parent_direction() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(400., 300.));
    let mut p = block();
    p.size[0] = px_f(200.);
    p.writing.direction = Direction::Rtl;
    p.margin[3] = px_f(30.);
    let p = t.insert(Some(root), p);
    let mut first = block();
    first.size[1] = px_f(30.);
    t.insert(Some(p), first);
    t.insert(Some(p), absolute(|s| s.size = [px_f(20.), px_f(20.)]));
    let placed = boxes(t, root, 400);
    let abs = placed.last().unwrap();
    assert_eq!((abs.0.x, abs.0.y), (px(210), px(30)));

    // An rtl parent inside an ltr containing block offers the space to its
    // left: eight 50px items wrap into 300px and the box ends at x = 300.
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(400., 300.));
    let mut p = block();
    p.size[0] = px_f(200.);
    p.writing.direction = Direction::Rtl;
    p.margin[3] = px_f(100.);
    let p = t.insert(Some(root), p);
    let a = t.insert(Some(p), absolute(|_| ()));
    let wrap = t.insert(
        Some(a),
        BoxStyle {
            display: Display::Flex,
            flex_wrap: FlexWrap::Wrap,
            ..Default::default()
        },
    );
    for _ in 0..8 {
        t.insert(Some(wrap), sized(50., 10.));
    }
    let placed = boxes(t, root, 400);
    assert_eq!((placed[2].0.x, placed[2].1.width), (px(0), px(300)));
}

/// A grid container records the static position of an absolute box it
/// passes up as the box's own corner, already aligned in its direction, so
/// an rtl grid parent's box is not moved by its width again.
#[test]
fn an_rtl_grid_parent_records_the_static_corner() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(400., 300.));
    let mut grid = BoxStyle {
        display: Display::Grid,
        ..Default::default()
    };
    grid.size = [px_f(200.), px_f(100.)];
    grid.writing.direction = Direction::Rtl;
    grid.margin[3] = px_f(30.);
    grid.margin[0] = px_f(15.);
    let grid = t.insert(Some(root), grid);
    t.insert(Some(grid), absolute(|s| s.size = [px_f(20.), px_f(20.)]));
    let placed = boxes(t, root, 400);
    let abs = placed.iter().find(|b| b.1.width == px(20)).unwrap();
    assert_eq!((abs.0.x, abs.0.y), (px(210), px(15)));
}

/// A positioned flex container is the containing block of the absolute
/// boxes it passes up: insets and percentages resolve against its padding
/// box, not the block that places them.
#[test]
fn a_positioned_flex_child_contains_its_absolute_boxes() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(400., 300.));
    let mut flex = BoxStyle {
        display: Display::Flex,
        position: Position::Relative,
        ..Default::default()
    };
    flex.size[0] = px_f(200.);
    flex.margin[3] = px_f(30.);
    flex.padding[0] = px_f(10.);
    flex.padding[2] = px_f(30.);
    let flex = t.insert(Some(root), flex);
    t.insert(Some(flex), sized(50., 100.));
    t.insert(
        Some(flex),
        absolute(|s| {
            s.inset[3] = px_f(0.);
            s.inset[0] = LengthValue::Percent(0.5);
            s.size = [px_f(20.), LengthValue::Percent(0.5)];
        }),
    );
    let placed = boxes(t, root, 400);
    let abs = placed.iter().find(|b| b.1.width == px(20)).unwrap();
    assert_eq!((abs.0.x, abs.0.y, abs.1.height), (px(30), px(70), px(70)));
}

/// vertical-align is not inherited (CSS Inline Layout 3 §4.2): a raised
/// span raises its text once, through its inline box.
#[test]
fn a_raised_span_raises_its_text_once() {
    let height = |align: VerticalAlign| {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let span = t.insert(
            Some(root),
            BoxStyle {
                display: Display::Inline,
                ..Default::default()
            },
        );
        let mut style = t.text_style(span).clone();
        style.vertical_align = align;
        t.set_text_style(span, style);
        t.set_text(span, "x".into());
        boxes(t, root, 400)[0].1.height
    };
    let raised = height(VerticalAlign::Length(px_f(10.)));
    assert_eq!(raised - height(VerticalAlign::Baseline), px(10));
}

/// A block container whose align-content is not normal establishes an
/// independent formatting context (CSS Box Alignment 3 §5.1), so its first
/// child's margin stays inside it.
#[test]
fn align_content_keeps_a_childs_margin_inside() {
    for (align, y, child_y) in [(AlignContent::Normal, 20, 20), (AlignContent::Start, 0, 20)] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let mut b = block();
        b.align_content = align;
        let b = t.insert(Some(root), b);
        let mut child = sized(10., 10.);
        child.margin[0] = px_f(20.);
        t.insert(Some(b), child);
        let placed = boxes(t, root, 400);
        assert_eq!(
            (placed[1].0.y, placed[2].0.y),
            (px(y), px(child_y)),
            "{align:?}"
        );
    }
}

/// A ratio given as one f32 still transfers an exact quotient exactly:
/// 200px at 16/9 is 112.5px, not a unit less.
#[test]
fn an_exact_ratio_quotient_is_not_truncated_a_unit_short() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.insert(
        Some(root),
        ratio_block(1., |s| {
            s.aspect_ratio = Some(AspectRatio::new(16., 9.));
            s.size[0] = px_f(200.);
        }),
    );
    assert_eq!(
        boxes(t, root, 400)[1].1.height,
        LayoutUnit::from_raw(112 * 64 + 32)
    );
}

/// A display: contents element generates no box; its children take its
/// place in the parent's flow (CSS Display 3 §2.5).
#[test]
fn display_contents_children_join_the_parent_flow() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let contents = t.insert(
        Some(root),
        BoxStyle {
            display: Display::Contents,
            ..Default::default()
        },
    );
    t.insert(Some(contents), sized(40., 20.));
    let inner = t.insert(
        Some(contents),
        BoxStyle {
            display: Display::Contents,
            ..Default::default()
        },
    );
    t.insert(Some(inner), sized(40., 10.));
    t.insert(Some(root), sized(40., 5.));
    let placed = boxes(t, root, 400);
    let at: Vec<_> = placed.iter().map(|b| (b.0.x, b.0.y)).collect();
    assert_eq!(
        at,
        [(0, 0), (0, 0), (0, 20), (0, 30)].map(|(x, y)| (px(x), px(y)))
    );
    assert_eq!(placed[0].1.height, px(35));
}

/// A height the ratio derives from a definite width is definite
/// (css-sizing-4 §5.1), so a percentage child resolves against it even
/// where a flex container fixes that height without proving it definite.
#[test]
fn a_ratio_height_is_a_percentage_basis_inside_a_flex_column() {
    let mut t = SimpleTree::default();
    let root = t.insert(
        None,
        BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: [px_f(400.), LengthValue::Auto],
            ..Default::default()
        },
    );
    let b = t.insert(Some(root), ratio_block(2., |s| s.size[0] = px_f(100.)));
    let mut fill = block();
    fill.size = [LengthValue::Percent(1.), LengthValue::Percent(1.)];
    t.insert(Some(b), fill);
    let mut job = session(t);
    job.start(root, space(400), Solver::Flex).unwrap();
    let id = finish(&mut job, 64).root;
    let item = job
        .arena()
        .get(job.arena().get(id).children.get(0).unwrap().fragment);
    let fill = job.arena().get(item.children.get(0).unwrap().fragment);
    assert_eq!((item.size.height, fill.size.height), (px(50), px(50)));
}

/// A root with display: none generates no box (CSS Display 3 §2.6): its
/// fragment is empty and has no size, whatever its own sizes say.
#[test]
fn a_display_none_root_has_an_empty_fragment() {
    let mut t = SimpleTree::default();
    let mut s = sized(162., 480.);
    s.display = Display::None;
    s.padding[0] = px_f(6.);
    s.border.left = px(3);
    let root = t.insert(None, s);
    t.insert(Some(root), sized(10., 10.));
    let mut job = session(t);
    let id = run(&mut job, root, 320, 64).root;
    let f = job.arena().get(id);
    assert_eq!((f.size.width, f.size.height), (px(0), px(0)));
    assert_eq!((f.children.iter().count(), f.border.left), (0, px(0)));
}

/// An over-constrained absolute box ignores the inset at the containing
/// block's inline end, which its direction decides (CSS 2 §10.3.7).
#[test]
fn over_constrained_insets_follow_the_containing_block_direction() {
    for (cb, own, x) in [
        (Direction::Rtl, Direction::Ltr, 290),
        (Direction::Ltr, Direction::Rtl, 10),
    ] {
        let mut t = SimpleTree::default();
        let mut root = sized(400., 300.);
        root.writing.direction = cb;
        let root = t.insert(None, root);
        t.insert(
            Some(root),
            absolute(|s| {
                s.writing.direction = own;
                s.inset[1] = px_f(10.);
                s.inset[3] = px_f(10.);
                s.size = [px_f(100.), px_f(10.)];
            }),
        );
        assert_eq!(boxes(t, root, 400)[1].0.x, px(x), "{cb:?} {own:?}");
    }
}

/// A ratio height that content grew is measured, not definite; one that
/// stands is definite.
#[test]
fn a_grown_ratio_height_is_not_proved_definite() {
    for (content, proof) in [(150., HeightProof::Measured), (10., HeightProof::Definite)] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, ratio_block(2., |s| s.size[0] = px_f(100.)));
        t.insert(Some(root), sized(10., content));
        let mut job = session(t);
        let id = run(&mut job, root, 400, 64).root;
        assert_eq!(job.arena().get(id).proof, proof, "{content}");
    }
}

#[test]
fn contents_text_enters_the_parent_paragraph() {
    let layout = |display| {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        tree.set_text(root, "Click ".into());
        let wrapper = tree.insert(
            Some(root),
            BoxStyle {
                display,
                ..Default::default()
            },
        );
        let mut style = tree.text_style(wrapper).clone();
        style.font.size = 24.;
        tree.set_text_style(wrapper, style);
        tree.set_text(wrapper, "Save".into());
        let child = tree.insert(
            Some(wrapper),
            BoxStyle {
                display: Display::Inline,
                ..Default::default()
            },
        );
        tree.set_text(child, " now".into());
        let mut job = session(tree);
        let id = run(&mut job, root, 400, 1).root;
        let fragment = job.arena().get(id);
        let mut nodes: Vec<_> = fragment
            .children
            .iter()
            .map(|placement| job.arena().get(placement.fragment).node)
            .collect();
        nodes.sort_unstable();
        if display == Display::Contents {
            assert_eq!(nodes, [child]);
        } else {
            assert_eq!(nodes, [wrapper, child]);
        }
        line_summaries(job.arena(), &fragment)
    };
    assert_eq!(layout(Display::Contents), layout(Display::Inline));
}

#[test]
fn contents_descent_and_ascent_each_spend_a_charge() {
    for depth in [16, 128] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut parent = root;
        for _ in 0..depth {
            parent = tree.insert(
                Some(parent),
                BoxStyle {
                    display: Display::Contents,
                    ..Default::default()
                },
            );
        }
        let mut job = session(tree);
        job.start(root, space(400), Solver::Block).unwrap();
        let mut charges = 0;
        loop {
            let mut budget = Budget::new(1);
            let answer = job.step(&mut budget);
            charges += budget.spent;
            match answer {
                Poll::Yielded => assert_eq!(budget.spent, 1),
                Poll::Done(answer) => {
                    assert!(job.arena().get(answer.root).children.is_empty());
                    break;
                }
                other => panic!("unexpected contents walk result: {other:?}"),
            }
        }
        assert!(
            (2 * depth..=2 * depth + 8).contains(&charges),
            "{depth} contents nodes spent {charges} charges"
        );
        println!("{depth} contents nodes spent {charges} charges");
    }
}

#[test]
fn preferred_flex_main_size_does_not_set_the_content_minimum() {
    let mut t = SimpleTree::default();
    let root = t.insert(
        None,
        BoxStyle {
            display: Display::Flex,
            ..sized(30., 30.)
        },
    );
    let item = t.insert(Some(root), sized(100., 20.));
    t.set_text(item, "x".into());
    let mut job = session(t);
    job.start(root, space(30), Solver::Flex).unwrap();
    let id = finish(&mut job, 1).root;
    let child = job.arena().get(id).children.get(0).unwrap().fragment;
    assert_eq!(job.arena().get(child).size.width, px(30));
}

#[test]
fn column_flex_cross_size_fits_descendant_text() {
    for display in [Display::Block, Display::Flex, Display::Grid] {
        let mut t = SimpleTree::default();
        let root = t.insert(
            None,
            BoxStyle {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexEnd,
                ..sized(200., 100.)
            },
        );
        let item = t.insert(
            Some(root),
            BoxStyle {
                display,
                ..Default::default()
            },
        );
        let child = t.insert(
            Some(item),
            BoxStyle {
                display: Display::Inline,
                ..Default::default()
            },
        );
        t.set_text(child, "x".into());
        let mut job = session(t);
        job.start(root, space(200), Solver::Flex).unwrap();
        let id = finish(&mut job, 1).root;
        let fragment = job.arena().get(id);
        let child = fragment.children.get(0).unwrap();
        assert_eq!(
            job.arena().get(child.fragment).size.width,
            px(16),
            "{display:?}"
        );
        assert_eq!(child.offset.x, px(184), "{display:?}");
    }
}

#[test]
fn positioned_static_margin_corner_survives_forwarding() {
    for display in [Display::Block, Display::Grid] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display,
                position: Position::Relative,
                ..sized(100., 100.)
            },
        );
        let mut rtl = sized(100., 30.);
        rtl.writing.direction = Direction::Rtl;
        let rtl = tree.insert(Some(root), rtl);
        let wrapper = tree.insert(
            Some(rtl),
            BoxStyle {
                display: Display::Contents,
                ..Default::default()
            },
        );
        let child = tree.insert(
            Some(wrapper),
            absolute(|s| {
                s.size = [px_f(20.), px_f(20.)];
                s.margin[1] = px_f(3.);
                s.margin[3] = px_f(7.);
            }),
        );
        let mut job = session(tree);
        job.start(
            root,
            space(100),
            if display == Display::Grid {
                Solver::Grid
            } else {
                Solver::Block
            },
        )
        .unwrap();
        let id = finish(&mut job, 1).root;
        let fragment = job.arena().get(id);
        let item = fragment
            .children
            .iter()
            .find(|item| job.arena().get(item.fragment).node == child)
            .unwrap();
        assert_eq!(item.offset.x, px(77), "{display:?}");
    }
}

#[test]
fn grid_uses_the_nearest_positioned_flex_padding_box() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Grid,
            ..sized(400., 100.)
        },
    );
    let outer = tree.insert(
        Some(root),
        BoxStyle {
            display: Display::Flex,
            ..sized(300., 100.)
        },
    );
    let inner = tree.insert(
        Some(outer),
        BoxStyle {
            display: Display::Flex,
            position: Position::Relative,
            min_size: [px_f(100.), px_f(20.)],
            ..sized(100., 20.)
        },
    );
    let child = tree.insert(
        Some(inner),
        absolute(|s| {
            s.size = [px_f(20.), px_f(20.)];
            s.inset[3] = LengthValue::Percent(0.5);
        }),
    );
    let mut job = session(tree);
    job.start(root, space(400), Solver::Grid).unwrap();
    let id = finish(&mut job, 1).root;
    let outer = job
        .arena()
        .get(job.arena().get(id).children.get(0).unwrap().fragment);
    let fragment = job.arena().get(outer.children.get(0).unwrap().fragment);
    assert_eq!(fragment.node, inner);
    let item = fragment
        .children
        .iter()
        .find(|item| job.arena().get(item.fragment).node == child)
        .unwrap();
    assert_eq!(item.offset.x, px(50));
}

#[test]
fn an_exact_aspect_ratio_does_not_gain_units_at_large_sizes() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, ratio_block(1., |s| s.size[0] = px_f(1_000_000.)));
    assert_eq!(boxes(tree, root, 1_000_000)[0].1.height, px(1_000_000));
}

#[test]
fn growable_ratio_height_stretches_after_the_line_is_final() {
    for factory in [
        exact_layout_flex::flex_factory,
        exact_layout_flex::general_flex_factory,
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            ratio_block(2., |s| {
                s.display = Display::Flex;
                s.size[0] = px_f(100.);
            }),
        );
        let mut tall = sized(20., 80.);
        tall.min_size[0] = px_f(0.);
        tree.insert(Some(root), tall);
        let mut stretch = block();
        stretch.size[0] = px_f(20.);
        stretch.min_size[0] = px_f(0.);
        tree.insert(Some(root), stretch);
        let mut registry = registry();
        registry.flex = factory;
        let mut job = LayoutJob::new(1, 1, tree, registry);
        job.start(root, space(100), Solver::Flex).unwrap();
        let id = finish(&mut job, 1).root;
        let root = job.arena().get(id);
        let item = job.arena().get(root.children.get(1).unwrap().fragment);
        assert_eq!((root.size.height, item.size.height), (px(80), px(80)));
        assert_eq!(root.proof, HeightProof::Measured);
    }
}

#[test]
fn flex_items_use_content_floors_in_the_ratio_dependent_cross_axis() {
    for (writing, direction, wrap) in [
        (Writing::default(), FlexDirection::Row, FlexWrap::Nowrap),
        (
            Writing {
                direction: Direction::Rtl,
                ..Default::default()
            },
            FlexDirection::RowReverse,
            FlexWrap::WrapReverse,
        ),
    ] {
        for (alignment, minimum, cap, line_cap, expected, percent_height) in [
            (
                AlignSelf::Start,
                LengthValue::Auto,
                LengthValue::Auto,
                LengthValue::Auto,
                130,
                50,
            ),
            (
                AlignSelf::Start,
                LengthValue::Auto,
                px_f(90.),
                LengthValue::Auto,
                90,
                50,
            ),
            (
                AlignSelf::Start,
                px_f(0.),
                LengthValue::Auto,
                LengthValue::Auto,
                50,
                50,
            ),
            (
                AlignSelf::Stretch,
                LengthValue::Auto,
                LengthValue::Auto,
                LengthValue::Auto,
                130,
                50,
            ),
            (
                AlignSelf::Stretch,
                LengthValue::Auto,
                LengthValue::Auto,
                px_f(90.),
                90,
                90,
            ),
        ] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Flex,
                    writing,
                    flex_direction: direction,
                    flex_wrap: wrap,
                    size: [px_f(100.), LengthValue::Auto],
                    max_size: [LengthValue::Auto, line_cap],
                    ..Default::default()
                },
            );
            let child = tree.insert(
                Some(root),
                ratio_block(2., |s| {
                    s.writing = writing;
                    s.size[0] = px_f(100.);
                    s.min_size[1] = minimum;
                    s.max_size[1] = cap;
                    s.align_self = alignment;
                }),
            );
            let nested = tree.insert(Some(child), sized(20., 80.));
            tree.insert(Some(nested), sized(10., 10.));
            tree.insert(
                Some(child),
                BoxStyle {
                    size: [px_f(20.), LengthValue::Percent(1.)],
                    ..block()
                },
            );
            let mut job = session(tree);
            job.start(root, space(100), Solver::Flex).unwrap();
            let accepted = finish(&mut job, 1);
            let parent = job.arena().get(accepted.root);
            let item = job.arena().get(parent.children.get(0).unwrap().fragment);
            // Only a single-line container clamps the line to its own cap.
            let (item_height, percent_height) =
                if wrap != FlexWrap::Nowrap && line_cap != LengthValue::Auto {
                    (130, 50)
                } else {
                    (expected, percent_height)
                };
            assert_eq!(
                (parent.size.height, item.size.height),
                (px(expected), px(item_height))
            );
            let percent = job.arena().get(item.children.get(1).unwrap().fragment);
            assert_eq!(percent.size.height, px(percent_height));
        }
    }
}

#[test]
fn a_ratio_derived_inline_size_keeps_its_automatic_content_minimum() {
    for (direction, wrap, writing) in [
        (FlexDirection::Column, FlexWrap::Nowrap, Writing::default()),
        (
            FlexDirection::ColumnReverse,
            FlexWrap::WrapReverse,
            Writing {
                direction: Direction::Rtl,
                ..Default::default()
            },
        ),
    ] {
        for (min, max, overflow, expected) in [
            (LengthValue::Auto, LengthValue::Auto, Overflow::Visible, 80),
            (LengthValue::Auto, px_f(60.), Overflow::Visible, 60),
            (px_f(0.), LengthValue::Auto, Overflow::Visible, 50),
            (LengthValue::Auto, LengthValue::Auto, Overflow::Hidden, 50),
        ] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Flex,
                    size: [px_f(100.), px_f(60.)],
                    flex_direction: direction,
                    flex_wrap: wrap,
                    writing,
                    align_items: AlignItems::Start,
                    ..Default::default()
                },
            );
            let item = tree.insert(
                Some(root),
                ratio_block(1., |s| {
                    s.size[1] = px_f(50.);
                    s.min_size[0] = min;
                    s.max_size[0] = max;
                    s.overflow = [overflow; 2];
                }),
            );
            tree.insert(Some(item), sized(80., 10.));
            let mut job = session(tree);
            job.start(root, space(100), Solver::Flex).unwrap();
            let accepted = finish(&mut job, 1);
            let root = job.arena().get(accepted.root);
            let item = job.arena().get(root.children.get(0).unwrap().fragment);
            assert_eq!(item.size.width, px(expected));
            assert_eq!(item.size.height, px(50));
        }
    }
}

#[test]
fn intrinsically_sized_grid_tracks_include_a_ratio_items_content_minimum() {
    let capped = || {
        GridTrackSize::MinMax(Box::new((
            GridTrackSize::Auto,
            GridTrackSize::Length(px_f(60.)),
        )))
    };
    for (track, direction, min_height, width) in [
        (
            GridTrackSize::Fr(1.),
            Direction::Ltr,
            LengthValue::Auto,
            120,
        ),
        (GridTrackSize::Auto, Direction::Rtl, LengthValue::Auto, 120),
        (
            GridTrackSize::MinContent,
            Direction::Rtl,
            LengthValue::Auto,
            120,
        ),
        (capped(), Direction::Ltr, LengthValue::Auto, 60),
        (capped(), Direction::Rtl, px_f(100.), 60),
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
                size: [px_f(50.), LengthValue::Auto],
                writing,
                grid: GridStyle {
                    columns: vec![track],
                    rows: vec![],
                },
                grid_container: GridContainerStyle {
                    justify_items: GridAlignment::Standard(AlignSelf::Stretch),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let item = tree.insert(
            Some(root),
            ratio_block(1., |s| {
                s.size[1] = px_f(80.);
                s.max_size[1] = px_f(60.);
                s.min_size[1] = min_height;
                s.writing = writing;
            }),
        );
        tree.insert(Some(item), sized(120., 10.));
        let mut job = session(tree);
        let mut offer = space(50);
        offer.writing = writing;
        job.start(root, offer, Solver::Grid).unwrap();
        let accepted = finish(&mut job, 1);
        let root = job.arena().get(accepted.root);
        let item = root.children.get(0).unwrap();
        assert_eq!(job.arena().get(item.fragment).size.width, px(width));
        assert_eq!(
            item.offset.x,
            px(if direction == Direction::Ltr {
                0
            } else {
                50 - width
            })
        );
    }
}

#[test]
fn grid_rows_update_an_auto_ratio_items_inline_contribution() {
    for (direction, track, row, minimum, expected) in [
        (
            Direction::Ltr,
            GridTrackSize::Auto,
            GridTrackSize::Auto,
            LengthValue::Auto,
            70,
        ),
        (
            Direction::Rtl,
            GridTrackSize::Auto,
            GridTrackSize::Length(px_f(80.)),
            LengthValue::Auto,
            80,
        ),
        (
            Direction::Ltr,
            GridTrackSize::Length(px_f(50.)),
            GridTrackSize::Auto,
            LengthValue::Auto,
            50,
        ),
        (
            Direction::Rtl,
            GridTrackSize::Auto,
            GridTrackSize::Length(px_f(30.)),
            LengthValue::Auto,
            50,
        ),
        (
            Direction::Ltr,
            GridTrackSize::Auto,
            GridTrackSize::Auto,
            px_f(0.),
            50,
        ),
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
                size: [px_f(50.), LengthValue::Auto],
                writing,
                grid: GridStyle {
                    columns: vec![track],
                    rows: vec![row],
                },
                ..Default::default()
            },
        );
        let item = tree.insert(
            Some(root),
            ratio_block(1., |s| {
                s.writing = writing;
                s.min_size[0] = minimum;
            }),
        );
        tree.insert(Some(item), sized(10., 70.));
        let mut job = session(tree);
        let mut offer = space(50);
        offer.writing = writing;
        job.start(root, offer, Solver::Grid).unwrap();
        let accepted = finish(&mut job, 1);
        let grid = job.arena().get(accepted.root);
        let child = grid.children.get(0).unwrap();
        assert_eq!(grid.size.width, px(50));
        assert_eq!(job.arena().get(child.fragment).size.width, px(expected));
        assert_eq!(
            child.offset.x,
            px(if direction == Direction::Rtl {
                50 - expected
            } else {
                0
            })
        );
    }
}

#[test]
fn an_absolute_wrapping_column_measures_all_columns_under_its_block_cap() {
    for (direction, cap, x) in [
        (FlexDirection::Column, 100., [0, 30, 60]),
        (FlexDirection::ColumnReverse, 100., [0, 30, 60]),
        (FlexDirection::ColumnReverse, 120., [0, 0, 30]),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, sized(300., 300.));
        let columns = tree.insert(
            Some(root),
            absolute(|s| {
                s.display = Display::Flex;
                s.flex_direction = direction;
                s.flex_wrap = FlexWrap::Wrap;
                s.max_size[1] = px_f(cap);
            }),
        );
        for _ in 0..3 {
            let mut child = sized(30., 60.);
            child.flex_shrink = 0.;
            tree.insert(Some(columns), child);
        }
        let placed = boxes(tree, root, 300);
        assert_eq!(placed[1].1.width, px(x[2] + 30));
        assert_eq!(
            placed[2..].iter().map(|(p, _)| p.x).collect::<Vec<_>>(),
            x.map(px)
        );
    }
}

#[test]
fn a_definite_flex_cross_size_does_not_cap_the_nonreplaced_row_content_minimum() {
    for (direction, writing, wrap) in [
        (FlexDirection::Row, Writing::default(), FlexWrap::Nowrap),
        (
            FlexDirection::RowReverse,
            Writing {
                direction: Direction::Rtl,
                ..Default::default()
            },
            FlexWrap::Wrap,
        ),
    ] {
        for (minimum, preferred, maximum, expected) in [
            (LengthValue::Auto, LengthValue::Auto, LengthValue::Auto, 120),
            (LengthValue::Auto, px_f(90.), LengthValue::Auto, 90),
            (LengthValue::Auto, LengthValue::Auto, px_f(90.), 90),
            (px_f(0.), LengthValue::Auto, LengthValue::Auto, 50),
        ] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Flex,
                    size: [px_f(50.), LengthValue::Auto],
                    flex_direction: direction,
                    flex_wrap: wrap,
                    writing,
                    ..Default::default()
                },
            );
            let item = tree.insert(
                Some(root),
                ratio_block(1., |s| {
                    s.size = [preferred, px_f(80.)];
                    s.min_size[0] = minimum;
                    s.max_size = [maximum, px_f(60.)];
                }),
            );
            tree.insert(Some(item), sized(120., 10.));
            let mut job = session(tree);
            job.start(root, space(50), Solver::Flex).unwrap();
            let accepted = finish(&mut job, 1);
            let root = job.arena().get(accepted.root);
            let item = root.children.get(0).unwrap();
            assert_eq!(job.arena().get(item.fragment).size.width, px(expected));
        }
    }
}

#[test]
fn a_blocks_intrinsic_contribution_includes_a_nested_contexts_preferred_width() {
    for display in [Display::Flex, Display::Grid] {
        for (width, cap, expected) in [(80., 60., 60), (45., 60., 45)] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, sized(300., 300.));
            let positioned = tree.insert(
                Some(root),
                absolute(|s| {
                    s.size[1] = px_f(50.);
                }),
            );
            let nested = tree.insert(
                Some(positioned),
                ratio_block(1., |s| {
                    s.display = display;
                    s.size[0] = px_f(width);
                    s.max_size[0] = px_f(cap);
                }),
            );
            tree.insert(Some(nested), sized(10., 120.));
            let placed = boxes(tree, root, 300);
            assert_eq!(placed[1].1.width, px(expected));
            assert_eq!(placed[2].1.width, px(expected));
        }
    }
}

#[test]
fn wrapping_rows_resolve_flex_bases_again_after_min_content_sizing() {
    for direction in [FlexDirection::Row, FlexDirection::RowReverse] {
        for (width, first_width, expected_height, item_width) in [
            (LengthValue::Auto, 100, 60, 60),
            (LengthValue::Percent(0.5), 100, 40, 50),
            (LengthValue::Percent(0.5), 112, 40, 56),
        ] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(
                None,
                BoxStyle {
                    display: Display::Flex,
                    flex_direction: direction,
                    flex_wrap: FlexWrap::Wrap,
                    align_content: AlignContent::Start,
                    ..Default::default()
                },
            );
            tree.insert(Some(root), sized(first_width as f32, 20.));
            for _ in 0..2 {
                let item = tree.insert(
                    Some(root),
                    BoxStyle {
                        size: [width, px_f(20.)],
                        min_size: [px_f(0.), LengthValue::Auto],
                        ..block()
                    },
                );
                let inner = tree.insert(
                    Some(item),
                    BoxStyle {
                        display: Display::Flex,
                        flex_wrap: FlexWrap::Wrap,
                        ..Default::default()
                    },
                );
                for _ in 0..2 {
                    tree.insert(Some(inner), sized(30., 5.));
                }
            }
            let mut job = session(tree);
            let available = [Available::MinContent, Available::MaxContent];
            job.start(
                root,
                ConstraintSpace::root(available, EnvRevision(1)),
                Solver::Flex,
            )
            .unwrap();
            let accepted = finish(&mut job, 1);
            let root = job.arena().get(accepted.root);
            assert_eq!(
                (root.size.width, root.size.height),
                (px(first_width), px(expected_height))
            );
            let item = root.children.get(1).unwrap();
            assert_eq!(job.arena().get(item.fragment).size.width, px(item_width));
            assert_eq!(item.offset.y, px(20));
        }
    }
}

#[test]
fn a_column_fit_content_probe_admits_shrinkage_without_losing_text_minima() {
    for (cap, text, expected, wrap) in [
        (20., "", 20, FlexWrap::Nowrap),
        (20., "", 20, FlexWrap::Wrap),
        (70., "aaaaaaaa aaaaaaaa", 100, FlexWrap::Nowrap),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: Display::Flex,
                flex_direction: FlexDirection::ColumnReverse,
                flex_wrap: wrap,
                size: [px_f(300.), px_f(cap)],
                align_items: AlignItems::Start,
                ..Default::default()
            },
        );
        let item = tree.insert(Some(root), ratio_block(1., |s| s.size[1] = px_f(100.)));
        if text.is_empty() {
            tree.insert(Some(item), sized(10., 10.));
        } else {
            tree.set_text(item, text.into());
        }
        let mut job = session(tree);
        job.start(root, space(300), Solver::Flex).unwrap();
        let accepted = finish(&mut job, 1);
        let root = job.arena().get(accepted.root);
        let item = job.arena().get(root.children.get(0).unwrap().fragment);
        assert_eq!(item.size.height, px(expected), "{text:?}");
    }
}

#[test]
fn the_ratio_does_not_prove_the_indefinite_axis_that_supplied_it() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, ratio_block(2., |_| {}));
    let mut child = block();
    child.size[1] = LengthValue::Percent(0.5);
    tree.insert(Some(root), child);
    let mut job = session(tree);
    let mut constraint = space(200);
    constraint.fixed[1] = Some((px(60), Definite(false)));
    job.start(root, constraint, Solver::Block).unwrap();
    let id = finish(&mut job, 1).root;
    let root = job.arena().get(id);
    let item = job.arena().get(root.children.get(0).unwrap().fragment);
    assert_eq!((root.size.width, root.size.height), (px(120), px(60)));
    assert_eq!(item.size.height, px(0));
}

fn standalone_tree(display: Display) -> (SimpleTree, [NodeKey; 3]) {
    let mut tree = SimpleTree::default();
    let outer = tree.insert(
        None,
        BoxStyle {
            position: Position::Relative,
            ..sized(200., 100.)
        },
    );
    let flex = tree.insert(
        Some(outer),
        BoxStyle {
            display,
            ..sized(80., 50.)
        },
    );
    let child = tree.insert(
        Some(flex),
        absolute(|s| {
            s.size = [px_f(20.), px_f(10.)];
            s.inset[0] = px_f(8.);
            s.inset[1] = px_f(5.);
        }),
    );
    (tree, [outer, flex, child])
}

/// Each box of a fragment tree: node, offset from the root, and size.
fn placements(arena: &FragmentArena, id: FragmentId) -> Vec<(NodeKey, [LayoutUnit; 4])> {
    let mut out = vec![];
    let mut stack = vec![(id, LayoutUnit::ZERO, LayoutUnit::ZERO)];
    while let Some((id, x, y)) = stack.pop() {
        let f = arena.get(id);
        out.push((f.node, [x, y, f.size.width, f.size.height]));
        for item in f.children.iter() {
            stack.push((item.fragment, x + item.offset.x, y + item.offset.y));
        }
    }
    out.sort_by_key(|(node, _)| *node);
    out
}

fn fresh(
    display: Display,
    root: usize,
    constraint: &ConstraintSpace,
    solver: Solver,
) -> Vec<(NodeKey, [LayoutUnit; 4])> {
    let (tree, keys) = standalone_tree(display);
    let mut job = session(tree);
    job.start(keys[root], constraint.clone(), solver).unwrap();
    let id = finish(&mut job, 1).root;
    placements(job.arena(), id)
}

/// A static flex, grid or block box asked to be the layout root while it
/// has a parent places its own absolute descendants (CSS Position 3 §4).
#[test]
fn standalone_roots_resolve_positioned_children_after_nested_use() {
    for (display, solver) in [
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
        (Display::Block, Solver::Block),
    ] {
        let (tree, [outer, inner, child]) = standalone_tree(display);
        let mut job = session(tree);
        job.start(outer, space(200), Solver::Block).unwrap();
        let id = finish(&mut job, 1).root;
        let nested = placements(job.arena(), id);
        assert_eq!(nested, fresh(display, 0, &space(200), Solver::Block));
        let f = job.arena().get(id);
        let item = f
            .children
            .iter()
            .find(|i| job.arena().get(i.fragment).node == inner);
        let question = job
            .arena()
            .space(job.arena().get(item.unwrap().fragment).key.0);
        assert!(!question.layout_root);
        // The same normalized question asked at the root differs only in its role.
        job.start(inner, question.clone(), solver).unwrap();
        let id = finish(&mut job, 1).root;
        let standalone = placements(job.arena(), id);
        assert_eq!(
            standalone,
            fresh(display, 1, &question, solver),
            "{display:?}"
        );
        let placed = |boxes: &[(NodeKey, [LayoutUnit; 4])]| {
            boxes
                .iter()
                .find(|(node, _)| *node == child)
                .map(|(_, r)| r[..2].to_vec())
        };
        assert_eq!(
            placed(&standalone),
            Some(vec![px(55), px(8)]),
            "{display:?}"
        );
        // Invalidate only the ancestor; its child asks the nested question again.
        let style = job.tree().style(outer).clone();
        assert_eq!(
            job.write(move |tree| tree.set_style(outer, style)),
            WriteDisposition::Applied
        );
        job.start(outer, space(200), Solver::Block).unwrap();
        let id = finish(&mut job, 1).root;
        let again = placements(job.arena(), id);
        assert_eq!(again, nested);
        assert_eq!(placed(&again), Some(vec![px(175), px(8)]), "{display:?}");
    }
}

#[test]
fn contents_descendants_enter_the_surrounding_formatting_context() {
    for (display, solver) in [
        (Display::Block, Solver::Block),
        (Display::Flex, Solver::Flex),
        (Display::Grid, Solver::Grid),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display,
                grid: GridStyle {
                    columns: vec![GridTrackSize::Length(LengthValue::Px(30.)); 3],
                    rows: vec![GridTrackSize::Length(LengthValue::Px(40.))],
                },
                ..sized(90., 40.)
            },
        );
        let before = tree.insert(Some(root), sized(30., 10.));
        let wrapper = tree.insert(
            Some(root),
            BoxStyle {
                display: Display::Contents,
                position: Position::Absolute,
                padding: [LengthValue::Px(70.); 4],
                ..block()
            },
        );
        let inner = tree.insert(
            Some(wrapper),
            BoxStyle {
                display: Display::Contents,
                ..block()
            },
        );
        let hidden = tree.insert(
            Some(inner),
            BoxStyle {
                display: Display::None,
                ..block()
            },
        );
        tree.insert(Some(hidden), sized(30., 10.));
        let middle = tree.insert(Some(inner), sized(30., 10.));
        let after = tree.insert(Some(root), sized(30., 10.));
        let mut job = session(tree);
        job.start(root, space(90), solver).unwrap();
        let accepted = finish(&mut job, 1);
        let fragment = job.arena().get(accepted.root);
        let placements: Vec<_> = fragment
            .children
            .iter()
            .map(|child| (job.arena().get(child.fragment).node, child.offset))
            .collect();
        let nodes = [before, middle, after];
        let expected: [_; 3] = std::array::from_fn(|i| {
            let node = nodes[i];
            let i = i as i32;
            let (x, y) = if solver == Solver::Block {
                (0, i * 10)
            } else {
                (i * 30, 0)
            };
            (node, LayoutPoint { x: px(x), y: px(y) })
        });
        assert_eq!(placements, expected, "{display:?}");
    }
}
