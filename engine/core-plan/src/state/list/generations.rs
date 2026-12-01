//! Collection view numbers and core slots have separate lifetimes. Publish the
//! mount generations in collection operation order: create row content then its
//! wrapper, create spacers, then destroy departed subtrees in collection order.
use super::*;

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
    fn take(&mut self, node: SlotId) -> Result<(), CoreFault> {
        let generation = self
            .retired
            .pop()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(CoreFault::IntegerOverflow)?;
        self.live.insert(node, generation);
        Ok(())
    }
    fn retire(&mut self, removed: &[SlotId]) {
        for node in removed {
            self.retired.push(self.live.remove(node).unwrap_or(1));
        }
    }
    pub(super) fn exchange(
        &mut self,
        mounted: &[Mounted],
        old: &[Keyed],
        index: &SizeIndex,
        mut retired: Vec<(Child, Vec<SlotId>)>,
        turn: &Turn<'_>,
    ) -> Result<(), CoreFault> {
        for m in mounted.iter().filter(|m| matches!(m.child, Child::Row(_))) {
            let id = m.slot.unwrap();
            if !self.live.contains_key(&id) {
                let nodes = subtree(turn, id);
                for &n in nodes[1..].iter().chain(nodes.first()) {
                    self.take(n)?
                }
            }
        }
        retired.sort_by_key(|(c, _)| match c {
            Child::Row(i) => {
                let key = &old[*i].identity;
                (usize::from(index.position(key).is_some()), key.as_str(), 0)
            }
            Child::Space(i, _) => (2, "", *i),
        });
        for m in mounted
            .iter()
            .filter(|m| matches!(m.child, Child::Space(..)))
        {
            let id = m.slot.unwrap();
            if !self.live.contains_key(&id) {
                self.take(id)?
            }
        }
        for (_, nodes) in &retired {
            self.retire(nodes)
        }
        Ok(())
    }
}
