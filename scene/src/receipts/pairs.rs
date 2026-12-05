//! Row pairs in a change (LLP 1078), made only by the publisher a list plan selects
//! ([`crate::Producer::publish_paired`]): the pairs the kernel recorded beside the receipts a
//! change covers ([`Kernel::replaced_since`]), folded in order (`K -> K'` then `K' -> K''` give
//! `K -> K''`; a pair whose created root a later covered commit destroyed without pairing it
//! onward is dropped), and kept only where the change removes a node its consumer holds at the
//! paired key and creates the other, and the held subtree and the created one have the same
//! kinds in the same order with the same child counts and hold no field: a later covered
//! commit may have changed the created row after its pair was recorded, or shown a field in
//! both. A whole revision carries none. Folding indexes the pairs by their created key, and
//! the change's removals are indexed once, so publishing N pairs is linear in N.
use super::*;
use crate::dom::SceneDom;
use exact_scene_schema::dom::NodeKey;
use std::collections::{HashMap, HashSet};

type Pair = (NodeKey, NodeKey);

/// A field's kind: a row that holds one is never paired, since its view carries the user's
/// draft and focus.
const FIELD: u32 = Kind::Field as u32;

impl Receipts {
    /// [`Receipts::publish`], with the row pairs its change may carry.
    #[inline]
    pub(crate) fn publish_paired(
        &mut self,
        kernel: &dyn SceneDom,
        facts: &Facts,
        composing: &BTreeMap<u32, (u32, u32, String)>,
    ) -> Refused<Option<Revision>> {
        let held = self.held_pairs(kernel);
        let mut revision = self.publish(kernel, facts, composing, false)?;
        if let Some(r) = revision.as_mut().filter(|r| r.header.whole == 0 && !held.is_empty()) {
            let removals: HashSet<u64> = r.removals.iter().map(|x| x.key).collect();
            self.probed(removals.len() + held.len());
            let records: HashMap<u32, &Node> = r.nodes.iter().map(|n| (n.node, n)).collect();
            let made = |(id, generation): (u32, u32)| {
                records.get(&id).is_some_and(|n| n.generation == generation)
            };
            let replaces = held
                .iter()
                .filter(|(from, _, node, shape)| {
                    removals.contains(from)
                        && made(*node)
                        && created_shape(r, &records, node.0, shape)
                })
                .map(|&(_, from, (node, _), _)| Replace::new(node, from))
                .collect();
            r.replaces = replaces;
        }
        Ok(revision)
    }

    /// Count `n` probes of an index made while publishing pairs; development builds count.
    #[inline(always)]
    fn probed(&self, _n: usize) {
        #[cfg(debug_assertions)]
        self.pair_probes.set(self.pair_probes.get() + _n);
    }

    /// The covered commits' pairs, folded, whose `from` the consumer holds at the paired key
    /// and whose `to` it does not hold at its generation, and whose held subtree holds no
    /// field: each as the removal key the change must carry, the held node, the node and
    /// generation the change must create, and the held subtree's shape.
    fn held_pairs(&self, kernel: &dyn SceneDom) -> Vec<(u64, u32, (u32, u32), Vec<(u32, usize)>)> {
        let Some(since) = self.stamp.map(|s| s.1) else {
            return Vec::new();
        };
        let mut recorded = kernel.replaced_since(since).into_iter().peekable();
        if recorded.peek().is_none() {
            return Vec::new();
        }
        let Some(commits) = kernel.receipts_since(since) else {
            return Vec::new();
        };
        // Each folded pair, whether it is still live, and the live ones by their created key.
        let mut pairs: Vec<(Pair, bool)> = Vec::new();
        let mut by_to: HashMap<NodeKey, usize> = HashMap::new();
        for r in commits {
            while recorded.next_if(|(e, _)| *e < r.epoch).is_some() {}
            if let Some((_, made)) = recorded.next_if(|(e, _)| *e == r.epoch) {
                self.probed(2 * made.len());
                for (from, to) in made {
                    let at = by_to.remove(&from).unwrap_or_else(|| {
                        pairs.push(((from, to), true));
                        pairs.len() - 1
                    });
                    pairs[at].0 .1 = to;
                    by_to.insert(to, at);
                }
            }
            if !by_to.is_empty() {
                self.probed(r.destroyed.len());
                for key in &r.destroyed {
                    if let Some(at) = by_to.remove(key) {
                        pairs[at].1 = false;
                    }
                }
            }
        }
        let held = |key: NodeKey| {
            let id = self.slots.by_key(key)?.id;
            let item = self.snapshot.items.get(&id)?;
            (item.node.generation == key.generation).then(|| (item.node.key(), id))
        };
        let new = |key: NodeKey| {
            let id = kernel.node_by_key(key)?.id;
            let held = self.snapshot.items.get(&id);
            held.is_none_or(|o| o.node.generation != key.generation).then_some((id, key.generation))
        };
        pairs
            .into_iter()
            .filter(|&(_, live)| live)
            .filter_map(|((from, to), _)| {
                let (key, id) = held(from)?;
                let new = new(to)?;
                let mut shape = Vec::new();
                held_shape(&self.snapshot, id, &mut shape);
                shape.iter().all(|&(kind, _)| kind != FIELD).then_some((key, id, new, shape))
            })
            .collect()
    }
}

/// The kinds and child counts of the held subtree at `id`, in preorder.
fn held_shape(snapshot: &Snapshot, id: u32, out: &mut Vec<(u32, usize)>) {
    let Some(item) = snapshot.items.get(&id) else {
        return out.push((u32::MAX, 0));
    };
    out.push((item.node.kind, item.children.len()));
    for &child in &item.children {
        held_shape(snapshot, child, out);
    }
}

/// Whether the subtree the change creates at `id` has `shape`: the same kinds in the same
/// order with the same child counts as the held one, and no field.
fn created_shape(
    r: &Revision,
    records: &HashMap<u32, &Node>,
    id: u32,
    shape: &[(u32, usize)],
) -> bool {
    fn walk(
        r: &Revision,
        records: &HashMap<u32, &Node>,
        id: u32,
        shape: &mut std::slice::Iter<'_, (u32, usize)>,
    ) -> bool {
        let (Some(n), Some(&(kind, count))) = (records.get(&id), shape.next()) else {
            return false;
        };
        let start = n.children_offset as usize;
        let Some(children) = r.children.get(start..start + n.children_count as usize) else {
            return false;
        };
        n.kind == kind
            && n.kind != FIELD
            && children.len() == count
            && children.iter().all(|&c| walk(r, records, c, shape))
    }
    let mut rest = shape.iter();
    walk(r, records, id, &mut rest) && rest.next().is_none()
}
