#![forbid(unsafe_code)]
mod common;
#[path = "common/uncached.rs"]
mod uncached;
use common::*;
use exact_layout::*;

#[test]
fn adjoining_sibling_margins() {
    for (bottom, top, gap) in [(12., 8., 12), (12., -8., 4), (-12., -8., -12)] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut first = sized(40., 20.);
        first.margin[2] = LengthValue::Px(bottom);
        tree.insert(Some(root), first);
        let mut second = sized(40., 10.);
        second.margin[0] = LengthValue::Px(top);
        tree.insert(Some(root), second);
        let mut job = session(tree);
        let id = run(&mut job, root, 100, 1).root;
        let f = job.arena().get(id);
        assert_eq!(f.children.get(1).unwrap().offset.y, px(20 + gap));
        assert_eq!(f.size.height, px(30 + gap));
    }
}

fn child(
    job: &LayoutJob,
    parent: FragmentId,
    index: usize,
) -> (LayoutPoint, std::rc::Rc<Fragment>) {
    let edge = *job.arena().get(parent).children.get(index).unwrap();
    (edge.offset, job.arena().get(edge.fragment))
}

#[test]
fn fixed_block_size_keeps_visible_line_overflow() {
    for (overflow, extent, propagated) in [
        (Overflow::Visible, 22, 22),
        (Overflow::Clip, 22, 10),
        (Overflow::Hidden, 25, 10),
        (Overflow::Auto, 25, 10),
    ] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, sized(100., 6.));
        let mut text = sized(80., 5.);
        text.padding[0] = LengthValue::Px(2.);
        text.padding[2] = LengthValue::Px(3.);
        text.overflow = [overflow; 2];
        let text = tree.insert(Some(root), text);
        tree.set_text(text, "x".into());
        tree.set_text_style(
            text,
            TextStyle {
                line_height: Some(px(20)),
                ..Default::default()
            },
        );
        let mut job = session(tree);
        let accepted = run(&mut job, root, 100, 1);
        let (_, text) = child(&job, accepted.root, 0);
        let parent = job.arena().get(accepted.root);
        assert_eq!(text.size.height, px(10));
        assert_eq!(text.overflow.height, px(extent), "{overflow:?}");
        assert_eq!(parent.size.height, px(6));
        assert_eq!(parent.overflow.height, px(propagated));
    }
}

#[test]
fn parent_edges_and_empty_chains() {
    for boundary in 0..4 {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let mut p = block();
        p.margin[0] = LengthValue::Px(5.);
        p.margin[2] = LengthValue::Px(4.);
        match boundary {
            1 => {
                p.border.top = px(1);
                p.border.bottom = px(1);
            }
            2 => {
                p.padding[0] = LengthValue::Px(1.);
                p.padding[2] = LengthValue::Px(1.);
            }
            3 => p.overflow = [Overflow::Hidden; 2],
            _ => (),
        }
        let parent = t.insert(Some(root), p);
        let mut empty = block();
        empty.margin[0] = LengthValue::Px(9.);
        empty.margin[2] = LengthValue::Px(-4.);
        t.insert(Some(parent), empty);
        let mut n = sized(10., 10.);
        n.margin[0] = LengthValue::Px(12.);
        n.margin[2] = LengthValue::Px(11.);
        t.insert(Some(parent), n);
        t.insert(Some(root), sized(20., 8.));
        let mut job = session(t);
        let id = run(&mut job, root, 100, 1).root;
        let (off, p) = child(&job, id, 0);
        let inset = i32::from(matches!(boundary, 1 | 2));
        let through = boundary == 0;
        assert_eq!(
            off.y,
            px(if through { 8 } else { 5 }),
            "boundary {boundary}"
        );
        assert_eq!(
            p.children.get(1).unwrap().offset.y,
            px(if through { 0 } else { 8 + inset })
        );
        assert!(
            job.arena()
                .get(p.children.get(0).unwrap().fragment)
                .self_collapsing
        );
        assert_eq!(p.size.height, px(if through { 10 } else { 29 + 2 * inset }));
        assert_eq!(
            child(&job, id, 1).0.y,
            off.y + p.size.height + px(if through { 11 } else { 4 })
        );
    }
}
fn float(w: f32, h: f32, side: FloatSide) -> BoxStyle {
    BoxStyle {
        float: side,
        ..sized(w, h)
    }
}
#[test]
fn staggered_floats_clear_and_exterior_bfc() {
    for (clear, y) in [
        (ClearSide::Left, 30),
        (ClearSide::Right, 45),
        (ClearSide::Both, 45),
        (ClearSide::None, 0),
    ] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        t.insert(Some(root), float(40., 30., FloatSide::Left));
        t.insert(Some(root), float(30., 45., FloatSide::Right));
        let b = BoxStyle {
            clear,
            overflow: [Overflow::Hidden; 2],
            size: [LengthValue::Auto, LengthValue::Px(6.)],
            ..block()
        };
        t.insert(Some(root), b);
        let mut job = session(t);
        let id = run(&mut job, root, 100, 1).root;
        let (off, b) = child(&job, id, 2);
        assert_eq!(off.y, px(y));
        assert_eq!(off.x, px(if y == 0 { 40 } else { 0 }));
        assert_eq!(
            b.size.width,
            px(match y {
                0 => 30,
                30 => 70,
                _ => 100,
            })
        );
    }
}
fn float_tree(margin: f32) -> (SimpleTree, NodeKey, NodeKey) {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.insert(Some(root), float(70., 16., FloatSide::Left));
    t.insert(Some(root), float(60., 16., FloatSide::Right));
    t.insert(Some(root), float(65., 16., FloatSide::Left));
    t.insert(Some(root), sized(5., 40.));
    let mut style = block();
    style.margin[0] = LengthValue::Px(margin);
    let p = t.insert(Some(root), style);
    t.set_text(p, "a b c d e f g h i j k l".into());
    t.set_text_style(
        p,
        TextStyle {
            line_height: Some(px(16)),
            ..Default::default()
        },
    );
    (t, root, p)
}
#[test]
fn float_offset_retry_after_negative_margin_matches_fresh() {
    let (t, root, p) = float_tree(24.);
    let mut job = session(t);
    let old = run(&mut job, root, 100, 64).root;
    let before = child(&job, old, 4).1.size.height;
    assert_eq!(
        job.write(move |t| {
            let mut s = t.style(p).clone();
            s.margin[0] = LengthValue::Px(-24.);
            t.set_style(p, s)
        }),
        WriteDisposition::Applied
    );
    let id = run(&mut job, root, 100, 1).root;
    for (i, (x, y)) in [(0, 0), (40, 16), (0, 32)].into_iter().enumerate() {
        assert_eq!(child(&job, id, i).0, LayoutPoint { x: px(x), y: px(y) })
    }
    let (place, para) = child(&job, id, 4);
    assert_eq!(place.y, px(16));
    assert_eq!(para.bfc_block_offset, Some(px(16)));
    assert_eq!((before, para.size.height), (px(64), px(96)));
    let (t, root, p) = float_tree(24.);
    let mut fresh = session(t);
    assert_eq!(
        fresh.write(move |t| {
            let mut s = t.style(p).clone();
            s.margin[0] = LengthValue::Px(-24.);
            t.set_style(p, s)
        }),
        WriteDisposition::Applied
    );
    let other = run(&mut fresh, root, 100, u32::MAX).root;
    assert_eq!(
        canonicalize_fragment_tree(job.arena(), id),
        canonicalize_fragment_tree(fresh.arena(), other)
    );
}
#[test]
fn positioned_descendants_choose_containing_block() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(400., 300.));
    t.insert(Some(root), sized(10., 25.));
    let mut cb = sized(210., 140.);
    cb.position = Position::Relative;
    cb.border.left = px(3);
    let parent = t.insert(Some(root), cb);
    let inner = t.insert(Some(parent), block());
    t.insert(Some(inner), sized(30., 20.));
    let mut image = BoxStyle {
        position: Position::Absolute,
        aspect_ratio: Some(AspectRatio::new(200., 656.)),
        size: [LengthValue::Px(200.), LengthValue::Auto],
        ..block()
    };
    image.max_size[1] = LengthValue::Px(130.);
    image.inset[1] = LengthValue::Px(4.);
    image.inset[2] = LengthValue::Px(6.);
    t.insert(Some(inner), image);
    let shrink = t.insert(
        Some(inner),
        BoxStyle {
            position: Position::Absolute,
            ..block()
        },
    );
    t.set_text(shrink, "abc".into());
    let mut fixed = sized(30., 40.);
    fixed.position = Position::Fixed;
    fixed.inset[1] = LengthValue::Px(10.);
    fixed.inset[2] = LengthValue::Px(20.);
    t.insert(Some(inner), fixed);
    let mut job = session(t);
    let id = run(&mut job, root, 400, 1).root;
    let parent_id = job.arena().get(id).children.get(1).unwrap().fragment;
    let (p, f) = child(&job, parent_id, 1);
    assert_eq!((p.x, p.y, f.size.height), (px(9), px(4), px(130)));
    let (p, f) = child(&job, parent_id, 2);
    assert_eq!((p.x, p.y, f.size.width), (px(3), px(20), px(48)));
    let (p, _) = child(&job, id, 2);
    assert_eq!((p.x, p.y), (px(360), px(240)));
}
#[test]
fn inline_edges_atomic_baseline_and_async_advances() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    let mut span = BoxStyle::default();
    span.padding[3] = LengthValue::Px(3.);
    let text = t.insert(Some(root), span);
    t.set_text(text, "ab".into());
    let atomic = t.insert(
        Some(root),
        BoxStyle {
            display: Display::InlineBlock,
            ..sized(20., 14.)
        },
    );
    t.insert(Some(atomic), sized(10., 8.));
    let mut job = session(t);
    job.start(root, space(100), Solver::Block).unwrap();
    let mut shaped = 0;
    let id = loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    shaped += 1;
                    let run = DeterministicShaper { em: 7. }.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    };
    let f = job.arena().get(id);
    assert!(shaped > 0);
    assert!(f.lines.is_some());
    let (_, inline) = child(&job, id, 0);
    assert_eq!(inline.node, text);
    assert_eq!(inline.size.width, px(17));
    let (p, a) = child(&job, id, 1);
    assert_eq!(a.node, atomic);
    assert_eq!(p.x, px(17));
    assert_eq!(p.y + px(14), f.baselines.first.unwrap());
}

#[test]
fn inline_pieces_commit_together_and_reflow_in_line_order() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    let span = tree.insert(Some(root), BoxStyle::default());
    tree.set_text(span, "xx xx xx".into());
    let block_after = tree.insert(Some(root), sized(10., 10.));
    let registry = SolverRegistry::new(exact_layout_block::block_factory);
    let mut job = LayoutJob::new(1, 1, tree, registry);

    let initial = run(&mut job, root, 200, 1);
    let mut scene = SceneModel::default();
    apply_receipt(&mut scene, &initial.receipt).unwrap();
    assert_eq!(scene, fresh_walk(job.arena(), initial.root));
    assert!(scene.records.contains_key(&(span, 0)));

    job.start(root, space(40), Solver::Block).unwrap();
    assert!(matches!(job.step(&mut Budget::new(1)), Poll::Yielded));
    job.cancel();
    assert_eq!(job.accepted_root(), Some(initial.root));
    assert_eq!(scene, fresh_walk(job.arena(), initial.root));

    assert_eq!(
        job.write(move |tree| {
            tree.set_style(
                block_after,
                BoxStyle {
                    display: Display::Grid,
                    ..sized(10., 10.)
                },
            );
        }),
        WriteDisposition::Applied
    );
    job.start(root, space(40), Solver::Block).unwrap();
    #[cfg(debug_assertions)]
    let mut staged = 0;
    loop {
        let mut budget = Budget::new(1);
        let result = job.step(&mut budget);
        #[cfg(debug_assertions)]
        {
            assert!(budget.layout_work.inline_pieces <= 1);
            staged += budget.layout_work.inline_pieces;
        }
        match result {
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
            Poll::Refused(LayoutRefusal::UnlinkedSolver("grid")) => break,
            other => panic!("unexpected layout result: {other:?}"),
        }
    }
    #[cfg(debug_assertions)]
    assert_eq!(staged, 3);
    assert_eq!(job.accepted_root(), Some(initial.root));
    assert_eq!(scene, fresh_walk(job.arena(), initial.root));

    assert_eq!(
        job.write(move |tree| tree.set_style(block_after, sized(10., 10.))),
        WriteDisposition::Applied
    );
    let reflowed = run(&mut job, root, 40, 1);
    apply_receipt(&mut scene, &reflowed.receipt).unwrap();
    assert_eq!(scene, fresh_walk(job.arena(), reflowed.root));
    let pieces = (0..3).map(|i| scene.records[&(span, i)].placement);
    let tops: Vec<_> = pieces
        .map(|p| {
            assert_eq!(p.parent, Some((root, 0)));
            p.offset.y
        })
        .collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]));
    assert!(!scene.records.contains_key(&(span, 3)));

    let wider = run(&mut job, root, 200, 1);
    apply_receipt(&mut scene, &wider.receipt).unwrap();
    assert_eq!(scene, fresh_walk(job.arena(), wider.root));
    assert!(!scene.records.contains_key(&(span, 1)));
}

#[test]
fn cancellation_during_shaping_keeps_publication() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.set_text(root, "first".into());
    let mut job = session(t);
    let old = run(&mut job, root, 90, 1).root;
    assert_eq!(
        job.write(move |t| t.set_text(root, "pending request".into())),
        WriteDisposition::Applied
    );
    job.start(root, space(90), Solver::Block).unwrap();
    let batch = loop {
        if let Poll::NeedsShaping(b) = job.step(&mut Budget::new(1)) {
            break b;
        }
    };
    assert_eq!(
        job.write(move |t| t.set_text(root, "final text".into())),
        WriteDisposition::Applied
    );
    assert_eq!(job.accepted_root(), Some(old));
    for (ticket, input) in batch.requests {
        assert_eq!(
            job.deliver_shaping(
                ticket,
                Ok(DeterministicShaper::default().shape(&input.request()))
            ),
            Err(Stale)
        );
    }
    let id = run(&mut job, root, 90, 1).root;
    let mut fresh = SimpleTree::default();
    let root = fresh.insert(None, block());
    fresh.begin_turn();
    fresh.begin_turn();
    fresh.set_text(root, "final text".into());
    let mut fresh = session(fresh);
    let other = run(&mut fresh, root, 90, u32::MAX).root;
    assert_eq!(
        canonicalize_fragment_tree(job.arena(), id),
        canonicalize_fragment_tree(fresh.arena(), other)
    );
}

#[test]
fn intrinsic_measure_and_final_text_leaf() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.set_text(root, "aa bbb".into());
    t.set_text_style(
        root,
        TextStyle {
            line_height: Some(px(20)),
            ..Default::default()
        },
    );
    let arena = FragmentArena::default();
    let r = registry();
    let ask = |kind| {
        uncached::question(
            &t,
            &arena,
            &r,
            Question {
                node: root,
                solver: Solver::Block,
                kind,
            },
        )
    };
    assert_eq!(
        ask(QuestionKind::Intrinsic(IntrinsicInput::default())),
        FrameAnswer::Intrinsic(MinMaxSizes {
            min_content: px(48),
            max_content: px(96)
        })
    );
    for (offer, w, h) in [(120, 96, 20), (50, 50, 40)] {
        let FrameAnswer::Layout(id) = ask(QuestionKind::Measure(space(offer))) else {
            unreachable!()
        };
        let f = arena.get(id);
        assert_eq!(
            f.size,
            LayoutSize {
                width: px(w),
                height: px(h)
            }
        );
        assert_eq!(f.proof, HeightProof::Measured);
        arena.release(id);
    }
    let tree = uncached::solve(&t, root, space(120), &r);
    let f = &tree.fragments[tree.root.0 as usize];
    assert_eq!(f.size.width, px(120));
    assert_eq!(
        f.baselines.first,
        Some(LayoutUnit::from_f64(14.8, Rounding::Trunc).unwrap())
    );
}
#[test]
fn emergency_minimums_match_text_intrinsics() {
    use exact_text::{
        items::Items,
        lines::{Prepared, Settings},
    };
    for (word_break, overflow_wrap) in [
        (WordBreak::Normal, OverflowWrap::Normal),
        (WordBreak::BreakWord, OverflowWrap::BreakWord),
        (WordBreak::Normal, OverflowWrap::Anywhere),
        (WordBreak::Normal, OverflowWrap::BreakWord),
    ] {
        let mut t = SimpleTree::default();
        let root = t.insert(None, block());
        let text = "abcde f\u{ad}gh";
        let style = TextStyle {
            word_break,
            overflow_wrap,
            ..Default::default()
        };
        let mut host = DeterministicShaper::default();
        let p = Prepared::new(
            &Items::plain(text),
            std::slice::from_ref(&style),
            Settings::default(),
            &mut host,
        )
        .unwrap();
        let expected = MinMaxSizes {
            min_content: p.min_content_width(&mut host),
            max_content: p.max_content_width(&mut host),
        };
        t.set_text(root, text.into());
        t.set_text_style(root, style);
        assert_eq!(
            uncached::question(
                &t,
                &FragmentArena::default(),
                &registry(),
                Question {
                    node: root,
                    solver: Solver::Block,
                    kind: QuestionKind::Intrinsic(IntrinsicInput::default())
                }
            ),
            FrameAnswer::Intrinsic(expected)
        );
    }
}
#[test]
fn next_float_edge_and_multiline_atomic_placement() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.insert(Some(root), float(85., 7., FloatSide::Left));
    let span = t.insert(Some(root), BoxStyle::default());
    t.set_text(span, "abc ".into());
    let atom = t.insert(
        Some(root),
        BoxStyle {
            display: Display::InlineBlock,
            ..sized(70., 16.)
        },
    );
    let mut job = session(t);
    let id = run(&mut job, root, 100, 1).root;
    let (_, inline) = child(&job, id, 1);
    assert_eq!(inline.node, span);
    let (p, a) = child(&job, id, 2);
    assert_eq!(a.node, atom);
    assert_eq!(p.x, px(0));
    assert!(p.y >= px(23));
    let f = job.arena().get(id);
    assert_eq!(job.arena().lines(f.lines.unwrap())[0].origin.y, px(7));
}
#[test]
fn absolute_stretch_and_centered_auto_margins() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, sized(200., 140.));
    let mut abs = BoxStyle {
        position: Position::Absolute,
        ..block()
    };
    abs.inset = [
        LengthValue::Px(5.),
        LengthValue::Px(12.),
        LengthValue::Px(15.),
        LengthValue::Px(8.),
    ];
    t.insert(Some(root), abs.clone());
    abs.size = [LengthValue::Px(100.), LengthValue::Px(60.)];
    abs.margin = [LengthValue::Auto; 4];
    t.insert(Some(root), abs);
    let mut job = session(t);
    let id = run(&mut job, root, 200, 1).root;
    let (p, a) = child(&job, id, 0);
    assert_eq!(
        (p.x, p.y, a.size.width, a.size.height),
        (px(8), px(5), px(180), px(120))
    );
    let (p, _) = child(&job, id, 1);
    assert_eq!((p.x, p.y), (px(48), px(35)));
}
#[test]
fn unavailable_shape_is_provisional_then_replaced() {
    let mut t = SimpleTree::default();
    let root = t.insert(None, block());
    t.set_text(root, "settle".into());
    let mut job = session(t);
    job.start(root, space(120), Solver::Block).unwrap();
    let estimated = loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::Done(a) => break a.root,
            Poll::NeedsShaping(batch) => {
                for (ticket, _) in batch.requests {
                    job.deliver_shaping(ticket, Err(ShapeFailure::Unavailable))
                        .unwrap();
                }
            }
        }
    };
    assert!(job.arena().get(estimated).provisional.is_some());
    let accepted = run(&mut job, root, 120, 1).root;
    assert_ne!(estimated, accepted);
    assert!(job.arena().get(accepted).provisional.is_none());
}

struct ContextShaper;
impl Shaper for ContextShaper {
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        let mut run = DeterministicShaper { em: 7. }.shape(req);
        run.unsafe_to_break = None;
        run.unsafe_to_concat = None;
        if let Some(g) = run.glyphs.last_mut() {
            g.advance += 2.;
        }
        run
    }
    fn metrics(&mut self, f: FontId) -> FontMetrics {
        DeterministicShaper { em: 12. }.metrics(f)
    }
    fn fallback(
        &mut self,
        text: &str,
        f: &FontStyle,
        l: Lang,
    ) -> Vec<(std::ops::Range<usize>, FontId)> {
        DeterministicShaper::default().fallback(text, f, l)
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities::default()
    }
}
#[test]
fn asynchronous_line_reshape_matches_host_pipeline() {
    use exact_text::{
        items::Items,
        lines::{Prepared, Settings},
    };
    let text = "ab cd ef gh ij kl mn";
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    tree.set_text(root, text.into());
    let mut r = registry();
    r.block = |_, k| {
        Ok(Box::new(
            exact_layout_block::BlockFrame::new(k).with_font_services(Box::new(ContextShaper)),
        ))
    };
    let mut job = LayoutJob::new(1, 1, tree, r);
    job.start(root, space(39), Solver::Block).unwrap();
    let mut partial = 0;
    let id = loop {
        match job.step(&mut Budget::new(1)) {
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => (),
            Poll::Done(a) => break a.root,
            Poll::NeedsShaping(batch) => {
                for (t, i) in batch.requests {
                    partial += usize::from(i.target.len() < text.len());
                    job.deliver_shaping(t, Ok(ContextShaper.shape(&i.request())))
                        .unwrap();
                }
            }
        }
    };
    assert!(partial >= 2);
    let reference = Prepared::new(
        &Items::plain(text),
        &[TextStyle::default()],
        Settings {
            width: px(39),
            ..Default::default()
        },
        &mut ContextShaper,
    )
    .unwrap();
    let expected: Vec<_> = reference
        .layout(&mut ContextShaper, None)
        .into_iter()
        .map(|l| (l.bytes.end, l.origin, l.block, l.used))
        .collect();
    assert_eq!(line_summaries(job.arena(), &job.arena().get(id)), expected);
}

#[test]
fn new_bfc_scans_until_its_specified_minimum_fits() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    tree.insert(Some(root), float(45., 15., FloatSide::Left));
    tree.insert(Some(root), float(25., 30., FloatSide::Right));
    let bfc = tree.insert(
        Some(root),
        BoxStyle {
            overflow: [Overflow::Hidden; 2],
            min_size: [LengthValue::Px(40.), LengthValue::Auto],
            ..block()
        },
    );
    tree.set_text(bfc, "word".into());
    let mut job = session(tree);
    let id = run(&mut job, root, 100, 1).root;
    let (p, b) = child(&job, id, 2);
    assert_eq!((p.x, p.y, b.size.width), (px(0), px(15), px(75)));
}

#[test]
fn missing_nested_solver_refuses_and_keeps_the_accepted_root() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, block());
    let parent = tree.insert(Some(root), block());
    let child = tree.insert(Some(parent), sized(10., 10.));
    let registry = SolverRegistry::new(exact_layout_block::block_factory);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    let previous = run(&mut job, root, 100, 1).root;
    let before = canonicalize_fragment_tree(job.arena(), previous);
    assert_eq!(
        job.write(move |tree| {
            tree.set_style(
                child,
                BoxStyle {
                    display: Display::Grid,
                    ..sized(10., 10.)
                },
            )
        }),
        WriteDisposition::Applied
    );
    job.start(root, space(100), Solver::Block).unwrap();
    let poll = (0..256)
        .map(|_| job.step(&mut Budget::new(1)))
        .find(|p| !matches!(p, Poll::Yielded))
        .expect("nested refusal must reach the caller");
    assert!(
        matches!(poll, Poll::Refused(LayoutRefusal::UnlinkedSolver("grid"))),
        "{poll:?}"
    );
    assert_eq!(job.accepted_root(), Some(previous));
    assert_eq!(canonicalize_fragment_tree(job.arena(), previous), before);
    assert_eq!(
        job.write(move |tree| tree.set_style(child, sized(10., 10.))),
        WriteDisposition::Applied
    );
    let accepted = run(&mut job, root, 100, 1);
    assert_eq!(accepted.receipt.base_root, Some(previous));
}

#[test]
fn invalid_shapes_produce_an_estimate_and_are_requested_again() {
    for (text, damage) in [("a", 0), ("é", 1), ("a", 2), ("a", 3), ("a", 4)] {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut job = session(tree);
        let previous = run(&mut job, root, 120, 1).root;
        assert_eq!(
            job.write(move |tree| tree.set_text(root, text.into())),
            WriteDisposition::Applied
        );
        job.start(root, space(120), Solver::Block).unwrap();
        let estimate = loop {
            match job.step(&mut Budget::new(16)) {
                Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
                Poll::Yielded => {}
                Poll::Done(a) => break a,
                Poll::NeedsShaping(batch) => {
                    assert_eq!(job.accepted_root(), Some(previous));
                    for (ticket, input) in batch.requests {
                        let mut glyphs = DeterministicShaper::default().shape(&input.request());
                        let first = &mut glyphs.glyphs[0];
                        match damage {
                            0 => first.cluster = input.target.end as u32,
                            1 => first.cluster = 1,
                            2 => first.advance = f32::NAN,
                            3 => first.x_offset = f32::INFINITY,
                            _ => first.y_offset = f32::NEG_INFINITY,
                        }
                        job.deliver_shaping(ticket, Ok(glyphs)).unwrap();
                    }
                }
            }
        };
        assert!(
            job.arena().get(estimate.root).provisional.is_some(),
            "seed {damage}"
        );
        assert_eq!(estimate.receipt.base_root, Some(previous));
        job.start(root, space(120), Solver::Block).unwrap();
        let request = loop {
            match job.step(&mut Budget::new(16)) {
                Poll::Yielded => {}
                Poll::NeedsShaping(batch) => break batch,
                other => panic!("invalid reply was retained: {other:?}"),
            }
        };
        assert!(request
            .requests
            .iter()
            .any(|(_, r)| r.paragraph.as_ref() == text));
        for (ticket, input) in request.requests {
            let valid = DeterministicShaper::default().shape(&input.request());
            job.deliver_shaping(ticket, Ok(valid)).unwrap();
        }
        let accepted = finish(&mut job, 4);
        assert!(job.arena().get(accepted.root).provisional.is_none());
    }
}

#[test]
fn non_finite_aspect_ratio_refuses_before_layout() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, sized(10., 10.));
    let mut job = session(tree);
    let old = run(&mut job, root, 100, 1).root;
    let canonical = canonicalize_fragment_tree(job.arena(), old);
    for (ratio, diagnostic) in [
        (f32::NAN, UnitDiagnostic::NanInput),
        (f32::INFINITY, UnitDiagnostic::Saturated),
        (f32::NEG_INFINITY, UnitDiagnostic::Saturated),
    ] {
        assert_eq!(
            job.write(move |tree| {
                let mut style = sized(0., 10.);
                style.size[1] = LengthValue::Auto;
                style.aspect_ratio = Some(AspectRatio::new(ratio, 1.));
                tree.set_style(root, style);
            }),
            WriteDisposition::Applied
        );
        job.start(root, space(100), Solver::Block).unwrap();
        loop {
            match job.step(&mut Budget::new(1)) {
                Poll::Yielded => (),
                Poll::Refused(reason) => {
                    assert_eq!(reason, LayoutRefusal::InvalidLength(diagnostic));
                    break;
                }
                other => panic!("aspect ratio {ratio} reached layout: {other:?}"),
            }
        }
        assert_eq!(job.accepted_root(), Some(old));
        assert_eq!(canonicalize_fragment_tree(job.arena(), old), canonical);
    }
}

#[test]
fn nan_length_refuses_before_replacing_accepted_geometry() {
    let mut tree = SimpleTree::default();
    let calc = tree.calc.insert(CalcExpression {
        px: f64::NAN,
        fraction: 0.5,
        ..Default::default()
    });
    let root = tree.insert(None, block());
    let child_node = tree.insert(Some(root), sized(10., 10.));
    let mut job = session(tree);
    let old = run(&mut job, root, 100, 1).root;
    let canonical = canonicalize_fragment_tree(job.arena(), old);
    for invalid in [
        LengthValue::Px(f32::NAN),
        LengthValue::Percent(f32::NAN),
        LengthValue::Calc(calc),
    ] {
        assert_eq!(
            job.write(move |tree| {
                let mut style = sized(10., 10.);
                style.padding[0] = invalid;
                tree.set_style(child_node, style);
            }),
            WriteDisposition::Applied
        );
        assert_eq!(
            job.start(root, space(100), Solver::Block),
            Err(LayoutRefusal::InvalidLength(UnitDiagnostic::NanInput)),
        );
        assert_eq!(job.accepted_root(), Some(old));
        assert_eq!(canonicalize_fragment_tree(job.arena(), old), canonical);
    }
    assert_eq!(
        job.write(move |tree| tree.set_style(child_node, sized(10., 10.))),
        WriteDisposition::Applied
    );
    let accepted = run(&mut job, root, 100, 1);
    assert_eq!(accepted.receipt.base_root, Some(old));
    assert!(accepted.receipt.ops.is_empty());
    assert_eq!(
        job.arena().get(accepted.root).size,
        LayoutSize {
            width: px(100),
            height: px(10)
        }
    );
    assert_eq!(
        child(&job, accepted.root, 0).1.padding,
        LayoutSides::default()
    );
}
