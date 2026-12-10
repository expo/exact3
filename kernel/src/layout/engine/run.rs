//! Solver driver, fragment walk, and layout publication for `Tree`.
use super::frames::{MulticolFlowFrame, TableShrinkFrame};
use super::geometry::{MaybeResolve, Point, Rect, ResolveOrZero, Size};
use super::leaf::{LeafBridge, LeafStage, MeasuredLeafFrame, ReplacedContainerFrame};
use super::lower::{avail_to_el, el_to_avail, from_unit, lower_box_style, unit};
use super::overflow::{populate_overflow, FragResult};
use super::style::{
    AlignItemsKeyword, AvailableSpace, BoxSizing, Direction, Display, ExpandedDimension,
    ExpandedLengthPercentageAuto, FlexDirection, Multicol, Overflow, Position, Style,
};
use super::tree::{
    Baselines, Layout, LayoutError, LayoutInput, LayoutOutput, NodeId, RequestedAxis, RunMode,
    SizingMode, Tree,
};
use exact_layout::{self as el, LayoutTree as _};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

impl<C> Tree<C> {
    pub(super) fn run_exact_layout<F>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        boundary_input: Option<LayoutInput>,
        measure_function: &mut F,
    ) -> Result<(), LayoutError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput,
    {
        let root_style = self
            .node(root)
            .ok_or(LayoutError::InvalidInputNode(root))?
            .style
            .clone();

        if root_style.display == Display::None {
            self.mark_hidden_subtree(root);
            return Ok(());
        }

        let mut simple = el::SimpleTree::default();
        let mut id_to_key: HashMap<NodeId, el::NodeKey> = HashMap::new();
        let mut key_to_id: HashMap<el::NodeKey, NodeId> = HashMap::new();
        let mut measured_leaves: HashMap<el::NodeKey, (NodeId, Rc<Style>, bool, bool, bool)> =
            HashMap::new();
        let mut replaced_containers: HashMap<el::NodeKey, (NodeId, Rc<Style>, bool, bool, bool)> =
            HashMap::new();
        let mut multicol_containers: HashMap<el::NodeKey, (NodeId, Multicol, Rc<Style>)> =
            HashMap::new();
        let mut table_keys: HashSet<el::NodeKey> = HashSet::new();
        let mut tracked_keys: HashMap<el::NodeKey, NodeId> = HashMap::new();
        let mut tracked_fixed_w: HashSet<NodeId> = HashSet::new();
        let mut tracked_fixed_h: HashSet<NodeId> = HashSet::new();
        let mut hidden_ids: Vec<NodeId> = Vec::new();
        let calc_resolver = self.calc_resolver;

        let root_margin = root_style
            .margin
            .resolve_or_zero(available_space.width.into_option(), calc_resolver);
        let root_needs_wrapper = root_style.position == Position::Absolute
            || (root_style.direction == Direction::Rtl && !root_style.size.width.is_auto())
            || root_margin.left != 0.0
            || root_margin.right != 0.0
            || root_margin.top != 0.0
            || root_margin.bottom != 0.0
            || root_style.margin.left.is_auto()
            || root_style.margin.right.is_auto()
            || root_style.margin.top.is_auto()
            || root_style.margin.bottom.is_auto();

        let wrapper_key = if root_needs_wrapper && boundary_input.is_none() {
            let mut ws = el::BoxStyle::default();
            ws.display = el::Display::Block;
            ws.position = el::Position::Relative;
            ws.overflow = [el::Overflow::Hidden; 2];
            ws.writing.direction = if root_style.position == Position::Absolute {
                el::Direction::Ltr
            } else {
                match root_style.direction {
                    Direction::Ltr => el::Direction::Ltr,
                    Direction::Rtl => el::Direction::Rtl,
                }
            };
            if let AvailableSpace::Definite(w) = available_space.width {
                ws.size[0] = el::LengthValue::Px(w);
            }
            if let AvailableSpace::Definite(h) = available_space.height {
                ws.size[1] = el::LengthValue::Px(h);
            }
            Some(simple.insert(None, ws))
        } else {
            None
        };

        let mut insert_stack: Vec<(NodeId, Option<el::NodeKey>, Option<Rc<Style>>, bool)> =
            vec![(root, wrapper_key, None, false)];
        while let Some((id, parent_key, parent_style, ancestor_hidden)) = insert_stack.pop() {
            let Some(data) = self.node(id) else {
                continue;
            };
            let style = data.style.clone();
            let is_hidden = ancestor_hidden || style.display == Display::None;
            if is_hidden {
                hidden_ids.push(id);
            }
            let children = data.children.clone();
            let is_leaf = children.is_empty() && data.context.is_some();

            let mut box_style = lower_box_style(
                &style,
                parent_style.as_deref(),
                &mut simple.calc,
                calc_resolver,
            );
            if id == root && wrapper_key.is_some() && box_style.display == el::Display::Block {
                if box_style.overflow == [el::Overflow::Visible; 2] {
                    box_style.overflow = [el::Overflow::Hidden; 2];
                }
            }
            if id == root && boundary_input.is_some() {
                box_style.margin = [el::LengthValue::Px(0.0); 4];
            }
            let is_replaced_container =
                !children.is_empty() && style.item_is_replaced && data.context.is_some();
            if (is_leaf || is_replaced_container || data.track_input) && !is_hidden {
                box_style.resolved_deps.percentage = [1, 1];
            }
            let is_shrink_in_block = style.item_is_table
                && style.size.width.is_auto()
                && style.position != Position::Absolute
                && parent_style
                    .as_deref()
                    .is_some_and(|p| p.display == Display::Block);

            let key = simple.insert(parent_key, box_style);
            id_to_key.insert(id, key);
            key_to_id.insert(key, id);

            if data.track_input && !is_hidden {
                tracked_keys.insert(key, id);
                if matches!(
                    style.size.width.expand(),
                    ExpandedDimension::Length(v) if v.is_finite() && v >= 0.0
                ) && matches!(
                    style.min_size.width.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                ) && matches!(
                    style.max_size.width.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                ) {
                    tracked_fixed_w.insert(id);
                }
                if matches!(
                    style.size.height.expand(),
                    ExpandedDimension::Length(v) if v.is_finite() && v >= 0.0
                ) && matches!(
                    style.min_size.height.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                ) && matches!(
                    style.max_size.height.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                ) {
                    tracked_fixed_h.insert(id);
                }
            }
            if is_shrink_in_block && !is_leaf && !is_hidden {
                table_keys.insert(key);
            }
            if (is_leaf || is_replaced_container) && !is_hidden {
                let parent_is_block = parent_style
                    .as_deref()
                    .map_or(true, |p| p.display == Display::Block);
                let parent_is_grid = parent_style.as_deref().is_some_and(|p| {
                    p.display == Display::Grid
                        && matches!(
                            p.justify_items.map(|a| a.keyword),
                            None | Some(AlignItemsKeyword::Stretch)
                        )
                });
                let parent_is_flex_row = parent_style.as_deref().is_some_and(|p| {
                    p.display == Display::Flex
                        && matches!(
                            p.flex_direction,
                            FlexDirection::Row | FlexDirection::RowReverse
                        )
                });
                let entry = (
                    id,
                    style.clone(),
                    parent_is_block,
                    parent_is_grid,
                    parent_is_flex_row,
                );
                if is_leaf {
                    measured_leaves.insert(key, entry);
                } else {
                    replaced_containers.insert(key, entry);
                }
            } else if !is_hidden {
                if let Some(mc) = style.rare.multicol {
                    multicol_containers.insert(key, (id, mc, style.clone()));
                }
            }
            if !is_hidden {
                for &child in children.iter().rev() {
                    insert_stack.push((child, Some(key), Some(style.clone()), false));
                }
            }
        }

        let root_key = id_to_key[&root];
        let job_root_key = wrapper_key.unwrap_or(root_key);

        let bridge = Rc::new(LeafBridge::default());
        let multicol_bounds_sink: Rc<RefCell<HashMap<NodeId, (Option<f32>, Option<f32>)>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let tracked_obs: Rc<RefCell<HashMap<NodeId, (bool, Option<el::ConstraintSpace>)>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let tracked_map = Rc::new(tracked_keys);
        let tracked_fixed_px_w = Rc::new(tracked_fixed_w);
        let tracked_fixed_px_h = Rc::new(tracked_fixed_h);
        let leaves_map = Rc::new(measured_leaves);
        let replaced_map = Rc::new(replaced_containers);
        let multicol_map = Rc::new(multicol_containers);
        let tables_set = Rc::new(table_keys);

        let mut registry = el::SolverRegistry::new(
            exact_layout_block::block_factory_with_measured_leaves_and_alignment,
        );
        registry.flex = exact_layout_flex::measured_flex_factory;
        exact_layout_grid::register_measured_grid(&mut registry);
        exact_layout_columns::register_columns(&mut registry);
        registry.register_measured_leaves();

        let block_factory = registry.block;
        let flex_factory = registry.flex;
        let grid_factory = registry.grid;
        let bridge_for_cfg = bridge.clone();
        let leaves_for_cfg = leaves_map.clone();
        let replaced_for_cfg = replaced_map.clone();
        let multicol_for_cfg = multicol_map.clone();
        let bounds_for_cfg = multicol_bounds_sink.clone();
        let tables_for_cfg = tables_set.clone();
        let tracked_for_cfg = tracked_map.clone();
        let obs_for_cfg = tracked_obs.clone();

        registry = registry.with_configured_factory(move |q| {
            if let Some(&tracked_id) = tracked_for_cfg.get(&q.node) {
                let mut obs = obs_for_cfg.borrow_mut();
                let entry = obs.entry(tracked_id).or_insert((false, None));
                match &q.kind {
                    el::QuestionKind::Intrinsic(intr) => {
                        let fixed_px_w = tracked_fixed_px_w.contains(&tracked_id);
                        if !fixed_px_w
                            || intr.ignore_preferred_inline_size
                            || intr.ignore_inline_bounds
                        {
                            entry.0 = true;
                        }
                    }
                    el::QuestionKind::Measure(sp) => {
                        let fixed_px_w = tracked_fixed_px_w.contains(&tracked_id);
                        let fixed_px_h = tracked_fixed_px_h.contains(&tracked_id);
                        let both_fixed = fixed_px_w
                            && fixed_px_h
                            && !sp.ignore_own_size[0]
                            && !sp.ignore_own_size[1]
                            && !sp.ignore_own_bounds[0]
                            && !sp.ignore_own_bounds[1];
                        if !both_fixed {
                            entry.0 = true;
                        }
                    }
                    el::QuestionKind::Layout(sp) => {
                        if let Some(prev) = &entry.1 {
                            if prev != sp {
                                entry.0 = true;
                            }
                        }
                        entry.1 = Some(sp.clone());
                    }
                }
            }
            if let Some((node_id, style, parent_is_block, parent_is_grid, parent_is_flex_row)) =
                leaves_for_cfg.get(&q.node)
            {
                return Some(Ok(Box::new(MeasuredLeafFrame {
                    node_id: *node_id,
                    kind: q.kind.clone(),
                    style: style.clone(),
                    parent_is_block: *parent_is_block,
                    parent_is_grid: *parent_is_grid,
                    parent_is_flex_row: *parent_is_flex_row,
                    calc_resolver,
                    bridge: bridge_for_cfg.clone(),
                    stage: LeafStage::Start,
                })));
            }
            if let Some((node_id, style, parent_is_block, parent_is_grid, parent_is_flex_row)) =
                replaced_for_cfg.get(&q.node)
            {
                let inner_factory = match q.solver {
                    el::Solver::Grid => grid_factory,
                    el::Solver::Flex => flex_factory,
                    _ => block_factory,
                };
                return Some(Ok(Box::new(ReplacedContainerFrame {
                    leaf: MeasuredLeafFrame {
                        node_id: *node_id,
                        kind: q.kind.clone(),
                        style: style.clone(),
                        parent_is_block: *parent_is_block,
                        parent_is_grid: *parent_is_grid,
                        parent_is_flex_row: *parent_is_flex_row,
                        calc_resolver,
                        bridge: bridge_for_cfg.clone(),
                        stage: LeafStage::Start,
                    },
                    kind: q.kind.clone(),
                    inner_factory,
                    inner: None,
                    leaf_size: None,
                })));
            }
            if q.solver == el::Solver::Block {
                if let Some((node_id, mc, style)) = multicol_for_cfg.get(&q.node) {
                    return Some(Ok(Box::new(MulticolFlowFrame {
                        kind: q.kind.clone(),
                        block: block_factory,
                        multicol: *mc,
                        style: style.clone(),
                        calc_resolver,
                        inner: None,
                        outer_w: None,
                        outer_h_override: None,
                        bounds_sink: bounds_for_cfg.clone(),
                        node_id: *node_id,
                        deferred_frag: None,
                        pending_oof: std::collections::VecDeque::new(),
                        active_pos: None,
                    })));
                }
            }
            if tables_for_cfg.contains(&q.node) {
                let inner_factory = match q.solver {
                    el::Solver::Grid => grid_factory,
                    el::Solver::Flex => flex_factory,
                    _ => block_factory,
                };
                return Some(Ok(Box::new(TableShrinkFrame {
                    kind: q.kind.clone(),
                    grid: inner_factory,
                    inner: None,
                    measuring: false,
                })));
            }
            if tracked_for_cfg.contains_key(&q.node) {
                let f = match q.solver {
                    el::Solver::Grid => grid_factory,
                    el::Solver::Flex => flex_factory,
                    _ => block_factory,
                };
                return Some(f(q.node, &q.kind));
            }
            None
        });

        let mut job = el::LayoutReleases::default().into_job(1, 1, simple, registry);

        let mut space = el::ConstraintSpace {
            available: [
                avail_to_el(available_space.width),
                avail_to_el(available_space.height),
            ],
            percent_basis: [
                available_space.width.into_option().map(unit),
                available_space.height.into_option().map(unit),
            ],
            writing: el::Writing {
                mode: el::WritingMode::HorizontalTb,
                direction: match root_style.direction {
                    Direction::Ltr => el::Direction::Ltr,
                    Direction::Rtl => el::Direction::Rtl,
                },
            },
            new_formatting_context: true,
            ..Default::default()
        };

        if let Some(bi) = boundary_input {
            if let Some(w) = bi.known_dimensions.width {
                space.fixed[0] = Some((unit(w), el::Definite(true)));
            }
            if let Some(h) = bi.known_dimensions.height {
                space.fixed[1] = Some((unit(h), el::Definite(true)));
            }
            if let Some(pw) = bi.parent_size.width {
                space.percent_basis[0] = Some(unit(pw));
            }
            if let Some(ph) = bi.parent_size.height {
                space.percent_basis[1] = Some(unit(ph));
            }
        }

        let root_solver = match job.tree().style(job_root_key).display {
            el::Display::Flex | el::Display::InlineFlex => el::Solver::Flex,
            el::Display::Grid | el::Display::InlineGrid => el::Solver::Grid,
            _ => el::Solver::Block,
        };

        job.start(job_root_key, space, root_solver)
            .map_err(|_| LayoutError::Engine(1))?;

        let mut budget = el::Budget::new(u32::MAX);
        let accepted = loop {
            budget.remaining = u32::MAX;
            match job.step(&mut budget) {
                el::Poll::Done(done) => break done,
                el::Poll::Yielded => continue,
                el::Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        let seq = input.metric_revision;
                        if let Some(demand) = bridge.pending.borrow_mut().remove(&seq) {
                            let output = if let Some(data) = self.node_mut(demand.node_id) {
                                let style = data.style.clone();
                                measure_function(
                                    demand.input,
                                    demand.node_id,
                                    data.context.as_mut(),
                                    &style,
                                )
                            } else {
                                LayoutOutput::default()
                            };
                            bridge.answers.borrow_mut().insert(seq, output);
                        }
                        let run = el::ShapedRun {
                            glyphs: Box::new([]),
                            font: input.font,
                            unsafe_to_break: None,
                            unsafe_to_concat: None,
                        };
                        let _ = job.deliver_shaping(ticket, Ok(run));
                    }
                }
                el::Poll::Refused(_) => return Err(LayoutError::Engine(1)),
            }
        };

        for id in hidden_ids {
            self.mark_hidden_subtree(id);
        }

        let arena = job.arena();
        let mut results: HashMap<NodeId, FragResult> = HashMap::new();
        let mut walk_stack: Vec<(el::FragmentId, f32, f32, Option<f32>, Option<f32>, u32)> =
            vec![(
                accepted.root,
                0.0,
                0.0,
                available_space.width.into_option(),
                available_space.height.into_option(),
                0,
            )];
        while let Some((frag_id, px, py, cb_w, cb_h, ord)) = walk_stack.pop() {
            let frag = arena.get(frag_id);
            let w = from_unit(frag.size.width);
            let h = from_unit(frag.size.height);
            let pad = Rect {
                top: from_unit(frag.padding.top),
                right: from_unit(frag.padding.right),
                bottom: from_unit(frag.padding.bottom),
                left: from_unit(frag.padding.left),
            };
            let brd = Rect {
                top: from_unit(frag.border.top),
                right: from_unit(frag.border.right),
                bottom: from_unit(frag.border.bottom),
                left: from_unit(frag.border.left),
            };
            let ov = if let Some(scroll) = &frag.scroll {
                let b = scroll.border_overflow(frag.size);
                Rect {
                    left: from_unit(b.x),
                    top: from_unit(b.y),
                    right: from_unit(b.x + b.width),
                    bottom: from_unit(b.y + b.height),
                }
            } else {
                Rect {
                    left: from_unit(frag.overflow.x),
                    top: from_unit(frag.overflow.y),
                    right: from_unit(frag.overflow.x + frag.overflow.width),
                    bottom: from_unit(frag.overflow.y + frag.overflow.height),
                }
            };

            if let Some(&node_id) = key_to_id.get(&frag.node) {
                results.insert(
                    node_id,
                    FragResult {
                        abs_x: px,
                        abs_y: py,
                        size: Size {
                            width: w,
                            height: h,
                        },
                        padding: pad,
                        border: brd,
                        overflow: ov,
                        parent_width: cb_w,
                        parent_height: cb_h,
                        proof: frag.proof,
                        baseline: frag.baselines.first.map(from_unit),
                        order: ord,
                    },
                );
            }

            let content_w = Some((w - pad.left - pad.right - brd.left - brd.right).max(0.0));
            let parent_has_def_h = frag.proof == el::HeightProof::Definite
                || frag.node == job_root_key && wrapper_key.is_some();
            let content_h = parent_has_def_h
                .then(|| (h - pad.top - pad.bottom - brd.top - brd.bottom).max(0.0));
            let placed_children: Vec<_> = frag.children.iter().enumerate().collect();
            for (i, placed) in placed_children.into_iter().rev() {
                walk_stack.push((
                    placed.fragment,
                    px + from_unit(placed.offset.x),
                    py + from_unit(placed.offset.y),
                    content_w,
                    content_h,
                    i as u32,
                ));
            }
        }

        let root_origin = if boundary_input.is_some() {
            let prev = self.layout(root).map_or(Point::ZERO, |l| l.location);
            results
                .get(&root)
                .map_or((0.0, 0.0), |r| (r.abs_x - prev.x, r.abs_y - prev.y))
        } else if wrapper_key.is_some() {
            (0.0, 0.0)
        } else {
            results
                .get(&root)
                .map_or((0.0, 0.0), |r| (r.abs_x, r.abs_y))
        };

        populate_overflow(root, |id| self.node(id), &mut results, calc_resolver);

        let mut publish_stack = vec![(root, root_origin.0, root_origin.1)];
        while let Some((id, parent_abs_x, parent_abs_y)) = publish_stack.pop() {
            let children = match self.node(id) {
                Some(n) => n.children.clone(),
                None => continue,
            };
            let parent_node = self
                .node(id)
                .and_then(|n| n.parent)
                .and_then(|p| self.node(p));
            let parent_is_grid = parent_node.is_some_and(|pn| pn.style.display == Display::Grid);
            let parent_grid_dir = parent_node.map_or(Direction::Ltr, |pn| pn.style.direction);
            let parent_grid_pad = self
                .node(id)
                .and_then(|n| n.parent)
                .and_then(|p| results.get(&p))
                .map_or((Rect::ZERO, Rect::ZERO), |pr| (pr.padding, pr.border));
            let parent_is_flex_col = parent_node.is_some_and(|pn| {
                pn.style.display == Display::Flex
                    && matches!(
                        pn.style.flex_direction,
                        FlexDirection::Column | FlexDirection::ColumnReverse
                    )
            });
            let mut cur_anc = self.node(id).and_then(|n| n.parent);
            let mut anc_baseline = false;
            while let Some(anc) = cur_anc {
                if let Some(an) = self.node(anc) {
                    if an
                        .style
                        .align_items
                        .is_some_and(|a| a.keyword == AlignItemsKeyword::Baseline)
                        || an
                            .style
                            .align_self
                            .is_some_and(|a| a.keyword == AlignItemsKeyword::Baseline)
                    {
                        anc_baseline = true;
                        break;
                    }
                    cur_anc = an.parent;
                } else {
                    break;
                }
            }
            let (next_x, next_y) = if let Some(res) = results.get(&id).copied() {
                let loc = Point {
                    x: res.abs_x - parent_abs_x,
                    y: res.abs_y - parent_abs_y,
                };
                if let Some(data) = self.node_mut(id) {
                    let style = &data.style;
                    let m = style
                        .margin
                        .resolve_or_zero(res.parent_width, calc_resolver);
                    let gutter = if style.scrollbar_width > 0.0 {
                        Size {
                            width: if style.overflow.y == Overflow::Scroll {
                                style.scrollbar_width
                            } else {
                                0.0
                            },
                            height: if style.overflow.x == Overflow::Scroll {
                                style.scrollbar_width
                            } else {
                                0.0
                            },
                        }
                    } else {
                        Size::ZERO
                    };
                    let new_layout = Layout {
                        order: res.order,
                        location: loc,
                        size: res.size,
                        content_size: Size {
                            width: res.overflow.right.max(res.size.width),
                            height: res.overflow.bottom.max(res.size.height),
                        },
                        scrollable_overflow_rect: res.overflow,
                        scrollbar_size: gutter,
                        border: res.border,
                        padding: res.padding,
                        margin: m,
                    };
                    let changed = data.layout != new_layout;
                    data.layout = new_layout;
                    data.dirty = false;
                    data.grid_origin = if parent_is_grid {
                        let grid_origin = match data.style.position {
                            Position::Relative => {
                                let left = data
                                    .style
                                    .inset
                                    .left
                                    .maybe_resolve(res.parent_width, calc_resolver);
                                let right = data
                                    .style
                                    .inset
                                    .right
                                    .maybe_resolve(res.parent_width, calc_resolver);
                                let top = data
                                    .style
                                    .inset
                                    .top
                                    .maybe_resolve(res.parent_height, calc_resolver);
                                let bottom = data
                                    .style
                                    .inset
                                    .bottom
                                    .maybe_resolve(res.parent_height, calc_resolver);
                                let dx = match (parent_grid_dir, left, right) {
                                    (Direction::Ltr, Some(l), _) => l,
                                    (Direction::Ltr, None, Some(r)) => -r,
                                    (Direction::Rtl, _, Some(r)) => -r,
                                    (Direction::Rtl, Some(l), None) => l,
                                    _ => 0.0,
                                };
                                let dy = match (top, bottom) {
                                    (Some(t), _) => t,
                                    (None, Some(b)) => -b,
                                    _ => 0.0,
                                };
                                Point {
                                    x: loc.x - dx,
                                    y: loc.y - dy,
                                }
                            }
                            Position::Absolute => {
                                let (gp, gb) = parent_grid_pad;
                                Point {
                                    x: gb.left + gp.left,
                                    y: gb.top + gp.top,
                                }
                            }
                            Position::Static => loc,
                        };
                        Some(grid_origin)
                    } else {
                        None
                    };
                    if data.style.rare.multicol.is_some() {
                        if let Some(recorded) = multicol_bounds_sink.borrow().get(&id).copied() {
                            data.multicol_bounds = recorded;
                        } else {
                            let adj_h = if data.style.box_sizing == BoxSizing::ContentBox {
                                (res.padding + res.border).vertical_axis_sum()
                            } else {
                                0.0
                            };
                            let min_h = data
                                .style
                                .min_size
                                .height
                                .maybe_resolve(res.parent_height, calc_resolver)
                                .map(|v| v + adj_h);
                            let max_h = data
                                .style
                                .max_size
                                .height
                                .maybe_resolve(res.parent_height, calc_resolver)
                                .map(|v| v + adj_h);
                            data.multicol_bounds = (min_h, max_h);
                        }
                    }
                    if data.track_input || id == root {
                        let obs = tracked_obs.borrow().get(&id).cloned();
                        let (probed_content, layout_space) = obs.unwrap_or((false, None));
                        let has_layout_obs = layout_space.is_some();
                        let inp = if id == root {
                            boundary_input.unwrap_or(LayoutInput {
                                run_mode: RunMode::PerformLayout,
                                sizing_mode: SizingMode::InherentSize,
                                axis: RequestedAxis::Both,
                                known_dimensions: Size::NONE,
                                parent_size: Size {
                                    width: available_space.width.into_option(),
                                    height: available_space.height.into_option(),
                                },
                                available_space,
                            })
                        } else if let Some(sp) = layout_space {
                            LayoutInput {
                                run_mode: RunMode::PerformLayout,
                                sizing_mode: if sp.ignore_own_size[0] && sp.ignore_own_size[1] {
                                    SizingMode::ContentSize
                                } else {
                                    SizingMode::InherentSize
                                },
                                axis: RequestedAxis::Both,
                                known_dimensions: Size {
                                    width: sp.fixed[0].map(|(u, _)| from_unit(u)),
                                    height: sp.fixed[1]
                                        .and_then(|(u, d)| d.0.then(|| from_unit(u))),
                                },
                                parent_size: Size {
                                    width: sp.percent_basis[0].map(from_unit).or(res.parent_width),
                                    height: sp.percent_basis[1]
                                        .map(from_unit)
                                        .or(res.parent_height),
                                },
                                available_space: Size {
                                    width: el_to_avail(sp.available[0]),
                                    height: el_to_avail(sp.available[1]),
                                },
                            }
                        } else {
                            LayoutInput {
                                run_mode: RunMode::PerformLayout,
                                sizing_mode: SizingMode::InherentSize,
                                axis: RequestedAxis::Both,
                                known_dimensions: Size {
                                    width: Some(new_layout.size.width),
                                    height: (res.proof == el::HeightProof::Definite)
                                        .then_some(new_layout.size.height),
                                },
                                parent_size: Size {
                                    width: res.parent_width,
                                    height: res.parent_height,
                                },
                                available_space: Size {
                                    width: AvailableSpace::Definite(new_layout.size.width),
                                    height: AvailableSpace::Definite(new_layout.size.height),
                                },
                            }
                        };
                        let out = LayoutOutput {
                            size: new_layout.size,
                            content_size: new_layout.size,
                            scrollable_overflow_rect: new_layout.scrollable_overflow_rect,
                            baselines: Baselines::from_first(res.baseline),
                        };
                        let style_def_h = data
                            .style
                            .size
                            .height
                            .maybe_resolve(inp.parent_size.height, calc_resolver)
                            .is_some();
                        let definite_h = style_def_h
                            || inp.known_dimensions.height.is_some()
                            || (parent_is_flex_col
                                && inp.parent_size.height.is_some()
                                && data.style.flex_grow > 0.0
                                && !data.style.flex_basis.is_auto());
                        let style_def_w = data
                            .style
                            .size
                            .width
                            .maybe_resolve(inp.parent_size.width, calc_resolver)
                            .is_some();
                        let definite_w = style_def_w
                            || inp.known_dimensions.width.is_some()
                            || (data.style.size.width.is_auto()
                                && matches!(
                                    inp.available_space.width,
                                    AvailableSpace::Definite(_)
                                ));
                        let has_definite_box = id == root
                            || (!probed_content
                                && has_layout_obs
                                && (!anc_baseline || (style_def_w && style_def_h))
                                && data.style.position != Position::Absolute
                                && definite_w
                                && definite_h
                                && data.style.aspect_ratio.is_none()
                                && data.style.rare.multicol.is_none());
                        let can_save = id == root
                            || (has_layout_obs
                                && !anc_baseline
                                && data.style.aspect_ratio.is_none()
                                && data.style.rare.multicol.is_none());
                        if boundary_input.is_none() || id != root {
                            if has_definite_box {
                                data.last_input = Some((inp, out));
                            } else {
                                data.last_input = None;
                            }
                            if can_save {
                                data.saved = Some((inp, out));
                            } else {
                                data.saved = None;
                            }
                        } else {
                            if let Some((old_inp, _)) = data.last_input {
                                data.last_input = Some((old_inp, out));
                            }
                            if let Some((old_inp, _)) = data.saved {
                                data.saved = Some((old_inp, out));
                            }
                        }
                    }
                    let queue = changed && !data.changed_queued;
                    if queue {
                        data.changed_queued = true;
                        self.changed.push(id);
                    }
                }
                (res.abs_x, res.abs_y)
            } else {
                if let Some(data) = self.node_mut(id) {
                    let changed = data.layout != Layout::default();
                    data.layout = Layout::default();
                    data.dirty = false;
                    data.last_input = None;
                    data.saved = None;
                    let queue = changed && !data.changed_queued;
                    if queue {
                        data.changed_queued = true;
                        self.changed.push(id);
                    }
                }
                (parent_abs_x, parent_abs_y)
            };
            for child in children.into_iter().rev() {
                publish_stack.push((child, next_x, next_y));
            }
        }

        if self.track_size_computations {
            self.size_cache_counts.passes += 1;
        }

        Ok(())
    }
}
