//! What a commit staged over several phases asks of the transaction before it copies
//! what it would be undone from (`Kernel::begin_document_commit`).
use super::{capacity, validate, ApplyError, NodeArena, Op, MAX_DEPTH};
use crate::generated::NodeType;
use crate::id::{IdMap, IdSet, ViewId};

/// Whether `continue_document` would write `ops`: its validation alone, for a caller
/// that prepares something between the check and the first write.
pub(crate) fn validated(arena: &NodeArena, ops: &[Op]) -> Result<(), ApplyError> {
    validate(
        arena,
        ops,
        #[cfg(exact_native)]
        None,
    )
    .map(|_| ())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Live(NodeType),
    Created(NodeType),
    Destroyed,
    Unknown,
}

/// How an ancestor walk ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Walk {
    Ended,
    TooDeep,
    Cycle,
}

/// The batch's view of the tree during validation: the arena plus overrides.
pub(super) struct Staged<'a> {
    pub(super) arena: &'a NodeArena,
    pub(super) created: IdMap<ViewId, NodeType>,
    /// The op that made each node the batch creates, its current generation's.
    #[cfg(exact_native)]
    pub(super) born: IdMap<ViewId, u32>,
    pub(super) destroyed: IdSet<ViewId>,
    pub(super) parents: IdMap<ViewId, Option<ViewId>>,
    pub(super) children: IdMap<ViewId, Vec<ViewId>>,
    pub(super) roots_added: IdSet<ViewId>,
    pub(super) roots_removed: IdSet<ViewId>,
}

impl<'a> Staged<'a> {
    pub(super) fn new(arena: &'a NodeArena, capacity: &capacity::Batch) -> Self {
        Staged {
            arena,
            created: IdMap::with_capacity_and_hasher(capacity.created, Default::default()),
            #[cfg(exact_native)]
            born: IdMap::default(),
            destroyed: IdSet::with_capacity_and_hasher(capacity.destroyed, Default::default()),
            parents: IdMap::with_capacity_and_hasher(capacity.parents, Default::default()),
            children: IdMap::with_capacity_and_hasher(capacity.children, Default::default()),
            roots_added: IdSet::with_capacity_and_hasher(capacity.roots_added, Default::default()),
            roots_removed: IdSet::with_capacity_and_hasher(
                capacity.roots_removed,
                Default::default(),
            ),
        }
    }

    pub(super) fn state(&self, id: ViewId) -> State {
        if self.destroyed.contains(&id) {
            return State::Destroyed;
        }
        if let Some(t) = self.created.get(&id) {
            return State::Created(*t);
        }
        match self.arena.slot_of(id) {
            Some(slot) => State::Live(self.arena.node_type(slot)),
            None => State::Unknown,
        }
    }

    /// The node type of a live-or-created id, or the rejection for anything else.
    pub(super) fn require(&self, op_index: usize, id: ViewId) -> Result<NodeType, ApplyError> {
        match self.state(id) {
            State::Live(t) | State::Created(t) => Ok(t),
            State::Destroyed => Err(ApplyError::DestroyedInBatch { op_index, id }),
            State::Unknown => Err(ApplyError::UnknownView { op_index, id }),
        }
    }

    pub(super) fn parent_of(&self, id: ViewId) -> Option<ViewId> {
        if let Some(p) = self.parents.get(&id) {
            return *p;
        }
        let slot = self.arena.slot_of(id)?;
        self.arena.parent(slot).map(|p| self.arena.local_id(p))
    }

    /// The staged children of `id`. A child that left in this batch still
    /// sits in the list it left (so leaving is O(1)); its staged parent
    /// says it is gone.
    pub(super) fn children_of(&self, id: ViewId) -> Vec<ViewId> {
        let kept = |c: &ViewId| self.parent_of(*c) == Some(id);
        if let Some(c) = self.children.get(&id) {
            #[cfg(test)]
            super::count(c.len(), 0);
            return c.iter().copied().filter(kept).collect();
        }
        match self.arena.slot_of(id) {
            Some(slot) => {
                #[cfg(test)]
                super::count(self.arena.children(slot).len(), 0);
                self.arena
                    .children(slot)
                    .iter()
                    .map(|c| self.arena.local_id(*c))
                    .filter(kept)
                    .collect()
            }
            None => Vec::new(),
        }
    }

    pub(super) fn is_root(&self, id: ViewId) -> bool {
        if self.roots_removed.contains(&id) {
            return false;
        }
        if self.roots_added.contains(&id) {
            return true;
        }
        self.arena
            .slot_of(id)
            .is_some_and(|s| self.arena.is_root(s))
    }

    /// Every ancestor of `id`, walked once per `SetChildren` rather than once
    /// per child, and at most [`MAX_DEPTH`] steps up: with that many above
    /// `id`, its children would already sit past the bound. Every validated
    /// SetChildren rejects cycles, so a revisit is impossible; it is refused
    /// as one rather than looping.
    pub(super) fn ancestors(&self, id: ViewId) -> (IdSet<ViewId>, Walk) {
        let mut out = IdSet::default();
        let mut cur = self.parent_of(id);
        while let Some(p) = cur {
            if !out.insert(p) {
                return (out, Walk::Cycle);
            }
            if out.len() >= MAX_DEPTH as usize {
                return (out, Walk::TooDeep);
            }
            cur = self.parent_of(p);
        }
        (out, Walk::Ended)
    }

    /// Every node this batch attached somewhere, and its subtree, ends at most
    /// [`MAX_DEPTH`] below the top of its tree. Depths are memoized upward and
    /// a checked subtree is not entered again, so a batch walks each affected
    /// node once.
    pub(super) fn check_depth(&self, arrivals: &[(usize, ViewId)]) -> Result<(), ApplyError> {
        let mut depths: IdMap<ViewId, u32> = IdMap::default();
        let mut checked: IdSet<ViewId> = IdSet::default();
        for &(op_index, top) in arrivals {
            if checked.contains(&top)
                || matches!(self.state(top), State::Destroyed | State::Unknown)
            {
                continue;
            }
            let mut stack = vec![(top, self.depth(top, &mut depths))];
            while let Some((id, depth)) = stack.pop() {
                if depth > MAX_DEPTH {
                    return Err(ApplyError::TooDeep {
                        op_index,
                        id,
                        depth,
                    });
                }
                if checked.insert(id) {
                    stack.extend(self.children_of(id).into_iter().map(|c| (c, depth + 1)));
                }
            }
        }
        Ok(())
    }

    /// How many ancestors `id` has in the staged tree, memoized along the way.
    /// A walk past [`MAX_DEPTH`] stops there: that is already a refusal.
    fn depth(&self, id: ViewId, memo: &mut IdMap<ViewId, u32>) -> u32 {
        let mut path = Vec::new();
        let mut cur = id;
        let mut depth = loop {
            if let Some(&known) = memo.get(&cur) {
                break known;
            }
            if path.len() > MAX_DEPTH as usize {
                return MAX_DEPTH + 1;
            }
            match self.parent_of(cur) {
                Some(parent) => {
                    path.push(cur);
                    cur = parent;
                }
                None => {
                    memo.insert(cur, 0);
                    break 0;
                }
            }
        };
        for node in path.into_iter().rev() {
            depth += 1;
            memo.insert(node, depth);
        }
        depth
    }

    pub(super) fn destroy(&mut self, id: ViewId) {
        // Its parent's staged list keeps it; `children_of` filters it out.
        self.parents.insert(id, None);
        if self.is_root(id) {
            self.roots_added.remove(&id);
            self.roots_removed.insert(id);
        }
        // A single op can destroy more nodes than the batch has operations.
        let mut subtree = vec![id];
        let mut next = 0;
        while next < subtree.len() {
            subtree.extend(self.children_of(subtree[next]));
            next += 1;
        }
        self.destroyed.reserve(subtree.len());
        for n in subtree {
            self.destroyed.insert(n);
            self.created.remove(&n);
            #[cfg(exact_native)]
            self.born.remove(&n);
        }
    }
}
