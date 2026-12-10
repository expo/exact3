//! Leaf layout, aspect-ratio resolution, and measured/replaced solver frames.
use super::geometry::{MaybeResolve, Rect, ResolveOrZero, Size};
use super::lower::{el_to_avail, from_unit, unit};
use super::style::{
    AlignItemsKeyword, AvailableSpace, BoxSizing, Direction, Display, Overflow, Position, Style,
};
use super::tree::{
    Baselines, LayoutInput, LayoutOutput, NodeId, RequestedAxis, RunMode, SizingMode,
};
use exact_layout as el;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub(super) fn clamp_f32(x: f32, mn: Option<f32>, mx: Option<f32>) -> f32 {
    let x = mx.map_or(x, |m| x.min(m));
    mn.map_or(x, |m| x.max(m))
}

pub(super) fn is_scroll_overflow(o: Overflow) -> bool {
    matches!(o, Overflow::Hidden | Overflow::Scroll)
}

#[derive(Clone, Copy)]
struct LeafRatio {
    ratio: f32,
    inset_w: f32,
    inset_h: f32,
}

impl LeafRatio {
    fn of(style: &Style, pb_w: f32, pb_h: f32) -> Option<Self> {
        let ratio = style.aspect_ratio.filter(|r| r.is_finite() && *r > 0.0)?;
        let (inset_w, inset_h) =
            if style.box_sizing == BoxSizing::ContentBox || style.aspect_ratio_content_box {
                (pb_w, pb_h)
            } else {
                (0.0, 0.0)
            };
        Some(Self {
            ratio,
            inset_w,
            inset_h,
        })
    }

    fn height(self, width: f32) -> f32 {
        (width - self.inset_w).max(0.0) / self.ratio + self.inset_h
    }

    fn width(self, height: f32) -> f32 {
        (height - self.inset_h).max(0.0) * self.ratio + self.inset_w
    }

    fn resolve(
        self,
        given: Size<Option<f32>>,
        min: Size<Option<f32>>,
        max: Size<Option<f32>>,
        floor_height: bool,
    ) -> (Size<Option<f32>>, Size<Option<f32>>, Size<Option<f32>>) {
        let (mut min_out, mut max_out) = (min, max);
        if given.width.is_none() {
            if let Some(h) = min.height {
                min_out.width = Some(min.width.unwrap_or(0.0).max(self.width(h)));
            }
            if let Some(h) = max.height {
                max_out.width = Some(max.width.map_or(self.width(h), |w| w.min(self.width(h))));
            }
        }
        if given.height.is_none() {
            if let Some(w) = min.width {
                min_out.height = Some(min.height.unwrap_or(0.0).max(self.height(w)));
            }
            if let Some(w) = max.width.filter(|_| !floor_height) {
                max_out.height = Some(max.height.map_or(self.height(w), |h| h.min(self.height(w))));
            }
        }
        let mut size = given;
        match (given.width, given.height) {
            (Some(w), None) => {
                let derived = self.height(clamp_f32(w, min_out.width, max_out.width));
                if floor_height {
                    let floor = max_out.height.map_or(derived, |m| derived.min(m));
                    min_out.height = Some(min_out.height.unwrap_or(0.0).max(floor));
                } else {
                    size.height = Some(derived);
                }
            }
            (None, Some(h)) => {
                size.width = Some(self.width(clamp_f32(h, min_out.height, max_out.height)));
            }
            _ => {}
        }
        (size, min_out, max_out)
    }
}

fn leaf_floors_height(style: &Style, min_height: Option<f32>) -> bool {
    !style.item_is_replaced
        && min_height.is_none()
        && !is_scroll_overflow(style.overflow.x)
        && !is_scroll_overflow(style.overflow.y)
}

fn replaced_constraints(
    size: Size<f32>,
    min: Size<Option<f32>>,
    max: Size<Option<f32>>,
    ratio: LeafRatio,
) -> Size<f32> {
    let w = (size.width - ratio.inset_w).max(0.0);
    let h = (size.height - ratio.inset_h).max(0.0);
    if w <= 0.0 || h <= 0.0 {
        let (_, transferred_min, _) = ratio.resolve(Size::NONE, min, max, false);
        let tw = transferred_min
            .width
            .map(|v| max.width.map_or(v, |m| v.min(m)));
        let th = transferred_min
            .height
            .map(|v| max.height.map_or(v, |m| v.min(m)));
        return Size {
            width: clamp_f32(
                tw.map_or(size.width, |v| size.width.max(v)),
                min.width,
                max.width,
            ),
            height: clamp_f32(
                th.map_or(size.height, |v| size.height.max(v)),
                min.height,
                max.height,
            ),
        };
    }
    let min_w = min.width.map_or(0.0, |v| (v - ratio.inset_w).max(0.0));
    let min_h = min.height.map_or(0.0, |v| (v - ratio.inset_h).max(0.0));
    let max_w = max
        .width
        .map_or(f32::INFINITY, |v| (v - ratio.inset_w).max(0.0))
        .max(min_w);
    let max_h = max
        .height
        .map_or(f32::INFINITY, |v| (v - ratio.inset_h).max(0.0))
        .max(min_h);
    let (rw, rh) = match (w > max_w, w < min_w, h > max_h, h < min_h) {
        (false, false, false, false) => (w, h),
        (true, _, true, _) => {
            if max_w / w <= max_h / h {
                (max_w, min_h.max(max_w * h / w))
            } else {
                (min_w.max(max_h * w / h), max_h)
            }
        }
        (_, true, _, true) => {
            if min_w / w <= min_h / h {
                (max_w.min(min_h * w / h), min_h)
            } else {
                (min_w, max_h.min(min_w * h / w))
            }
        }
        (_, true, true, _) => (min_w, max_h),
        (true, _, _, true) => (max_w, min_h),
        (true, _, _, _) => (max_w, (max_w * h / w).max(min_h)),
        (_, true, _, _) => (min_w, (min_w * h / w).min(max_h)),
        (_, _, true, _) => ((max_h * w / h).max(min_w), max_h),
        (_, _, _, true) => ((min_h * w / h).min(max_w), min_h),
    };
    Size {
        width: rw + ratio.inset_w,
        height: rh + ratio.inset_h,
    }
}

/// Compute a leaf box's layout given its style and a content measurement closure.
pub fn compute_leaf_layout(
    inputs: LayoutInput,
    style: &Style,
    calc_resolver: impl Fn(*const (), f32) -> f32,
    measure_function: impl FnOnce(Size<Option<f32>>, Size<AvailableSpace>) -> Size<f32>,
) -> LayoutOutput {
    let LayoutInput {
        known_dimensions,
        parent_size,
        available_space,
        sizing_mode,
        run_mode,
        ..
    } = inputs;

    if run_mode == RunMode::PerformHiddenLayout || style.display == Display::None {
        return LayoutOutput::default();
    }

    let padding = style
        .padding
        .resolve_or_zero(parent_size.width, &calc_resolver);
    let border = style
        .border
        .resolve_or_zero(parent_size.width, &calc_resolver);
    let pb = padding + border;
    let pb_w = pb.horizontal_axis_sum();
    let pb_h = pb.vertical_axis_sum();
    let adj_w = if style.box_sizing == BoxSizing::ContentBox {
        pb_w
    } else {
        0.0
    };
    let adj_h = if style.box_sizing == BoxSizing::ContentBox {
        pb_h
    } else {
        0.0
    };

    let ratio = LeafRatio::of(style, pb_w, pb_h);
    let ratio_content_width = sizing_mode == SizingMode::ContentSize
        && inputs.axis == RequestedAxis::Horizontal
        && ratio.is_some()
        && !style.item_is_replaced
        && known_dimensions.width.is_none()
        && (known_dimensions.height.is_none()
            || available_space.width == AvailableSpace::MinContent);

    let (given, raw_min, raw_max) = match sizing_mode {
        SizingMode::ContentSize if ratio_content_width => (
            known_dimensions,
            Size {
                width: None,
                height: style
                    .min_size
                    .height
                    .maybe_resolve(parent_size.height, &calc_resolver)
                    .map(|v| v + adj_h),
            },
            Size {
                width: None,
                height: style
                    .max_size
                    .height
                    .maybe_resolve(parent_size.height, &calc_resolver)
                    .map(|v| v + adj_h),
            },
        ),
        SizingMode::ContentSize => (known_dimensions, Size::NONE, Size::NONE),
        SizingMode::InherentSize => {
            let sw = style
                .size
                .width
                .maybe_resolve(parent_size.width, &calc_resolver)
                .map(|v| v + adj_w);
            let sh = style
                .size
                .height
                .maybe_resolve(parent_size.height, &calc_resolver)
                .map(|v| v + adj_h);
            let mnw = style
                .min_size
                .width
                .maybe_resolve(parent_size.width, &calc_resolver)
                .map(|v| v + adj_w);
            let mnh = style
                .min_size
                .height
                .maybe_resolve(parent_size.height, &calc_resolver)
                .map(|v| v + adj_h);
            let mxw = style
                .max_size
                .width
                .maybe_resolve(parent_size.width, &calc_resolver)
                .map(|v| v + adj_w);
            let mxh = style
                .max_size
                .height
                .maybe_resolve(parent_size.height, &calc_resolver)
                .map(|v| v + adj_h);
            (
                Size {
                    width: known_dimensions.width.or(sw),
                    height: known_dimensions.height.or(sh),
                },
                Size {
                    width: mnw,
                    height: mnh,
                },
                Size {
                    width: mxw,
                    height: mxh,
                },
            )
        }
    };

    let floor_height = leaf_floors_height(style, raw_min.height);
    let floor_width = !style.item_is_replaced
        && raw_min.width.is_none()
        && !is_scroll_overflow(style.overflow.x)
        && !is_scroll_overflow(style.overflow.y);
    let (node_size, node_min, node_max) = match ratio {
        Some(r) if ratio_content_width => {
            let authored_max_w = raw_max.width;
            let (mut sz, mut mn, mut mx) = r.resolve(given, raw_min, raw_max, floor_height);
            if given.height.is_some() {
                mx.width = authored_max_w;
            }
            if floor_width {
                if let Some(w) = sz.width.take() {
                    let floor = mx.width.map_or(w, |m| w.min(m));
                    mn.width = Some(mn.width.unwrap_or(0.0).max(floor));
                }
            }
            (sz, mn, mx)
        }
        Some(r) => {
            let authored_max_w = raw_max.width;
            let (mut sz, mut mn, mut mx) = r.resolve(given, raw_min, raw_max, floor_height);
            // CSS Sizing 4 §5.2: a non-replaced leaf with auto width, definite height,
            // and aspect-ratio wraps at the ratio width while still expanding for wider
            // unbreakable content unless capped by authored `max-width` or `overflow`.
            if floor_width && given.width.is_none() && given.height.is_some() {
                mx.width = authored_max_w;
                if let Some(w) = sz.width {
                    let floor = mx.width.map_or(w, |m| w.min(m));
                    mn.width = Some(mn.width.unwrap_or(0.0).max(floor));
                    if matches!(
                        available_space.width,
                        AvailableSpace::MinContent | AvailableSpace::MaxContent
                    ) {
                        sz.width = None;
                    }
                }
            }
            (sz, mn, mx)
        }
        None => (given, raw_min, raw_max),
    };

    let sb_w = if style.overflow.y == Overflow::Scroll {
        style.scrollbar_width
    } else {
        0.0
    };
    let sb_h = if style.overflow.x == Overflow::Scroll {
        style.scrollbar_width
    } else {
        0.0
    };
    let inset_w = pb_w + sb_w;
    let inset_h = pb_h + sb_h;

    if run_mode == RunMode::ComputeSize {
        if let (Some(w), Some(h)) = (node_size.width, node_size.height) {
            return LayoutOutput {
                size: Size {
                    width: clamp_f32(w, node_min.width, node_max.width).max(pb_w),
                    height: clamp_f32(h, node_min.height, node_max.height).max(pb_h),
                },
                content_size: Size::ZERO,
                scrollable_overflow_rect: Rect::ZERO,
                baselines: Baselines::NONE,
            };
        }
    }

    let avail_content = Size {
        width: match known_dimensions.width.or(node_size.width) {
            Some(w) => {
                AvailableSpace::Definite(clamp_f32(w, node_min.width, node_max.width) - inset_w)
            }
            None => match available_space.width {
                AvailableSpace::Definite(w) => {
                    AvailableSpace::Definite(clamp_f32(w, node_min.width, node_max.width) - inset_w)
                }
                other => other,
            },
        },
        height: match known_dimensions.height.or(node_size.height) {
            Some(h) => {
                AvailableSpace::Definite(clamp_f32(h, node_min.height, node_max.height) - inset_h)
            }
            None => match available_space.height {
                AvailableSpace::Definite(h) => AvailableSpace::Definite(
                    clamp_f32(h, node_min.height, node_max.height) - inset_h,
                ),
                other => other,
            },
        },
    };

    // ComputeSize passes border-box `known_dimensions`; PerformLayout passes `Size::NONE`.
    let measured = measure_function(
        match run_mode {
            RunMode::ComputeSize => known_dimensions,
            RunMode::PerformLayout => Size::NONE,
            RunMode::PerformHiddenLayout => unreachable!(),
        },
        avail_content,
    );

    let ratio_auto_width_can_grow = ratio.is_some()
        && floor_width
        && given.width.is_none()
        && given.height.is_some()
        && node_size.width.is_some();
    let clamped = Size {
        width: clamp_f32(
            if ratio_auto_width_can_grow {
                let target = node_size.width.unwrap();
                target.max(measured.width + inset_w)
            } else {
                known_dimensions
                    .width
                    .or(node_size.width)
                    .unwrap_or(measured.width + inset_w)
            },
            node_min.width,
            node_max.width,
        ),
        height: clamp_f32(
            known_dimensions
                .height
                .or(node_size.height)
                .unwrap_or(measured.height + inset_h),
            node_min.height,
            node_max.height,
        ),
    };

    let size = match ratio {
        Some(r) if node_size.width.is_none() && node_size.height.is_none() => {
            if style.item_is_replaced {
                replaced_constraints(
                    Size {
                        width: measured.width + inset_w,
                        height: measured.height + inset_h,
                    },
                    raw_min,
                    raw_max,
                    r,
                )
            } else {
                let derived = r.height(clamped.width);
                let height = if floor_height {
                    clamped
                        .height
                        .max(node_max.height.map_or(derived, |m| derived.min(m)))
                } else {
                    derived
                };
                Size {
                    width: clamped.width,
                    height: clamp_f32(height, node_min.height, node_max.height),
                }
            }
        }
        _ => clamped,
    };
    let final_w = size.width.max(pb_w);
    let final_h = size.height.max(pb_h);

    let is_scroll = is_scroll_overflow(style.overflow.x) || is_scroll_overflow(style.overflow.y);
    let is_rtl = style.direction == Direction::Rtl;
    let start_pad = if is_rtl { padding.right } else { padding.left };
    let end_pad = if is_rtl { padding.left } else { padding.right };
    let scrollable_overflow_rect = if style.item_is_replaced {
        Rect {
            left: 0.0,
            top: 0.0,
            right: (final_w - border.horizontal_axis_sum()).max(0.0),
            bottom: (final_h - border.vertical_axis_sum()).max(0.0),
        }
    } else {
        Rect {
            left: 0.0,
            right: start_pad + measured.width + if is_scroll { end_pad } else { 0.0 },
            top: 0.0,
            bottom: padding.top + measured.height + if is_scroll { padding.bottom } else { 0.0 },
        }
    };

    LayoutOutput {
        size: Size {
            width: final_w,
            height: final_h,
        },
        content_size: Size {
            width: measured.width + padding.horizontal_axis_sum(),
            height: measured.height + padding.vertical_axis_sum(),
        },
        scrollable_overflow_rect,
        baselines: Baselines::NONE,
    }
}

/// Request from a measured-leaf `SolverFrame` to the synchronous driver loop.
#[derive(Clone, Debug)]
pub(super) struct LeafDemand {
    pub(super) node_id: NodeId,
    pub(super) input: LayoutInput,
}

/// Shared communication channel between `MeasuredLeafFrame` (running inside
/// `exact_layout::LayoutJob`) and `Tree::run_exact_layout`.
#[derive(Default)]
pub(super) struct LeafBridge {
    pub(super) seq: Cell<u64>,
    pub(super) pending: RefCell<HashMap<u64, LeafDemand>>,
    pub(super) answers: RefCell<HashMap<u64, LayoutOutput>>,
}

pub(super) enum LeafStage {
    Start,
    WaitingLayout(u64),
    WaitingIntrinsic(u64, u64),
}

/// Solver frame for kernel measured leaves (`Text`, `TextInput`, `Image`, `Control`,
/// `AlertPrefix`). Bridges any `QuestionKind` synchronously to `measure_function`
/// via `FrameStep::Shape` + `Poll::NeedsShaping`.
pub(super) struct MeasuredLeafFrame {
    pub(super) node_id: NodeId,
    pub(super) kind: el::QuestionKind,
    pub(super) style: Rc<Style>,
    pub(super) parent_is_block: bool,
    pub(super) parent_is_grid: bool,
    pub(super) parent_is_flex_row: bool,
    pub(super) calc_resolver: fn(*const (), f32) -> f32,
    pub(super) bridge: Rc<LeafBridge>,
    pub(super) stage: LeafStage,
}

fn shape_input_for(seq: u64) -> el::ShapeInput {
    el::ShapeInput {
        paragraph: el::ShapeParagraph::from(""),
        target: 0..0,
        context: 0..0,
        font: el::FontId(0),
        features: el::FeatureSetId(0),
        level: el::BidiLevel(0),
        script: el::Script(0),
        lang: el::Lang(0),
        metric_revision: seq,
    }
}

impl el::SolverFrame for MeasuredLeafFrame {
    fn step(&mut self, ctx: &mut el::StepContext<'_>, _budget: &mut el::Budget) -> el::FrameStep {
        match self.stage {
            LeafStage::Start => match &self.kind {
                el::QuestionKind::Layout(space) | el::QuestionKind::Measure(space) => {
                    let is_measure = matches!(self.kind, el::QuestionKind::Measure(_));
                    // For an auto-height leaf stretched by flex/grid, leave
                    // `known.height` unset during measurement so height proof is
                    // recorded, then apply the stretched height to the fragment.
                    let stretched_h = if self.style.size.height.is_auto() {
                        space.fixed[1].map(|(u, _)| from_unit(u))
                    } else {
                        None
                    };
                    let known = Size {
                        width: space.fixed[0].map(|(u, _)| from_unit(u)),
                        height: if stretched_h.is_some() {
                            None
                        } else {
                            space.fixed[1].and_then(|(u, d)| d.0.then(|| from_unit(u)))
                        },
                    };
                    let parent_size = Size {
                        width: space.percent_basis[0].map(from_unit),
                        height: space.percent_basis[1].map(from_unit),
                    };
                    let available_space = Size {
                        width: el_to_avail(space.available[0]),
                        height: el_to_avail(space.available[1]),
                    };
                    let height_gives_width = self.style.aspect_ratio.is_some()
                        && (known.height.is_some()
                            || self
                                .style
                                .size
                                .height
                                .maybe_resolve(parent_size.height, self.calc_resolver)
                                .is_some());
                    let abs_shrunk_width = self.style.position == Position::Absolute
                        && !self.style.item_is_replaced
                        && !height_gives_width
                        && self.style.size.width.is_auto()
                        && matches!(available_space.width, AvailableSpace::Definite(_));
                    let grid_stretch_width = self.parent_is_grid
                        && self.style.position != Position::Absolute
                        && !self.style.item_is_replaced
                        && self.style.size.width.is_auto()
                        && !height_gives_width
                        && matches!(
                            self.style.justify_self.map(|a| a.keyword),
                            None | Some(AlignItemsKeyword::Stretch)
                        );
                    let block_fill_width = if known.width.is_none()
                        && (abs_shrunk_width
                            || grid_stretch_width
                            || (self.parent_is_block
                                && self.style.display == Display::Block
                                && !self.style.item_is_replaced
                                && !self.style.item_is_table
                                && self.style.size.width.is_auto()
                                && !height_gives_width
                                && self.style.position != Position::Absolute))
                    {
                        if let AvailableSpace::Definite(w) = available_space.width {
                            let pad = self
                                .style
                                .padding
                                .resolve_or_zero(parent_size.width, self.calc_resolver);
                            let brd = self
                                .style
                                .border
                                .resolve_or_zero(parent_size.width, self.calc_resolver);
                            let pb_w = (pad + brd).horizontal_axis_sum();
                            let adj_w = if self.style.box_sizing == BoxSizing::ContentBox {
                                pb_w
                            } else {
                                0.0
                            };
                            let max_w = self
                                .style
                                .max_size
                                .width
                                .maybe_resolve(parent_size.width, self.calc_resolver)
                                .map(|v| v + adj_w);
                            let min_w = self
                                .style
                                .min_size
                                .width
                                .maybe_resolve(parent_size.width, self.calc_resolver)
                                .map(|v| v + adj_w);
                            let w = max_w.map_or(w, |m| w.min(m));
                            let w = min_w.map_or(w, |m| w.max(m));
                            Some(w.max(pb_w))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let known = Size {
                        width: known.width.or(block_fill_width),
                        height: known.height,
                    };
                    let sizing_mode = if (space.ignore_own_size[0] && space.ignore_own_size[1])
                        || (is_measure
                            && (space.ignore_own_size[0]
                                || space.ignore_own_size[1]
                                || space.ignore_own_bounds[0]
                                || space.ignore_own_bounds[1]))
                    {
                        SizingMode::ContentSize
                    } else {
                        SizingMode::InherentSize
                    };
                    let input = LayoutInput {
                        run_mode: if is_measure {
                            RunMode::ComputeSize
                        } else {
                            RunMode::PerformLayout
                        },
                        sizing_mode,
                        axis: RequestedAxis::Both,
                        known_dimensions: known,
                        parent_size,
                        available_space,
                    };
                    let seq = self.bridge.seq.get() + 1;
                    self.bridge.seq.set(seq);
                    self.bridge.pending.borrow_mut().insert(
                        seq,
                        LeafDemand {
                            node_id: self.node_id,
                            input,
                        },
                    );
                    self.stage = LeafStage::WaitingLayout(seq);
                    el::FrameStep::Shape(vec![(ctx.node, shape_input_for(seq))])
                }
                el::QuestionKind::Intrinsic(intr) => {
                    let parent_size = Size {
                        width: intr.percent_basis[0].map(from_unit),
                        height: intr.percent_basis[1].map(from_unit),
                    };
                    let known = Size {
                        width: None,
                        height: intr.definite_block.map(from_unit),
                    };
                    let min_sizing_mode = if intr.ignore_preferred_inline_size
                        || intr.ignore_inline_bounds
                        || (self.parent_is_flex_row
                            && self.style.item_is_replaced
                            && self.style.aspect_ratio.is_none())
                    {
                        SizingMode::ContentSize
                    } else {
                        SizingMode::InherentSize
                    };
                    let max_sizing_mode =
                        if intr.ignore_preferred_inline_size || intr.ignore_inline_bounds {
                            SizingMode::ContentSize
                        } else {
                            SizingMode::InherentSize
                        };
                    let s1 = self.bridge.seq.get() + 1;
                    let s2 = s1 + 1;
                    self.bridge.seq.set(s2);
                    {
                        let mut pending = self.bridge.pending.borrow_mut();
                        pending.insert(
                            s1,
                            LeafDemand {
                                node_id: self.node_id,
                                input: LayoutInput {
                                    run_mode: RunMode::ComputeSize,
                                    sizing_mode: min_sizing_mode,
                                    axis: RequestedAxis::Horizontal,
                                    known_dimensions: known,
                                    parent_size,
                                    available_space: Size {
                                        width: AvailableSpace::MinContent,
                                        height: intr
                                            .definite_block
                                            .map_or(AvailableSpace::MaxContent, |u| {
                                                AvailableSpace::Definite(from_unit(u))
                                            }),
                                    },
                                },
                            },
                        );
                        pending.insert(
                            s2,
                            LeafDemand {
                                node_id: self.node_id,
                                input: LayoutInput {
                                    run_mode: RunMode::ComputeSize,
                                    sizing_mode: max_sizing_mode,
                                    axis: RequestedAxis::Horizontal,
                                    known_dimensions: known,
                                    parent_size,
                                    available_space: Size {
                                        width: AvailableSpace::MaxContent,
                                        height: intr
                                            .definite_block
                                            .map_or(AvailableSpace::MaxContent, |u| {
                                                AvailableSpace::Definite(from_unit(u))
                                            }),
                                    },
                                },
                            },
                        );
                    }
                    self.stage = LeafStage::WaitingIntrinsic(s1, s2);
                    el::FrameStep::Shape(vec![
                        (ctx.node, shape_input_for(s1)),
                        (ctx.node, shape_input_for(s2)),
                    ])
                }
            },
            LeafStage::WaitingLayout(seq) => {
                let output = self
                    .bridge
                    .answers
                    .borrow_mut()
                    .remove(&seq)
                    .unwrap_or_default();
                let space = match &self.kind {
                    el::QuestionKind::Layout(s) | el::QuestionKind::Measure(s) => s,
                    _ => unreachable!(),
                };
                let parent_w = space.percent_basis[0].map(from_unit);
                let pad = self
                    .style
                    .padding
                    .resolve_or_zero(parent_w, self.calc_resolver);
                let brd = self
                    .style
                    .border
                    .resolve_or_zero(parent_w, self.calc_resolver);
                let final_h = if self.style.size.height.is_auto() {
                    space.fixed[1].map_or(output.size.height, |(u, _)| from_unit(u))
                } else {
                    output.size.height
                };
                let width = unit(output.size.width.max(0.0));
                let height = unit(final_h.max(0.0));
                let ov_w = unit(output.scrollable_overflow_rect.right.max(0.0));
                let ov_h = unit(output.scrollable_overflow_rect.bottom.max(0.0));
                let bl = output.baselines.first_baselines.y.map(unit);
                let proof = if space.fixed[1].is_some_and(|(_, d)| d.0) {
                    el::HeightProof::Definite
                } else {
                    el::HeightProof::Measured
                };
                let frag = el::Fragment {
                    node: ctx.node,
                    key: ctx.key.unwrap(),
                    size: el::LayoutSize { width, height },
                    overflow: el::LayoutRect {
                        x: el::LayoutUnit::ZERO,
                        y: el::LayoutUnit::ZERO,
                        width: ov_w,
                        height: ov_h,
                    },
                    padding: el::LayoutSides {
                        top: unit(pad.top.max(0.0)),
                        right: unit(pad.right.max(0.0)),
                        bottom: unit(pad.bottom.max(0.0)),
                        left: unit(pad.left.max(0.0)),
                    },
                    border: el::LayoutSides {
                        top: unit(brd.top.max(0.0)),
                        right: unit(brd.right.max(0.0)),
                        bottom: unit(brd.bottom.max(0.0)),
                        left: unit(brd.left.max(0.0)),
                    },
                    baselines: el::Baselines {
                        first: bl,
                        last: bl,
                    },
                    proof,
                    ..Default::default()
                };
                el::FrameStep::Finish(el::FrameAnswer::Layout(ctx.arena.insert(frag)))
            }
            LeafStage::WaitingIntrinsic(s1, s2) => {
                let mut answers = self.bridge.answers.borrow_mut();
                let o1 = answers.remove(&s1).unwrap_or_default();
                let o2 = answers.remove(&s2).unwrap_or_default();
                let intr = match &self.kind {
                    el::QuestionKind::Intrinsic(i) => i,
                    _ => unreachable!(),
                };
                let min_f32 = if self.style.item_is_replaced
                    && intr.percent_basis[0].is_none()
                    && ((!intr.ignore_preferred_inline_size
                        && self.style.size.width.into_raw().uses_percentage())
                        || (!intr.ignore_inline_bounds
                            && self.style.max_size.width.into_raw().uses_percentage()))
                {
                    let pad = self.style.padding.resolve_or_zero(None, self.calc_resolver);
                    let brd = self.style.border.resolve_or_zero(None, self.calc_resolver);
                    let pb_w = (pad + brd).horizontal_axis_sum();
                    let min_w = if !intr.ignore_inline_bounds {
                        self.style
                            .min_size
                            .width
                            .maybe_resolve(Some(0.0), self.calc_resolver)
                            .map(|v| {
                                if self.style.box_sizing == BoxSizing::ContentBox {
                                    v + pb_w
                                } else {
                                    v
                                }
                            })
                            .unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    min_w.max(pb_w)
                } else {
                    o1.size.width
                };
                // Round text/intrinsic leaf widths up to the next 1/64 px so a container
                // sized to max-content never feeds back a slightly narrower definite width.
                let ceil_unit = |v: f32| {
                    let u = unit(v.max(0.0));
                    if from_unit(u) < v {
                        el::LayoutUnit::from_raw(u.raw().saturating_add(1))
                    } else {
                        u
                    }
                };
                let min_w = if self.style.item_is_replaced {
                    unit(min_f32.max(0.0))
                } else {
                    ceil_unit(min_f32)
                };
                let max_w = if self.style.item_is_replaced {
                    unit(o2.size.width.max(min_f32).max(0.0))
                } else {
                    ceil_unit(o2.size.width.max(min_f32))
                };
                el::FrameStep::Finish(el::FrameAnswer::Intrinsic(el::MinMaxSizes {
                    min_content: min_w,
                    max_content: max_w,
                }))
            }
        }
    }
}

/// Replaced container (e.g. a `<canvas>` with children): sized as a measured leaf
/// first, then lays out its children inside that fixed box without letting children
/// resize the container.
pub(super) struct ReplacedContainerFrame {
    pub(super) leaf: MeasuredLeafFrame,
    pub(super) kind: el::QuestionKind,
    pub(super) inner_factory: el::SolverFactory,
    pub(super) inner: Option<Box<dyn el::SolverFrame>>,
    pub(super) leaf_size: Option<(el::LayoutUnit, el::LayoutUnit)>,
}

impl el::SolverFrame for ReplacedContainerFrame {
    fn step(&mut self, ctx: &mut el::StepContext<'_>, budget: &mut el::Budget) -> el::FrameStep {
        if let Some(inner) = self.inner.as_mut() {
            let step = inner.step(ctx, budget);
            if let el::FrameStep::Finish(el::FrameAnswer::Layout(frag_id)) = step {
                if let Some((lw, lh)) = self.leaf_size {
                    let mut frag = (*ctx.arena.get(frag_id)).clone();
                    frag.size.width = lw;
                    frag.size.height = lh;
                    let new_id = ctx.arena.insert(frag);
                    ctx.arena.release(frag_id);
                    return el::FrameStep::Finish(el::FrameAnswer::Layout(new_id));
                }
            }
            return step;
        }
        let step = self.leaf.step(ctx, budget);
        match step {
            el::FrameStep::Finish(el::FrameAnswer::Layout(leaf_frag_id))
                if matches!(self.kind, el::QuestionKind::Layout(_)) =>
            {
                let size = ctx.arena.get(leaf_frag_id).size;
                ctx.arena.release(leaf_frag_id);
                self.leaf_size = Some((size.width, size.height));
                let mut child_space = match &self.kind {
                    el::QuestionKind::Layout(s) => s.clone(),
                    _ => unreachable!(),
                };
                child_space.fixed[0] = Some((size.width, el::Definite(true)));
                child_space.fixed[1] = Some((size.height, el::Definite(true)));
                child_space.available[0] = el::Available::Definite(size.width);
                child_space.available[1] = el::Available::Definite(size.height);
                child_space.new_formatting_context = true;
                match (self.inner_factory)(ctx.node, &el::QuestionKind::Layout(child_space)) {
                    Ok(frame) => {
                        self.inner = Some(frame);
                        el::FrameStep::Continue
                    }
                    Err(refusal) => el::FrameStep::Refuse(refusal),
                }
            }
            other => other,
        }
    }
}
