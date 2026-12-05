//! Lightweight monospace layout over `WebDom` using `exact-layout` solvers
//! (for `bake` layout lint and snapshot activity tests).

use exact_engine_api::host_seams::web_runtime::{WebDom, WebNodeRef};
use exact_layout::{
    AlignContent, AlignItems, AlignSelf, Available, BoxSizing, BoxStyle, Budget, ConstraintSpace,
    Definite, Direction, Display, FlexDirection, FlexWrap, FragmentArena, FragmentId,
    JustifyContent, LayoutRefusal, LayoutReleases, LayoutSides, LayoutTree, LayoutUnit,
    LeafFailure, LeafMetrics, LeafSizing, LengthValue, MeasureLeaf, MinMaxSizes, NodeKey, Overflow,
    Poll, Position, SimpleTree, Solver, SolverRegistry, Writing, WritingMode,
};
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{
    AlignContent as CssAlignContent, AlignItems as CssAlignItems, AlignSelf as CssAlignSelf,
    BorderStyle, BoxSizing as CssBoxSizing, Dimension, Display as CssDisplay,
    FlexDirection as CssFlexDirection, FlexWrap as CssFlexWrap,
    JustifyContent as CssJustifyContent, Overflow as CssOverflow, PositionType as CssPosition,
    StyleProps,
};
use std::collections::HashMap;
use std::rc::Rc;

/// Resolved layout frame of a view in root-relative points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

struct MonospaceLeaf {
    text: String,
    font_size: f32,
    min_box: Option<(f32, f32)>,
}

impl MeasureLeaf for MonospaceLeaf {
    fn natural_block_is_final(&self) -> bool {
        true
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let u = |pt: f32| LayoutUnit::from_raw((pt.max(0.0) * 64.0).round() as i32);
        if let Some((bw, bh)) = self.min_box {
            let w = known[0].unwrap_or_else(|| u(bw));
            let h = known[1].unwrap_or_else(|| u(bh));
            let mut m = LeafMetrics::fixed([w, h]);
            m.baseline = Some(h);
            m.contributions[0] = MinMaxSizes {
                min_content: u(bw),
                max_content: u(bw),
            };
            m.contributions[1] = MinMaxSizes {
                min_content: u(bh),
                max_content: u(bh),
            };
            return Ok(m);
        }
        let char_w = (self.font_size * 0.6).max(1.0);
        let line_h = (self.font_size * 1.2).max(1.0);
        if self.text.is_empty() {
            let w = known[0].unwrap_or(LayoutUnit::ZERO);
            let h = known[1].unwrap_or(LayoutUnit::ZERO);
            let mut m = LeafMetrics::fixed([w, h]);
            m.baseline = Some(h);
            m.contributions = [
                MinMaxSizes {
                    min_content: LayoutUnit::ZERO,
                    max_content: LayoutUnit::ZERO,
                },
                MinMaxSizes {
                    min_content: LayoutUnit::ZERO,
                    max_content: LayoutUnit::ZERO,
                },
            ];
            return Ok(m);
        }
        let max_line_chars = self
            .text
            .split('\n')
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0);
        let longest_word = self
            .text
            .split_whitespace()
            .map(|w| w.chars().count())
            .max()
            .unwrap_or(0);
        let min_w = (longest_word as f32) * char_w;
        let max_w = (max_line_chars as f32) * char_w;
        let avail_w = known[0].map(|w| w.to_f64() as f32);
        let lines = match avail_w {
            Some(w) if w > 0.0 => {
                let cols = ((w / char_w).floor() as usize).max(1);
                self.text
                    .split('\n')
                    .map(|line| {
                        let count = line.chars().count();
                        count.max(1).div_ceil(cols)
                    })
                    .sum::<usize>()
                    .max(1)
            }
            _ => self.text.split('\n').count().max(1),
        };
        let nat_h = (lines as f32) * line_h;
        let nat_w = avail_w.map_or(max_w, |w| w);
        let w = known[0].unwrap_or_else(|| u(nat_w));
        let h = known[1].unwrap_or_else(|| u(nat_h));
        let mut m = LeafMetrics::fixed([w, h]);
        m.baseline = Some(h);
        m.contributions[0] = MinMaxSizes {
            min_content: u(min_w),
            max_content: u(max_w),
        };
        m.contributions[1] = MinMaxSizes {
            min_content: u(nat_h),
            max_content: u(nat_h),
        };
        Ok(m)
    }
}

fn len(d: &Dimension) -> LengthValue {
    match d {
        Dimension::Auto => LengthValue::Auto,
        Dimension::Points(p) => LengthValue::Px(*p),
        Dimension::Percent(p) => LengthValue::Percent(*p),
        _ => LengthValue::Auto,
    }
}

fn overflow(o: CssOverflow) -> Overflow {
    match o {
        CssOverflow::Visible => Overflow::Visible,
        CssOverflow::Hidden => Overflow::Hidden,
        CssOverflow::Clip => Overflow::Clip,
        CssOverflow::Scroll => Overflow::Scroll,
        CssOverflow::Auto => Overflow::Auto,
    }
}

fn box_style(node: &WebNodeRef<'_>) -> BoxStyle {
    let s: &StyleProps = node.style;
    let display = match s.display {
        CssDisplay::Block => Display::Block,
        CssDisplay::Flex => Display::Flex,
        CssDisplay::Grid => Display::Grid,
        CssDisplay::None => Display::None,
    };
    let position = match s.position_type {
        CssPosition::Static => Position::Static,
        CssPosition::Relative => Position::Relative,
        CssPosition::Absolute => Position::Absolute,
        CssPosition::Sticky => Position::Sticky,
    };
    let border_px = |p: f32, style: BorderStyle| -> LayoutUnit {
        if !matches!(style, BorderStyle::None | BorderStyle::Hidden) && p > 0.0 {
            LayoutUnit::from_raw((p * 64.0).round() as i32)
        } else {
            LayoutUnit::ZERO
        }
    };
    let leaf_sizing = match node.node_type {
        NodeType::Text => LeafSizing::BlockText,
        _ => LeafSizing::Intrinsic,
    };
    BoxStyle {
        display,
        position,
        inset: [len(&s.top), len(&s.right), len(&s.bottom), len(&s.left)],
        size: [len(&s.width), len(&s.height)],
        min_size: [len(&s.min_width), len(&s.min_height)],
        max_size: [len(&s.max_width), len(&s.max_height)],
        box_sizing: match s.box_sizing {
            CssBoxSizing::BorderBox => BoxSizing::BorderBox,
            CssBoxSizing::ContentBox => BoxSizing::ContentBox,
        },
        padding: [
            len(&s.padding_top),
            len(&s.padding_right),
            len(&s.padding_bottom),
            len(&s.padding_left),
        ],
        margin: [
            len(&s.margin_top),
            len(&s.margin_right),
            len(&s.margin_bottom),
            len(&s.margin_left),
        ],
        border: LayoutSides {
            top: border_px(s.border_width_top, s.border_style_top),
            right: border_px(s.border_width_right, s.border_style_right),
            bottom: border_px(s.border_width_bottom, s.border_style_bottom),
            left: border_px(s.border_width_left, s.border_style_left),
        },
        overflow: [overflow(s.overflow_x), overflow(s.overflow_y)],
        flex_direction: match s.flex_direction {
            CssFlexDirection::Row => FlexDirection::Row,
            CssFlexDirection::RowReverse => FlexDirection::RowReverse,
            CssFlexDirection::Column => FlexDirection::Column,
            CssFlexDirection::ColumnReverse => FlexDirection::ColumnReverse,
        },
        flex_wrap: match s.flex_wrap {
            CssFlexWrap::Nowrap => FlexWrap::Nowrap,
            CssFlexWrap::Wrap => FlexWrap::Wrap,
            CssFlexWrap::WrapReverse => FlexWrap::WrapReverse,
        },
        flex_grow: s.flex_grow,
        flex_shrink: s.flex_shrink,
        flex_basis: len(&s.flex_basis),
        gap: [LengthValue::Px(s.column_gap), LengthValue::Px(s.row_gap)],
        align_items: match s.align_items {
            CssAlignItems::Normal => AlignItems::Normal,
            CssAlignItems::Stretch => AlignItems::Stretch,
            CssAlignItems::Start | CssAlignItems::SelfStart => AlignItems::Start,
            CssAlignItems::End | CssAlignItems::SelfEnd => AlignItems::End,
            CssAlignItems::FlexStart => AlignItems::FlexStart,
            CssAlignItems::FlexEnd => AlignItems::FlexEnd,
            CssAlignItems::Center => AlignItems::Center,
            CssAlignItems::Baseline => AlignItems::Baseline,
        },
        align_self: match s.align_self {
            CssAlignSelf::Auto => AlignSelf::Auto,
            CssAlignSelf::Stretch => AlignSelf::Stretch,
            CssAlignSelf::Start | CssAlignSelf::SelfStart => AlignSelf::Start,
            CssAlignSelf::End | CssAlignSelf::SelfEnd => AlignSelf::End,
            CssAlignSelf::FlexStart => AlignSelf::FlexStart,
            CssAlignSelf::FlexEnd => AlignSelf::FlexEnd,
            CssAlignSelf::Center => AlignSelf::Center,
            CssAlignSelf::Baseline => AlignSelf::Baseline,
        },
        justify_content: match s.justify_content {
            CssJustifyContent::Normal => JustifyContent::Normal,
            CssJustifyContent::FlexStart => JustifyContent::FlexStart,
            CssJustifyContent::FlexEnd => JustifyContent::FlexEnd,
            CssJustifyContent::Start => JustifyContent::Start,
            CssJustifyContent::End => JustifyContent::End,
            CssJustifyContent::Center => JustifyContent::Center,
            CssJustifyContent::SpaceBetween => JustifyContent::SpaceBetween,
            CssJustifyContent::SpaceAround => JustifyContent::SpaceAround,
            CssJustifyContent::SpaceEvenly => JustifyContent::SpaceEvenly,
        },
        align_content: match s.align_content {
            CssAlignContent::Normal => AlignContent::Normal,
            CssAlignContent::Stretch => AlignContent::Stretch,
            CssAlignContent::Start => AlignContent::Start,
            CssAlignContent::End => AlignContent::End,
            CssAlignContent::FlexStart => AlignContent::FlexStart,
            CssAlignContent::FlexEnd => AlignContent::FlexEnd,
            CssAlignContent::Center => AlignContent::Center,
            CssAlignContent::SpaceBetween => AlignContent::SpaceBetween,
            CssAlignContent::SpaceAround => AlignContent::SpaceAround,
            CssAlignContent::SpaceEvenly => AlignContent::SpaceEvenly,
        },
        writing: Writing {
            direction: Direction::Ltr,
            mode: WritingMode::HorizontalTb,
        },
        leaf_sizing,
        ..Default::default()
    }
}

fn solver_for(display: Display) -> Solver {
    match display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        _ => Solver::Block,
    }
}

fn build_tree(
    dom: &WebDom,
    id: ViewId,
    parent: Option<NodeKey>,
    tree: &mut SimpleTree,
    key_to_view: &mut HashMap<NodeKey, ViewId>,
    view_to_key: &mut HashMap<ViewId, NodeKey>,
) -> Option<NodeKey> {
    let node = dom.node(id)?;
    let style = box_style(&node);
    let key = tree.insert(parent, style);
    key_to_view.insert(key, id);
    view_to_key.insert(id, key);
    let children = node.children();
    if children.is_empty() {
        let leaf: Option<MonospaceLeaf> = match node.node_type {
            NodeType::Text => {
                let text = node.props.str(PropId::Text).unwrap_or("").to_owned();
                let font_size = if node.style.font_size > 0.0 {
                    node.style.font_size
                } else {
                    16.0
                };
                Some(MonospaceLeaf {
                    text,
                    font_size,
                    min_box: None,
                })
            }
            NodeType::TextInput => Some(MonospaceLeaf {
                text: String::new(),
                font_size: 16.0,
                min_box: Some((120.0, 32.0)),
            }),
            NodeType::Control => {
                let is_button = node.props.str(PropId::Type) == Some("button");
                let label = node
                    .props
                    .str(PropId::Title)
                    .or_else(|| node.props.str(PropId::Text))
                    .unwrap_or("");
                if is_button && label.is_empty() {
                    None
                } else {
                    Some(MonospaceLeaf {
                        text: label.to_owned(),
                        font_size: 16.0,
                        min_box: if is_button { None } else { Some((20.0, 20.0)) },
                    })
                }
            }
            NodeType::Image | NodeType::Canvas | NodeType::Svg | NodeType::Video => {
                Some(MonospaceLeaf {
                    text: String::new(),
                    font_size: 16.0,
                    min_box: Some((0.0, 0.0)),
                })
            }
            _ => None,
        };
        if let Some(leaf) = leaf {
            let epoch = tree.epoch(key);
            let _ = tree.set_measured_leaf(key, epoch, Some(Rc::new(leaf)));
        }
    } else {
        for child in children {
            build_tree(dom, child, Some(key), tree, key_to_view, view_to_key);
        }
    }
    Some(key)
}

fn collect_frames(
    arena: &FragmentArena,
    frag_id: FragmentId,
    origin_x: f32,
    origin_y: f32,
    key_to_view: &HashMap<NodeKey, ViewId>,
    out: &mut HashMap<ViewId, Frame>,
) {
    let frag = arena.get(frag_id);
    if let Some(&view) = key_to_view.get(&frag.node) {
        out.insert(
            view,
            Frame {
                x: origin_x,
                y: origin_y,
                width: frag.size.width.to_f64() as f32,
                height: frag.size.height.to_f64() as f32,
            },
        );
    }
    for placed in frag.children.iter() {
        let cx = origin_x + placed.offset.x.to_f64() as f32;
        let cy = origin_y + placed.offset.y.to_f64() as f32;
        collect_frames(arena, placed.fragment, cx, cy, key_to_view, out);
    }
}

fn run_job(
    tree: SimpleTree,
    root_key: NodeKey,
    space: ConstraintSpace,
    solver: Solver,
    key_to_view: &HashMap<NodeKey, ViewId>,
) -> Result<HashMap<ViewId, Frame>, LayoutRefusal> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
    exact_layout_flex::register_flex(&mut reg);
    exact_layout_grid::register_grid(&mut reg);
    reg.register_measured_leaves();
    let mut job = LayoutReleases::default().into_job(1, 1, tree, reg);
    job.start(root_key, space, solver)?;
    let accepted = loop {
        let mut budget = Budget::new(100_000);
        match job.step(&mut budget) {
            Poll::Yielded => continue,
            Poll::Done(a) => break a,
            Poll::Refused(e) => return Err(e),
            Poll::NeedsShaping(_) => return Err(LayoutRefusal::UnsupportedSpace),
        }
    };
    let mut frames = HashMap::new();
    collect_frames(
        job.arena(),
        accepted.root,
        0.0,
        0.0,
        key_to_view,
        &mut frames,
    );
    Ok(frames)
}

/// Lay out `root` in `dom` at a definite `(width, height)` viewport.
pub(crate) fn compute_layout(
    dom: &WebDom,
    root: ViewId,
    width: f32,
    height: f32,
) -> Result<HashMap<ViewId, Frame>, LayoutRefusal> {
    let mut tree = SimpleTree::default();
    let mut key_to_view = HashMap::new();
    let mut view_to_key = HashMap::new();
    let Some(root_key) = build_tree(
        dom,
        root,
        None,
        &mut tree,
        &mut key_to_view,
        &mut view_to_key,
    ) else {
        return Ok(HashMap::new());
    };
    let w = LayoutUnit::from_raw((width * 64.0).round() as i32);
    let h = LayoutUnit::from_raw((height * 64.0).round() as i32);
    let space = ConstraintSpace {
        available: [Available::Definite(w), Available::Definite(h)],
        fixed: [Some((w, Definite(true))), Some((h, Definite(true)))],
        percent_basis: [Some(w), Some(h)],
        new_formatting_context: true,
        ..Default::default()
    };
    let solver = solver_for(tree.style(root_key).display);
    run_job(tree, root_key, space, solver, &key_to_view)
}

/// Fit-content height of `target` inside `root` for a definite `width`.
#[cfg(test)]
pub(crate) fn fit_content_height(
    dom: &WebDom,
    root: ViewId,
    target: ViewId,
    width: f32,
) -> Option<f32> {
    let mut tree = SimpleTree::default();
    let mut key_to_view = HashMap::new();
    let mut view_to_key = HashMap::new();
    let root_key = build_tree(
        dom,
        root,
        None,
        &mut tree,
        &mut key_to_view,
        &mut view_to_key,
    )?;
    let w = LayoutUnit::from_raw((width * 64.0).round() as i32);
    let space = ConstraintSpace {
        available: [Available::Definite(w), Available::MaxContent],
        fixed: [Some((w, Definite(true))), None],
        percent_basis: [Some(w), None],
        new_formatting_context: true,
        ..Default::default()
    };
    let solver = solver_for(tree.style(root_key).display);
    let frames = run_job(tree, root_key, space, solver, &key_to_view).ok()?;
    frames.get(&target).map(|f| f.height)
}
