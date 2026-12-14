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

#[derive(Default)]
pub(super) struct Walk {
    pending: Vec<SlotId>,
}

impl Walk {
    pub(super) fn subtree<'a, 's>(
        &'a mut self,
        turn: &'a Turn<'s>,
        root: SlotId,
    ) -> impl Iterator<Item = SlotId> + use<'a, 's> {
        self.pending.clear();
        self.pending.push(root);
        core::iter::from_fn(move || {
            let node = self.pending.pop()?;
            if let Some(children) = turn.collection(node) {
                let start = self.pending.len();
                self.pending.extend(children.iter());
                self.pending[start..].reverse();
            }
            Some(node)
        })
    }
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
        retired: &[SlotId],
        walk: &mut Walk,
        turn: &Turn<'_>,
    ) {
        for m in mounted.iter().filter(|m| matches!(m.child, Child::Row(_))) {
            let id = m.slot.unwrap();
            if !self.live.contains_key(&id) {
                for node in walk.subtree(turn, id).skip(1) {
                    self.take(node);
                }
                self.take(id);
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
        self.retire(retired);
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
