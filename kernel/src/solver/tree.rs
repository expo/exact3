//! Tree container and solver driver backed by `exact-layout*`.

use super::convert::{to_box_style, GridLines};
use super::incremental::{build_root_space, icb_box_style, shared_leaf_marker, PersistentLayout};
pub use super::style_types::*;
pub use super::types::*;
use exact_layout::{
    BoxStyle, Display as LDisplay, FragmentArena, FragmentId, LayoutTree as _, LayoutUnit,
    LeafMetrics, LengthValue, MinMaxSizes, NodeKey, Position as LPosition, PreparedBoxStyle,
    Rounding, SimpleTree, Solver,
};
use std::collections::HashMap;
use std::rc::Rc;

/// Compatibility policy enum for legacy size-cache configuration calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SizeCachePolicy {
    All,
    #[default]
    Nine,
    Off,
}

/// Compatibility counters for legacy size-cache inspection calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeCacheCounts {
    pub passes: usize,
    pub computed: usize,
    pub repeated: usize,
    pub stopped_replays: usize,
    pub replayed_max_answers: usize,
    pub max_answers: usize,
}

/// Partial tree traversal trait matching the kernel's call sites.
pub trait TraversePartialTree {
    type ChildIter<'a>: Iterator<Item = NodeId>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_>;
    fn child_count(&self, parent_node_id: NodeId) -> usize;
    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId;
}

#[derive(Clone, Debug)]
pub(super) struct NodeSlot<C> {
    pub(super) generation: u32,
    pub(super) style: Rc<Style>,
    pub(super) children: Vec<NodeId>,
    pub(super) parent: Option<NodeId>,
    pub(super) context: Option<C>,
    pub(super) layout: Layout,
    pub(super) unrounded: Layout,
    pub(super) saved: Option<(LayoutInput, LayoutOutput)>,
    pub(super) last_input: Option<(LayoutInput, LayoutOutput)>,
    pub(super) dirty: bool,
    pub(super) changed_queued: bool,
    pub(super) grid_origin: Option<Point<f32>>,
    pub(super) multicol_bounds: (Option<f32>, Option<f32>),
}

/// Layout tree container backed by `exact-layout`, `exact-layout-block`,
/// `exact-layout-flex`, `exact-layout-grid`, and `exact-layout-columns`.
pub struct TaffyTree<C = ()> {
    slots: Vec<Option<NodeSlot<C>>>,
    free: Vec<u32>,
    generations: Vec<u32>,
    live_count: usize,
    round: bool,
    calc_resolver: fn(*const (), f32) -> f32,
    hoisted_absolutes: HashMap<NodeId, Vec<NodeId>>,
    pub(super) layout_changes: Vec<NodeId>,
    memo_enabled: bool,
    memo_root: Option<NodeId>,
    pub(super) persistent: Option<Box<PersistentLayout>>,
}

impl<C: std::fmt::Debug> std::fmt::Debug for TaffyTree<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaffyTree")
            .field("live_count", &self.live_count)
            .field("slots", &self.slots)
            .finish()
    }
}

impl<C: Clone> Clone for TaffyTree<C> {
    fn clone(&self) -> Self {
        Self {
            slots: self.slots.clone(),
            free: self.free.clone(),
            generations: self.generations.clone(),
            live_count: self.live_count,
            round: self.round,
            calc_resolver: self.calc_resolver,
            hoisted_absolutes: self.hoisted_absolutes.clone(),
            layout_changes: self.layout_changes.clone(),
            memo_enabled: self.memo_enabled,
            memo_root: self.memo_root,
            persistent: None,
        }
    }
}

impl<C> Default for TaffyTree<C> {
    fn default() -> Self {
        Self::new()
    }
}

fn default_calc(_: *const (), _: f32) -> f32 {
    0.0
}

impl<C> TaffyTree<C> {
    pub fn new() -> Self {
        Self::with_capacity(16)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            free: Vec::new(),
            generations: Vec::with_capacity(capacity),
            live_count: 0,
            round: true,
            calc_resolver: default_calc,
            hoisted_absolutes: HashMap::new(),
            layout_changes: Vec::new(),
            memo_enabled: false,
            memo_root: None,
            persistent: None,
        }
    }

    pub fn disable_rounding(&mut self) {
        self.round = false;
    }

    pub fn set_calc_resolver(&mut self, resolver: fn(*const (), f32) -> f32) {
        self.calc_resolver = resolver;
    }

    fn make_id(index: u32, generation: u32) -> NodeId {
        NodeId((u64::from(generation) << 32) | u64::from(index))
    }

    pub(super) fn split_id(id: NodeId) -> (usize, u32) {
        ((id.0 & 0xffff_ffff) as usize, (id.0 >> 32) as u32)
    }

    pub(super) fn slot(&self, id: NodeId) -> Result<&NodeSlot<C>, TaffyError> {
        let (idx, gen) = Self::split_id(id);
        match self.slots.get(idx).and_then(Option::as_ref) {
            Some(s) if s.generation == gen => Ok(s),
            _ => Err(TaffyError::InvalidInputNode(id)),
        }
    }

    pub(super) fn slot_mut(&mut self, id: NodeId) -> Result<&mut NodeSlot<C>, TaffyError> {
        let (idx, gen) = Self::split_id(id);
        match self.slots.get_mut(idx).and_then(Option::as_mut) {
            Some(s) if s.generation == gen => Ok(s),
            _ => Err(TaffyError::InvalidInputNode(id)),
        }
    }

    fn alloc(&mut self, style: Rc<Style>, context: Option<C>) -> NodeId {
        let (idx, generation) = if let Some(idx) = self.free.pop() {
            let gen = self.generations[idx as usize].wrapping_add(1);
            self.generations[idx as usize] = gen;
            (idx, gen)
        } else {
            let idx = self.slots.len() as u32;
            self.slots.push(None);
            self.generations.push(1);
            (idx, 1)
        };
        self.slots[idx as usize] = Some(NodeSlot {
            generation,
            style,
            children: Vec::new(),
            parent: None,
            context,
            layout: Layout::new(),
            unrounded: Layout::new(),
            saved: None,
            last_input: None,
            dirty: true,
            changed_queued: false,
            grid_origin: None,
            multicol_bounds: (None, None),
        });
        self.live_count += 1;
        Self::make_id(idx, generation)
    }

    pub fn new_leaf(&mut self, style: impl Into<Rc<Style>>) -> Result<NodeId, TaffyError> {
        Ok(self.alloc(style.into(), None))
    }

    pub fn new_leaf_with_context(
        &mut self,
        style: impl Into<Rc<Style>>,
        context: C,
    ) -> Result<NodeId, TaffyError> {
        Ok(self.alloc(style.into(), Some(context)))
    }

    pub fn new_with_children(
        &mut self,
        style: impl Into<Rc<Style>>,
        children: &[NodeId],
    ) -> Result<NodeId, TaffyError> {
        let id = self.alloc(style.into(), None);
        self.set_children(id, children)?;
        Ok(id)
    }

    pub fn remove(&mut self, node: NodeId) -> Result<NodeId, TaffyError> {
        let (idx, gen) = Self::split_id(node);
        let slot = match self.slots.get(idx).and_then(Option::as_ref) {
            Some(s) if s.generation == gen => s,
            _ => return Err(TaffyError::InvalidInputNode(node)),
        };
        let parent = slot.parent;
        let children = slot.children.clone();
        if let Some(p) = parent {
            if let Ok(ps) = self.slot_mut(p) {
                ps.children.retain(|&c| c != node);
            }
            let _ = self.mark_dirty(p);
        }
        for c in children {
            if let Ok(cs) = self.slot_mut(c) {
                if cs.parent == Some(node) {
                    cs.parent = None;
                }
            }
        }
        self.slots[idx] = None;
        self.free.push(idx as u32);
        self.live_count = self.live_count.saturating_sub(1);
        if let Some(p) = &mut self.persistent {
            p.pending_removed.push(node);
            if let Some(parent) = parent {
                p.pending_children.push(parent);
            }
        }
        Ok(node)
    }

    pub fn set_style(
        &mut self,
        node: NodeId,
        style: impl Into<Rc<Style>>,
    ) -> Result<(), TaffyError> {
        self.set_style_unmarked(node, style)?;
        self.mark_dirty(node)
    }

    pub fn set_style_unmarked(
        &mut self,
        node: NodeId,
        style: impl Into<Rc<Style>>,
    ) -> Result<(), TaffyError> {
        let slot = self.slot_mut(node)?;
        slot.style = style.into();
        if let Some(p) = &mut self.persistent {
            p.pending_styles.push(node);
        }
        Ok(())
    }

    pub fn set_shared_style(&mut self, node: NodeId, style: Rc<Style>) -> Result<(), TaffyError> {
        let slot = self.slot_mut(node)?;
        slot.style = style;
        if let Some(p) = &mut self.persistent {
            p.pending_styles.push(node);
        }
        self.mark_dirty(node)
    }

    pub fn set_shared_style_unmarked(
        &mut self,
        node: NodeId,
        style: Rc<Style>,
    ) -> Result<(), TaffyError> {
        let slot = self.slot_mut(node)?;
        slot.style = style;
        if let Some(p) = &mut self.persistent {
            p.pending_styles.push(node);
        }
        Ok(())
    }

    pub fn style(&self, node: NodeId) -> Result<&Style, TaffyError> {
        Ok(&self.slot(node)?.style)
    }

    pub fn set_children(&mut self, parent: NodeId, children: &[NodeId]) -> Result<(), TaffyError> {
        let old = self.slot(parent)?.children.clone();
        for c in old {
            if let Ok(cs) = self.slot_mut(c) {
                if cs.parent == Some(parent) {
                    cs.parent = None;
                }
            }
        }
        for &c in children {
            let prev = self.slot(c)?.parent;
            if let Some(prev_p) = prev.filter(|&p| p != parent) {
                if let Ok(ps) = self.slot_mut(prev_p) {
                    ps.children.retain(|&id| id != c);
                }
                if let Some(p) = &mut self.persistent {
                    p.pending_children.push(prev_p);
                }
                let _ = self.mark_dirty(prev_p);
            }
            self.slot_mut(c)?.parent = Some(parent);
        }
        self.slot_mut(parent)?.children = children.to_vec();
        if let Some(p) = &mut self.persistent {
            p.pending_children.push(parent);
        }
        self.mark_dirty(parent)
    }

    pub fn set_children_unmarked(&mut self, parent: NodeId, children: &[NodeId]) -> bool {
        let Ok(old) = self.slot(parent).map(|s| s.children.clone()) else {
            return false;
        };
        // If any child currently belongs to a different parent, fall back to full set_children.
        for &c in children {
            let Ok(cs) = self.slot(c) else {
                return false;
            };
            if cs.parent.is_some_and(|p| p != parent) {
                return false;
            }
        }
        for c in old {
            if let Ok(cs) = self.slot_mut(c) {
                if cs.parent == Some(parent) {
                    cs.parent = None;
                }
            }
        }
        for &c in children {
            if let Ok(cs) = self.slot_mut(c) {
                cs.parent = Some(parent);
            }
        }
        if let Ok(ps) = self.slot_mut(parent) {
            ps.children = children.to_vec();
        }
        if let Some(p) = &mut self.persistent {
            p.pending_children.push(parent);
        }
        true
    }

    pub fn children(&self, parent: NodeId) -> Result<Vec<NodeId>, TaffyError> {
        Ok(self.slot(parent)?.children.clone())
    }

    pub fn parent(&self, child: NodeId) -> Option<NodeId> {
        self.slot(child).ok().and_then(|s| s.parent)
    }

    pub fn total_node_count(&self) -> usize {
        self.live_count
    }

    pub fn dirty(&self, node: NodeId) -> Result<bool, TaffyError> {
        Ok(self.slot(node)?.dirty)
    }

    pub fn mark_dirty(&mut self, mut node: NodeId) -> Result<(), TaffyError> {
        let _ = self.slot(node)?;
        if let Some(p) = &mut self.persistent {
            p.pending_touches.push(node);
        }
        while let Ok(slot) = self.slot_mut(node) {
            slot.dirty = true;
            slot.saved = None;
            let Some(p) = slot.parent else { break };
            node = p;
        }
        Ok(())
    }

    pub fn mark_dirty_to(&mut self, mut node: NodeId, stop: NodeId) -> bool {
        if let Some(p) = &mut self.persistent {
            p.pending_touches.push(node);
        }
        let mut reached = false;
        while let Ok(slot) = self.slot_mut(node) {
            slot.dirty = true;
            if node == stop {
                reached = true;
                break;
            }
            let Some(p) = slot.parent else { break };
            node = p;
        }
        reached
    }

    pub fn get_node_context(&self, node: NodeId) -> Option<&C> {
        self.slot(node).ok().and_then(|s| s.context.as_ref())
    }

    pub fn get_node_context_mut(&mut self, node: NodeId) -> Option<&mut C> {
        self.slot_mut(node).ok().and_then(|s| s.context.as_mut())
    }

    pub fn layout(&self, node: NodeId) -> Result<&Layout, TaffyError> {
        Ok(&self.slot(node)?.layout)
    }

    pub fn unrounded_layout(&self, node: NodeId) -> &Layout {
        self.slot(node)
            .map(|s| &s.unrounded)
            .unwrap_or(EMPTY_LAYOUT)
    }

    pub fn saved_layout(&self, node: NodeId) -> Option<(LayoutInput, LayoutOutput)> {
        self.slot(node).ok().and_then(|s| s.saved)
    }

    pub fn last_layout_input(&self, node: NodeId) -> Option<(LayoutInput, LayoutOutput)> {
        self.slot(node).ok().and_then(|s| s.last_input)
    }

    pub fn take_layout_changes(&mut self) -> Vec<NodeId> {
        let out = std::mem::take(&mut self.layout_changes);
        for &node in &out {
            if let Ok(slot) = self.slot_mut(node) {
                slot.changed_queued = false;
            }
        }
        out
    }

    pub fn grid_origin(&self, node: NodeId) -> Option<Point<f32>> {
        self.slot(node).ok().and_then(|s| s.grid_origin)
    }

    pub fn multicol_bounds(&self, node: NodeId) -> (Option<f32>, Option<f32>) {
        self.slot(node)
            .map(|s| s.multicol_bounds)
            .unwrap_or((None, None))
    }

    pub fn set_hoisted_absolutes(
        &mut self,
        owners: impl IntoIterator<Item = (NodeId, Vec<NodeId>)>,
    ) {
        self.hoisted_absolutes = owners.into_iter().collect();
    }

    pub fn enable_memo(&mut self, enabled: bool) {
        self.memo_enabled = enabled;
    }

    pub fn set_memo_root(&mut self, root: NodeId, enabled: bool) {
        self.memo_root = enabled.then_some(root);
    }

    pub fn forget_memo(&mut self) {
        self.persistent = None;
    }

    pub fn memo_counts(&self) -> (usize, usize) {
        (0, 0)
    }

    pub fn set_size_cache_policy(&mut self, _policy: SizeCachePolicy) {}
    pub fn size_cache_counts(&self) -> SizeCacheCounts {
        SizeCacheCounts::default()
    }
    pub fn size_cache_bytes(&self) -> usize {
        0
    }
    pub fn size_cache_history(&self) -> (usize, usize) {
        (0, 0)
    }
    pub fn size_cache_occupancy(&self) -> std::iter::Empty<(NodeId, usize)> {
        std::iter::empty()
    }
    pub fn size_cache_peaks(&self) -> std::iter::Empty<(NodeId, usize)> {
        std::iter::empty()
    }
    pub fn reset_size_cache_counts(&mut self) {}
    pub fn track_size_computations(&mut self, _enabled: bool) {}
    pub fn track_layout_input(&mut self, _node: NodeId, _enabled: bool) {}

    pub fn compute_layout(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
    ) -> Result<(), TaffyError> {
        self.compute_layout_with_measure(root, available_space, |_, _, _, _| LayoutOutput::HIDDEN)
    }

    pub fn compute_layout_with_measure<F>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        mut measure_function: F,
    ) -> Result<(), TaffyError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput,
    {
        let input = LayoutInput {
            run_mode: RunMode::PerformLayout,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: Size::NONE,
            parent_size: Size {
                width: available_space.width.into_option(),
                height: available_space.height.into_option(),
            },
            available_space,
            vertical_margins_are_collapsible: Line {
                start: false,
                end: false,
            },
        };
        let _ = self.run_exact_layout(root, input, true, &mut measure_function)?;
        Ok(())
    }

    pub fn compute_boundary_with_measure<F>(
        &mut self,
        root: NodeId,
        input: LayoutInput,
        measure_function: &mut F,
    ) -> LayoutOutput
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput + ?Sized,
    {
        self.run_exact_layout(root, input, false, measure_function)
            .unwrap_or(LayoutOutput::HIDDEN)
    }

    fn run_exact_layout<F>(
        &mut self,
        root: NodeId,
        root_input: LayoutInput,
        wrap_icb: bool,
        measure_function: &mut F,
    ) -> Result<LayoutOutput, TaffyError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput + ?Sized,
    {
        let root_slot = self.slot(root)?;
        if !root_slot.dirty {
            if let Some((prev_in, prev_out)) = root_slot.last_input {
                if prev_in == root_input {
                    return Ok(prev_out);
                }
            }
        }
        let root_orig_style = root_slot.style.clone();

        if wrap_icb && root_orig_style.display != Display::None {
            if let Some(output) = self.try_incremental_layout(root, root_input, measure_function)? {
                return Ok(output);
            }
        } else if wrap_icb {
            self.persistent = None;
        }

        // Collect all reachable nodes using a dense slot-indexed `seen` bitmap.
        let slot_cap = self.slots.len();
        let mut seen = vec![false; slot_cap];
        let mut order: Vec<NodeId> = Vec::with_capacity(self.live_count);
        let mut stack = Vec::with_capacity(16);
        stack.push(root);
        while let Some(id) = stack.pop() {
            let (idx, _) = Self::split_id(id);
            if idx >= slot_cap || seen[idx] {
                continue;
            }
            seen[idx] = true;
            order.push(id);
            if let Ok(slot) = self.slot(id) {
                for &child in slot.children.iter().rev() {
                    stack.push(child);
                }
            }
        }

        if root_orig_style.display == Display::None {
            for &id in &order {
                self.record_layout(id, Layout::new());
                if let Ok(slot) = self.slot_mut(id) {
                    slot.dirty = false;
                    if id == root {
                        slot.last_input = Some((root_input, LayoutOutput::HIDDEN));
                        slot.saved = Some((root_input, LayoutOutput::HIDDEN));
                    }
                }
            }
            return Ok(LayoutOutput::HIDDEN);
        }

        let leaf_marker = shared_leaf_marker();

        let mut box_tree = SimpleTree::with_capacity(order.len() + 2);
        let mut id_to_key: Vec<Option<(u32, NodeKey)>> = vec![None; slot_cap];
        let mut key_to_id: Vec<Option<NodeId>> = Vec::with_capacity(order.len() + 2);
        let mut slot_is_leaf: Vec<bool> = vec![false; slot_cap];
        let mut grid_lines: HashMap<NodeId, [GridLines; 2]> = HashMap::new();
        let mut clearance_cb: HashMap<NodeId, (NodeKey, Rect<f32>)> = HashMap::new();
        let mut abs_cb_of: Vec<Option<NodeId>> = Vec::new();
        let mut has_clearance = false;
        let mut has_grid_lines = false;
        let mut style_cache: Vec<(usize, bool, PreparedBoxStyle)> = Vec::with_capacity(16);

        let (icb_key, orphan_key) = if wrap_icb {
            let icb = box_tree.insert(None, icb_box_style(root_input.available_space));
            let orphan = box_tree.insert(None, BoxStyle::default());
            (Some(icb), Some(orphan))
        } else {
            (None, None)
        };

        // Insert nodes top-down so every parent exists before its children.
        for &id in &order {
            let slot = self.slot(id)?;
            let (idx, gen) = Self::split_id(id);
            let parent_id = slot.parent.filter(|&p| {
                let (pidx, pgen) = Self::split_id(p);
                id_to_key
                    .get(pidx)
                    .copied()
                    .flatten()
                    .is_some_and(|(g, _)| g == pgen)
            });
            let cb_id = if !clearance_cb.is_empty() {
                if abs_cb_of.is_empty() {
                    abs_cb_of.resize(slot_cap, None);
                }
                let cb = match parent_id {
                    Some(p) => {
                        if self
                            .slot(p)
                            .is_ok_and(|ps| ps.style.position != Position::Static)
                        {
                            p
                        } else {
                            let (pidx, _) = Self::split_id(p);
                            abs_cb_of[pidx].unwrap_or(root)
                        }
                    }
                    None => root,
                };
                abs_cb_of[idx] = Some(cb);
                cb
            } else {
                root
            };

            let parent_grid = if has_grid_lines {
                parent_id.and_then(|p| grid_lines.get(&p))
            } else {
                None
            };
            let is_leaf = slot.children.is_empty() && slot.context.is_some();
            let style_ptr = Rc::as_ptr(&slot.style) as usize;
            let can_cache_style = parent_grid.is_none()
                && clearance_cb.is_empty()
                && slot.style.rare.inset_credit == 0;
            let cached_idx = if can_cache_style {
                style_cache
                    .iter()
                    .position(|&(p, l, _)| p == style_ptr && l == is_leaf)
            } else {
                None
            };

            let mut parent_key = parent_id
                .and_then(|p| {
                    let (pidx, _) = Self::split_id(p);
                    id_to_key[pidx].map(|(_, k)| k)
                })
                .or(icb_key);

            let key = if let Some(ci) = cached_idx {
                box_tree.insert_prepared(parent_key, &style_cache[ci].2)
            } else {
                let (mut box_style, own_grid) =
                    to_box_style(&slot.style, parent_grid, &mut box_tree.calc, is_leaf);

                // Apply LLP 1123 D3 `absolute_clearance` / `inset_credit` when this
                // node is an absolutely positioned child inside a cleared container.
                if id != root && slot.style.position == Position::Absolute {
                    if slot.style.rare.inset_credit != 0 {
                        has_clearance = true;
                    }
                    if !clearance_cb.is_empty() {
                        if let Some(&(cl_key, cl)) = clearance_cb.get(&cb_id) {
                            if parent_id == Some(cb_id) {
                                parent_key = Some(cl_key);
                            }
                            let credit = slot.style.rare.inset_credit;
                            for (cidx, clearance_edge, bit) in [
                                (0usize, cl.top, 1u8),
                                (1usize, cl.right, 2u8),
                                (2usize, cl.bottom, 4u8),
                                (3usize, cl.left, 8u8),
                            ] {
                                if (credit & bit) != 0 && clearance_edge > 0.0 {
                                    if let LengthValue::Px(v) = box_style.inset[cidx] {
                                        box_style.inset[cidx] =
                                            LengthValue::Px((v - clearance_edge).max(0.0));
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(lines) = own_grid {
                    has_grid_lines = true;
                    grid_lines.insert(id, lines);
                }
                if can_cache_style && !has_grid_lines && style_cache.len() < 32 {
                    let prepared = box_tree.prepare_style(box_style);
                    let k = box_tree.insert_prepared(parent_key, &prepared);
                    style_cache.push((style_ptr, is_leaf, prepared));
                    k
                } else {
                    box_tree.insert(parent_key, box_style)
                }
            };
            if is_leaf {
                let epoch = box_tree.epoch(key);
                let _ = box_tree.set_measured_leaf(key, epoch, Some(leaf_marker.clone()));
            }
            let cl = slot.style.rare.absolute_clearance;
            if cl != Rect::ZERO {
                has_clearance = true;
                let cl_style = BoxStyle {
                    display: LDisplay::Block,
                    position: LPosition::Absolute,
                    inset: [
                        LengthValue::Px(cl.top),
                        LengthValue::Px(cl.right),
                        LengthValue::Px(cl.bottom),
                        LengthValue::Px(cl.left),
                    ],
                    ..BoxStyle::default()
                };
                let cl_key = box_tree.insert(Some(key), cl_style);
                clearance_cb.insert(id, (cl_key, cl));
            }
            id_to_key[idx] = Some((gen, key));
            slot_is_leaf[idx] = is_leaf;
            let kidx = key.index as usize;
            if key_to_id.len() <= kidx {
                key_to_id.resize(kidx + 1, None);
            }
            key_to_id[kidx] = Some(id);
        }

        let (root_idx, _) = Self::split_id(root);
        let root_key = id_to_key[root_idx].expect("root key inserted").1;
        let start_key = icb_key.unwrap_or(root_key);
        let start_writing = box_tree.style(start_key).writing;
        let root_solver = if icb_key.is_some() {
            Solver::Block
        } else {
            match box_tree.style(start_key).display {
                LDisplay::Flex | LDisplay::InlineFlex => Solver::Flex,
                LDisplay::Grid | LDisplay::InlineGrid => Solver::Grid,
                _ => Solver::Block,
            }
        };

        let root_space = build_root_space(root_input, start_writing, icb_key.is_some());
        let mut session = Self::new_persistent_session(box_tree);
        let accepted = self.run_session_to_done(
            &mut session,
            start_key,
            root_space,
            root_solver,
            root_input.parent_size,
            &key_to_id,
            measure_function,
        )?;

        // Mark all visited nodes clean and reset hidden ones.
        let mut laid_out = vec![false; slot_cap];
        let mut laid_out_count = 0usize;
        let mut last_frags: Vec<Option<(FragmentId, Option<f32>)>> = vec![None; key_to_id.len()];
        let mut root_output = LayoutOutput::HIDDEN;
        {
            let arena = session.arena();
            let (actual_root_frag_id, root_offset) = if icb_key.is_some() {
                let icb_frag = arena.get(accepted.root);
                let found = icb_frag
                    .children
                    .iter()
                    .find(|c| arena.get(c.fragment).node == root_key)
                    .copied();
                if let Some(child) = found {
                    let loc = Point {
                        x: from_unit(child.offset.x),
                        y: from_unit(child.offset.y),
                    };
                    (Some(child.fragment), loc)
                } else {
                    (None, Point::ZERO)
                }
            } else {
                let preserved_loc = self
                    .slot(root)
                    .map(|s| s.layout.location)
                    .unwrap_or(Point::ZERO);
                (Some(accepted.root), preserved_loc)
            };

            if let Some(rf_id) = actual_root_frag_id {
                let root_frag = arena.get(rf_id);
                let root_overflow = fragment_overflow_rect(&root_frag);
                root_output = LayoutOutput::from_sizes_and_baselines(
                    Size {
                        width: from_unit(root_frag.size.width),
                        height: from_unit(root_frag.size.height),
                    },
                    root_overflow,
                    Baselines {
                        first: root_frag.baselines.first.map(from_unit),
                        last: root_frag.baselines.last.map(from_unit),
                    },
                );
                self.write_fragment(
                    arena,
                    rf_id,
                    root_offset,
                    root_input.parent_size,
                    ParentHints::root(),
                    &key_to_id,
                    &mut laid_out,
                    &mut laid_out_count,
                    &mut last_frags,
                );
            }
        }

        // Hidden / display:none nodes that produced no fragment get zero layout.
        if laid_out_count < order.len() {
            for &id in &order {
                let (idx, _) = Self::split_id(id);
                if !laid_out[idx] {
                    self.record_layout(id, Layout::new());
                    if let Ok(slot) = self.slot_mut(id) {
                        slot.dirty = false;
                    }
                }
            }
        }
        if let Ok(slot) = self.slot_mut(root) {
            slot.dirty = false;
            slot.last_input = Some((root_input, root_output));
            slot.saved = Some((root_input, root_output));
        }

        if let (Some(icb_key), Some(orphan_key)) = (icb_key, orphan_key) {
            if !has_clearance && !has_grid_lines {
                self.persistent = Some(Box::new(PersistentLayout {
                    session,
                    root,
                    icb_key,
                    orphan_key,
                    last_avail: root_input.available_space,
                    last_parent_size: root_input.parent_size,
                    id_to_key,
                    key_to_id,
                    last_frags,
                    slot_is_leaf,
                    leaf_marker,
                    has_clearance,
                    has_grid_lines,
                    pending_styles: Vec::new(),
                    pending_children: Vec::new(),
                    pending_touches: Vec::new(),
                    pending_removed: Vec::new(),
                    invalidated: false,
                }));
            } else {
                self.persistent = None;
            }
        }

        Ok(root_output)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_fragment(
        &mut self,
        arena: &FragmentArena,
        frag_id: FragmentId,
        offset: Point<f32>,
        parent_content_size: Size<Option<f32>>,
        parent_hints: ParentHints,
        key_to_id: &[Option<NodeId>],
        laid_out: &mut [bool],
        laid_out_count: &mut usize,
        last_frags: &mut [Option<(FragmentId, Option<f32>)>],
    ) {
        let frag = arena.get(frag_id);
        let frag_size = Size {
            width: from_unit(frag.size.width),
            height: from_unit(frag.size.height),
        };
        let padding = if frag.padding == exact_layout::LayoutSides::default() {
            Rect::ZERO
        } else {
            Rect {
                top: from_unit(frag.padding.top),
                right: from_unit(frag.padding.right),
                bottom: from_unit(frag.padding.bottom),
                left: from_unit(frag.padding.left),
            }
        };
        let border = if frag.border == exact_layout::LayoutSides::default() {
            Rect::ZERO
        } else {
            Rect {
                top: from_unit(frag.border.top),
                right: from_unit(frag.border.right),
                bottom: from_unit(frag.border.bottom),
                left: from_unit(frag.border.left),
            }
        };
        let content_size = Size {
            width: Some(
                (frag_size.width - padding.left - padding.right - border.left - border.right)
                    .max(0.0),
            ),
            height: Some(
                (frag_size.height - padding.top - padding.bottom - border.top - border.bottom)
                    .max(0.0),
            ),
        };

        let mut pass_offset = Point::ZERO;
        let mut child_hints = parent_hints;
        let kidx = frag.node.index as usize;
        if let Some(node_id) = key_to_id.get(kidx).copied().flatten() {
            let (idx, _) = Self::split_id(node_id);
            if idx < laid_out.len() && !laid_out[idx] {
                laid_out[idx] = true;
                *laid_out_count += 1;
            }
            if kidx < last_frags.len() {
                last_frags[kidx] = Some((frag_id, parent_content_size.width));
            }
            child_hints = self.write_node_fragment_data_with_hints(
                node_id,
                &frag,
                offset,
                frag_size,
                padding,
                border,
                parent_content_size,
                content_size.height.is_some(),
                parent_hints,
            );
        } else {
            // Synthetic wrapper node (e.g., clearance container): accumulate offset for its children.
            pass_offset = offset;
        }
        for child in frag.children.iter() {
            let child_offset = Point {
                x: pass_offset.x + from_unit(child.offset.x),
                y: pass_offset.y + from_unit(child.offset.y),
            };
            self.write_fragment(
                arena,
                child.fragment,
                child_offset,
                content_size,
                child_hints,
                key_to_id,
                laid_out,
                laid_out_count,
                last_frags,
            );
        }
    }

    pub(super) fn write_node_fragment_data(
        &mut self,
        node_id: NodeId,
        frag: &exact_layout::Fragment,
        offset: Point<f32>,
        frag_size: Size<f32>,
        padding: Rect<f32>,
        border: Rect<f32>,
        parent_content_size: Size<Option<f32>>,
    ) {
        let parent_hints = self
            .slot(node_id)
            .ok()
            .and_then(|slot| slot.parent)
            .and_then(|p| self.slot(p).ok())
            .map(|ps| {
                ParentHints::from_style(
                    &ps.style,
                    parent_content_size.height.is_some(),
                    ps.last_input
                        .is_some_and(|(inp, _)| inp.known_dimensions.height.is_some()),
                )
            })
            .unwrap_or_else(ParentHints::root);
        let _ = self.write_node_fragment_data_with_hints(
            node_id,
            frag,
            offset,
            frag_size,
            padding,
            border,
            parent_content_size,
            true,
            parent_hints,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn write_node_fragment_data_with_hints(
        &mut self,
        node_id: NodeId,
        frag: &exact_layout::Fragment,
        offset: Point<f32>,
        frag_size: Size<f32>,
        padding: Rect<f32>,
        border: Rect<f32>,
        parent_content_size: Size<Option<f32>>,
        own_has_content_h: bool,
        parent_hints: ParentHints,
    ) -> ParentHints {
        let mut scrollable_overflow_rect = fragment_overflow_rect(frag);
        let calc = self.calc_resolver;
        let mut push_change = false;
        let mut child_hints = ParentHints::root();
        if let Ok(slot) = self.slot_mut(node_id) {
            if let Some(ov) = slot.style.rare.multicol.and_then(|mc| mc.overflow) {
                scrollable_overflow_rect = ov;
            }
            let s = &slot.style;
            let margin = if s.margin == Style::DEFAULT.margin {
                Rect::ZERO
            } else {
                let mut m = s.margin.resolve_or_zero(parent_content_size.width, calc);
                if let Some(pw) = parent_content_size.width {
                    if s.margin.left.is_auto() || s.margin.right.is_auto() {
                        let non_auto = (if s.margin.left.is_auto() { 0.0 } else { m.left })
                            + (if s.margin.right.is_auto() {
                                0.0
                            } else {
                                m.right
                            });
                        let free = (pw - frag_size.width - non_auto).max(0.0);
                        match (s.margin.left.is_auto(), s.margin.right.is_auto()) {
                            (true, true) => {
                                m.left = free / 2.0;
                                m.right = free / 2.0;
                            }
                            (true, false) => m.left = free,
                            (false, true) => m.right = free,
                            (false, false) => {}
                        }
                    }
                }
                m
            };
            let scrollbar_size = Size {
                width: if s.overflow.y == Overflow::Scroll {
                    s.scrollbar_width
                } else {
                    0.0
                },
                height: if s.overflow.x == Overflow::Scroll {
                    s.scrollbar_width
                } else {
                    0.0
                },
            };
            let p_def_h = parent_hints.def_h;
            let fixed_w = !s.size.width.is_auto()
                || (parent_hints.flex_or_grid && (s.flex_grow > 0.0 || parent_hints.flex_col));
            let fixed_h = (!s.size.height.is_auto()
                && (!s.size.height.0.uses_percentage() || p_def_h))
                || (parent_hints.flex_col && s.flex_grow > 0.0 && p_def_h)
                || (parent_hints.flex_row
                    && p_def_h
                    && matches!(
                        s.align_self.or(parent_hints.align_items),
                        None | Some(AlignItems::Stretch)
                    ));
            let last_known = Size {
                width: fixed_w.then_some(frag_size.width),
                height: fixed_h.then_some(frag_size.height),
            };
            let layout = Layout {
                order: frag.index,
                location: offset,
                size: frag_size,
                scrollable_overflow_rect,
                scrollbar_size,
                border,
                padding,
                margin,
            };
            let replay_parent_size = Size {
                width: parent_content_size.width,
                height: p_def_h.then_some(parent_content_size.height).flatten(),
            };
            let node_input = LayoutInput {
                run_mode: RunMode::PerformLayout,
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Both,
                known_dimensions: last_known,
                parent_size: replay_parent_size,
                available_space: Size {
                    width: parent_content_size
                        .width
                        .map_or(AvailableSpace::MaxContent, AvailableSpace::Definite),
                    height: replay_parent_size
                        .height
                        .map_or(AvailableSpace::MaxContent, AvailableSpace::Definite),
                },
                vertical_margins_are_collapsible: Line {
                    start: false,
                    end: false,
                },
            };
            let saved_input = LayoutInput {
                known_dimensions: Size {
                    width: Some(frag_size.width),
                    height: Some(frag_size.height),
                },
                ..node_input
            };
            let node_output = LayoutOutput::from_sizes_and_baselines(
                frag_size,
                scrollable_overflow_rect,
                Baselines {
                    first: frag.baselines.first.map(from_unit),
                    last: frag.baselines.last.map(from_unit),
                },
            );
            child_hints =
                ParentHints::from_style(s, own_has_content_h, last_known.height.is_some());
            if slot.layout != layout && !slot.changed_queued {
                slot.changed_queued = true;
                push_change = true;
            }
            slot.dirty = false;
            slot.layout = layout;
            slot.unrounded = layout;
            slot.last_input = Some((node_input, node_output));
            slot.saved = Some((saved_input, node_output));
            if slot.style.rare.multicol.is_some() {
                let s = &slot.style;
                let pb_v = if s.box_sizing == BoxSizing::BorderBox {
                    padding.top + padding.bottom + border.top + border.bottom
                } else {
                    0.0
                };
                let min_h = s
                    .min_size
                    .height
                    .maybe_resolve(parent_content_size.height, calc)
                    .map(|v| (v - pb_v).max(0.0));
                let max_h = s
                    .max_size
                    .height
                    .maybe_resolve(parent_content_size.height, calc)
                    .map(|v| (v - pb_v).max(0.0));
                slot.multicol_bounds = (min_h, max_h);
            } else {
                slot.multicol_bounds = (None, None);
            }
        }
        if push_change {
            self.layout_changes.push(node_id);
        }
        child_hints
    }

    pub(super) fn record_layout(&mut self, node: NodeId, layout: Layout) {
        if let Ok(slot) = self.slot_mut(node) {
            let changed = slot.layout != layout;
            slot.layout = layout;
            slot.unrounded = layout;
            if changed && !slot.changed_queued {
                slot.changed_queued = true;
                self.layout_changes.push(node);
            }
        }
    }
    pub(super) fn measure_kernel_leaf<F>(
        &mut self,
        node: NodeId,
        known: [Option<LayoutUnit>; 2],
        parent_size: Size<Option<f32>>,
        is_layout: bool,
        needs_min: bool,
        measure: &mut F,
    ) -> LeafMetrics
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput + ?Sized,
    {
        let calc = self.calc_resolver;
        let Ok(slot) = self.slot_mut(node) else {
            return LeafMetrics::fixed([LayoutUnit::ZERO; 2]);
        };
        let style = &*slot.style;
        let ctx_opt = &mut slot.context;
        let padding = if style.padding == Style::DEFAULT.padding {
            Rect::ZERO
        } else {
            style.padding.resolve_or_zero(parent_size.width, calc)
        };
        let border = if style.border == Style::DEFAULT.border {
            Rect::ZERO
        } else {
            style.border.resolve_or_zero(parent_size.width, calc)
        };
        let pb_w = padding.left + padding.right + border.left + border.right;
        let pb_h = padding.top + padding.bottom + border.top + border.bottom;

        let mut invoke = |run_mode: RunMode,
                          sizing_mode: SizingMode,
                          axis: RequestedAxis,
                          known_bb: Size<Option<f32>>,
                          avail_space: Size<AvailableSpace>|
         -> LayoutOutput {
            let input = LayoutInput {
                run_mode,
                sizing_mode,
                axis,
                known_dimensions: known_bb,
                parent_size,
                available_space: avail_space,
                vertical_margins_are_collapsible: Line {
                    start: false,
                    end: false,
                },
            };
            (measure)(input, node, ctx_opt.as_mut(), style)
        };

        let known_bb = Size {
            width: known[0].map(|w| from_unit(w) + pb_w),
            height: known[1].map(|h| from_unit(h) + pb_h),
        };
        let avail_space = Size {
            width: known_bb
                .width
                .map_or(AvailableSpace::MaxContent, AvailableSpace::Definite),
            height: known_bb
                .height
                .map_or(AvailableSpace::MaxContent, AvailableSpace::Definite),
        };
        let out = invoke(
            if is_layout {
                RunMode::PerformLayout
            } else {
                RunMode::ComputeSize
            },
            SizingMode::InherentSize,
            RequestedAxis::Both,
            known_bb,
            avail_space,
        );
        let content_w = known[0].unwrap_or_else(|| to_unit((out.size.width - pb_w).max(0.0)));
        let content_h = known[1].unwrap_or_else(|| to_unit((out.size.height - pb_h).max(0.0)));

        let mut has_natural_size = true;
        let mut ratio = None;
        if style.item_is_replaced
            && known == [None, None]
            && content_w == LayoutUnit::ZERO
            && content_h == LayoutUnit::ZERO
        {
            let probe_w = 100.0_f32;
            let probe_out = invoke(
                RunMode::PerformLayout,
                SizingMode::InherentSize,
                RequestedAxis::Both,
                Size::NONE,
                Size {
                    width: AvailableSpace::Definite(probe_w + pb_w),
                    height: AvailableSpace::MaxContent,
                },
            );
            let pw = (probe_out.size.width - pb_w).max(0.0);
            let ph = (probe_out.size.height - pb_h).max(0.0);
            if pw > 0.0 && ph > 0.0 {
                has_natural_size = false;
                ratio = Some(f64::from(pw) / f64::from(ph));
            }
        }

        let (min_w, max_w) = if let Some(w) = known[0] {
            (w, w)
        } else if !has_natural_size {
            (LayoutUnit::ZERO, LayoutUnit::ZERO)
        } else if !needs_min {
            (content_w, content_w)
        } else {
            let min_out = invoke(
                RunMode::ComputeSize,
                SizingMode::ContentSize,
                RequestedAxis::Horizontal,
                Size::NONE,
                Size {
                    width: AvailableSpace::MinContent,
                    height: AvailableSpace::MaxContent,
                },
            );
            let min_u = to_unit((min_out.size.width - pb_w).max(0.0));
            let max_u = content_w.max(min_u);
            (min_u, max_u)
        };

        let baseline = out
            .baselines
            .first
            .map(|y| to_unit((y - padding.top - border.top).max(0.0)));

        LeafMetrics {
            size: [content_w, content_h],
            has_natural_size,
            contributions: [
                MinMaxSizes {
                    min_content: min_w,
                    max_content: max_w,
                },
                MinMaxSizes {
                    min_content: content_h,
                    max_content: content_h,
                },
            ],
            ratio,
            baseline,
        }
    }
}

pub(super) fn fragment_overflow_rect(frag: &exact_layout::Fragment) -> Rect<f32> {
    if let Some(scroll) = &frag.scroll {
        Rect {
            left: from_unit(scroll.overflow.x).min(0.0),
            top: from_unit(scroll.overflow.y).min(0.0),
            right: from_unit(scroll.overflow.x + scroll.overflow.width).max(0.0),
            bottom: from_unit(scroll.overflow.y + scroll.overflow.height).max(0.0),
        }
    } else {
        // Convert border-box-relative overflow to padding-box-origin coordinates.
        let origin_x = from_unit(frag.border.left);
        let origin_y = from_unit(frag.border.top);
        let left = (from_unit(frag.overflow.x) - origin_x).min(0.0);
        let top = (from_unit(frag.overflow.y) - origin_y).min(0.0);
        let right = (from_unit(frag.overflow.x + frag.overflow.width) - origin_x).max(0.0);
        let bottom = (from_unit(frag.overflow.y + frag.overflow.height) - origin_y).max(0.0);
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }
}

#[inline(always)]
pub(super) fn from_unit(u: LayoutUnit) -> f32 {
    (u.raw() as f32) * (1.0 / 64.0)
}

#[inline(always)]
pub(super) fn to_unit(px: f32) -> LayoutUnit {
    if !px.is_finite() {
        return LayoutUnit::ZERO;
    }
    LayoutUnit::from_f32(px, Rounding::NearestAway).unwrap_or(LayoutUnit::ZERO)
}

#[derive(Clone, Copy)]
struct ParentHints {
    def_h: bool,
    flex_or_grid: bool,
    flex_col: bool,
    flex_row: bool,
    align_items: Option<AlignItems>,
}

impl ParentHints {
    fn root() -> Self {
        Self {
            def_h: true,
            flex_or_grid: false,
            flex_col: false,
            flex_row: false,
            align_items: None,
        }
    }

    fn from_style(ps: &Style, has_content_h: bool, last_known_h: bool) -> Self {
        let def_h = (!ps.size.height.is_auto()
            && (!ps.size.height.0.uses_percentage() || has_content_h))
            || last_known_h;
        let is_flex = ps.display == Display::Flex;
        Self {
            def_h,
            flex_or_grid: is_flex || ps.display == Display::Grid,
            flex_col: is_flex
                && matches!(
                    ps.flex_direction,
                    FlexDirection::Column | FlexDirection::ColumnReverse
                ),
            flex_row: is_flex
                && matches!(
                    ps.flex_direction,
                    FlexDirection::Row | FlexDirection::RowReverse
                ),
            align_items: ps.align_items,
        }
    }
}

const EMPTY_LAYOUT: &Layout = &Layout::new();

impl<C> TraversePartialTree for TaffyTree<C> {
    type ChildIter<'a>
        = std::iter::Copied<std::slice::Iter<'a, NodeId>>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        self.slot(parent_node_id)
            .map(|s| s.children.as_slice())
            .unwrap_or(&[])
            .iter()
            .copied()
    }

    fn child_count(&self, parent_node_id: NodeId) -> usize {
        self.slot(parent_node_id)
            .map(|s| s.children.len())
            .unwrap_or(0)
    }

    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        self.slot(parent_node_id)
            .expect("invalid parent node")
            .children[child_index]
    }
}
