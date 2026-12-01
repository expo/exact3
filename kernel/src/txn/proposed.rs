//! The tree a batch proposes, read before any of it is written: the validation's own view
//! of the batch (`Staged`), with each node's props and position row as the batch leaves
//! them. A host that refuses some trees asks this before a one-phase commit writes, so a
//! refusal has nothing to put back (LLP 1172 P9: no staged commit for it).
//!
//! What it reads it reads through the writer: a node the batch makes starts at the op the
//! validation records as making its current generation, and its position row is the
//! node's own replayed with the writer's own patch and clear. The content region is the one publication keeps: its owner's generation
//! survives the batch.
use super::{validate, ApplyError, NodeArena, Op, Staged, State};
use crate::generated::{NodeType, PositionType, PropId, StyleId};
use crate::id::{IdSet, ViewId};
use crate::props::PropValue;
use crate::StyleProps;

/// The tree `ops` would make of the arena, read by [`crate::Kernel::proposed`].
pub struct Proposed<'p> {
    staged: &'p Staged<'p>,
    ops: &'p [Op],
    owner: Option<ViewId>,
    /// The tree before the staged commit that wrote this one, where one has written.
    before: Option<&'p NodeArena>,
}

/// `read` of the tree `ops` would make, if the batch validates; nothing is written.
/// `owner` is the registered content region's owner, where its key resolves; `before` is the
/// tree before a staged commit that has written the arena.
pub(crate) fn proposed<R>(
    arena: &NodeArena,
    ops: &[Op],
    owner: Option<ViewId>,
    before: Option<&NodeArena>,
    read: impl FnOnce(&Proposed<'_>) -> R,
) -> Result<R, ApplyError> {
    let (mut read, mut out) = (Some(read), None);
    validate(
        arena,
        ops,
        Some(&mut |staged: &Staged<'_>| {
            let read = read.take().expect("a validation inspects once");
            out = Some(read(&Proposed {
                staged,
                ops,
                owner,
                before,
            }));
        }),
    )?;
    Ok(out.expect("a validation that passes inspects"))
}

/// Whether `op` can change whether a node is a modal target or can be given a block: its
/// tag, role, popover or position row, its parent, or its being a root.
pub(crate) fn may_move_target(op: &Op) -> bool {
    match op {
        Op::SetProp { prop, .. } | Op::ClearProp { prop, .. } => TARGET_PROPS.contains(prop),
        Op::SetStyle { patch, .. } => position(patch.mask.union(patch.written)),
        Op::ClearStyle { mask, .. } => position(*mask),
        Op::SetChildren { .. } | Op::AttachRoot { .. } => true,
        Op::CreateView { .. } | Op::DestroyView { .. } | Op::SetLooks { .. } => false,
    }
}

const TARGET_PROPS: [PropId; 3] = [
    PropId::SemanticTag,
    PropId::AccessibilityRole,
    PropId::Popover,
];

fn position(mask: crate::StyleMask) -> bool {
    mask.has(StyleId::PositionType)
}

impl Proposed<'_> {
    /// The node's type, where the batch leaves it live.
    pub fn node_type(&self, id: ViewId) -> Option<NodeType> {
        match self.staged.state(id) {
            State::Live(t) | State::Created(t) => Some(t),
            State::Destroyed | State::Unknown => None,
        }
    }

    /// The prop `prop` of `id` as the batch leaves it: its last write in the batch, or what
    /// the arena holds. A node the batch makes starts with none.
    pub fn prop(&self, id: ViewId, prop: PropId) -> Option<&PropValue> {
        let born = self.born(id)?;
        let written = self.since(born).iter().rev().find_map(|op| match op {
            Op::SetProp {
                id: at,
                prop: p,
                value,
            } if *at == id && *p == prop => Some(Some(value)),
            Op::ClearProp { id: at, prop: p } if *at == id && *p == prop => Some(None),
            _ => None,
        });
        match (written, born) {
            (Some(value), _) => value,
            (None, Some(_)) => None,
            (None, None) => {
                let arena = self.staged.arena;
                arena.props(arena.slot_of(id)?).get(prop)
            }
        }
    }

    /// Whether `id` is under a root as the batch leaves it, where the native pass visits it.
    pub fn attached(&self, id: ViewId) -> bool {
        let mut top = id;
        for _ in 0..=super::MAX_DEPTH {
            match self.staged.parent_of(top) {
                Some(parent) => top = parent,
                None => break,
            }
        }
        self.node_type(top).is_some() && self.staged.is_root(top)
    }

    /// Why `id` cannot be given a block in this tree, as
    /// [`crate::Kernel::host_block_refusal`] answers of the tree once written.
    pub fn host_block_refusal(&self, id: ViewId) -> Result<(), crate::KernelError> {
        use crate::error::LayoutError;
        let Some(node_type) = self.node_type(id) else {
            return Err(LayoutError::UnknownView(id).into());
        };
        let parent = self.staged.parent_of(id);
        let parent_type = parent.and_then(|p| self.node_type(p));
        let run = |t, p: Option<NodeType>| t == NodeType::Text && p == Some(NodeType::Text);
        let grand = parent.and_then(|p| self.staged.parent_of(p));
        let inline_image = node_type == NodeType::Image
            && parent_type == Some(NodeType::Text)
            && !run(NodeType::Text, grand.and_then(|g| self.node_type(g)));
        let refused = if self.staged.is_root(id) {
            Some("a root is laid out in its offer")
        } else if run(node_type, parent_type) || inline_image {
            Some("an inline run or image has no box of its own")
        } else if self.region() && !self.lifted(id) {
            Some("only a top-layer block while a content region is registered")
        } else {
            None
        };
        refused.map_or(Ok(()), |why| Err(LayoutError::HostBlock(why).into()))
    }

    /// Why a modal target under a root that `ops` can change cannot be given a block: each
    /// node whose tag, role, popover or position `ops` write, and each node `ops` place or
    /// make a root, where it was none before them (a staged commit's included), with all it
    /// holds. What `ops` change of no such node leaves every other target as it was
    /// (`may_move_target`).
    pub fn target_refusal(&self, ops: &[Op]) -> Result<(), crate::KernelError> {
        let mut seen = IdSet::default();
        let mut tops = Vec::new();
        for op in ops.iter().filter(|op| may_move_target(op)) {
            match op {
                Op::SetChildren { children, .. } => tops.extend(children.iter().copied()),
                // A root attached again changes nothing it holds.
                Op::AttachRoot { id } if self.root_added(*id) => tops.push(*id),
                Op::SetProp { id, .. }
                | Op::ClearProp { id, .. }
                | Op::SetStyle { id, .. }
                | Op::ClearStyle { id, .. } => {
                    if seen.insert(*id) && self.attached(*id) {
                        self.refuse_target(*id)?;
                    }
                }
                _ => {}
            }
        }
        // Each subtree a batch places is walked once, if it ends under a root.
        let (mut walked, mut stack) = (IdSet::default(), Vec::new());
        for top in tops {
            if self.attached(top) {
                stack.push(top);
            }
            while let Some(id) = stack.pop() {
                if walked.insert(id) {
                    if seen.insert(id) {
                        self.refuse_target(id)?;
                    }
                    stack.extend(self.staged.children_of(id));
                }
            }
        }
        Ok(())
    }

    /// Whether `id` is a root the batch makes of a node that was none: one the validation
    /// records as added, or, where a staged commit has written the batch, a root whose node
    /// was none before that commit's first write.
    fn root_added(&self, id: ViewId) -> bool {
        if self.staged.roots_added.contains(&id) {
            return true;
        }
        let Some(before) = self.before else {
            return false;
        };
        let was_root = |key| before.resolve(key).is_some_and(|slot| before.is_root(slot));
        self.staged.is_root(id) && self.staged.arena.key_of(id).is_some_and(|k| !was_root(k))
    }

    /// `id`'s refusal, where it is a modal target.
    fn refuse_target(&self, id: ViewId) -> Result<(), crate::KernelError> {
        let text = |prop| self.prop(id, prop).and_then(|v| v.as_str());
        let target = crate::invocation::is_modal_target(
            text(PropId::SemanticTag),
            text(PropId::AccessibilityRole),
            self.prop(id, PropId::Popover).is_some(),
        );
        match target && self.node_type(id).is_some() {
            true => self.host_block_refusal(id),
            false => Ok(()),
        }
    }

    /// Whether a content region is registered once the batch is published: its owner's
    /// generation is one the batch neither destroys nor makes again.
    fn region(&self) -> bool {
        self.owner
            .is_some_and(|owner| matches!(self.staged.state(owner), State::Live(_)))
    }

    /// Whether `id` is in the top layer as the batch leaves it: a popover whose author did
    /// not write `position: sticky` (`style::top_layer::lifted`). A start's row is no
    /// author's, so only the node's own row can keep it out.
    fn lifted(&self, id: ViewId) -> bool {
        if self.prop(id, PropId::Popover).is_none() {
            return false;
        }
        let Some(born) = self.born(id) else {
            return false;
        };
        // The node's own row, then the writer's own patch and clear of it. Where the writer
        // skips one it would change nothing: a row its style does not set holds the default.
        let arena = self.staged.arena;
        let mut style = match (born, arena.slot_of(id)) {
            (None, Some(slot)) => arena.style(slot).clone(),
            _ => StyleProps::default(),
        };
        for op in self.since(born) {
            match op {
                Op::SetStyle { id: at, patch } if *at == id => style.apply_patch(patch),
                Op::ClearStyle {
                    id: at,
                    mask,
                    written,
                } if *at == id => style.clear_authored(*mask, *written),
                _ => {}
            }
        }
        let row = crate::style::top_layer::of_popover(&style, true);
        row == PositionType::Absolute
    }

    /// The ops after `born`: all of them for a node the arena holds, else those after the op
    /// that made the node's current generation.
    fn since(&self, born: Option<usize>) -> &[Op] {
        &self.ops[born.map_or(0, |at| at + 1)..]
    }

    /// `None` where the batch leaves `id` dead; else the op that made its current
    /// generation, for a node the batch makes, or `None` within for one the arena holds.
    fn born(&self, id: ViewId) -> Option<Option<usize>> {
        match self.staged.state(id) {
            State::Live(_) => Some(None),
            State::Created(_) => Some(self.staged.born.get(&id).map(|at| *at as usize)),
            State::Destroyed | State::Unknown => None,
        }
    }
}
