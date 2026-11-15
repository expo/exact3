//! Layout traversal and memo replay over the retained tree.
use super::*;

/// View over the Taffy tree that holds the tree itself along with a reference to the context
/// and implements LayoutTree. This allows the context to be stored outside of the TaffyTree struct
/// which makes the lifetimes of the context much more flexible.
pub(crate) struct TaffyView<'t, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    /// A reference to the TaffyTree
    pub(crate) taffy: &'t mut TaffyTree<NodeContext>,
    /// The context provided for passing to measure functions if layout is run over this struct
    pub(crate) measure_function: MeasureFunction,
    /// EXACT PATCH 29: the marked root's layout being recorded, if one is.
    pub(crate) rec: Option<Box<Recorder>>,
    /// A recorded layout read what its trace cannot hold.
    pub(crate) poison: core::cell::Cell<bool>,
    /// A marked root is being replayed or recorded: one inside it is an
    /// ordinary box.
    pub(crate) memoizing: bool,
}

impl<'t, NodeContext, MeasureFunction> TaffyView<'t, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    /// A view of `taffy` whose leaves `measure_function` measures.
    pub(crate) fn over(taffy: &'t mut TaffyTree<NodeContext>, measure_function: MeasureFunction) -> Self {
        TaffyView { taffy, measure_function, rec: None, poison: core::cell::Cell::new(false), memoizing: false }
    }
}

impl<NodeContext, MeasureFunction> TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    #[inline(always)]
    /// Unified implementation that both `LayoutPartialTree::compute_child_layout`
    /// and `LayoutBlockContainer::compute_block_child_layout` delegate to.
    fn compute_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        #[cfg(feature = "block_layout")] block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
        if self.rec.is_some() {
            return self.recorded_child_layout(node_id, inputs, block_ctx);
        }
        // If RunMode is PerformHiddenLayout then this indicates that an ancestor node is `Display::None`
        // and thus that we should lay out this node using hidden layout regardless of it's own display style.
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            debug_log!("HIDDEN");
            return compute_hidden_layout(self, node_id);
        }

        // We run the following wrapped in "compute_cached_layout", which will check the cache for an entry matching the node and inputs and:
        //   - Return that entry if exists
        //   - Else call the passed closure (below) to compute the result
        //
        // If there was no cache match and a new result needs to be computed then that result will be added to the cache
        compute_cached_layout(self, node_id, inputs, |tree, node_id, inputs| {
            let display_mode = tree.taffy.nodes[node_id.into()].style.display;
            let has_children = tree.child_count(node_id) > 0;

            debug_log!(display_mode);
            debug_log_node!(inputs);

            // EXACT PATCH 16: a replaced element that holds children (a canvas
            // laying out its subtree) is sized by the measure function, as a
            // leaf; its children are then laid out in that box, as an
            // independent formatting context, and never size it.
            let node_key = node_id.into();
            if has_children
                && display_mode != Display::None
                && tree.taffy.nodes[node_key].style.item_is_replaced
                && tree.taffy.nodes[node_key].has_context
            {
                let style = &tree.taffy.nodes[node_key].style;
                let node_context = tree.taffy.node_context_data.get_mut(node_key);
                let leaf = (tree.measure_function)(inputs, node_id, node_context, style);
                if inputs.run_mode != RunMode::PerformLayout {
                    tree.taffy.size_counts.computed(node_id, &inputs, &leaf);
                    return leaf;
                }
                let inputs = LayoutInput { known_dimensions: leaf.size.map(Some), ..inputs };
                let children = match display_mode {
                    #[cfg(feature = "flexbox")]
                    Display::Flex => compute_flexbox_layout(tree, node_id, inputs),
                    #[cfg(feature = "grid")]
                    Display::Grid => compute_grid_layout(tree, node_id, inputs),
                    #[cfg(feature = "block_layout")]
                    _ => compute_block_layout(tree, node_id, inputs, None),
                    #[cfg(not(feature = "block_layout"))]
                    _ => leaf,
                };
                return LayoutOutput { scrollable_overflow_rect: children.scrollable_overflow_rect, ..leaf };
            }

            // EXACT PATCH 29: a marked root that establishes its own formatting
            // context (so nothing of its parent's reaches its algorithm).
            #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
            if tree.taffy.nodes[node_key].memo_root
                && has_children
                && !tree.memoizing
                && !tree.taffy.memo.off
                && matches!(display_mode, Display::Flex | Display::Grid)
            {
                return tree.memo_layout(node_id, inputs);
            }

            // Dispatch to a layout algorithm based on the node's display style and whether the node has children or not.
            let output = match (display_mode, has_children) {
                (Display::None, _) => compute_hidden_layout(tree, node_id),
                #[cfg(feature = "block_layout")]
                (Display::Block, true) => compute_block_layout(tree, node_id, inputs, block_ctx),
                #[cfg(feature = "block_layout")]
                (Display::FlowRoot, true) => compute_block_layout(tree, node_id, inputs, None),
                #[cfg(feature = "flexbox")]
                (Display::Flex, true) => compute_flexbox_layout(tree, node_id, inputs),
                #[cfg(feature = "grid")]
                (Display::Grid, true) => compute_grid_layout(tree, node_id, inputs),
                (_, false) => {
                    let node_key = node_id.into();
                    // EXACT PATCH 30: a multi-column leaf (a paragraph) reports its height
                    // bounds as the block path does
                    #[cfg(feature = "block_layout")]
                    {
                        let style = &*tree.taffy.nodes[node_key].style;
                        let bounds = (inputs.run_mode == RunMode::PerformLayout && style.rare.multicol.is_some())
                            .then(|| crate::compute::leaf::height_bounds(&inputs, style, tree.taffy.calc_resolver));
                        if let Some((min, max)) = bounds {
                            tree.set_multicol_bounds(node_id, min, max);
                        }
                    }
                    let style = &tree.taffy.nodes[node_key].style;
                    let has_context = tree.taffy.nodes[node_key].has_context;
                    let node_context = has_context.then(|| tree.taffy.node_context_data.get_mut(node_key)).flatten();
                    (tree.measure_function)(inputs, node_id, node_context, style)
                }
            };
            tree.taffy.size_counts.computed(node_id, &inputs, &output);
            output
        })
    }

    /// EXACT PATCH 29: note that a recorded layout read `node`'s style or
    /// child count. A trace holds those of a visited box and of its
    /// children; anything else it could not prove again, so it is dropped.
    #[inline(always)]
    fn reads(&self, node: NodeId) {
        if let Some(rec) = &self.rec {
            if !rec.read(node) {
                self.poison.set(true);
            }
        }
    }

    /// The same for `node`'s children: a trace holds a visited box's.
    #[inline(always)]
    fn reads_children(&self, node: NodeId) {
        if let Some(rec) = &self.rec {
            if !rec.visited(node) {
                self.poison.set(true);
            }
        }
    }

    /// Whether `node` under `inputs` is computed by a container algorithm
    /// (so a recorded layout visits it) rather than answered whole.
    fn computes(&self, node_id: NodeId, inputs: &LayoutInput) -> bool {
        let node = &self.taffy.nodes[node_id.into()];
        self.taffy.child_count(node_id) > 0
            && node.style.display != Display::None
            && inputs.run_mode != RunMode::PerformHiddenLayout
            && !(node.style.item_is_replaced && node.has_context)
    }

    /// A box's layout computed outside the trace being recorded: the trace
    /// holds its answer only.
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn outside(&mut self, node_id: NodeId, inputs: LayoutInput, block_ctx: Option<&mut BlockContext<'_>>) -> LayoutOutput {
        let rec = self.rec.take();
        let output = self.compute_child_layout(node_id, inputs, block_ctx);
        self.rec = rec;
        output
    }

    /// [`Self::compute_child_layout`] inside a recorded layout.
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn recorded_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        let Some(node) = self.rec.as_mut().and_then(|rec| rec.index(node_id)) else {
            self.poison.set(true);
            return self.outside(node_id, inputs, block_ctx);
        };
        // A leaf, a hidden or replaced box, or an answer its cache holds.
        let cached = inputs.run_mode != RunMode::PerformHiddenLayout
            && self.taffy.cache_get(node_id, &inputs).is_some();
        if cached || !self.computes(node_id, &inputs) {
            let output = self.outside(node_id, inputs, block_ctx);
            if let Some(rec) = self.rec.as_mut() {
                // Asked before in this layout: the same answer, whether its
                // cache still holds it or it was measured again.
                if inputs.run_mode == RunMode::PerformHiddenLayout || !rec.repeats(node, &inputs) {
                    rec.answered(node, &inputs, &output);
                    rec.events.push(Event::Query { node, input: inputs, output });
                }
            }
            return output;
        }
        let output = self.visit(node_id, node, inputs, block_ctx);
        self.taffy.size_counts.computed(node_id, &inputs, &output);
        self.taffy.cache_store(node_id, &inputs, output);
        if let Some(rec) = self.rec.as_mut() {
            rec.answered(node, &inputs, &output);
            rec.events.push(Event::Store { node, input: inputs, output });
        }
        output
    }

    /// Compute a container inside a recorded layout: what its algorithm
    /// reads of it and of its children first, then the algorithm.
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn visit(
        &mut self,
        node_id: NodeId,
        node: u32,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        let taffy = &*self.taffy;
        let style = taffy.nodes[node_id.into()].style.clone();
        let display = style.display;
        if let Some(rec) = self.rec.as_mut() {
            let first = rec.visit(node_id);
            let kids: Rc<[Kid]> = match first {
                Some(_) => taffy.children[node_id.into()]
                    .iter()
                    .map(|&child| {
                        rec.child(child);
                        Kid {
                            style: taffy.nodes[child.into()].style.clone(),
                            children: taffy.child_count(child) as u32,
                        }
                    })
                    .collect(),
                None => Rc::from([]),
            };
            rec.events.push(Event::Visit { node, input: inputs, style, first: first.unwrap_or(NONE), kids });
        }
        match display {
            Display::Flex => compute_flexbox_layout(self, node_id, inputs),
            Display::Grid => compute_grid_layout(self, node_id, inputs),
            Display::Block => compute_block_layout(self, node_id, inputs, block_ctx),
            _ => compute_block_layout(self, node_id, inputs, None),
        }
    }

    /// The layout of a marked root whose cache has no answer: a replay of a
    /// trace it matches step for step, else its algorithm, recorded.
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn memo_layout(&mut self, root: NodeId, inputs: LayoutInput) -> LayoutOutput {
        let mut memo = core::mem::take(&mut self.taffy.memo);
        self.memoizing = true;
        let attempt = memo.attempt();
        let replayed = if attempt { self.replay(&mut memo, root, inputs) } else { None };
        let output = match replayed {
            Some(output) => {
                memo.hit();
                output
            }
            None if attempt => {
                self.poison.set(false);
                self.rec = Some(Box::new(Recorder::new(root)));
                let output = self.visit(root, 0, inputs, None);
                if let Some(mut rec) = self.rec.take() {
                    if !rec.poisoned && !self.poison.get() {
                        rec.events.push(Event::End { output });
                        memo.insert(core::mem::take(&mut rec.events));
                    }
                }
                output
            }
            None if self.taffy.nodes[root.into()].style.display == Display::Grid => {
                compute_grid_layout(self, root, inputs)
            }
            None => compute_flexbox_layout(self, root, inputs),
        };
        if replayed.is_none() {
            self.taffy.size_counts.computed(root, &inputs, &output);
        }
        self.memoizing = false;
        self.taffy.memo = memo;
        output
    }

    /// Walk the traces from their start, proving each step on `root`'s
    /// subtree and making its writes; the root's output where a trace ends.
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn replay(&mut self, memo: &mut Memo, root: NodeId, inputs: LayoutInput) -> Option<LayoutOutput> {
        let mut nodes = core::mem::take(&mut memo.nodes);
        let mut overflows = core::mem::take(&mut memo.overflows);
        nodes.clear();
        nodes.push(root);
        overflows.clear();
        let mut stored = core::mem::take(&mut memo.stored);
        stored.clear();
        let mut at = memo.first;
        let output = loop {
            if at == NONE {
                break None;
            }
            match &memo.steps[at as usize].event {
                Event::Store { node, input, output } => {
                    self.taffy.cache_store(nodes[*node as usize], input, *output);
                    stored.push(nodes[*node as usize]);
                    if input.run_mode == RunMode::PerformLayout {
                        if let Some(overflow) = overflows.get_mut(*node as usize) {
                            *overflow = None;
                        }
                    }
                }
                Event::InvalidateLayout { node } => self.taffy.invalidate_final_layout_ancestors(nodes[*node as usize]),
                Event::Layout { node, layout } => {
                    // The overflow the box gave this time, where it was asked.
                    let mut layout = *layout;
                    if let Some(Some(overflow)) = overflows.get(*node as usize) {
                        layout.scrollable_overflow_rect = *overflow;
                    }
                    self.set_unrounded_layout(nodes[*node as usize], &layout);
                }
                Event::Static { node, position } => self.set_static_position(nodes[*node as usize], *position),
                Event::Bounds { node, min, max } => self.set_multicol_bounds(nodes[*node as usize], *min, *max),
                Event::Origin { node, origin } => self.set_grid_origin(nodes[*node as usize], *origin),
                Event::End { output } => break Some(*output),
                Event::Visit { .. } | Event::Query { .. } => {
                    let root = (at == memo.first).then_some(inputs);
                    match self.outcome(memo, at, &mut nodes, root) {
                        Some((step, answer)) => {
                            at = step;
                            if let (Some(answer), Some((node, input))) = (answer, memo.steps[at as usize].event.call()) {
                                if input.run_mode == RunMode::PerformLayout {
                                    if overflows.len() <= node as usize {
                                        overflows.resize(node as usize + 1, None);
                                    }
                                    overflows[node as usize] = Some(answer.scrollable_overflow_rect);
                                }
                            }
                        }
                        None => break None,
                    }
                }
            }
            at = memo.steps[at as usize].next;
        };
        // The layout that follows a replay that stopped is recorded as it
        // would be had no replay run: the containers the replay finished
        // are computed again, not found in their caches (each is stored
        // again as that layout passes it: what the replay did, it does).
        if output.is_none() {
            if self.taffy.size_counts.enabled && !stored.is_empty() { self.taffy.size_counts.counts.stopped_replays += 1; }
            for &node in &stored {
                self.taffy.nodes[node.into()].cache.clear();
                self.taffy.size_counts.clear(node);
            }
        }
        if output.is_some() && self.taffy.size_counts.enabled {
            let most = nodes.iter().map(|&node| self.taffy.nodes[node.into()].cache.size_answers()).max().unwrap_or(0);
            self.taffy.size_counts.counts.replayed_max_answers = self.taffy.size_counts.counts.replayed_max_answers.max(most);
        }
        memo.nodes = nodes;
        memo.overflows = overflows;
        memo.stored = stored;
        output
    }

    /// The outcome, among those recorded at `head`'s place, that this tree
    /// gives: a visit whose box and children have the recorded styles, or
    /// the answer the box gives when asked (returned with it). `root`: the
    /// place is the root's (its outcomes differ in their inputs too).
    #[cfg(all(feature = "flexbox", feature = "grid", feature = "block_layout"))]
    fn outcome(
        &mut self,
        memo: &Memo,
        head: u32,
        nodes: &mut Vec<NodeId>,
        root: Option<LayoutInput>,
    ) -> Option<(u32, Option<LayoutOutput>)> {
        let (node, input) = match root {
            Some(inputs) => (0, inputs),
            None => memo.steps[head as usize].event.call().map(|(node, input)| (node, *input))?,
        };
        let id = *nodes.get(node as usize)?;
        let computes = self.computes(id, &input);
        // Asked for real where the box answers without its algorithm
        // running here, as the layout this replays would ask it.
        let held = match (computes, root) {
            (true, None) => self.taffy.cache_get(id, &input),
            _ => None,
        };
        let cached = held.is_some();
        let mut answer = if computes { held } else { Some(self.compute_child_layout(id, input, None)) };
        // An answer the box gives is the outcome where one recorded equals
        // it; a box with none (a container its cache does not answer) is
        // visited.
        let find = |view: &Self, answer: Option<LayoutOutput>, nodes: &mut Vec<NodeId>| {
            let mut at = head;
            while at != NONE {
                let step = &memo.steps[at as usize];
                match &step.event {
                    Event::Query { node: n, input: i, output } => {
                        if *n == node && *i == input && answer.is_some_and(|a| crate::tree::memo::same_answer(&input, &a, output)) {
                            return Some((at, answer));
                        }
                    }
                    Event::Visit { node: n, input: i, style, first, kids } => {
                        if answer.is_none()
                            && computes
                            && *n == node
                            && *i == input
                            && view.visits(id, style, *first, kids, nodes)
                        {
                            return Some((at, None));
                        }
                    }
                    _ => {}
                }
                at = step.alt;
            }
            None
        };
        if let Some(found) = find(self, answer, nodes) {
            return Some(found);
        }
        // A container its cache answered, unlike any answer recorded: as
        // one visited, where one like it was.
        if cached {
            return find(self, None, nodes);
        }
        let mut asked = false;
        let mut at = head;
        while at != NONE {
            asked |= matches!(memo.steps[at as usize].event, Event::Query { .. });
            at = memo.steps[at as usize].alt;
        }
        if asked && answer.is_none() && root.is_none() && self.taffy.nodes[id.into()].style.display != Display::Block {
            answer = Some(self.compute_child_layout(id, input, None));
            return find(self, answer, nodes);
        }
        None
    }

    /// Whether `id` and its children are what a recorded visit read; its
    /// children then take their indices.
    fn visits(&self, id: NodeId, style: &Rc<Style>, first: u32, kids: &[Kid], nodes: &mut Vec<NodeId>) -> bool {
        let taffy = &*self.taffy;
        if !crate::tree::memo::same_style(&taffy.nodes[id.into()].style, style) {
            return false;
        }
        if first == NONE {
            return true;
        }
        let children = &taffy.children[id.into()];
        if nodes.len() != first as usize
            || children.len() != kids.len()
            || !children.iter().zip(kids).all(|(&child, kid)| {
                taffy.child_count(child) as u32 == kid.children
                    && crate::tree::memo::same_style(&taffy.nodes[child.into()].style, &kid.style)
            })
        {
            return false;
        }
        nodes.extend(children.iter().copied());
        true
    }
}

// TraversePartialTree impl for TaffyView
impl<NodeContext, MeasureFunction> TraversePartialTree for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    type ChildIter<'a>
        = TaffyTreeChildIter<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        self.reads_children(parent_node_id);
        self.taffy.child_ids(parent_node_id)
    }

    #[inline(always)]
    fn child_count(&self, parent_node_id: NodeId) -> usize {
        self.reads(parent_node_id);
        self.taffy.child_count(parent_node_id)
    }

    #[inline(always)]
    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        self.reads_children(parent_node_id);
        self.taffy.get_child_id(parent_node_id, child_index)
    }
}

// TraverseTree impl for TaffyView
impl<NodeContext, MeasureFunction> TraverseTree for TaffyView<'_, NodeContext, MeasureFunction> where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput
{
}

// LayoutPartialTree impl for TaffyView
impl<NodeContext, MeasureFunction> LayoutPartialTree for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;

    type CustomIdent = DefaultCheapStr;

    #[inline(always)]
    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.reads(node_id);
        &self.taffy.nodes[node_id.into()].style
    }

    #[inline(always)]
    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout) {
        let mut snapped = *layout;
        snapped.location = snapped.location.map(crate::layout_unit::q);
        snapped.size = snapped.size.map(crate::layout_unit::q);
        #[cfg(feature = "content_size")]
        { snapped.scrollable_overflow_rect = snapped.scrollable_overflow_rect.map(crate::layout_unit::q); }
        let layout = &snapped;
        if let Some(rec) = self.rec.as_mut() {
            if let Some(node) = rec.index(node_id) {
                rec.wrote(node, layout);
            }
        }
        let old = &mut self.taffy.nodes[node_id.into()].unrounded_layout;
        if *old != *layout {
            *old = *layout;
            let key = node_id.into();
            if !self.taffy.changed_layout_indices.contains_key(key) {
                self.taffy.changed_layout_indices.insert(key, self.taffy.changed_layouts.len());
                self.taffy.changed_layouts.push(node_id);
            }
        }
    }

    fn invalidate_final_layout(&mut self, node_id: NodeId) {
        if let Some(rec) = self.rec.as_mut() {
            if let Some(node) = rec.index(node_id) {
                rec.events.push(Event::InvalidateLayout { node });
            }
        }
        self.taffy.invalidate_final_layout_ancestors(node_id);
    }

    #[inline(always)]
    fn resolve_calc_value(&self, val: *const (), basis: f32) -> f32 {
        (self.taffy.calc_resolver)(val, basis)
    }

    #[inline(always)]
    fn compute_child_layout(&mut self, node_id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute_child_layout(
            node_id,
            inputs,
            #[cfg(feature = "block_layout")]
            None,
        )
    }

    #[inline(always)]
    fn set_static_position(&mut self, node_id: NodeId, position: StaticPosition) {
        if let Some(rec) = self.rec.as_mut() {
            if let Some(node) = rec.index(node_id) {
                rec.events.push(Event::Static { node, position });
            }
        }
        self.taffy.static_positions.insert(node_id.into(), position);
    }

    fn set_multicol_bounds(&mut self, node_id: NodeId, min: Option<f32>, max: Option<f32>) {
        // Raise the maximum to a larger minimum, as the layout clamps the box (CSS 2 §10.7)
        let max = max.map(|max| min.map_or(max, |min| max.max(min)));
        if let Some(rec) = self.rec.as_mut() {
            if let Some(node) = rec.index(node_id) {
                rec.events.push(Event::Bounds { node, min, max });
            }
        }
        self.taffy.multicol_bounds.insert(node_id.into(), (min, max));
    }

    #[inline(always)]
    fn set_grid_origin(&mut self, node_id: NodeId, origin: Point<f32>) {
        if let Some(rec) = self.rec.as_mut() {
            if let Some(node) = rec.index(node_id) {
                rec.events.push(Event::Origin { node, origin });
            }
        }
        // A changed origin is a changed layout to the caller, as a changed location is.
        let key = node_id.into();
        if self.taffy.grid_origins.insert(key, origin) != Some(origin) && !self.taffy.changed_layout_indices.contains_key(key) {
            self.taffy.changed_layout_indices.insert(key, self.taffy.changed_layouts.len());
            self.taffy.changed_layouts.push(node_id);
        }
    }

    #[inline(always)]
    fn hoisted_absolute_count(&self, node_id: NodeId) -> usize {
        let count = self.taffy.hoisted_absolutes.get(node_id.into()).map_or(0, Vec::len);
        // A box laid out by an ancestor that is not its parent is read
        // through the tree, not through a call a trace holds.
        if count > 0 && self.rec.is_some() {
            self.poison.set(true);
        }
        count
    }

    fn hoisted_absolute(&self, node_id: NodeId, index: usize) -> Option<(NodeId, StaticPosition, Point<f32>)> {
        let taffy = &*self.taffy;
        let child = *taffy.hoisted_absolutes.get(node_id.into())?.get(index)?;
        let position = *taffy.static_positions.get(child.into())?;
        // The origin of the child's parent in `node_id`'s coordinates: the locations of the
        // boxes from that parent up to, not including, `node_id`.
        // A box under a hidden ancestor generates no box; its parent's record is stale.
        let mut origin = Point::ZERO;
        let mut at = (*taffy.parents.get(child.into())?)?;
        while at != node_id {
            let node = taffy.nodes.get(at.into())?;
            if node.style.display == Display::None {
                return None;
            }
            let location = node.unrounded_layout.location;
            origin = Point { x: origin.x + location.x, y: origin.y + location.y };
            at = (*taffy.parents.get(at.into())?)?;
        }
        Some((child, position, origin))
    }
}

impl<NodeContext, MeasureFunction> CacheTree for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    fn cache_get(&mut self, node_id: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.taffy.cache_get(node_id, input)
    }

    fn cache_store(&mut self, node_id: NodeId, input: &LayoutInput, layout_output: LayoutOutput) {
        self.taffy.cache_store(node_id, input, layout_output)
    }

    fn cache_clear(&mut self, node_id: NodeId) {
        self.taffy.nodes[node_id.into()].cache.clear();
        self.taffy.size_counts.clear(node_id);
    }
}

#[cfg(feature = "block_layout")]
impl<NodeContext, MeasureFunction> LayoutBlockContainer for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    #[inline(always)]
    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    #[inline(always)]
    fn get_block_child_style(&self, child_node_id: NodeId) -> Self::BlockItemStyle<'_> {
        self.get_core_container_style(child_node_id)
    }

    #[inline(always)]
    fn compute_block_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.compute_child_layout(node_id, inputs, block_ctx)
    }
}

#[cfg(feature = "flexbox")]
impl<NodeContext, MeasureFunction> LayoutFlexboxContainer for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    #[inline(always)]
    fn get_flexbox_container_style(&self, node_id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.reads(node_id);
        &self.taffy.nodes[node_id.into()].style
    }

    #[inline(always)]
    fn get_flexbox_child_style(&self, child_node_id: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.reads(child_node_id);
        &self.taffy.nodes[child_node_id.into()].style
    }
}

#[cfg(feature = "grid")]
impl<NodeContext, MeasureFunction> LayoutGridContainer for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    #[inline(always)]
    fn get_grid_container_style(&self, node_id: NodeId) -> Self::GridContainerStyle<'_> {
        self.reads(node_id);
        &self.taffy.nodes[node_id.into()].style
    }

    #[inline(always)]
    fn get_grid_child_style(&self, child_node_id: NodeId) -> Self::GridItemStyle<'_> {
        self.reads(child_node_id);
        &self.taffy.nodes[child_node_id.into()].style
    }

    #[inline(always)]
    #[cfg(feature = "detailed_layout_info")]
    fn set_detailed_grid_info(&mut self, node_id: NodeId, detailed_grid_info: DetailedGridInfo) {
        self.taffy.nodes[node_id.into()].detailed_layout_info = DetailedLayoutInfo::Grid(Box::new(detailed_grid_info));
    }
}

// RoundTree impl for TaffyView
impl<NodeContext, MeasureFunction> RoundTree for TaffyView<'_, NodeContext, MeasureFunction>
where
    MeasureFunction: FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style) -> LayoutOutput,
{
    #[inline(always)]
    fn get_unrounded_layout(&self, node: NodeId) -> Layout {
        self.taffy.nodes[node.into()].unrounded_layout
    }

    #[inline(always)]
    fn set_final_layout(&mut self, node_id: NodeId, layout: &Layout) {
        let final_layout = &mut self.taffy.nodes[node_id.into()].final_layout;
        match final_layout {
            Some(held) => **held = *layout,
            None => *final_layout = Some(Box::new(*layout)),
        }
    }
}
