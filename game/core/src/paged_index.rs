//! Persistent key directories. Children stay attached across comparison unwinds.
//!
//! A node is a page of at most 32 entries shared by reference: a clone shares
//! them all, and a write copies the nodes on its path that another holds. A
//! directory whose values are nothing is the whole map ([`Index::digest`],
//! [`Index::changes`]); each node keeps its entries' hash until it is written.
use exact_game_store::{Count, Work};
use std::cell::Cell;
use std::rc::Rc;

const FANOUT: usize = 32;

#[derive(Clone)]
enum Body<K: Copy + Ord> {
    Leaf(Vec<(K, u32)>),
    Branch(Vec<(K, Rc<Node<K>>)>),
}

#[derive(Clone)]
struct Node<K: Copy + Ord> {
    body: Body<K>,
    hash: Cell<Option<u64>>,
}

/// The node behind `node`, copied where another directory shares it, and its
/// hash forgotten.
fn owned<'a, K: Copy + Ord>(node: &'a mut Rc<Node<K>>, work: &Work) -> &'a mut Node<K> {
    if Rc::strong_count(node) > 1 {
        work.add(Count::PagesCopied, 1);
    }
    let node = Rc::make_mut(node);
    node.hash.set(None);
    node
}

#[inline]
fn branch_child<K: Copy + Ord>(children: &[(K, Rc<Node<K>>)], key: &K) -> usize {
    if children.last().is_some_and(|entry| key >= &entry.0) {
        return children.len() - 1;
    }
    children
        .binary_search_by(|(k, _)| k.cmp(key))
        .unwrap_or_else(|i| i.saturating_sub(1))
}

fn split_tail<T>(entries: &mut Vec<T>) -> Vec<T> {
    let mut right = Vec::with_capacity(FANOUT + 1);
    right.extend(entries.drain(FANOUT / 2..));
    right
}

impl<K: Copy + Ord> Node<K> {
    fn leaf(entries: Vec<(K, u32)>) -> Self {
        Self {
            body: Body::Leaf(entries),
            hash: Cell::new(None),
        }
    }

    fn branch(children: Vec<(K, Rc<Node<K>>)>) -> Self {
        Self {
            body: Body::Branch(children),
            hash: Cell::new(None),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match &self.body {
            Body::Leaf(e) => e.len(),
            Body::Branch(c) => c.len(),
        }
    }

    #[inline]
    fn first_entry_key(&self) -> K {
        match &self.body {
            Body::Leaf(e) => e[0].0,
            Body::Branch(c) => c[0].0,
        }
    }

    #[inline]
    fn first_entry_key_opt(&self) -> Option<K> {
        match &self.body {
            Body::Leaf(e) => e.first().map(|(k, _)| *k),
            Body::Branch(c) => c.first().map(|(k, _)| *k),
        }
    }

    /// Where a search for `key` (or past it) goes in this node; with no key,
    /// its first entry.
    fn place(&self, key: Option<&K>, after: bool) -> usize {
        match (key, &self.body) {
            (None, _) => 0,
            (Some(key), Body::Leaf(entries)) => entries
                .binary_search_by(|(k, _)| k.cmp(key))
                .map_or_else(|i| i, |i| i + usize::from(after)),
            (Some(key), Body::Branch(children)) => branch_child(children, key),
        }
    }

    fn get(&self, key: &K, work: &Work) -> Option<(&K, &u32)> {
        let mut n = self;
        loop {
            match &n.body {
                Body::Leaf(entries) => {
                    work.add(Count::PagedSpine, 1);
                    if entries.is_empty() {
                        return None;
                    }
                    let i = entries.binary_search_by(|(k, _)| k.cmp(key)).ok()?;
                    let (k, slot) = &entries[i];
                    return Some((k, slot));
                }
                Body::Branch(children) => {
                    if children.is_empty() {
                        return None;
                    }
                    let at = branch_child(children, key);
                    n = &children[at].1;
                }
            }
        }
    }

    /// Descends once. A shared parent lends a temporary child handle, then
    /// installs it only if the leaf changed. A miss keeps the original path.
    fn edit(node: &mut Rc<Self>, key: Option<K>, edit: Edit, work: &Work) -> Change<K> {
        let children = match &node.body {
            Body::Branch(children) => children,
            Body::Leaf(entries) => {
                work.add(Count::PagedSpine, 1);
                let position = key.map_or(Ok(0), |k| {
                    if entries.last().is_some_and(|e| k > e.0) {
                        Err(entries.len())
                    } else {
                        entries.binary_search_by(|e| e.0.cmp(&k))
                    }
                });
                let old = position.ok().map(|i| entries[i]);
                if matches!(
                    (edit, old),
                    (Edit::Insert(_), Some(_)) | (Edit::Remove, None)
                ) {
                    return Change {
                        old,
                        changed: false,
                        split: None,
                    };
                }
                let Body::Leaf(entries) = &mut owned(node, work).body else {
                    unreachable!()
                };
                match edit {
                    Edit::Insert(slot) => {
                        entries.insert(position.unwrap_err(), (key.unwrap(), slot))
                    }
                    Edit::Move(slot) => entries[position.expect("the moved key exists")].1 = slot,
                    Edit::Remove => {
                        entries.remove(position.unwrap());
                    }
                }
                let split =
                    (entries.len() > FANOUT).then(|| Rc::new(Self::leaf(split_tail(entries))));
                return Change {
                    old,
                    changed: true,
                    split,
                };
            }
        };
        let at = key.map_or(0, |k| branch_child(children, &k));
        let mut detached;
        let shared = Rc::strong_count(node) > 1;
        let child = if shared {
            detached = children[at].1.clone();
            &mut detached
        } else {
            let Body::Branch(children) = &mut Rc::get_mut(node).unwrap().body else {
                unreachable!()
            };
            &mut children[at].1
        };
        let mut change = Self::edit(child, key, edit, work);
        if change.changed {
            let replacement = shared.then(|| child.clone());
            let Body::Branch(children) = &mut owned(node, work).body else {
                unreachable!()
            };
            if let Some(child) = replacement {
                children[at].1 = child;
            }
            if let Some(first) = children[at].1.first_entry_key_opt() {
                children[at].0 = first;
            } else {
                children.remove(at);
            }
            if let Some(right) = change.split.take() {
                children.insert(at + 1, (right.first_entry_key(), right));
            }
            change.split =
                (children.len() > FANOUT).then(|| Rc::new(Self::branch(split_tail(children))));
        }
        change
    }

    /// The wrapping sum of `row` over the keys, kept until a write.
    fn sum(&self, cached: bool, row: &mut dyn FnMut(&K) -> u64, work: &Work) -> u64 {
        if let Some(hash) = self.hash.get().filter(|_| cached) {
            return hash;
        }
        let sum = match &self.body {
            Body::Leaf(entries) => {
                work.add(Count::PagedHashes, 1);
                entries
                    .iter()
                    .fold(0u64, |sum, (key, _)| sum.wrapping_add(row(key)))
            }
            Body::Branch(children) => children.iter().fold(0u64, |sum, (_, c)| {
                sum.wrapping_add(c.sum(cached, row, work))
            }),
        };
        self.hash.set(Some(sum));
        sum
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Insert(u32),
    Move(u32),
    Remove,
}

struct Change<K: Copy + Ord> {
    old: Option<(K, u32)>,
    changed: bool,
    split: Option<Rc<Node<K>>>,
}

#[derive(Clone)]
pub(crate) struct Index<K: Copy + Ord> {
    root: Rc<Node<K>>,
    len: usize,
    pub work: Work,
}

impl<K: Copy + Ord> Index<K> {
    pub fn new() -> Self {
        Self {
            root: Rc::new(Node::leaf(Vec::new())),
            len: 0,
            work: Work::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// The nodes on a path from the root to a leaf.
    pub fn depth(&self) -> usize {
        let mut n = &*self.root;
        let mut depth = 1;
        while let Body::Branch(children) = &n.body {
            let Some((_, c)) = children.first() else {
                break;
            };
            (n, depth) = (c, depth + 1);
        }
        depth
    }

    /// A branch keeps the least key of each child, including its first.
    pub fn first_key(&self) -> Option<&K> {
        match &self.root.body {
            Body::Leaf(e) => e.first().map(|e| &e.0),
            Body::Branch(c) => c.first().map(|c| &c.0),
        }
    }
    pub fn get(&self, key: &K) -> Option<(&K, &u32)> {
        self.root.get(key, &self.work)
    }
    fn edit(&mut self, key: Option<K>, edit: Edit) -> Option<(K, u32)> {
        let change = Node::edit(&mut self.root, key, edit, &self.work);
        if change.changed {
            self.work.add(Count::RowsWritten, 1);
            match edit {
                Edit::Insert(_) => self.len += 1,
                Edit::Move(_) => (),
                Edit::Remove => self.len -= 1,
            }
            if let Some(right) = change.split {
                let left = (self.root.first_entry_key(), self.root.clone());
                self.root = Rc::new(Node::branch(vec![left, (right.first_entry_key(), right)]));
            } else if self.len == 0 {
                self.root = Rc::new(Node::leaf(Vec::new()));
            }
        }
        change.old
    }
    pub fn insert_if_absent(&mut self, key: K, slot: u32) -> Option<u32> {
        self.edit(Some(key), Edit::Insert(slot)).map(|(_, i)| i)
    }
    pub fn update_slot(&mut self, key: &K, slot: u32) {
        self.edit(Some(*key), Edit::Move(slot));
    }
    pub fn remove_entry(&mut self, key: &K) -> Option<(K, u32)> {
        self.edit(Some(*key), Edit::Remove)
    }
    pub fn pop_first(&mut self) -> Option<(K, u32)> {
        self.edit(None, Edit::Remove)
    }
    /// The entries from the least at or after `key`, or from the first with
    /// none, in order: one search from the root, then along each leaf and up
    /// and down the path between leaves, so each node is entered once. Where
    /// `reseek`, a seeded read searches from the root again at each leaf.
    pub fn range(&self, key: Option<&K>, reseek: bool) -> Range<'_, K> {
        let root = &*self.root;
        let mut r = Range {
            path: [(root, 0); DEEPEST],
            depth: 0,
            work: &self.work,
            #[cfg(debug_assertions)]
            reseek,
        };
        let _ = reseek;
        r.seek(key, false);
        r
    }

    /// The wrapping sum of `row` over every key: each node's part is kept
    /// until it is written, unless `cached` is false.
    pub fn digest(&self, cached: bool, row: &mut dyn FnMut(&K) -> u64) -> u64 {
        self.root.sum(cached, row, &self.work)
    }

    /// Merge both directories in key order. Enter each node at most once
    /// and skip the rest of a shared subtree as soon as the paths meet.
    pub fn changes(
        &self,
        before: &Self,
        skip_shared: bool,
        f: &mut dyn FnMut(Option<K>, Option<K>),
    ) {
        if skip_shared && Rc::ptr_eq(&self.root, &before.root) {
            return;
        }
        let (mut a, mut b) = (self.range(None, false), before.range(None, false));
        let (ha, hb) = (a.depth, b.depth);
        while let (Some((x, left)), Some((y, right))) = (a.head(), b.head()) {
            if skip_shared && std::ptr::eq(left, right) {
                a.pop();
                b.pop();
                continue;
            }
            // A branch names its child's least key. On a tie descend the
            // taller side first so shared nodes meet even after a root split.
            let order = x.cmp(y).then_with(|| (hb - b.depth).cmp(&(ha - a.depth)));
            let now = if order.is_gt() { None } else { a.step() };
            let was = if order.is_lt() { None } else { b.step() };
            if now.is_some() || was.is_some() {
                f(now.map(|e| *e.0), was.map(|e| *e.0));
            }
        }
        for (k, _) in a {
            f(Some(*k), None);
        }
        for (k, _) in b {
            f(None, Some(*k));
        }
    }
}

/// The most nodes on a path from a root to a leaf. A node at a height above
/// the leaves gains a child only when one below it splits, and splits only
/// past 32, sixteen more than it was made with; so each height takes sixteen
/// times the inserts of the one below to fill, and 2^64 inserts make a
/// directory 17 deep.
const DEEPEST: usize = 17;

/// The path from the root to the next entry or, between leaves, the next
/// child. Each parent points at the child below it on the path.
pub(crate) struct Range<'a, K: Copy + Ord> {
    path: [(&'a Node<K>, usize); DEEPEST],
    /// The nodes on the path; none once every entry is read.
    depth: usize,
    work: &'a Work,
    /// Whether a seeded read searches from the root again at each leaf.
    #[cfg(debug_assertions)]
    reseek: bool,
}

impl<'a, K: Copy + Ord> Range<'a, K> {
    /// Searches from the root for the least entry at or after `key` (or
    /// strictly after it); with no key, the first.
    fn seek(&mut self, key: Option<&K>, after: bool) {
        let mut node = self.path[0].0;
        self.depth = 0;
        loop {
            self.work.add(Count::PagedSpine, 1);
            let at = node.place(key, after);
            self.path[self.depth] = (node, at);
            self.depth += 1;
            if at == node.len() {
                self.pop();
                return;
            }
            let Body::Branch(children) = &node.body else {
                return;
            };
            node = &children[at].1;
        }
    }

    fn head(&self) -> Option<(&'a K, &'a Node<K>)> {
        let (n, at) = self.path[self.depth.checked_sub(1)?];
        let key = match &n.body {
            Body::Leaf(e) => &e[at].0,
            Body::Branch(c) => &c[at].0,
        };
        Some((key, n))
    }

    fn pop(&mut self) {
        self.depth -= 1;
        self.advance();
    }

    fn advance(&mut self) {
        while self.depth > 0 {
            let (n, i) = &mut self.path[self.depth - 1];
            *i += 1;
            if *i < n.len() {
                return;
            }
            self.depth -= 1;
        }
    }

    /// Enter one child or consume one key. A comparison can skip the child
    /// before the next step, while an ordinary range continues to the leaf.
    fn step(&mut self) -> Option<(&'a K, &'a u32)> {
        let (n, at) = self.path[self.depth - 1];
        match &n.body {
            Body::Leaf(e) => {
                let (key, slot) = &e[at];
                #[cfg(debug_assertions)]
                if self.reseek && at + 1 == e.len() {
                    self.seek(Some(key), true);
                    return Some((key, slot));
                }
                self.advance();
                Some((key, slot))
            }
            Body::Branch(c) => {
                self.work.add(Count::PagedSpine, 1);
                self.path[self.depth] = (&c[at].1, 0);
                self.depth += 1;
                None
            }
        }
    }
}

impl<'a, K: Copy + Ord> Iterator for Range<'a, K> {
    type Item = (&'a K, &'a u32);
    fn next(&mut self) -> Option<Self::Item> {
        while self.depth > 0 {
            if let Some(entry) = self.step() {
                return Some(entry);
            }
        }
        None
    }
}
