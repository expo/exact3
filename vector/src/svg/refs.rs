use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

/// [`Kernel::resolve_id`]'s rule over any tree, including a kernel-free
/// document (LLP 1048.004). An entry holds the first candidate in tree order
/// at or below each ancestor. A reference walks up to the first indexed ancestor,
/// its deepest common ancestor with any candidate, in O(depth) time.
/// With no shared ancestor it uses the first candidate globally. Tree order
/// compares child positions from the root, then keys; roots have no position.
///
/// Call [`Self::clear`] when candidates, parentage or sibling order change.
#[derive(Debug, Default, Clone)]
pub struct IdIndex<K> {
    entries: RefCell<HashMap<String, Nearest<K>>>,
}

#[derive(Debug, Clone)]
struct Nearest<K> {
    first: Option<K>,
    multiple: bool,
    ancestors: HashMap<K, K>,
}

impl<K: Copy + Ord + Hash> IdIndex<K> {
    /// Forget entries before changing their tree or ids.
    pub fn clear(&mut self) {
        self.entries.get_mut().clear();
    }

    /// Resolve an id. Nonempty candidate sets and their tree positions are
    /// cached until invalidation; sibling lists are read once per parent
    /// while building an entry, even when many candidates share it.
    pub fn resolve<C, I>(
        &self,
        id: &str,
        from: Option<K>,
        candidates: impl FnOnce() -> C,
        parent: impl Fn(K) -> Option<K>,
        children: impl Fn(K) -> I,
    ) -> Option<K>
    where
        C: IntoIterator<Item = K>,
        I: IntoIterator<Item = K>,
    {
        let mut entries = self.entries.borrow_mut();
        if !entries.contains_key(id) {
            let candidates: Vec<_> = candidates().into_iter().collect();
            if candidates.is_empty() {
                return None;
            }
            let mut entry = Nearest {
                first: candidates.first().copied(),
                multiple: candidates.len() > 1,
                ancestors: HashMap::new(),
            };
            if entry.multiple {
                let mut positions: HashMap<K, HashMap<K, usize>> = HashMap::new();
                let mut ranked = Vec::with_capacity(candidates.len());
                for node in candidates {
                    let mut chain = vec![node];
                    let mut order = Vec::new();
                    let mut child = node;
                    while let Some(p) = parent(child) {
                        let siblings = positions
                            .entry(p)
                            .or_insert_with(|| children(p).into_iter().enumerate().map(|(i, c)| (c, i)).collect());
                        order.push(*siblings.get(&child).unwrap_or(&usize::MAX));
                        chain.push(p);
                        child = p;
                    }
                    order.reverse();
                    ranked.push((order, node, chain));
                }
                ranked.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
                entry.first = ranked.first().map(|(_, node, _)| *node);
                for (_, node, chain) in ranked {
                    for ancestor in chain {
                        entry.ancestors.entry(ancestor).or_insert(node);
                    }
                }
            }
            entries.insert(id.to_owned(), entry);
        }
        let entry = &entries[id];
        if !entry.multiple {
            return entry.first;
        }
        let mut node = from?;
        loop {
            if let Some(candidate) = entry.ancestors.get(&node) {
                return Some(*candidate);
            }
            match parent(node) {
                Some(p) => node = p,
                None => return entry.first,
            }
        }
    }
}
