//! Persistent incremental `exact_layout::LayoutSession<SimpleTree>` driver for `TaffyTree`.

use super::convert::{has_named_grid_lines, to_box_style};
use super::style_types::*;
use super::tree::{from_unit, to_unit, TaffyTree};
use super::types::*;
use exact_layout::{
    Available as LAvailable, BoxStyle, Budget, ConstraintSpace, Definite, Display as LDisplay,
    FragmentArena, FragmentId, LayoutReleases, LayoutSession, LayoutTree as _, LayoutUnit,
    LeafFailure, LeafMetrics, LengthValue, MeasureLeaf, NodeKey, Poll as LPoll,
    Position as LPosition, SimpleTree, Solver, SolverRegistry,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Shared marker installed on measured leaf nodes in `SimpleTree`.
/// Actual measurement runs synchronously via [`exact_layout::LayoutJob::step_with_leaf`].
pub(crate) struct DirectLeaf;

impl MeasureLeaf for DirectLeaf {
    fn measure(&self, _known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        Err(LeafFailure::Unavailable)
    }
}

pub(crate) fn shared_leaf_marker() -> Rc<dyn MeasureLeaf> {
    Rc::new(DirectLeaf)
}

pub(crate) fn make_registry() -> SolverRegistry {
    fn kernel_block_factory(
        _: NodeKey,
        kind: &exact_layout::QuestionKind,
    ) -> Result<Box<dyn exact_layout::SolverFrame>, exact_layout::LayoutRefusal> {
        Ok(Box::new(
            exact_layout_block::BlockFrame::without_inline(kind).with_block_alignment(),
        ))
    }

    let mut registry = SolverRegistry::new(kernel_block_factory);
    exact_layout_flex::register_flex(&mut registry);
    exact_layout_grid::register_grid(&mut registry);
    exact_layout_columns::register_columns(&mut registry);
    registry.register_measured_leaves();
    registry
}

pub(crate) fn icb_box_style(available_space: Size<AvailableSpace>) -> BoxStyle {
    let icb_len = |s: AvailableSpace| match s {
        AvailableSpace::Definite(v) => LengthValue::Px(if v.is_finite() { v } else { 0.0 }),
        AvailableSpace::MinContent | AvailableSpace::MaxContent => LengthValue::Auto,
    };
    BoxStyle {
        display: LDisplay::Block,
        position: LPosition::Relative,
        size: [
            icb_len(available_space.width),
            icb_len(available_space.height),
        ],
        ..BoxStyle::default()
    }
}

pub(crate) fn build_root_space(
    root_input: LayoutInput,
    writing: exact_layout::Writing,
    layout_root: bool,
) -> ConstraintSpace {
    let avail = |s: AvailableSpace, known: Option<f32>| -> LAvailable {
        if let Some(k) = known {
            return LAvailable::Definite(to_unit(k));
        }
        match s {
            AvailableSpace::Definite(v) => LAvailable::Definite(to_unit(v)),
            AvailableSpace::MinContent => LAvailable::MinContent,
            AvailableSpace::MaxContent => LAvailable::MaxContent,
        }
    };
    ConstraintSpace {
        available: [
            avail(
                root_input.available_space.width,
                root_input.known_dimensions.width,
            ),
            avail(
                root_input.available_space.height,
                root_input.known_dimensions.height,
            ),
        ],
        fixed: [
            root_input
                .known_dimensions
                .width
                .map(|w| (to_unit(w), Definite(true))),
            root_input
                .known_dimensions
                .height
                .map(|h| (to_unit(h), Definite(true))),
        ],
        percent_basis: [
            root_input.parent_size.width.map(to_unit),
            root_input.parent_size.height.map(to_unit),
        ],
        layout_root,
        writing,
        ..ConstraintSpace::default()
    }
}

pub(crate) struct PersistentLayout {
    pub(crate) session: LayoutSession<SimpleTree>,
    pub(crate) root: NodeId,
    pub(crate) icb_key: NodeKey,
    pub(crate) orphan_key: NodeKey,
    pub(crate) last_avail: Size<AvailableSpace>,
    pub(crate) last_parent_size: Size<Option<f32>>,
    pub(crate) id_to_key: Vec<Option<(u32, NodeKey)>>,
    pub(crate) key_to_id: Vec<Option<NodeId>>,
    pub(crate) last_frags: Vec<Option<(FragmentId, Option<f32>)>>,
    pub(crate) slot_is_leaf: Vec<bool>,
    pub(crate) leaf_marker: Rc<dyn MeasureLeaf>,
    pub(crate) has_clearance: bool,
    pub(crate) has_grid_lines: bool,
    pub(crate) pending_styles: Vec<NodeId>,
    pub(crate) pending_children: Vec<NodeId>,
    pub(crate) pending_touches: Vec<NodeId>,
    pub(crate) pending_removed: Vec<NodeId>,
    pub(crate) invalidated: bool,
}

impl PersistentLayout {
    #[inline]
    pub(crate) fn get_key(&self, id: NodeId) -> Option<NodeKey> {
        let (idx, gen) = TaffyTree::<()>::split_id(id);
        match self.id_to_key.get(idx).copied().flatten() {
            Some((g, key)) if g == gen => Some(key),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn id_of(&self, key: NodeKey) -> Option<NodeId> {
        self.key_to_id.get(key.index as usize).copied().flatten()
    }

    pub(crate) fn set_mapping(&mut self, id: NodeId, key: NodeKey, is_leaf: bool) {
        let (idx, gen) = TaffyTree::<()>::split_id(id);
        if self.id_to_key.len() <= idx {
            self.id_to_key.resize(idx + 1, None);
        }
        if self.slot_is_leaf.len() <= idx {
            self.slot_is_leaf.resize(idx + 1, false);
        }
        self.id_to_key[idx] = Some((gen, key));
        self.slot_is_leaf[idx] = is_leaf;

        let kidx = key.index as usize;
        if self.key_to_id.len() <= kidx {
            self.key_to_id.resize(kidx + 1, None);
        }
        if self.last_frags.len() <= kidx {
            self.last_frags.resize(kidx + 1, None);
        }
        self.key_to_id[kidx] = Some(id);
        self.last_frags[kidx] = None;
    }

    pub(crate) fn clear_mapping(&mut self, id: NodeId) -> Option<NodeKey> {
        let (idx, gen) = TaffyTree::<()>::split_id(id);
        let key = match self.id_to_key.get(idx).copied().flatten() {
            Some((g, key)) if g == gen => key,
            _ => return None,
        };
        self.id_to_key[idx] = None;
        if idx < self.slot_is_leaf.len() {
            self.slot_is_leaf[idx] = false;
        }
        let kidx = key.index as usize;
        if kidx < self.key_to_id.len() {
            self.key_to_id[kidx] = None;
        }
        if kidx < self.last_frags.len() {
            self.last_frags[kidx] = None;
        }
        Some(key)
    }

    #[inline]
    pub(crate) fn last_frag(&self, key: NodeKey) -> Option<(FragmentId, Option<f32>)> {
        self.last_frags.get(key.index as usize).copied().flatten()
    }

    #[inline]
    pub(crate) fn set_last_frag(&mut self, key: NodeKey, frag: FragmentId, parent_w: Option<f32>) {
        let kidx = key.index as usize;
        if self.last_frags.len() <= kidx {
            self.last_frags.resize(kidx + 1, None);
        }
        self.last_frags[kidx] = Some((frag, parent_w));
    }
}

#[derive(Clone, Copy)]
enum NodeRef {
    Existing(NodeKey),
    Inserted(usize),
}

enum TreeEdit {
    SetIcbStyle(BoxStyle),
    Remove(NodeKey),
    Insert {
        id: NodeId,
        style: Rc<Style>,
        is_leaf: bool,
    },
    SetChildren {
        parent: NodeRef,
        children: Vec<NodeRef>,
        leaf_change: Option<(NodeId, Rc<Style>, bool)>,
    },
    SetStyle {
        key: NodeKey,
        style: Rc<Style>,
        is_leaf: bool,
    },
    Touch(NodeKey),
}

fn style_needs_full_rebuild(style: &Style) -> bool {
    style.rare.absolute_clearance != Rect::ZERO
        || style.rare.inset_credit != 0
        || has_named_grid_lines(style)
}

impl<C> TaffyTree<C> {
    pub(crate) fn try_incremental_layout<F>(
        &mut self,
        root: NodeId,
        root_input: LayoutInput,
        measure_function: &mut F,
    ) -> Result<Option<LayoutOutput>, TaffyError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput + ?Sized,
    {
        let mut pers = match self.persistent.take() {
            Some(p) => p,
            None => return Ok(None),
        };
        if pers.invalidated
            || pers.root != root
            || pers.has_clearance
            || pers.has_grid_lines
            || pers.get_key(root).is_none()
        {
            return Ok(None);
        }

        let pending_removed = std::mem::take(&mut pers.pending_removed);
        let pending_children = std::mem::take(&mut pers.pending_children);
        let pending_styles = std::mem::take(&mut pers.pending_styles);
        let pending_touches = std::mem::take(&mut pers.pending_touches);

        let mut edits: Vec<TreeEdit> = Vec::new();
        let mut inserted_map: Vec<(NodeId, usize, bool)> = Vec::new();
        let mut newly_hidden: Vec<NodeId> = Vec::new();
        let mut touched_nodes: Vec<NodeId> = Vec::new();

        // 1. Removals.
        for id in pending_removed {
            if let Some(key) = pers.clear_mapping(id) {
                edits.push(TreeEdit::Remove(key));
            }
        }

        // Helper to recursively queue unmapped subtrees under a newly attached node.
        let mut need_rebuild = false;
        let find_inserted = |inserted: &[(NodeId, usize, bool)], id: NodeId| -> Option<usize> {
            inserted
                .iter()
                .find(|&&(nid, _, _)| nid == id)
                .map(|&(_, idx, _)| idx)
        };

        // 2. Child list updates (may introduce new subtrees).
        let mut seen_children_parents: Vec<NodeId> = Vec::new();
        for parent_id in pending_children {
            if seen_children_parents.contains(&parent_id) {
                continue;
            }
            seen_children_parents.push(parent_id);
            let Ok(pslot) = self.slot(parent_id) else {
                continue;
            };
            let parent_ref = if let Some(pk) = pers.get_key(parent_id) {
                NodeRef::Existing(pk)
            } else if let Some(ins_idx) = find_inserted(&inserted_map, parent_id) {
                NodeRef::Inserted(ins_idx)
            } else {
                // Detached parent not currently in the persistent tree; if it gets
                // attached by an ancestor in this loop, its subtree will be inserted then.
                continue;
            };
            touched_nodes.push(parent_id);

            let children_ids: Vec<NodeId> = pslot.children.clone();
            let now_leaf = children_ids.is_empty() && pslot.context.is_some();
            let (pidx, _) = Self::split_id(parent_id);
            let was_leaf = pers.slot_is_leaf.get(pidx).copied().unwrap_or(false);
            let leaf_change = if matches!(parent_ref, NodeRef::Existing(_)) && now_leaf != was_leaf
            {
                if pidx < pers.slot_is_leaf.len() {
                    pers.slot_is_leaf[pidx] = now_leaf;
                }
                Some((parent_id, pslot.style.clone(), now_leaf))
            } else {
                None
            };

            let mut child_refs: Vec<NodeRef> = Vec::with_capacity(children_ids.len());
            let mut sub_stack: Vec<NodeId> = Vec::new();
            for &cid in &children_ids {
                if let Some(ck) = pers.get_key(cid) {
                    child_refs.push(NodeRef::Existing(ck));
                } else if let Some(ins_idx) = find_inserted(&inserted_map, cid) {
                    child_refs.push(NodeRef::Inserted(ins_idx));
                } else {
                    let Ok(cslot) = self.slot(cid) else {
                        need_rebuild = true;
                        break;
                    };
                    if style_needs_full_rebuild(&cslot.style) {
                        need_rebuild = true;
                        break;
                    }
                    let c_leaf = cslot.children.is_empty() && cslot.context.is_some();
                    let ins_idx = inserted_map.len();
                    inserted_map.push((cid, ins_idx, c_leaf));
                    edits.push(TreeEdit::Insert {
                        id: cid,
                        style: cslot.style.clone(),
                        is_leaf: c_leaf,
                    });
                    child_refs.push(NodeRef::Inserted(ins_idx));
                    if !cslot.children.is_empty() {
                        sub_stack.push(cid);
                    }
                }
            }
            if need_rebuild {
                break;
            }
            edits.push(TreeEdit::SetChildren {
                parent: parent_ref,
                children: child_refs,
                leaf_change,
            });

            // Insert any descendants of newly mounted nodes.
            while let Some(nid) = sub_stack.pop() {
                let Ok(nslot) = self.slot(nid) else {
                    need_rebuild = true;
                    break;
                };
                let n_ref = if let Some(nk) = pers.get_key(nid) {
                    NodeRef::Existing(nk)
                } else if let Some(idx) = find_inserted(&inserted_map, nid) {
                    NodeRef::Inserted(idx)
                } else {
                    need_rebuild = true;
                    break;
                };
                let nchildren = nslot.children.clone();
                let mut nrefs = Vec::with_capacity(nchildren.len());
                for &gc in &nchildren {
                    if let Some(gck) = pers.get_key(gc) {
                        nrefs.push(NodeRef::Existing(gck));
                    } else if let Some(idx) = find_inserted(&inserted_map, gc) {
                        nrefs.push(NodeRef::Inserted(idx));
                    } else {
                        let Ok(gcslot) = self.slot(gc) else {
                            need_rebuild = true;
                            break;
                        };
                        if style_needs_full_rebuild(&gcslot.style) {
                            need_rebuild = true;
                            break;
                        }
                        let gc_leaf = gcslot.children.is_empty() && gcslot.context.is_some();
                        let idx = inserted_map.len();
                        inserted_map.push((gc, idx, gc_leaf));
                        edits.push(TreeEdit::Insert {
                            id: gc,
                            style: gcslot.style.clone(),
                            is_leaf: gc_leaf,
                        });
                        nrefs.push(NodeRef::Inserted(idx));
                        if !gcslot.children.is_empty() {
                            sub_stack.push(gc);
                        }
                    }
                }
                if need_rebuild {
                    break;
                }
                edits.push(TreeEdit::SetChildren {
                    parent: n_ref,
                    children: nrefs,
                    leaf_change: None,
                });
            }
            if need_rebuild {
                break;
            }
        }
        if need_rebuild {
            return Ok(None);
        }

        // 3. Style updates.
        let mut seen_styles: Vec<NodeId> = Vec::new();
        for id in pending_styles {
            if seen_styles.contains(&id) {
                continue;
            }
            seen_styles.push(id);
            if find_inserted(&inserted_map, id).is_some() {
                // Already inserted with its latest style above.
                continue;
            }
            let Some(key) = pers.get_key(id) else {
                continue;
            };
            let Ok(slot) = self.slot(id) else {
                continue;
            };
            if style_needs_full_rebuild(&slot.style) {
                return Ok(None);
            }
            touched_nodes.push(id);
            let is_leaf = slot.children.is_empty() && slot.context.is_some();
            if slot.style.display == Display::None {
                newly_hidden.push(id);
            }
            edits.push(TreeEdit::SetStyle {
                key,
                style: slot.style.clone(),
                is_leaf,
            });
        }

        // 4. Direct dirties / leaf content changes (`mark_dirty` / `mark_dirty_to`).
        let mut seen_touches: Vec<NodeId> = Vec::new();
        for id in pending_touches {
            if seen_touches.contains(&id) {
                continue;
            }
            seen_touches.push(id);
            let Some(key) = pers.get_key(id) else {
                continue;
            };
            if self.slot(id).is_err() {
                continue;
            }
            touched_nodes.push(id);
            if !seen_styles.contains(&id) {
                edits.push(TreeEdit::Touch(key));
            }
        }

        // 5. Viewport / available space updates.
        if pers.last_avail != root_input.available_space {
            edits.push(TreeEdit::SetIcbStyle(icb_box_style(
                root_input.available_space,
            )));
            pers.last_avail = root_input.available_space;
        }
        if pers.last_parent_size != root_input.parent_size {
            pers.last_parent_size = root_input.parent_size;
        }

        // Apply all edits to `SimpleTree` in a single turn.
        if !edits.is_empty() {
            let icb_key = pers.icb_key;
            let orphan_key = pers.orphan_key;
            let leaf_marker = pers.leaf_marker.clone();
            let created_out: Rc<RefCell<Vec<(NodeId, NodeKey, bool)>>> =
                Rc::new(RefCell::new(Vec::with_capacity(inserted_map.len())));
            let created_in = created_out.clone();

            let _ = pers.session.write(move |tree: &mut SimpleTree| {
                let mut inserted_keys: Vec<NodeKey> = Vec::new();
                let resolve = |r: NodeRef, keys: &[NodeKey]| match r {
                    NodeRef::Existing(k) => k,
                    NodeRef::Inserted(i) => keys[i],
                };
                for edit in edits {
                    match edit {
                        TreeEdit::SetIcbStyle(style) => {
                            tree.set_style(icb_key, style);
                        }
                        TreeEdit::Remove(key) => {
                            if tree.contains(key) {
                                if let Some(p) = tree.parent(key) {
                                    tree.touch(p);
                                }
                                let mut crossed = Vec::new();
                                tree.remove_one_local(key, &mut crossed);
                                for anc in crossed {
                                    if tree.contains(anc) {
                                        tree.touch(anc);
                                    }
                                }
                            }
                        }
                        TreeEdit::Insert { id, style, is_leaf } => {
                            let (box_style, _) =
                                to_box_style(&style, None, &mut tree.calc, is_leaf);
                            let key = tree.insert(Some(orphan_key), box_style);
                            if is_leaf {
                                let epoch = tree.epoch(key);
                                let _ =
                                    tree.set_measured_leaf(key, epoch, Some(leaf_marker.clone()));
                            }
                            inserted_keys.push(key);
                            created_in.borrow_mut().push((id, key, is_leaf));
                        }
                        TreeEdit::SetChildren {
                            parent,
                            children,
                            leaf_change,
                        } => {
                            let parent_key = resolve(parent, &inserted_keys);
                            if !tree.contains(parent_key) {
                                continue;
                            }
                            let desired: Vec<NodeKey> = children
                                .into_iter()
                                .map(|c| resolve(c, &inserted_keys))
                                .filter(|&k| tree.contains(k))
                                .collect();
                            if tree.children(parent_key) != desired.as_slice() {
                                let detach: Vec<NodeKey> = tree
                                    .children(parent_key)
                                    .iter()
                                    .copied()
                                    .filter(|k| !desired.contains(k))
                                    .collect();
                                for old_c in detach {
                                    tree.reparent(old_c, orphan_key, 0);
                                }
                                for (idx, &ck) in desired.iter().enumerate() {
                                    if tree.children(parent_key).get(idx) != Some(&ck) {
                                        tree.reparent(ck, parent_key, idx);
                                    }
                                }
                            }
                            if let Some((_pid, style, now_leaf)) = leaf_change {
                                let (box_style, _) =
                                    to_box_style(&style, None, &mut tree.calc, now_leaf);
                                tree.set_style(parent_key, box_style);
                                let epoch = tree.epoch(parent_key);
                                let leaf = now_leaf.then(|| leaf_marker.clone());
                                let _ = tree.set_measured_leaf(parent_key, epoch, leaf);
                            }
                        }
                        TreeEdit::SetStyle {
                            key,
                            style,
                            is_leaf,
                        } => {
                            if tree.contains(key) {
                                let (box_style, _) =
                                    to_box_style(&style, None, &mut tree.calc, is_leaf);
                                tree.set_style(key, box_style);
                            }
                        }
                        TreeEdit::Touch(key) => {
                            if tree.contains(key) {
                                tree.touch(key);
                            }
                        }
                    }
                }
            });

            for (id, key, is_leaf) in created_out.borrow().iter().copied() {
                pers.set_mapping(id, key, is_leaf);
            }
        }

        // Zero out any subtrees whose style became `display: none`.
        if !newly_hidden.is_empty() {
            let mut stack = newly_hidden;
            while let Some(id) = stack.pop() {
                self.record_layout(id, Layout::new());
                if let Some(key) = pers.get_key(id) {
                    let kidx = key.index as usize;
                    if kidx < pers.last_frags.len() {
                        pers.last_frags[kidx] = None;
                    }
                }
                if let Ok(slot) = self.slot_mut(id) {
                    slot.dirty = false;
                    stack.extend(slot.children.iter().copied());
                }
            }
        }

        // Run incremental layout on the persistent session!
        let start_writing = pers.session.tree().style(pers.icb_key).writing;
        let root_space = build_root_space(root_input, start_writing, true);
        let accepted = self.run_session_to_done(
            &mut pers.session,
            pers.icb_key,
            root_space,
            Solver::Block,
            root_input.parent_size,
            &pers.key_to_id,
            measure_function,
        )?;

        let root_key = pers.get_key(root).expect("root key present");
        let mut root_output = LayoutOutput::HIDDEN;
        let icb_frag = pers.session.arena().get(accepted.root);
        let found = icb_frag
            .children
            .iter()
            .find(|c| pers.session.arena().get(c.fragment).node == root_key)
            .copied();
        if let Some(child) = found {
            let root_offset = Point {
                x: from_unit(child.offset.x),
                y: from_unit(child.offset.y),
            };
            let rf_id = child.fragment;
            {
                let arena = pers.session.arena();
                let root_frag = arena.get(rf_id);
                let root_overflow = super::tree::fragment_overflow_rect(&root_frag);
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
            }
            self.write_fragment_incremental(&mut pers, rf_id, root_offset, root_input.parent_size);
        }

        // Clear dirty flags for any touched nodes inside `display: none` subtrees.
        for mut id in touched_nodes {
            while let Ok(slot) = self.slot_mut(id) {
                if !slot.dirty {
                    break;
                }
                slot.dirty = false;
                let Some(p) = slot.parent else { break };
                id = p;
            }
        }
        if let Ok(slot) = self.slot_mut(root) {
            slot.dirty = false;
            slot.last_input = Some((root_input, root_output));
            slot.saved = Some((root_input, root_output));
        }

        self.persistent = Some(pers);
        Ok(Some(root_output))
    }

    pub(crate) fn run_session_to_done<F>(
        &mut self,
        session: &mut LayoutSession<SimpleTree>,
        start_key: NodeKey,
        root_space: ConstraintSpace,
        root_solver: Solver,
        root_parent_size: Size<Option<f32>>,
        key_to_id: &[Option<NodeId>],
        measure_function: &mut F,
    ) -> Result<exact_layout::AcceptedLayout, TaffyError>
    where
        F: FnMut(LayoutInput, NodeId, Option<&mut C>, &Style) -> LayoutOutput + ?Sized,
    {
        let mut cb = |key: NodeKey,
                      known: [Option<LayoutUnit>; 2],
                      basis: [Option<LayoutUnit>; 2],
                      is_layout: bool,
                      needs_min: bool|
         -> Result<LeafMetrics, LeafFailure> {
            let Some(node) = key_to_id.get(key.index as usize).copied().flatten() else {
                return Err(LeafFailure::Unavailable);
            };
            let leaf_parent_size = Size {
                width: basis[0].map(from_unit).or(root_parent_size.width),
                height: basis[1].map(from_unit).or(root_parent_size.height),
            };
            Ok(self.measure_kernel_leaf(
                node,
                known,
                leaf_parent_size,
                is_layout,
                needs_min,
                measure_function,
            ))
        };
        let mut budget = Budget::new(u32::MAX);
        session
            .start_with_leaf(start_key, root_space, root_solver, &mut budget, &mut cb)
            .map_err(|err| TaffyError::Engine(format!("{err:?}")))?;
        loop {
            let mut step_budget = Budget::new(u32::MAX);
            match session.step_with_leaf(&mut step_budget, &mut cb) {
                LPoll::Done(acc) => return Ok(acc),
                LPoll::Yielded => continue,
                LPoll::Refused(err) => {
                    return Err(TaffyError::Engine(format!("{err:?}")));
                }
                LPoll::NeedsShaping(_) => {
                    return Err(TaffyError::Engine("unexpected shaping request".into()));
                }
            }
        }
    }

    pub(crate) fn write_fragment_incremental(
        &mut self,
        pers: &mut PersistentLayout,
        frag_id: FragmentId,
        offset: Point<f32>,
        parent_content_size: Size<Option<f32>>,
    ) {
        let arena = pers.session.arena();
        let frag = arena.get(frag_id);
        let frag_node = frag.node;
        if let Some(node_id) = pers.id_of(frag_node) {
            if let Some((prev_frag, prev_parent_w)) = pers.last_frag(frag_node) {
                if prev_frag == frag_id && prev_parent_w == parent_content_size.width {
                    if let Ok(slot) = self.slot_mut(node_id) {
                        if !slot.dirty {
                            if slot.layout.location != offset {
                                slot.layout.location = offset;
                                slot.unrounded.location = offset;
                                if !slot.changed_queued {
                                    slot.changed_queued = true;
                                    self.layout_changes.push(node_id);
                                }
                            }
                            return;
                        }
                    }
                }
            }
        }

        let frag_size = Size {
            width: from_unit(frag.size.width),
            height: from_unit(frag.size.height),
        };
        let padding = Rect {
            top: from_unit(frag.padding.top),
            right: from_unit(frag.padding.right),
            bottom: from_unit(frag.padding.bottom),
            left: from_unit(frag.padding.left),
        };
        let border = Rect {
            top: from_unit(frag.border.top),
            right: from_unit(frag.border.right),
            bottom: from_unit(frag.border.bottom),
            left: from_unit(frag.border.left),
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
        if let Some(node_id) = pers.id_of(frag_node) {
            self.write_node_fragment_data(
                node_id,
                &frag,
                offset,
                frag_size,
                padding,
                border,
                parent_content_size,
            );
            if let Ok(slot) = self.slot_mut(node_id) {
                slot.dirty = false;
            }
            pers.set_last_frag(frag_node, frag_id, parent_content_size.width);
        } else {
            pass_offset = offset;
        }

        // Walk children without allocating a `Vec` on every node.
        let child_count = pers.session.arena().get(frag_id).children.len();
        for i in 0..child_count {
            let child = *pers.session.arena().get(frag_id).children.get(i).unwrap();
            let child_offset = Point {
                x: pass_offset.x + from_unit(child.offset.x),
                y: pass_offset.y + from_unit(child.offset.y),
            };
            self.write_fragment_incremental(pers, child.fragment, child_offset, content_size);
        }
    }

    pub(crate) fn new_persistent_session(box_tree: SimpleTree) -> LayoutSession<SimpleTree> {
        let mut session = LayoutReleases::default().into_job(1, 1, box_tree, make_registry());
        session.set_skip_receipt(true);
        session
    }
}
