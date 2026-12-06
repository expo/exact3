//! A persistent ordered map. A clone shares every node, and a write copies only the nodes
//! on the path it changes, so a turn builds its next index beside the one that stands and
//! commits it by a move, which allocates nothing. Lookup, insertion and removal compare
//! O(log n) keys; a range from a key visits O(log n + k) nodes. The tree is an AVL tree,
//! so its height stays under 1.45 log2(n + 2).
use alloc::{rc::Rc, vec::Vec};
use core::{borrow::Borrow, cmp::Ordering};

type Link<K, V> = Option<Rc<Node<K, V>>>;

#[derive(Clone)]
struct Node<K, V> {
    key: K,
    value: V,
    height: u8,
    left: Link<K, V>,
    right: Link<K, V>,
}

/// Keys in order, each with one value. Keys and values are cloned when a write copies the
/// node that holds them, so both should be cheap to clone (`Rc<str>`, a count, an `Rc`).
pub struct Ordered<K, V> {
    root: Link<K, V>,
    len: usize,
}

impl<K, V> Clone for Ordered<K, V> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            len: self.len,
        }
    }
}

impl<K, V> Default for Ordered<K, V> {
    fn default() -> Self {
        Self { root: None, len: 0 }
    }
}

fn height<K, V>(link: &Link<K, V>) -> u8 {
    link.as_ref().map_or(0, |node| node.height)
}

impl<K, V> Ordered<K, V> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.get_key_value(key).map(|(_, value)| value)
    }

    /// The key as the map holds it, with its value.
    pub fn get_key_value<Q: Ord + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
    {
        let mut link = &self.root;
        while let Some(node) = link {
            match key.cmp(node.key.borrow()) {
                Ordering::Less => link = &node.left,
                Ordering::Greater => link = &node.right,
                Ordering::Equal => return Some((&node.key, &node.value)),
            }
        }
        None
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.get(key).is_some()
    }

    /// Every entry, in key order.
    pub fn iter(&self) -> Iter<'_, K, V> {
        let mut iter = Iter { stack: Vec::new() };
        iter.descend(&self.root);
        iter
    }

    /// The entries whose keys are at or after `from`, in key order.
    pub fn range_from<Q: Ord + ?Sized>(&self, from: &Q) -> Iter<'_, K, V>
    where
        K: Borrow<Q>,
    {
        let mut stack = Vec::new();
        let mut link = &self.root;
        while let Some(node) = link {
            if node.key.borrow() >= from {
                stack.push(&**node);
                link = &node.left;
            } else {
                link = &node.right;
            }
        }
        Iter { stack }
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    /// The nodes this map holds that `before` does not: those the writes since it was
    /// cloned from `before` copied or made. A work count for tests; it allocates.
    pub fn copied_from(&self, before: &Self) -> usize {
        fn nodes<K, V>(link: &Link<K, V>, out: &mut Vec<*const Node<K, V>>) {
            if let Some(node) = link {
                out.push(Rc::as_ptr(node));
                nodes(&node.left, out);
                nodes(&node.right, out);
            }
        }
        let (mut old, mut new) = (Vec::new(), Vec::new());
        nodes(&before.root, &mut old);
        nodes(&self.root, &mut new);
        old.sort_unstable();
        new.iter().filter(|n| old.binary_search(n).is_err()).count()
    }

    /// Whether two maps share their root: a copy no write has changed.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.root, &other.root) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl<K: Ord + Clone, V: Clone> Ordered<K, V> {
    /// Set `key`'s value; returns whether the key is new.
    pub fn insert(&mut self, key: K, value: V) -> bool {
        let added = insert(&mut self.root, key, value);
        self.len += usize::from(added);
        added
    }

    /// Remove `key`; returns whether it was present. An absent key copies nothing.
    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        if !self.contains_key(key) {
            return false;
        }
        remove(&mut self.root, key);
        self.len -= 1;
        true
    }
}

fn fix<K, V>(node: &mut Node<K, V>) {
    node.height = 1 + height(&node.left).max(height(&node.right));
}

fn rotate_right<K: Clone, V: Clone>(root: &mut Rc<Node<K, V>>) {
    let mut left = Rc::make_mut(root).left.take().expect("a left child");
    let node = Rc::make_mut(root);
    node.left = Rc::make_mut(&mut left).right.take();
    fix(node);
    let old = core::mem::replace(root, left);
    let node = Rc::make_mut(root);
    node.right = Some(old);
    fix(node);
}

fn rotate_left<K: Clone, V: Clone>(root: &mut Rc<Node<K, V>>) {
    let mut right = Rc::make_mut(root).right.take().expect("a right child");
    let node = Rc::make_mut(root);
    node.right = Rc::make_mut(&mut right).left.take();
    fix(node);
    let old = core::mem::replace(root, right);
    let node = Rc::make_mut(root);
    node.left = Some(old);
    fix(node);
}

fn balance<K: Clone, V: Clone>(root: &mut Rc<Node<K, V>>) {
    let node = Rc::make_mut(root);
    fix(node);
    let (left, right) = (height(&node.left), height(&node.right));
    if left > right + 1 {
        let child = node.left.as_mut().expect("a taller left");
        if height(&child.left) < height(&child.right) {
            rotate_left(child);
        }
        rotate_right(root);
    } else if right > left + 1 {
        let child = node.right.as_mut().expect("a taller right");
        if height(&child.right) < height(&child.left) {
            rotate_right(child);
        }
        rotate_left(root);
    }
}

fn insert<K: Ord + Clone, V: Clone>(link: &mut Link<K, V>, key: K, value: V) -> bool {
    let Some(root) = link.as_mut() else {
        *link = Some(Rc::new(Node {
            key,
            value,
            height: 1,
            left: None,
            right: None,
        }));
        return true;
    };
    let node = Rc::make_mut(root);
    let added = match key.cmp(&node.key) {
        Ordering::Less => insert(&mut node.left, key, value),
        Ordering::Greater => insert(&mut node.right, key, value),
        Ordering::Equal => {
            node.value = value;
            return false;
        }
    };
    if added {
        balance(root);
    }
    added
}

/// Remove `key`, which the tree holds.
fn remove<K: Ord + Clone, V: Clone, Q: Ord + ?Sized>(link: &mut Link<K, V>, key: &Q)
where
    K: Borrow<Q>,
{
    let root = link.as_mut().expect("a present key");
    match key.cmp(root.key.borrow()) {
        Ordering::Less => {
            remove(&mut Rc::make_mut(root).left, key);
            balance(root);
        }
        Ordering::Greater => {
            remove(&mut Rc::make_mut(root).right, key);
            balance(root);
        }
        Ordering::Equal => {
            let node = link.take().expect("a present key");
            let Node { left, right, .. } = Rc::try_unwrap(node).unwrap_or_else(|n| (*n).clone());
            *link = match (left, right) {
                (None, None) => None,
                (Some(child), None) | (None, Some(child)) => Some(child),
                (Some(left), Some(right)) => {
                    let mut right = Some(right);
                    let (key, value) = take_min(&mut right);
                    let mut root = Rc::new(Node {
                        key,
                        value,
                        height: 0,
                        left: Some(left),
                        right,
                    });
                    balance(&mut root);
                    Some(root)
                }
            };
        }
    }
}

/// Remove the least entry of a nonempty subtree and return it.
fn take_min<K: Clone, V: Clone>(link: &mut Link<K, V>) -> (K, V) {
    let root = link.as_mut().expect("a nonempty subtree");
    if root.left.is_some() {
        let least = take_min(&mut Rc::make_mut(root).left);
        balance(root);
        return least;
    }
    let node = link.take().expect("a nonempty subtree");
    let Node {
        key, value, right, ..
    } = Rc::try_unwrap(node).unwrap_or_else(|n| (*n).clone());
    *link = right;
    (key, value)
}

pub struct Iter<'a, K, V> {
    stack: Vec<&'a Node<K, V>>,
}

impl<'a, K, V> Iter<'a, K, V> {
    fn descend(&mut self, mut link: &'a Link<K, V>) {
        while let Some(node) = link {
            self.stack.push(node);
            link = &node.left;
        }
    }
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);
    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        self.descend(&node.right);
        Some((&node.key, &node.value))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::collections::BTreeMap;

    fn balanced<K, V>(link: &Link<K, V>) -> u8 {
        let Some(node) = link else { return 0 };
        let (l, r) = (balanced(&node.left), balanced(&node.right));
        assert!(l.abs_diff(r) <= 1, "an unbalanced node");
        assert_eq!(node.height, 1 + l.max(r), "a stale height");
        node.height
    }

    /// Each operation agrees with an ordered map, and a copy taken before it is unchanged.
    #[test]
    fn agrees_with_an_ordered_map_and_copies_stand() {
        let (mut map, mut model) = (Ordered::default(), BTreeMap::new());
        let mut snapshots = Vec::new();
        let mut seed = 7u64;
        for step in 0..4_000u32 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let key = (seed >> 33) % 512;
            if seed >> 63 == 0 {
                assert_eq!(map.insert(key, step), model.insert(key, step).is_none());
            } else {
                assert_eq!(map.remove(&key), model.remove(&key).is_some());
            }
            if step % 400 == 0 {
                snapshots.push((map.clone(), model.clone()));
            }
            assert_eq!(map.len(), model.len());
            balanced(&map.root);
        }
        for (map, model) in snapshots.iter().chain([&(map, model)]) {
            let got: Vec<_> = map.iter().map(|(k, v)| (*k, *v)).collect();
            let want: Vec<_> = model.iter().map(|(k, v)| (*k, *v)).collect();
            assert_eq!(got, want);
            for from in [0, 100, 511, 600] {
                let got: Vec<_> = map.range_from(&from).map(|(k, _)| *k).collect();
                let want: Vec<_> = model.range(from..).map(|(k, _)| *k).collect();
                assert_eq!(got, want);
            }
        }
    }

    /// Cost law: each write to a copy makes at most height + 2 nodes (its path, the node
    /// it adds and one a double rotation copies), at 1,000 and at 16,000 keys, and shares
    /// every other node. The seed builds the copy over again, and
    /// the same check refuses it.
    #[test]
    fn a_write_to_a_copy_copies_only_its_path() {
        for seed in [false, true] {
            let mut refused = 0;
            for n in [1_000u64, 16_000] {
                let mut map = Ordered::default();
                for key in 0..n {
                    map.insert(key * 2, ());
                }
                let before = map.clone();
                let mut after = if seed {
                    let mut rebuilt = Ordered::default();
                    for (key, _) in before.iter() {
                        rebuilt.insert(*key, ());
                    }
                    rebuilt
                } else {
                    before.clone()
                };
                after.insert(n + 1, ());
                after.remove(&(n / 2 * 2));
                let bound = 2 * (usize::from(height(&before.root)) + 2);
                let made = after.copied_from(&before);
                std::println!("{n} keys seed={seed}: {made} nodes made, bound {bound}");
                if made > bound {
                    refused += 1;
                } else {
                    assert_eq!(before.len() + 1 - 1, after.len());
                }
                assert!(before.contains_key(&(n / 2 * 2)), "the copy taken stands");
            }
            assert_eq!(refused, if seed { 2 } else { 0 }, "seed={seed}");
        }
    }
}
