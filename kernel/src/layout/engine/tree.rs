//! Node tree CRUD and layout API backed by `exact-layout`.
use super::geometry::{Point, Rect, Size};
pub use super::leaf::compute_leaf_layout;
use super::style::{AvailableSpace, Style};
use crate::id::IdMap;
use std::rc::Rc;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u64);

impl From<u64> for NodeId {
    fn from(v: u64) -> Self {
        Self(v)
    }
}
impl From<usize> for NodeId {
    fn from(v: usize) -> Self {
        Self(v as u64)
    }
}
impl From<NodeId> for u64 {
    fn from(v: NodeId) -> Self {
        v.0
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LayoutError {
    InvalidInputNode(NodeId),
    InvalidParentNode(NodeId),
    InvalidChildNode(NodeId),
    InvalidChildIndex {
        parent: NodeId,
        child_index: usize,
        child_count: usize,
    },
    Engine(u8),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RunMode {
    PerformLayout,
    ComputeSize,
    PerformHiddenLayout,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SizingMode {
    ContentSize,
    InherentSize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RequestedAxis {
    Horizontal,
    Vertical,
    Both,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LayoutInput {
    pub run_mode: RunMode,
    pub sizing_mode: SizingMode,
    pub axis: RequestedAxis,
    pub known_dimensions: Size<Option<f32>>,
    pub parent_size: Size<Option<f32>>,
    pub available_space: Size<AvailableSpace>,
}

impl LayoutInput {
    pub const HIDDEN: Self = Self {
        run_mode: RunMode::PerformHiddenLayout,
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Both,
        known_dimensions: Size::NONE,
        parent_size: Size::NONE,
        available_space: Size {
            width: AvailableSpace::MaxContent,
            height: AvailableSpace::MaxContent,
        },
    };
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Baselines {
    pub first_baselines: Point<Option<f32>>,
}

impl Baselines {
    pub const NONE: Self = Self {
        first_baselines: Point { x: None, y: None },
    };

    pub fn from_first(y: Option<f32>) -> Self {
        Self {
            first_baselines: Point { x: None, y },
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LayoutOutput {
    pub size: Size<f32>,
    pub content_size: Size<f32>,
    pub scrollable_overflow_rect: Rect<f32>,
    pub baselines: Baselines,
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub order: u32,
    pub location: Point<f32>,
    pub size: Size<f32>,
    pub content_size: Size<f32>,
    pub scrollable_overflow_rect: Rect<f32>,
    pub scrollbar_size: Size<f32>,
    pub border: Rect<f32>,
    pub padding: Rect<f32>,
    pub margin: Rect<f32>,
}

/// Kept for API compatibility with `kernel::layout::size_cache`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum SizeCachePolicy {
    #[default]
    All,
    Nine,
    Off,
}

/// Kept for API compatibility with `kernel::layout::size_cache`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SizeCacheCounts {
    pub computed: usize,
    pub repeated: usize,
    pub passes: usize,
    pub max_answers: usize,
    pub stopped_replays: usize,
    pub replayed_max_answers: usize,
}

pub trait TraversePartialTree {
    type ChildIter<'a>: Iterator<Item = NodeId>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_>;
    fn child_count(&self, parent_node_id: NodeId) -> usize;
    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId;
}

#[derive(Clone, Debug)]
pub(super) struct NodeData<C> {
    pub(super) style: Rc<Style>,
    pub(super) children: Vec<NodeId>,
    pub(super) parent: Option<NodeId>,
    pub(super) context: Option<C>,
    pub(super) layout: Layout,
    pub(super) dirty: bool,
    pub(super) changed_queued: bool,
    pub(super) track_input: bool,
    pub(super) memo_root: bool,
    pub(super) last_input: Option<(LayoutInput, LayoutOutput)>,
    pub(super) saved: Option<(LayoutInput, LayoutOutput)>,
    pub(super) grid_origin: Option<Point<f32>>,
    pub(super) multicol_bounds: (Option<f32>, Option<f32>),
}

/// Drop-in node tree backed by `exact-layout`'s solvers.
pub struct Tree<C = ()> {
    nodes: Vec<Option<NodeData<C>>>,
    free: Vec<u32>,
    generations: Vec<u32>,
    live: usize,
    pub(super) calc_resolver: fn(*const (), f32) -> f32,
    pub(super) changed: Vec<NodeId>,
    hoisted: IdMap<NodeId, Vec<NodeId>>,
    memo_enabled: bool,
    size_cache_policy: SizeCachePolicy,
    pub(super) track_size_computations: bool,
    pub(super) size_cache_counts: SizeCacheCounts,
}

impl<C: core::fmt::Debug> core::fmt::Debug for Tree<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Tree")
            .field("live", &self.live)
            .field("nodes", &self.nodes)
            .finish()
    }
}

impl<C: Clone> Clone for Tree<C> {
    fn clone(&self) -> Self {
        Self {
            nodes: self.nodes.clone(),
            free: self.free.clone(),
            generations: self.generations.clone(),
            live: self.live,
            calc_resolver: self.calc_resolver,
            changed: self.changed.clone(),
            hoisted: self.hoisted.clone(),
            memo_enabled: self.memo_enabled,
            size_cache_policy: self.size_cache_policy,
            track_size_computations: self.track_size_computations,
            size_cache_counts: self.size_cache_counts,
        }
    }
}

impl<C> Default for Tree<C> {
    fn default() -> Self {
        Self::new()
    }
}

fn default_calc(_: *const (), _: f32) -> f32 {
    0.0
}

fn pack_id(index: u32, gen: u32) -> NodeId {
    NodeId(((gen as u64) << 32) | (index as u64))
}

fn unpack_id(id: NodeId) -> (usize, u32) {
    ((id.0 & 0xffff_ffff) as usize, (id.0 >> 32) as u32)
}

impl<C> Tree<C> {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            generations: Vec::new(),
            live: 0,
            calc_resolver: default_calc,
            changed: Vec::new(),
            hoisted: IdMap::default(),
            memo_enabled: false,
            size_cache_policy: SizeCachePolicy::All,
            track_size_computations: false,
            size_cache_counts: SizeCacheCounts::default(),
        }
    }

    pub fn disable_rounding(&mut self) {}

    pub fn set_calc_resolver(&mut self, resolver: fn(*const (), f32) -> f32) {
        self.calc_resolver = resolver;
    }

    pub fn track_size_computations(&mut self, on: bool) {
        self.track_size_computations = on;
    }

    pub fn set_size_cache_policy(&mut self, policy: SizeCachePolicy) {
        self.size_cache_policy = policy;
    }

    pub fn reset_size_cache_counts(&mut self) {
        self.size_cache_counts = SizeCacheCounts::default();
    }

    pub fn size_cache_counts(&self) -> SizeCacheCounts {
        self.size_cache_counts
    }

    pub fn size_cache_history(&self) -> (usize, usize) {
        (0, 0)
    }

    pub fn size_cache_occupancy(&self) -> impl Iterator<Item = (NodeId, usize)> + '_ {
        core::iter::empty()
    }

    pub fn size_cache_peaks(&self) -> impl Iterator<Item = (NodeId, usize)> + '_ {
        core::iter::empty()
    }

    pub fn size_cache_bytes(&self) -> usize {
        0
    }

    pub fn enable_memo(&mut self, on: bool) {
        self.memo_enabled = on;
    }

    pub fn forget_memo(&mut self) {}

    pub fn set_memo_root(&mut self, node: NodeId, on: bool) {
        if let Some(n) = self.node_mut(node) {
            n.memo_root = on;
        }
    }

    pub fn memo_counts(&self) -> (usize, usize) {
        (0, 0)
    }

    pub fn set_hoisted_absolutes(&mut self, owners: IdMap<NodeId, Vec<NodeId>>) {
        self.hoisted = owners;
    }

    pub fn total_node_count(&self) -> usize {
        self.live
    }

    pub(super) fn node(&self, id: NodeId) -> Option<&NodeData<C>> {
        let (idx, gen) = unpack_id(id);
        if self.generations.get(idx).copied() != Some(gen) {
            return None;
        }
        self.nodes.get(idx).and_then(|o| o.as_ref())
    }

    pub(super) fn node_mut(&mut self, id: NodeId) -> Option<&mut NodeData<C>> {
        let (idx, gen) = unpack_id(id);
        if self.generations.get(idx).copied() != Some(gen) {
            return None;
        }
        self.nodes.get_mut(idx).and_then(|o| o.as_mut())
    }

    fn alloc(&mut self, style: Rc<Style>, context: Option<C>) -> NodeId {
        let idx = if let Some(free) = self.free.pop() {
            free as usize
        } else {
            let idx = self.nodes.len();
            self.nodes.push(None);
            self.generations.push(1);
            idx
        };
        let gen = self.generations[idx];
        self.nodes[idx] = Some(NodeData {
            style,
            children: Vec::new(),
            parent: None,
            context,
            layout: Layout::default(),
            dirty: true,
            changed_queued: false,
            track_input: false,
            memo_root: false,
            last_input: None,
            saved: None,
            grid_origin: None,
            multicol_bounds: (None, None),
        });
        self.live += 1;
        pack_id(idx as u32, gen)
    }

    pub fn new_leaf(&mut self, style: impl Into<Rc<Style>>) -> Result<NodeId, LayoutError> {
        Ok(self.alloc(style.into(), None))
    }

    pub fn new_leaf_with_context(
        &mut self,
        style: impl Into<Rc<Style>>,
        context: C,
    ) -> Result<NodeId, LayoutError> {
        Ok(self.alloc(style.into(), Some(context)))
    }

    pub fn new_with_children(
        &mut self,
        style: impl Into<Rc<Style>>,
        children: &[NodeId],
    ) -> Result<NodeId, LayoutError> {
        let node = self.alloc(style.into(), None);
        self.set_children(node, children)?;
        Ok(node)
    }

    pub fn remove(&mut self, id: NodeId) -> Result<NodeId, LayoutError> {
        let (idx, gen) = unpack_id(id);
        if self.generations.get(idx).copied() != Some(gen) {
            return Err(LayoutError::InvalidInputNode(id));
        }
        let Some(data) = self.nodes[idx].take() else {
            return Err(LayoutError::InvalidInputNode(id));
        };
        if let Some(parent) = data.parent {
            if let Some(p) = self.node_mut(parent) {
                p.children.retain(|&c| c != id);
            }
            let _ = self.mark_dirty(parent);
        }
        for child in data.children {
            if let Some(c) = self.node_mut(child) {
                if c.parent == Some(id) {
                    c.parent = None;
                }
            }
        }
        self.generations[idx] = self.generations[idx].wrapping_add(1).max(1);
        self.free.push(idx as u32);
        self.live -= 1;
        if data.changed_queued {
            self.changed.retain(|&n| n != id);
        }
        Ok(id)
    }

    pub fn style(&self, id: NodeId) -> Result<&Style, LayoutError> {
        self.node(id)
            .map(|n| n.style.as_ref())
            .ok_or(LayoutError::InvalidInputNode(id))
    }

    pub fn set_style_unmarked(&mut self, id: NodeId, style: Rc<Style>) {
        if let Some(n) = self.node_mut(id) {
            n.style = style;
        }
    }

    pub fn track_layout_input(&mut self, id: NodeId, track: bool) {
        if let Some(n) = self.node_mut(id) {
            n.track_input = track;
            if !track {
                n.last_input = None;
                n.saved = None;
            }
        }
    }

    pub fn last_layout_input(&self, id: NodeId) -> Option<(LayoutInput, LayoutOutput)> {
        self.node(id)?.last_input
    }

    pub fn saved_layout(&self, id: NodeId) -> Option<(LayoutInput, LayoutOutput)> {
        self.node(id)?.saved
    }

    pub fn get_node_context(&self, id: NodeId) -> Option<&C> {
        self.node(id)?.context.as_ref()
    }

    pub fn get_node_context_mut(&mut self, id: NodeId) -> Option<&mut C> {
        self.node_mut(id)?.context.as_mut()
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }

    pub fn children(&self, id: NodeId) -> Result<Vec<NodeId>, LayoutError> {
        self.node(id)
            .map(|n| n.children.clone())
            .ok_or(LayoutError::InvalidParentNode(id))
    }

    pub fn set_children(&mut self, parent: NodeId, children: &[NodeId]) -> Result<(), LayoutError> {
        if self.node(parent).is_none() {
            return Err(LayoutError::InvalidParentNode(parent));
        }
        for &c in children {
            if self.node(c).is_none() {
                return Err(LayoutError::InvalidChildNode(c));
            }
        }
        let old = self.node(parent).unwrap().children.clone();
        for old_child in old {
            if let Some(c) = self.node_mut(old_child) {
                if c.parent == Some(parent) {
                    c.parent = None;
                }
            }
        }
        for &child in children {
            let prev_parent = self.node(child).and_then(|c| c.parent);
            if let Some(pp) = prev_parent.filter(|&pp| pp != parent) {
                if let Some(p) = self.node_mut(pp) {
                    p.children.retain(|&x| x != child);
                }
                let _ = self.mark_dirty(pp);
            }
            if let Some(c) = self.node_mut(child) {
                c.parent = Some(parent);
            }
        }
        if let Some(p) = self.node_mut(parent) {
            p.children = children.to_vec();
        }
        let _ = self.mark_dirty(parent);
        Ok(())
    }

    pub fn set_children_unmarked(&mut self, parent: NodeId, children: &[NodeId]) -> bool {
        if self.node(parent).is_none() || children.iter().any(|&c| self.node(c).is_none()) {
            return false;
        }
        for &c in children {
            if let Some(pp) = self.node(c).and_then(|n| n.parent) {
                if pp != parent {
                    return false;
                }
            }
        }
        let old = self.node(parent).unwrap().children.clone();
        for old_child in old {
            if let Some(c) = self.node_mut(old_child) {
                if c.parent == Some(parent) {
                    c.parent = None;
                }
            }
        }
        for &child in children {
            if let Some(c) = self.node_mut(child) {
                c.parent = Some(parent);
            }
        }
        if let Some(p) = self.node_mut(parent) {
            p.children = children.to_vec();
        }
        true
    }

    pub fn mark_dirty(&mut self, id: NodeId) -> Result<(), LayoutError> {
        if self.node(id).is_none() {
            return Err(LayoutError::InvalidInputNode(id));
        }
        let mut cur = Some(id);
        while let Some(n) = cur {
            if let Some(data) = self.node_mut(n) {
                data.dirty = true;
                data.last_input = None;
                data.saved = None;
                cur = data.parent;
            } else {
                break;
            }
        }
        Ok(())
    }

    pub fn mark_dirty_to(&mut self, id: NodeId, stop: NodeId) {
        let mut cur = Some(id);
        while let Some(n) = cur {
            if let Some(data) = self.node_mut(n) {
                data.dirty = true;
                if n == stop {
                    break;
                }
                data.last_input = None;
                data.saved = None;
                cur = data.parent;
            } else {
                break;
            }
        }
    }

    pub fn dirty(&self, id: NodeId) -> Result<bool, LayoutError> {
        self.node(id)
            .map(|n| n.dirty)
            .ok_or(LayoutError::InvalidInputNode(id))
    }

    pub fn layout(&self, id: NodeId) -> Result<&Layout, LayoutError> {
        self.node(id)
            .map(|n| &n.layout)
            .ok_or(LayoutError::InvalidInputNode(id))
    }

    pub fn unrounded_layout(&self, id: NodeId) -> &Layout {
        static ZERO: Layout = Layout {
            order: 0,
            location: Point::ZERO,
            size: Size::ZERO,
            content_size: Size::ZERO,
            scrollable_overflow_rect: Rect::ZERO,
            scrollbar_size: Size::ZERO,
            border: Rect::ZERO,
            padding: Rect::ZERO,
            margin: Rect::ZERO,
        };
        self.node(id).map_or(&ZERO, |n| &n.layout)
    }

    pub fn take_layout_changes(&mut self) -> Vec<NodeId> {
        let out = core::mem::take(&mut self.changed);
        for &id in &out {
            if let Some(n) = self.node_mut(id) {
                n.changed_queued = false;
            }
        }
        out
    }

    pub fn grid_origin(&self, id: NodeId) -> Option<Point<f32>> {
        self.node(id)?.grid_origin
    }

    pub fn multicol_bounds(&self, id: NodeId) -> (Option<f32>, Option<f32>) {
        self.node(id).map_or((None, None), |n| n.multicol_bounds)
    }

    pub fn compute_layout(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
    ) -> Result<(), LayoutError> {
        let calc = self.calc_resolver;
        self.compute_layout_with_measure(root, available_space, |inputs, _, _, style| {
            compute_leaf_layout(inputs, style, calc, |_, _| Size::ZERO)
        })
    }

    pub fn compute_layout_with_measure<F>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        mut measure_function: F,
    ) -> Result<(), LayoutError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput,
    {
        if self.node(root).is_none() {
            return Err(LayoutError::InvalidInputNode(root));
        }
        if !self.dirty(root).unwrap_or(true)
            && self
                .node(root)
                .and_then(|n| n.last_input)
                .is_some_and(|(inp, _)| inp.available_space == available_space)
        {
            return Ok(());
        }
        self.run_exact_layout(root, available_space, None, &mut measure_function)
    }

    pub fn compute_boundary_with_measure<F>(
        &mut self,
        root: NodeId,
        input: LayoutInput,
        mut measure_function: F,
    ) -> LayoutOutput
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput,
    {
        let _ = self.run_exact_layout(
            root,
            input.available_space,
            Some(input),
            &mut measure_function,
        );
        let l = self.layout(root).copied().unwrap_or_default();
        let baselines = self
            .node(root)
            .and_then(|n| n.saved.or(n.last_input))
            .map_or(Baselines::NONE, |(_, out)| out.baselines);
        LayoutOutput {
            size: l.size,
            content_size: l.size,
            scrollable_overflow_rect: l.scrollable_overflow_rect,
            baselines,
        }
    }

    pub(super) fn mark_hidden_subtree(&mut self, root: NodeId) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let (queue, children) = if let Some(n) = self.node_mut(id) {
                let prev = n.layout;
                n.layout = Layout::default();
                n.dirty = false;
                let queue = prev != n.layout && !n.changed_queued;
                if queue {
                    n.changed_queued = true;
                }
                (queue, n.children.clone())
            } else {
                continue;
            };
            if queue {
                self.changed.push(id);
            }
            stack.extend(children);
        }
    }
}

impl<C> TraversePartialTree for Tree<C> {
    type ChildIter<'a>
        = std::vec::IntoIter<NodeId>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        self.node(parent_node_id)
            .map_or_else(Vec::new, |n| n.children.clone())
            .into_iter()
    }

    fn child_count(&self, parent_node_id: NodeId) -> usize {
        self.node(parent_node_id).map_or(0, |n| n.children.len())
    }

    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        self.node(parent_node_id)
            .and_then(|n| n.children.get(child_index).copied())
            .expect("valid child index")
    }
}
