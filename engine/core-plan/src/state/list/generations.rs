//! Collection view numbers and core slots have separate lifetimes. A mount takes the
//! generation after the one most lately retired: a row's content then its wrapper, then
//! the spacers, and last the departed subtrees retire in the order they left.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

#[derive(Clone, Default)]
pub(in crate::state) struct Mounts {
    retired: Vec<u32>,
    pub(in crate::state) live: BTreeMap<SlotId, u32>,
}

pub(super) fn subtree(turn: &Turn<'_>, root: SlotId) -> Vec<SlotId> {
    let mut result = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        result.push(node);
        if let Some(children) = turn.collection(node) {
            let next: Vec<_> = children.iter().collect();
            pending.extend(next.into_iter().rev());
        }
    }
    result
}
impl Mounts {
    pub(super) fn keep_or_take(&mut self, node: SlotId) {
        if !self.live.contains_key(&node) {
            self.take(node);
        }
    }

    /// The generation after the last is 1, and never zero: no mount is refused for its
    /// number.
    fn take(&mut self, node: SlotId) {
        let generation = match self.retired.pop().unwrap_or(0).wrapping_add(1) {
            0 => 1,
            next => next,
        };
        self.live.insert(node, generation);
    }
    fn retire(&mut self, removed: &[SlotId]) {
        for node in removed {
            self.retired.push(self.live.remove(node).unwrap_or(1));
        }
    }
    pub(super) fn exchange(
        &mut self,
        mounted: &[Mounted],
        retired: Vec<Vec<SlotId>>,
        turn: &Turn<'_>,
    ) {
        for m in mounted.iter().filter(|m| matches!(m.child, Child::Row(_))) {
            let id = m.slot.unwrap();
            if !self.live.contains_key(&id) {
                let nodes = subtree(turn, id);
                for &n in nodes[1..].iter().chain(nodes.first()) {
                    self.take(n)
                }
            }
        }
        for m in mounted
            .iter()
            .filter(|m| matches!(m.child, Child::Space(..)))
        {
            let id = m.slot.unwrap();
            if !self.live.contains_key(&id) {
                self.take(id)
            }
        }
        for nodes in &retired {
            self.retire(nodes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generation after the last is 1, as the current engine's slot wraps
    /// (`kernel/src/arena.rs`, `alloc`), and the turn that mounts it is not refused.
    #[test]
    fn the_generation_after_the_last_is_one() {
        let mut mounts = Mounts {
            retired: vec![u32::MAX, 7],
            live: BTreeMap::new(),
        };
        let [first, second] = [0, 1].map(|slot| SlotId {
            slot,
            generation: 0,
        });
        mounts.take(first);
        mounts.take(second);
        assert_eq!([mounts.live[&first], mounts.live[&second]], [8, 1]);
    }
}
