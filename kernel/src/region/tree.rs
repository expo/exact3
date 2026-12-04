use super::{BoxFacts, RegionFrame, RegionGeometry, RegionOffset, OWNER, REGION_NODES};
use crate::solver::prelude::NodeId;
use crate::{
    arena::NodeArena, layout::LayoutTree, style::taffy_style, Frame, LayoutError, NodeType, Offer,
    TextMeasurer,
};
use std::collections::HashMap;

/// Entirely local handles. Arena's ordinary engine mapping is never touched.
pub(super) struct Derived {
    tree: LayoutTree,
    slots: Vec<u32>,
    nodes: HashMap<u32, NodeId>,
    root: NodeId,
}
impl Derived {
    pub fn build(
        arena: &NodeArena,
        root: u32,
        cut: Option<u32>,
        branch: Option<u32>,
        bounded: bool,
    ) -> Result<Self, LayoutError> {
        let mut tree = LayoutTree::new();
        let mut slots = Vec::new();
        let mut nodes = HashMap::new();
        let mut stack = vec![root];
        while let Some(s) = stack.pop() {
            // A closed top-layer box has no block while covered whole, but
            // remains outside the region publication.
            if s != root && (arena.blocks.holds(s) || crate::style::top_layer::is_box(arena, s)) {
                continue;
            }
            if bounded && slots.len() == REGION_NODES {
                return Err(LayoutError::ContentRegion("mounted node limit"));
            }
            slots.push(s);
            let node = tree.new_leaf_for(
                arena,
                taffy_style(arena, s),
                s,
                arena.node_type(s).is_measured_leaf(),
            );
            nodes.insert(s, node);
            if Some(s) == cut {
                if let Some(b) = branch {
                    stack.push(b)
                }
            } else {
                stack.extend(arena.children(s).iter().rev().copied());
            }
        }
        for &s in &slots {
            if matches!(arena.node_type(s), NodeType::Text | NodeType::Control) {
                continue;
            }
            // An alert's title is its first item, as `rebuild` makes it.
            let title = arena
                .has_alert_prefix(s)
                .then(|| tree.new_alert_prefix(s, arena.grouped_alert(s)));
            let children = if Some(s) == cut {
                title
                    .into_iter()
                    .chain(branch.and_then(|b| nodes.get(&b).copied()))
                    .collect()
            } else {
                let authored = arena
                    .children(s)
                    .iter()
                    .filter_map(|c| Some((arena.style(*c).order, nodes.get(c).copied()?)));
                let items = title.map(|n| (0, n)).into_iter().chain(authored).collect();
                crate::layout::order::ordered(arena, s, items)
            };
            tree.set_children(nodes[&s], &children);
        }
        tree.find_tables(arena, &slots);
        let root = nodes[&root];
        Ok(Self {
            tree,
            slots,
            nodes,
            root,
        })
    }
    /// Retain the actual owner as the containing block. It is not an arena root
    /// and receives no global root auto-width repair. Only its external resolved
    /// size/location is supplied; child lowering/inheritance is unchanged.
    pub fn constrain_owner(&mut self, arena: &NodeArena, slot: u32, frame: Frame) {
        let mut style = taffy_style(arena, slot);
        style.size = crate::solver::geometry::Size {
            width: crate::solver::style::Dimension::length(frame.width),
            height: crate::solver::style::Dimension::length(frame.height),
        };
        style.min_size = crate::solver::geometry::Size {
            width: crate::solver::style::LengthPercentageAuto::length(frame.width),
            height: crate::solver::style::LengthPercentageAuto::length(frame.height),
        };
        style.max_size = style.min_size;
        style.margin = crate::solver::geometry::Rect {
            left: crate::solver::style::LengthPercentageAuto::length(0.),
            right: crate::solver::style::LengthPercentageAuto::length(0.),
            top: crate::solver::style::LengthPercentageAuto::length(0.),
            bottom: crate::solver::style::LengthPercentageAuto::length(0.),
        };
        style.inset = crate::solver::geometry::Rect {
            left: crate::solver::style::LengthPercentageAuto::auto(),
            right: crate::solver::style::LengthPercentageAuto::auto(),
            top: crate::solver::style::LengthPercentageAuto::auto(),
            bottom: crate::solver::style::LengthPercentageAuto::auto(),
        };
        self.tree.set_style(self.root, style);
    }
    pub fn compute(
        &mut self,
        arena: &NodeArena,
        m: &mut dyn TextMeasurer,
        offer: Offer,
    ) -> Result<(), LayoutError> {
        self.tree
            .compute_mapped(self.root, offer, arena, m, &|s| self.nodes.get(&s).copied())
    }
    pub fn provisional_chrome(&self) -> bool {
        self.tree.provisional_chrome()
    }
    pub fn paint_offers(&self, arena: &NodeArena) -> Vec<(u32, f32)> {
        self.slots
            .iter()
            .filter_map(|&s| {
                if !arena.node_type(s).is_measured_leaf()
                    || arena.node_type(s) == NodeType::Image
                    || arena.node_type(s) == NodeType::Control
                    || arena.is_inline_run(s)
                {
                    return None;
                }
                let mut ancestor = Some(s);
                while let Some(a) = ancestor {
                    if arena.style(a).display == crate::Display::None {
                        return None;
                    }
                    ancestor = arena.parent(a);
                }
                let l = self.tree.layout(self.nodes[&s]);
                Some((
                    s,
                    (l.size.width
                        - l.padding.left
                        - l.padding.right
                        - l.border.left
                        - l.border.right)
                        .max(0.),
                ))
            })
            .collect()
    }
    pub fn frames(
        &self,
        arena: &NodeArena,
        root: u32,
        cut: Option<u32>,
        branch: Option<u32>,
    ) -> Result<RegionGeometry, LayoutError> {
        let mut frames = Vec::with_capacity(self.slots.len());
        let mut offsets = Vec::with_capacity(self.slots.len());
        let mut facts = BoxFacts::default();
        // Each box with the origin it is placed from and its parent's
        // frame's origin, which differ for a table's parts.
        let mut stack = vec![(root, (0., 0.), OWNER, false, (0., 0.))];
        while let Some((s, (x, y), parent, hidden, (px, py))) = stack.pop() {
            let Some(&node) = self.nodes.get(&s) else {
                continue;
            };
            let hidden = hidden || arena.style(s).display == crate::Display::None;
            let l = self.tree.layout(node);
            let inline = arena.is_inline_run(s);
            let frame = if inline {
                Frame::default()
            } else {
                Frame {
                    x: x + l.location.x,
                    y: y + l.location.y,
                    width: l.size.width,
                    height: l.size.height,
                }
            };
            if ![
                frame.x,
                frame.y,
                frame.width,
                frame.height,
                l.scrollable_overflow_rect.right,
                l.scrollable_overflow_rect.bottom,
            ]
            .into_iter()
            .all(f32::is_finite)
            {
                return Err(LayoutError::ContentRegion("nonfinite candidate geometry"));
            }
            // The constrained owner supplies only the external origin/size.
            // Omit it from publication, keeping direct-child parent=OWNER.
            let next_parent = if s == root {
                if frame.x != 0. || frame.y != 0. || inline {
                    return Err(LayoutError::ContentRegion("nonzero derived owner origin"));
                }
                OWNER
            } else {
                if frames.len() == REGION_NODES {
                    return Err(LayoutError::ContentRegion("mounted node limit"));
                }
                let ordinal = frames.len() as u32;
                facts.record(arena, &self.tree, s, node, hidden);
                frames.push(RegionFrame {
                    node: arena.key(s),
                    frame,
                    content: (
                        l.scrollable_overflow_rect.right,
                        l.scrollable_overflow_rect.bottom,
                    ),
                    height_measured: self.tree.height_measured(node),
                });
                offsets.push(RegionOffset {
                    parent,
                    x: x - px + l.location.x,
                    y: y - py + l.location.y,
                    inline,
                });
                ordinal
            };
            let at = (frame.x, frame.y);
            let origin = if inline {
                at
            } else {
                self.tree.parts_origin(arena, s, node, (x, y), at)
            };
            if Some(s) == cut {
                if let Some(b) = branch {
                    stack.push((b, origin, next_parent, hidden, at))
                }
            } else {
                for &c in arena.children(s).iter().rev() {
                    stack.push((c, origin, next_parent, hidden, at))
                }
            }
        }
        Ok(RegionGeometry {
            frames,
            offsets,
            facts,
            provisional_chrome: self.provisional_chrome(),
        })
    }
}

pub(super) struct ShellGeometry {
    pub frames: Vec<RegionFrame>,
    pub facts: BoxFacts,
}

impl BoxFacts {
    /// What the pass resolved for the box `s`, engine node `n`, beside its
    /// frame.
    fn record(&mut self, arena: &NodeArena, tree: &LayoutTree, s: u32, n: NodeId, hidden: bool) {
        let key = arena.key(s);
        if let Some(content) = tree.field_content_rect(arena, s, n).filter(|_| !hidden) {
            self.field_content.insert(key, content);
        }
        if let Some(basis) = tree.button_containing_width(n).filter(|_| !hidden) {
            self.button_bases.insert(key, basis);
        }
        let inset = crate::id::BoxInset::of(arena, s, tree.layout(n), tree.text_item(n));
        if inset != crate::id::BoxInset::default() {
            self.insets.insert(key, inset);
        }
    }
}

/// Compute using the existing shell tree, staging frames without arena writes.
/// The candidate tree above has a separate map and cannot overwrite these IDs.
pub(super) fn shell(
    arena: &NodeArena,
    tree: &mut LayoutTree,
    measurer: &mut dyn TextMeasurer,
    root: u32,
    cut: u32,
    offer: Offer,
) -> Result<ShellGeometry, LayoutError> {
    let engine_root = arena
        .taffy(root)
        .ok_or_else(|| LayoutError::Engine("shell root absent".into()))?;
    let owner = arena
        .taffy(cut)
        .ok_or_else(|| LayoutError::Engine("region owner absent".into()))?;
    tree.cut_children(owner);
    tree.compute(engine_root, offer, arena, measurer)?;
    let mut frames = Vec::new();
    let mut facts = BoxFacts::default();
    let mut stack = vec![(root, 0., 0., false)];
    while let Some((s, x, y, hidden)) = stack.pop() {
        let hidden = hidden || arena.style(s).display == crate::Display::None;
        // An inline run or image has no engine node: its paragraph's.
        if arena.in_paragraph(s) {
            continue;
        }
        let n = arena
            .taffy(s)
            .ok_or_else(|| LayoutError::Engine("shell node absent".into()))?;
        let l = tree.layout(n);
        let frame = Frame {
            x: x + l.location.x,
            y: y + l.location.y,
            width: l.size.width,
            height: l.size.height,
        };
        if ![
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            l.scrollable_overflow_rect.right,
            l.scrollable_overflow_rect.bottom,
        ]
        .into_iter()
        .all(f32::is_finite)
        {
            return Err(LayoutError::ContentRegion("nonfinite shell geometry"));
        }
        facts.record(arena, tree, s, n, hidden);
        frames.push(RegionFrame {
            node: arena.key(s),
            frame,
            content: (
                l.scrollable_overflow_rect.right,
                l.scrollable_overflow_rect.bottom,
            ),
            height_measured: tree.height_measured(n),
        });
        if s != cut {
            // Each independent subtree is laid out after the region.
            for &c in arena.children(s).iter().rev() {
                if !arena.blocks.holds(c) {
                    stack.push((c, frame.x, frame.y, hidden))
                }
            }
        }
    }
    Ok(ShellGeometry { frames, facts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kernel, MonospaceMeasurer, Op};

    #[test]
    fn region_without_fields_or_insets_allocates_no_box_fact_storage() {
        let mut kernel = Kernel::new(Box::new(MonospaceMeasurer::default()));
        let mut ops: Vec<_> = (1..=REGION_NODES as u32)
            .map(|id| Op::CreateView {
                id,
                node_type: NodeType::View,
            })
            .collect();
        ops.push(Op::SetChildren {
            id: 1,
            children: (2..=REGION_NODES as u32).collect(),
        });
        ops.push(Op::AttachRoot { id: 1 });
        kernel.apply(0, 0, &ops).unwrap();
        let arena = kernel.arena();
        let root = kernel.node(1).unwrap().key.index;
        let mut derived = Derived::build(arena, root, None, None, true).unwrap();
        derived
            .compute(
                arena,
                &mut MonospaceMeasurer::default(),
                Offer::definite(400., 300.),
            )
            .unwrap();
        let geometry = derived.frames(arena, root, None, None).unwrap();
        assert_eq!(geometry.frames.len(), REGION_NODES - 1);
        assert!(geometry.facts.field_content.is_empty());
        assert_eq!(geometry.facts.field_content.capacity(), 0);
        assert_eq!(geometry.facts.insets.capacity(), 0);
        assert_eq!(
            geometry.project(Frame::default()).unwrap().len(),
            REGION_NODES - 1
        );
    }
}
