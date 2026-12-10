//! Multi-column flow and shrink-to-fit container frames.
use super::geometry::{MaybeResolve, ResolveOrZero};
use super::leaf::clamp_f32;
use super::lower::{from_unit, unit};
use super::style::{BoxSizing, Multicol, Overflow, Position, Style};
use super::tree::NodeId;
use exact_layout::{self as el, LayoutTree as _};
use exact_layout_block::positioned::{PositionedBox, PositionedStep};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

/// Wraps a multi-column block container so its children lay out at the column
/// width (CSS Multi-column Layout 1 §3.4) while the container keeps its own
/// outer width, resolved `used_height` from `kernel/src/fragment.rs`, and
/// `multicol_bounds` (min/max height resolved against the true parent basis).
pub(super) struct MulticolFlowFrame {
    pub(super) kind: el::QuestionKind,
    pub(super) block: el::SolverFactory,
    pub(super) multicol: Multicol,
    pub(super) style: Rc<Style>,
    pub(super) calc_resolver: fn(*const (), f32) -> f32,
    pub(super) inner: Option<Box<dyn el::SolverFrame>>,
    pub(super) outer_w: Option<f32>,
    pub(super) outer_h_override: Option<f32>,
    pub(super) bounds_sink: Rc<RefCell<HashMap<NodeId, (Option<f32>, Option<f32>)>>>,
    pub(super) node_id: NodeId,
    pub(super) deferred_frag: Option<el::Fragment>,
    pub(super) pending_oof: VecDeque<el::OutOfFlow>,
    pub(super) active_pos: Option<PositionedBox>,
}

impl el::SolverFrame for MulticolFlowFrame {
    fn step(&mut self, ctx: &mut el::StepContext<'_>, budget: &mut el::Budget) -> el::FrameStep {
        if self.inner.is_none() {
            match &self.kind {
                el::QuestionKind::Layout(space) | el::QuestionKind::Measure(space) => {
                    let parent_w = space.percent_basis[0].map(from_unit);
                    let parent_h = space.percent_basis[1].map(from_unit);
                    let pad = self
                        .style
                        .padding
                        .resolve_or_zero(parent_w, self.calc_resolver);
                    let brd = self
                        .style
                        .border
                        .resolve_or_zero(parent_w, self.calc_resolver);
                    let pb = pad + brd;
                    let pb_w = pb.horizontal_axis_sum();
                    let pb_h = pb.vertical_axis_sum();
                    let sb_w = if self.style.overflow.y == Overflow::Scroll {
                        self.style.scrollbar_width
                    } else {
                        0.0
                    };
                    let sb_h = if self.style.overflow.x == Overflow::Scroll {
                        self.style.scrollbar_width
                    } else {
                        0.0
                    };
                    let inset_w = pb_w + sb_w;
                    let inset_h = pb_h + sb_h;
                    let adj_w = if self.style.box_sizing == BoxSizing::ContentBox {
                        pb_w
                    } else {
                        0.0
                    };
                    let adj_h = if self.style.box_sizing == BoxSizing::ContentBox {
                        pb_h
                    } else {
                        0.0
                    };
                    let min_w = self
                        .style
                        .min_size
                        .width
                        .maybe_resolve(parent_w, self.calc_resolver)
                        .map(|v| v + adj_w);
                    let max_w = self
                        .style
                        .max_size
                        .width
                        .maybe_resolve(parent_w, self.calc_resolver)
                        .map(|v| v + adj_w);
                    let min_h = self
                        .style
                        .min_size
                        .height
                        .maybe_resolve(parent_h, self.calc_resolver)
                        .map(|v| v + adj_h);
                    let max_h = self
                        .style
                        .max_size
                        .height
                        .maybe_resolve(parent_h, self.calc_resolver)
                        .map(|v| v + adj_h)
                        .map(|mx| min_h.map_or(mx, |mn| mx.max(mn)));
                    if matches!(self.kind, el::QuestionKind::Layout(_)) {
                        self.bounds_sink
                            .borrow_mut()
                            .insert(self.node_id, (min_h, max_h));
                    }
                    let style_w = self
                        .style
                        .size
                        .width
                        .maybe_resolve(parent_w, self.calc_resolver)
                        .map(|v| v + adj_w);
                    let style_h = self
                        .style
                        .size
                        .height
                        .maybe_resolve(parent_h, self.calc_resolver)
                        .map(|v| v + adj_h);
                    let fixed_w = space.fixed[0].map(|(u, _)| from_unit(u));
                    let avail_w = match space.available[0] {
                        el::Available::Definite(u) => Some(from_unit(u)),
                        _ => None,
                    };
                    let outer_w = fixed_w
                        .or(style_w)
                        .or_else(|| {
                            (self.style.position != Position::Absolute).then_some(avail_w)?
                        })
                        .map(|w| clamp_f32(w, min_w, max_w).max(pb_w));

                    let mut flow_space = space.clone();
                    flow_space.new_formatting_context = true;
                    let mut export_oof = false;
                    if let Some(ow) = outer_w {
                        let content_w = (ow - inset_w).max(0.0);
                        let (_, col_w) = self.multicol.columns(content_w);
                        let flow_outer_w = col_w + inset_w;
                        self.outer_w = Some(ow);
                        flow_space.fixed[0] = Some((unit(flow_outer_w), el::Definite(true)));
                        flow_space.available[0] = el::Available::Definite(unit(flow_outer_w));
                        if (flow_outer_w - ow).abs() > f32::EPSILON {
                            export_oof = true;
                        }
                    }
                    if let Some(used_h) = self.multicol.used_height {
                        let fixed_h = space.fixed[1].and_then(|(u, d)| d.0.then(|| from_unit(u)));
                        if fixed_h.is_none() && style_h.is_none() {
                            let h = clamp_f32(used_h + inset_h, min_h, max_h).max(pb_h);
                            self.outer_h_override = Some(h);
                        }
                        flow_space.fixed[1] = None;
                    }
                    let flow_kind = match self.kind {
                        el::QuestionKind::Layout(_) => el::QuestionKind::Layout(flow_space),
                        el::QuestionKind::Measure(_) => el::QuestionKind::Measure(flow_space),
                        _ => unreachable!(),
                    };
                    let factory = if export_oof {
                        exact_layout_block::block_factory_with_measured_leaves_and_alignment_exporting_oof
                    } else {
                        self.block
                    };
                    match factory(ctx.node, &flow_kind) {
                        Ok(frame) => self.inner = Some(frame),
                        Err(refusal) => return el::FrameStep::Refuse(refusal),
                    }
                }
                el::QuestionKind::Intrinsic(_) => match (self.block)(ctx.node, &self.kind) {
                    Ok(frame) => self.inner = Some(frame),
                    Err(refusal) => return el::FrameStep::Refuse(refusal),
                },
            }
        }
        if self.deferred_frag.is_some() {
            return self.step_positioned(ctx);
        }
        let step = self.inner.as_mut().unwrap().step(ctx, budget);
        if let el::FrameStep::Finish(el::FrameAnswer::Layout(frag_id)) = step {
            let need_oof = !ctx.arena.get(frag_id).out_of_flow.is_empty();
            let need_patch = need_oof
                || self.outer_w.is_some()
                || self.outer_h_override.is_some()
                || self.multicol.overflow.is_some()
                || ctx.arena.get(frag_id).end_margin_strut != el::MarginStrut::default()
                || ctx.arena.get(frag_id).self_collapsing;
            if need_patch {
                let mut frag = (*ctx.arena.get(frag_id)).clone();
                if let Some(ow) = self.outer_w {
                    frag.size.width = unit(ow.max(0.0));
                }
                if let Some(oh) = self.outer_h_override {
                    frag.size.height = unit(oh.max(0.0));
                }
                if let Some(ov) = self.multicol.overflow {
                    frag.overflow = el::LayoutRect {
                        x: unit(ov.left),
                        y: unit(ov.top),
                        width: unit((ov.right - ov.left).max(0.0)),
                        height: unit((ov.bottom - ov.top).max(0.0)),
                    };
                    frag.scroll = None;
                }
                frag.end_margin_strut = el::MarginStrut::default();
                frag.self_collapsing = false;
                if need_oof {
                    let existing: Vec<el::PlacedChild> = frag.children.iter().copied().collect();
                    let mut writable =
                        el::ChildList::with_hint(existing.len() + frag.out_of_flow.len());
                    for c in existing {
                        writable.push(ctx.arena, c);
                    }
                    frag.children = writable;
                    let oofs = std::mem::take(&mut frag.out_of_flow);
                    self.pending_oof = oofs.into_vec().into();
                    self.deferred_frag = Some(frag);
                    ctx.arena.release(frag_id);
                    return self.step_positioned(ctx);
                }
                ctx.arena.release(frag_id);
                let new_id = ctx.arena.insert(frag);
                return el::FrameStep::Finish(el::FrameAnswer::Layout(new_id));
            }
        }
        step
    }
}

impl MulticolFlowFrame {
    fn step_positioned(&mut self, ctx: &mut el::StepContext<'_>) -> el::FrameStep {
        let space = match &self.kind {
            el::QuestionKind::Layout(s) | el::QuestionKind::Measure(s) => s,
            _ => unreachable!(),
        };
        if self.active_pos.is_none() {
            let Some(e) = self.pending_oof.pop_front() else {
                let frag = self.deferred_frag.take().unwrap();
                let new_id = ctx.arena.insert(frag);
                return el::FrameStep::Finish(el::FrameAnswer::Layout(new_id));
            };
            let style = ctx.tree.style(ctx.node);
            let child = ctx.tree.style(e.node);
            let contains = e.containing_block.is_some()
                || space.layout_root
                || ctx.tree.parent(ctx.node).is_none()
                || (style.position != el::Position::Static
                    && child.position != el::Position::Fixed);
            if !contains {
                let frag = self.deferred_frag.as_mut().unwrap();
                let mut exported = std::mem::take(&mut frag.out_of_flow).into_vec();
                exported.push(e);
                frag.out_of_flow = exported.into();
                return el::FrameStep::Continue;
            }
            let b = style.padding_edge_inset();
            let cl = style.absolute_clearance;
            let size = self.deferred_frag.as_ref().unwrap().size;
            let z = el::LayoutUnit::ZERO;
            let cb = el::PositioningContainer {
                padding_box: el::LayoutRect {
                    x: b.left + cl.left,
                    y: b.top + cl.top,
                    width: (size.width - b.left - b.right - cl.left - cl.right).max(z),
                    height: (size.height - b.top - b.bottom - cl.top - cl.bottom).max(z),
                },
                writing: style.writing,
            };
            let eff_cl = if e.containing_block.is_some() {
                el::LayoutSides::default()
            } else {
                cl
            };
            let solver = exact_layout_block::solver(child);
            match PositionedBox::new_with_clearance(e, solver, cb, eff_cl, space.env, ctx.tree) {
                Ok(pos) => self.active_pos = Some(pos),
                Err(err) => return err.into(),
            }
        }
        match self.active_pos.as_mut().unwrap().step(ctx) {
            PositionedStep::Ask(q) => el::FrameStep::Ask(q),
            PositionedStep::Place(id, offset) => {
                self.active_pos = None;
                let placed = el::PlacedChild {
                    fragment: id,
                    offset,
                };
                let frag = self.deferred_frag.as_mut().unwrap();
                frag.children.extend([(ctx.arena, placed)]);
                let has_oof = ctx.arena.with(id, |f| !f.out_of_flow.is_empty());
                if has_oof {
                    let f = ctx.arena.get(id);
                    for oof in f.out_of_flow.iter() {
                        self.pending_oof
                            .push_back(oof.forwarded(offset, &f, ctx.tree));
                    }
                }
                el::FrameStep::Continue
            }
        }
    }
}

/// Shrink-to-fit wrapper for `item_is_table` containers in block parents
/// (HTML tables and native button containers).
pub(super) struct TableShrinkFrame {
    pub(super) kind: el::QuestionKind,
    pub(super) grid: el::SolverFactory,
    pub(super) inner: Option<Box<dyn el::SolverFrame>>,
    pub(super) measuring: bool,
}

impl el::SolverFrame for TableShrinkFrame {
    fn step(&mut self, ctx: &mut el::StepContext<'_>, budget: &mut el::Budget) -> el::FrameStep {
        if self.inner.is_none() {
            let style = ctx.tree.style(ctx.node);
            let shrink = match &self.kind {
                el::QuestionKind::Layout(space) | el::QuestionKind::Measure(space)
                    if space.fixed[0].is_none()
                        && matches!(space.available[0], el::Available::Definite(_))
                        && style.size[0] == el::LengthValue::Auto =>
                {
                    Some(space.clone())
                }
                _ => None,
            };
            let first = if let Some(space) = shrink {
                self.measuring = true;
                el::QuestionKind::Intrinsic(el::IntrinsicInput {
                    writing: space.writing,
                    epoch: ctx.tree.epoch(ctx.node),
                    env: space.env,
                    percent_basis: space.percent_basis,
                    definite_block: space.fixed[1].filter(|v| v.1 .0).map(|v| v.0),
                    ignore_preferred_inline_size: false,
                    ignore_inline_bounds: false,
                })
            } else {
                self.kind.clone()
            };
            match (self.grid)(ctx.node, &first) {
                Ok(frame) => self.inner = Some(frame),
                Err(refusal) => return el::FrameStep::Refuse(refusal),
            }
        }
        let step = self.inner.as_mut().unwrap().step(ctx, budget);
        if self.measuring {
            if let el::FrameStep::Finish(el::FrameAnswer::Intrinsic(sizes)) = step {
                let mut final_kind = self.kind.clone();
                if let el::QuestionKind::Layout(space) | el::QuestionKind::Measure(space) =
                    &mut final_kind
                {
                    if let el::Available::Definite(offer) = space.available[0] {
                        let width = offer.max(sizes.min_content).min(sizes.max_content);
                        space.fixed[0] = Some((width, el::Definite(true)));
                    }
                }
                self.measuring = false;
                match (self.grid)(ctx.node, &final_kind) {
                    Ok(frame) => {
                        self.inner = Some(frame);
                        return el::FrameStep::Continue;
                    }
                    Err(refusal) => return el::FrameStep::Refuse(refusal),
                }
            }
        }
        step
    }
}
