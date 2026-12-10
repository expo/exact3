//! Place a repeated child interval in a validated, acyclic declaration tree.
use alloc::{collections::BTreeMap, vec, vec::Vec};
#[derive(Clone, Copy)]
pub struct Interval<I> {
    pub parent: I,
    pub first: u32,
    last: u32,
}
impl<I: Copy + Eq> Interval<I> {
    pub fn new(mut sites: impl Iterator<Item = (Option<I>, u32)>) -> Option<Self> {
        let (parent, first) = sites.next()?;
        let mut span = Self {
            parent: parent?,
            first,
            last: first,
        };
        for (_, order) in sites {
            span.first = span.first.min(order);
            span.last = span.last.max(order);
        }
        Some(span)
    }
    /// The narrowest child interval containing every declaration. Ascending
    /// from a child keeps its order at each candidate ancestor.
    pub fn common(
        mut sites: impl Iterator<Item = (Option<I>, u32)>,
        parent: impl Fn(I) -> (Option<I>, u32),
    ) -> Option<Self>
    where
        I: Ord,
    {
        let (mut node, mut order) = sites.next()?;
        let mut chain = Vec::new();
        let mut spans = BTreeMap::new();
        while let Some(id) = node {
            chain.push(id);
            spans.insert(id, (1usize, order, order));
            (node, order) = parent(id);
        }
        let mut count = 1;
        for (mut node, mut order) in sites {
            count += 1;
            while let Some(id) = node {
                if let Some((hits, first, last)) = spans.get_mut(&id) {
                    *hits += 1;
                    *first = (*first).min(order);
                    *last = (*last).max(order);
                }
                (node, order) = parent(id);
            }
        }
        chain.into_iter().find_map(|parent| {
            let (hits, first, last) = spans[&parent];
            (hits == count).then_some(Self {
                parent,
                first,
                last,
            })
        })
    }
    pub fn map<T>(self, id: impl FnOnce(I) -> T) -> Interval<T> {
        Interval {
            parent: id(self.parent),
            first: self.first,
            last: self.last,
        }
    }
    pub fn contains(&self, parent: Option<I>, order: u32) -> bool {
        parent == Some(self.parent) && (self.first..=self.last).contains(&order)
    }
}
pub fn schedule<I: Copy + Ord>(
    nodes: impl Iterator<Item = (I, Option<I>, u32)>,
    span: Option<Interval<I>>,
) -> (Vec<I>, Option<(I, usize)>) {
    let mut children = BTreeMap::<Option<I>, Vec<(u32, Option<I>)>>::new();
    for (id, parent, order) in nodes {
        if !span.is_some_and(|s| s.contains(parent, order)) {
            children.entry(parent).or_default().push((order, Some(id)));
        }
    }
    if let Some(s) = span {
        children
            .entry(Some(s.parent))
            .or_default()
            .push((s.first, None));
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| b.cmp(a));
    }
    let mut pending = children.remove(&None).unwrap_or_default();
    let mut order = Vec::new();
    let mut marker = None;
    while let Some((_, site)) = pending.pop() {
        if let Some(id) = site {
            order.push(id);
            pending.extend(children.remove(&Some(id)).into_iter().flatten());
        } else {
            marker = span.map(|s| (s.parent, order.len()));
        }
    }
    (order, marker)
}

/// A declaration contributes to its parent node or, for an arm root, its arm.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub enum Group {
    Node(u32),
    Arm(u32),
}
#[derive(Clone, Copy)]
pub enum Site {
    Node(u32),
    Branch(u32),
    Use(u32),
    Slot(u32),
}
#[derive(Clone, Copy)]
pub struct Place {
    pub arm: Option<u32>,
    pub parent: Option<u32>,
    pub order: u32,
}
impl Place {
    fn group(self) -> Option<Group> {
        self.parent
            .map(Group::Node)
            .or_else(|| self.arm.map(Group::Arm))
    }
}
pub struct Topology {
    groups: BTreeMap<Group, Vec<(u32, Site)>>,
    pub root: Group,
}
impl Topology {
    pub fn new(
        span: Interval<u32>,
        nodes: &[Place],
        regions: &[Place],
    ) -> Result<Self, &'static str> {
        Self::with_uses(span, nodes, regions, &[], &[], &[])
    }
    pub fn with_uses(
        span: Interval<u32>,
        nodes: &[Place],
        regions: &[Place],
        uses: &[Place],
        slots: &[Place],
        skip_regions: &[bool],
    ) -> Result<Self, &'static str> {
        let root = Group::Node(span.parent);
        let mut groups = BTreeMap::<Group, Vec<(u32, Site)>>::new();
        for (index, r) in regions.iter().enumerate() {
            if skip_regions.get(index).copied().unwrap_or(false) {
                continue;
            }
            if r.parent.is_some_and(|n| nodes[n as usize].arm != r.arm) {
                return Err("regions.container");
            }
            groups
                .entry(r.group().ok_or("regions.container")?)
                .or_default()
                .push((r.order, Site::Branch(index as u32)));
        }
        for (index, u) in uses.iter().enumerate() {
            if u.arm.is_none() && u.parent == Some(span.parent) && !span.contains(u.parent, u.order)
            {
                continue;
            }
            if u.parent.is_some_and(|n| nodes[n as usize].arm != u.arm) {
                return Err("regions.container");
            }
            groups
                .entry(u.group().ok_or("regions.container")?)
                .or_default()
                .push((u.order, Site::Use(index as u32)));
        }
        for (index, sl) in slots.iter().enumerate() {
            if sl.parent.is_some_and(|n| nodes[n as usize].arm != sl.arm) {
                return Err("regions.container");
            }
            groups
                .entry(sl.group().ok_or("regions.container")?)
                .or_default()
                .push((sl.order, Site::Slot(index as u32)));
        }
        for (index, n) in nodes.iter().enumerate() {
            if n.arm.is_none() && n.parent == Some(span.parent) && !span.contains(n.parent, n.order)
            {
                continue;
            }
            if let Some(group) = n.group() {
                groups
                    .entry(group)
                    .or_default()
                    .push((n.order, Site::Node(index as u32)));
            }
        }
        for sites in groups.values_mut() {
            sites.sort_by_key(|s| s.0);
        }
        Ok(Self { root, groups })
    }
    pub fn children(&self, group: Group) -> &[(u32, Site)] {
        self.groups
            .get(&group)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn descendants(
        &self,
        arms: impl Fn(u32) -> core::ops::Range<u32>,
    ) -> Result<Vec<u32>, &'static str> {
        self.descendants_with_uses(arms, |_| (None, None))
    }
    pub fn descendants_with_uses(
        &self,
        arms: impl Fn(u32) -> core::ops::Range<u32>,
        use_arms: impl Fn(u32) -> (Option<u32>, Option<u32>),
    ) -> Result<Vec<u32>, &'static str> {
        let mut stack = vec![(self.root, 0)];
        let mut nodes = Vec::new();
        let mut visited_arms = BTreeMap::<u32, ()>::new();
        while let Some((group, depth)) = stack.pop() {
            if depth > 128 {
                return Err("regions.depth");
            }
            for (_, site) in self.children(group) {
                match *site {
                    Site::Node(id) => {
                        nodes.push(id);
                        stack.push((Group::Node(id), depth + 1));
                    }
                    Site::Branch(id) => {
                        stack.extend(arms(id).map(|id| (Group::Arm(id), depth + 1)))
                    }
                    Site::Use(id) => {
                        let (def_arm, slot_arm) = use_arms(id);
                        if let Some(arm) = def_arm {
                            if visited_arms.insert(arm, ()).is_none() {
                                stack.push((Group::Arm(arm), depth + 1));
                            }
                        }
                        if let Some(arm) = slot_arm {
                            if visited_arms.insert(arm, ()).is_none() {
                                stack.push((Group::Arm(arm), depth + 1));
                            }
                        }
                    }
                    Site::Slot(_) => {}
                }
            }
        }
        Ok(nodes)
    }
}
