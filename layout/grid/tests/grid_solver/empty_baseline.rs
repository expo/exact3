//! CSS Box Alignment 3 §9.1 synthesized border-box baselines for empty grid items
//! (LLP 1236.001 D1).
use super::*;

/// Empty-baseline block leaf double returning `Baselines::default()` (`first: None, last: None`)
/// when the node has no text, matching an empty block box in `exact-layout-block`.
struct EmptyAwareLeaf(QuestionKind);

impl SolverFrame for EmptyAwareLeaf {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        assert!(budget.charge(1));
        let style = ctx.tree.style(ctx.node);
        let text = ctx.tree.text(ctx.node);
        let sizes = MinMaxSizes {
            min_content: px(text.split_whitespace().map(str::len).max().unwrap_or(0) as i32 * 10),
            max_content: px(text.len() as i32 * 10),
        };
        let space = match &self.0 {
            QuestionKind::Intrinsic(_) => return FrameStep::Finish(FrameAnswer::Intrinsic(sizes)),
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => space,
        };
        let resolve = |axis: usize, fallback| {
            space.fixed[axis]
                .map(|(size, _)| size)
                .unwrap_or_else(|| match style.size[axis] {
                    LengthValue::Px(value) => LayoutUnit::from_f32(value, Rounding::Trunc).unwrap(),
                    _ => fallback,
                })
        };
        let size = LayoutSize {
            width: resolve(0, sizes.max_content),
            height: resolve(1, px(0)),
        };
        let baselines = if text.is_empty() {
            Baselines::default()
        } else {
            Baselines {
                first: Some(px(8)),
                last: Some(px(8)),
            }
        };
        let f = Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            proof: HeightProof::Measured,
            baselines,
            overflow: LayoutRect {
                width: size.width,
                height: size.height,
                ..Default::default()
            },
            ..Default::default()
        };
        FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(f)))
    }
}

fn empty_aware_registry() -> SolverRegistry {
    let mut reg = SolverRegistry::new(|_, kind| Ok(Box::new(EmptyAwareLeaf(kind.clone()))));
    register_grid(&mut reg);
    reg
}

/// W1 verification: empty grid items synthesize a baseline at their border-box
/// block-end edge (`size[1]`) across contribution (`record_contribution`), shared
/// row ascent (`record_layout`), and placement (`place_child`), matching Chrome 156
/// and `layout/flex` (asymmetric margins: `height:20px; margin:10px 0 30px` beside
/// `height:50px; margin-top:5px` -> row height `85px`, item offsets `y=35` and `y=5`).
#[test]
fn empty_grid_items_synthesize_baselines_across_contribution_layout_and_placement() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            align_items: AlignItems::Baseline,
            ..source(vec![length(50.); 2], vec![GridTrackSize::Auto])
        },
    );
    let mut a = BoxStyle {
        size: [LengthValue::Px(50.), LengthValue::Px(20.)],
        ..Default::default()
    };
    a.margin[0] = LengthValue::Px(10.);
    a.margin[2] = LengthValue::Px(30.);
    tree.insert(Some(root), a);

    let mut b = BoxStyle {
        size: [LengthValue::Px(50.), LengthValue::Px(50.)],
        ..Default::default()
    };
    b.margin[0] = LengthValue::Px(5.);
    tree.insert(Some(root), b);

    let mut job = LayoutReleases::default().into_job(1, 1, tree, empty_aware_registry());
    let (id, _, _) = run(&mut job, root, 16);
    let f = job.arena().get(id);
    let items = geometry(&job, id);

    // Chrome 156 verified values:
    //   item a: ascent = 10 + 20 = 30, descent = 30
    //   item b: ascent = 5 + 50 = 55, descent = 0
    //   shared ascent = 55, row height = 55 + 30 = 85
    //   item a y = 55 - 20 = 35, item b y = 55 - 50 = 5
    assert_eq!(f.size.height, px(85));
    assert_eq!(f.baselines.first, Some(px(55)));
    assert_eq!(items[0].0, point(0, 35));
    assert_eq!(items[1].0, point(50, 5));
}

/// W1 seed refusing omitted synthesis: an empty item (`baselines.first == None`,
/// height `40px`, margin-top `5px`) paired with a text item (`baseline = 8px`,
/// height `20px`) must push the text item down to align its `8px` baseline with
/// the empty item's synthesized `45px` ascent (row height `57px`, text item `y=37`).
/// Without synthesis the text item stays at `y=0` and the row stays at `45px`.
#[test]
fn seeded_empty_grid_item_baseline_aligns_text_sibling_and_grows_row() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            align_items: AlignItems::Baseline,
            ..source(vec![length(50.); 2], vec![GridTrackSize::Auto])
        },
    );
    let mut empty_item = BoxStyle {
        size: [LengthValue::Px(50.), LengthValue::Px(40.)],
        ..Default::default()
    };
    empty_item.margin[0] = LengthValue::Px(5.);
    tree.insert(Some(root), empty_item);

    let text_item = tree.insert(
        Some(root),
        BoxStyle {
            size: [LengthValue::Px(50.), LengthValue::Px(20.)],
            ..Default::default()
        },
    );
    tree.set_text(text_item, "x".into());

    let mut job = LayoutReleases::default().into_job(1, 1, tree, empty_aware_registry());
    let (id, _, _) = run(&mut job, root, 16);
    let f = job.arena().get(id);
    let items = geometry(&job, id);

    // Without empty-item synthesis, `items[1].0.y` would be `0` and `f.size.height` would be `45`.
    assert_eq!(items[0].0, point(0, 5));
    assert_eq!(items[1].0, point(50, 37));
    assert_eq!(f.size.height, px(57));
    assert_eq!(f.baselines.first, Some(px(45)));
}

#[test]
fn last_baseline_shares_the_orthogonal_border_edge_unless_a_margin_is_auto() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            align_items: AlignItems::LastBaseline,
            ..source(vec![length(50.); 3], vec![length(100.)])
        },
    );
    let text = tree.insert(
        Some(root),
        BoxStyle {
            size: [LengthValue::Px(20.); 2],
            ..Default::default()
        },
    );
    tree.set_text(text, "x".into());
    let mut vertical = BoxStyle {
        size: [LengthValue::Px(16.); 2],
        ..Default::default()
    };
    vertical.writing.mode = WritingMode::VerticalLr;
    tree.insert(Some(root), vertical.clone());
    vertical.margin[0] = LengthValue::Auto;
    tree.insert(Some(root), vertical);

    let mut job = LayoutReleases::default().into_job(1, 1, tree, empty_aware_registry());
    let (id, _, _) = run(&mut job, root, 1);
    let items = geometry(&job, id);
    // The text baseline is 12px from the end. The auto margin takes the full 84px of free space.
    assert_eq!(items[0].0.y, px(80));
    assert_eq!(items[1].0.y, px(72));
    assert_eq!(items[2].0.y, px(84));
}
