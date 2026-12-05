//! Former positions use the old reading order and the new tree's membership.

use super::{Kernel, ViewId};
use std::collections::{BTreeMap, BTreeSet};

pub use exact_scene::dom::{resolve_focus_gaps, FocusGap, FormerFocusTree};

/// A view and its allocation generation.
pub type FocusIdentity = (ViewId, u32);

/// The live kernel's former positions across publications.
#[derive(Default)]
pub struct FocusHistory {
    root: Option<FocusIdentity>,
    nodes: BTreeMap<FocusIdentity, Past>,
    gaps: BTreeMap<FocusIdentity, FocusGap<FocusIdentity>>,
}

struct Past {
    id: ViewId,
    position: Option<(FocusIdentity, usize)>,
    children: Vec<ViewId>,
}

impl FormerFocusTree for FocusHistory {
    type Key = FocusIdentity;

    fn position(&self, key: FocusIdentity) -> Option<(FocusIdentity, usize)> {
        self.nodes.get(&key)?.position
    }

    fn children(&self, parent: FocusIdentity) -> &[ViewId] {
        &self.nodes[&parent].children
    }
}

impl FocusHistory {
    /// Read the settled topology at one publication. Changing active scope
    /// retires its former positions.
    pub fn publish(&mut self, kernel: &Kernel, root: ViewId) {
        let selected = kernel.node(root).map(|node| (node.id, node.key.generation));
        let mut nodes = BTreeMap::new();
        for id in kernel.preorder_where(&kernel.roots(), |_, _| true) {
            let node = kernel.node(id).expect("preorder names a mounted node");
            if node.is_inline_run() {
                continue;
            }
            let position = node.parent.and_then(|p| kernel.node(p)).map(|parent| {
                let slot = if parent.node_type == crate::NodeType::Text {
                    parent
                        .child_nodes()
                        .take_while(|child| child.id != id)
                        .filter(|child| !child.is_inline_run())
                        .count()
                } else {
                    kernel.arena().child_index(node.slot)
                };
                ((parent.id, parent.key.generation), slot)
            });
            nodes.insert(
                (id, node.key.generation),
                Past {
                    id,
                    position,
                    children: node
                        .child_nodes()
                        .filter(|child| !child.is_inline_run())
                        .map(|child| child.id)
                        .collect(),
                },
            );
        }
        if selected == self.root {
            let gone: BTreeSet<_> = self
                .nodes
                .keys()
                .copied()
                .filter(|key| !nodes.contains_key(key))
                .collect();
            self.gaps = resolve_focus_gaps(
                self,
                &self.gaps,
                gone,
                |key| nodes.contains_key(&key),
                |id, parent| {
                    let node = kernel.node(id)?;
                    let key = (node.id, node.key.generation);
                    let entry = nodes.get(&key)?;
                    (entry.position?.0 == parent).then_some(key)
                },
                |_| {},
            );
        } else {
            self.gaps.clear();
        }
        self.nodes = nodes;
        self.root = selected;
    }

    /// The current locations of the retained former positions.
    pub fn gaps(
        &self,
    ) -> impl Iterator<Item = (FocusIdentity, ViewId, Option<ViewId>, usize)> + '_ {
        self.gaps.iter().map(|(&key, gap)| {
            let parent = &self.nodes[&gap.parent];
            let next = gap.successor.map(|anchor| &self.nodes[&anchor]);
            let slot = next
                .and_then(|anchor| anchor.position)
                .map_or(parent.children.len(), |(_, slot)| slot);
            (key, parent.id, next.map(|node| node.id), slot)
        })
    }

    /// Retire the former positions after an accepted keyboard landing.
    pub fn accepted_focus(&mut self) {
        self.gaps.clear();
    }
}
