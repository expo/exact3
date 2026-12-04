//! Allocate layout handles and rebuild trees from arena columns.

use super::*;
use std::collections::HashMap;

impl LayoutTree {
    /// Allocate a leaf; `measured` leaves carry their slot for the measure closure.
    pub fn new_leaf(
        &mut self,
        style: crate::solver::style::Style,
        slot: u32,
        measured: bool,
    ) -> NodeId {
        // The raw constructor has no arena. The first layout classifies this slot.
        self.alloc_leaf(style, slot, measured, true)
    }

    pub(crate) fn new_leaf_for(
        &mut self,
        arena: &NodeArena,
        style: crate::solver::Style,
        slot: u32,
        measured: bool,
    ) -> NodeId {
        self.alloc_leaf(style, slot, measured, arena.is_native_text_control(slot))
    }

    pub(super) fn alloc_leaf(
        &mut self,
        style: crate::solver::Style,
        slot: u32,
        measured: bool,
        field_candidate: bool,
    ) -> NodeId {
        let boundary = replayable(&style);
        let absolute = style.position == crate::solver::Position::Absolute;
        let style = self.share(style);
        let result = if measured {
            self.taffy.new_leaf_with_context(
                style,
                MeasureContext {
                    slot,
                    ..Default::default()
                },
            )
        } else {
            self.taffy.new_leaf(style)
        };
        match result {
            Ok(node) => {
                self.slots.insert(node, slot);
                if field_candidate {
                    self.field_chrome.insert(node, None);
                }
                self.made(node);
                self.taffy.track_layout_input(node, boundary);
                if absolute {
                    self.absolutes.insert(node);
                    self.hoists_stale = true;
                }
                node
            }
            Err(e) => {
                // Unreachable: leaf allocation cannot fail. Record it and hand back a
                // placeholder that every later call reports as a fault.
                self.fault.get_or_insert_with(|| format!("new_leaf: {e:?}"));
                NodeId::from(usize::MAX)
            }
        }
    }

    /// Reconstruct the whole engine tree from the arena's columns, writing the
    /// new handles back. This is rehydration: columns plus rebuild.
    pub fn rebuild(arena: &mut NodeArena) -> LayoutTree {
        let mut tree = LayoutTree::new();
        arena.clear_taffy();
        let slots: Vec<u32> = arena
            .iter_live()
            .filter(|s| !arena.in_paragraph(*s))
            .collect();
        for slot in &slots {
            let node = LayoutMirror::new_leaf(
                &mut tree,
                arena,
                *slot,
                arena.node_type(*slot).is_measured_leaf(),
            )
            .expect("layout mirror");
            arena.set_taffy(*slot, Some(node));
            if arena.has_alert_prefix(*slot) {
                tree.new_alert_prefix(*slot, arena.grouped_alert(*slot));
            }
        }
        for slot in &slots {
            // Inline runs and a select's options are never laid out.
            if matches!(arena.node_type(*slot), NodeType::Text | NodeType::Control) {
                continue;
            }
            if let Some(node) = arena.taffy(*slot) {
                let before = tree.alert_prefixes.get(slot).copied();
                let children = order::laid_out(arena, *slot, before, |child| arena.taffy(child));
                tree.set_children(node, &children);
            }
        }
        tree.tables.find(arena, &slots);
        #[cfg(test)]
        {
            tree.probes.mirrored = slots.len();
        }
        tree
    }

    /// A separate engine tree of the subtrees at `roots`, for a trial that
    /// must leave the ordinary tree, its caches and its frames alone; its
    /// handles by slot. The arena's own handles are never written.
    pub(crate) fn of_subtrees(
        arena: &NodeArena,
        roots: &[u32],
    ) -> (LayoutTree, HashMap<u32, NodeId>) {
        let mut tree = LayoutTree::new();
        let slots: Vec<u32> = roots.iter().flat_map(|&root| arena.subtree(root)).collect();
        let nodes: HashMap<u32, NodeId> = slots
            .iter()
            .map(|&slot| {
                let node = tree.new_leaf_for(
                    arena,
                    taffy_style(arena, slot),
                    slot,
                    arena.node_type(slot).is_measured_leaf(),
                );
                (slot, node)
            })
            .collect();
        for &slot in &slots {
            if arena.has_alert_prefix(slot) {
                tree.new_alert_prefix(slot, arena.grouped_alert(slot));
            }
        }
        for slot in slots {
            if matches!(arena.node_type(slot), NodeType::Text | NodeType::Control) {
                continue;
            }
            let node = nodes[&slot];
            let before = tree.alert_prefixes.get(&slot).copied();
            let children = order::laid_out(arena, slot, before, |child| nodes.get(&child).copied());
            tree.set_children(node, &children);
        }
        let slots: Vec<u32> = nodes.keys().copied().collect();
        tree.tables.find(arena, &slots);
        (tree, nodes)
    }

    /// Give `node`, standing in for `parent`, those of `parent`'s children
    /// `nodes` holds, in the order its layout takes them.
    pub(crate) fn adopt(
        &mut self,
        arena: &NodeArena,
        parent: u32,
        node: NodeId,
        nodes: &HashMap<u32, NodeId>,
    ) {
        let before = if arena.has_alert_prefix(parent) {
            match self.alert_prefixes.get(&parent).copied() {
                Some(prefix) => Some(prefix),
                None => Some(self.new_alert_prefix(parent, arena.grouped_alert(parent))),
            }
        } else {
            None
        };
        let children = order::laid_out(arena, parent, before, |child| nodes.get(&child).copied());
        self.set_children(node, &children);
    }
}
