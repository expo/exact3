//! Immutable plan indexing and each runner's evaluated binding values.
use super::component::ComponentLinks;
use super::{bridge, component, deps::Deps, deps::RowDependencies, vm};
use exact_plan::{ArmsId, ComponentUsesId, NodesId, Plan, RegionsId, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// A child site under a parent node or region arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// A static plan node.
    Node(NodesId),
    /// A dynamic region (`if`, `match`, `for`, `component`).
    Region(RegionsId),
    /// A component use site.
    Component(ComponentUsesId),
}

impl Site {
    pub fn rank(self) -> u8 {
        match self {
            Site::Node(_) => 0,
            Site::Region(_) => 1,
            Site::Component(_) => 2,
        }
    }
}

fn stable_order(len: usize, less: &dyn Fn(usize, usize) -> bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    order.sort_by(|&a, &b| {
        if less(a, b) {
            std::cmp::Ordering::Less
        } else if less(b, a) {
            std::cmp::Ordering::Greater
        } else {
            a.cmp(&b)
        }
    });
    order
}

type SiteParent = (Option<NodesId>, Option<ArmsId>);
pub type SiteEntry = (SiteParent, u32, Site);

/// Child sites shared by runners of one immutable plan; evaluated values stay local.
#[derive(Debug)]
pub struct SiteIndex {
    pub data: std::sync::Arc<SiteData>,
    pub keyframes: bridge::KeyframesTable,
    pub resolve_keyframes: bridge::KeyframesLink,
    pub components: Option<&'static ComponentLinks>,
    /// Values may contain runner-owned references; only indexing is shared.
    pub constants: RefCell<BTreeMap<u32, Value>>,
}

#[derive(Debug)]
pub struct SiteData {
    groups: Vec<(SiteParent, std::ops::Range<usize>)>,
    sites: Vec<(u32, Site)>,
    pub deps: Deps,
    pub projections: Vec<vm::Prepared>,
}

impl SiteIndex {
    /// Index the exact parent/arm pair, preserving authored order and rank
    /// ties, with every capability linked.
    pub fn new(plan: &Plan) -> Self {
        Self::linked(plan, Some(bridge::KeyframesTable::resolve))
    }

    /// Index with the caller's keyframe link; the component entry only for a plan
    /// with component tables, so any other plan is indexed as without it.
    pub fn linked(plan: &Plan, keyframes: bridge::KeyframesLink) -> Self {
        let components = Some(&component::COMPONENTS);
        Self::selected(
            plan,
            keyframes,
            components.filter(|_| !plan.component_defs.is_empty()),
        )
    }

    pub fn selected(
        plan: &Plan,
        keyframes: bridge::KeyframesLink,
        components: Option<&'static ComponentLinks>,
    ) -> Self {
        match components {
            Some(link) => Self::build::<true>(plan, keyframes, Some(link)),
            None => Self::build::<false>(plan, keyframes, None),
        }
    }

    pub fn build<const EXT: bool>(
        plan: &Plan,
        keyframes: bridge::KeyframesLink,
        components: Option<&'static ComponentLinks>,
    ) -> Self {
        let mut entries = Vec::with_capacity(plan.nodes.len() + plan.regions.len());
        for (i, n) in plan.nodes.iter().enumerate() {
            entries.push(((n.parent, n.arm), n.order, Site::Node(NodesId(i as u32))));
        }
        for (i, r) in plan.regions.iter().enumerate() {
            let id = RegionsId(i as u32);
            entries.push(((r.parent, r.arm), r.order, Site::Region(id)));
        }
        if EXT {
            component::index(plan, &mut entries);
        }
        let key = |i: usize| (entries[i].0, entries[i].1, entries[i].2.rank());
        let order = stable_order(entries.len(), &|i, j| key(i) < key(j));
        let mut groups: Vec<(SiteParent, std::ops::Range<usize>)> = Vec::new();
        let mut sites = Vec::with_capacity(entries.len());
        for (parent, order, site) in order.into_iter().map(|i| entries[i]) {
            let end = sites.len() + 1;
            if let Some((previous, range)) = groups
                .last_mut()
                .filter(|(previous, _)| *previous == parent)
            {
                debug_assert_eq!(*previous, parent);
                range.end = end;
            } else {
                groups.push((parent, sites.len()..end));
            }
            sites.push((order, site));
        }
        groups.shrink_to_fit();
        let mut index = Self {
            data: std::sync::Arc::new(SiteData {
                groups,
                sites,
                deps: Deps::default(),
                projections: plan
                    .bindings
                    .iter()
                    .map(|b| vm::Prepared::new(plan.code(b.expr)))
                    .collect(),
            }),
            keyframes: bridge::keyframes(plan),
            resolve_keyframes: keyframes,
            components,
            constants: RefCell::default(),
        };
        let deps = Deps::new::<EXT>(plan, &index);
        std::sync::Arc::get_mut(&mut index.data).unwrap().deps = deps;
        index
    }

    pub fn sharing(
        plan: &Plan,
        data: std::sync::Arc<SiteData>,
        keyframes: bridge::KeyframesLink,
        components: Option<&'static ComponentLinks>,
    ) -> Self {
        Self {
            data,
            keyframes: bridge::keyframes(plan),
            resolve_keyframes: keyframes,
            components,
            constants: RefCell::default(),
        }
    }

    /// What every binding, site, derive and resource argument reads.
    pub fn deps(&self) -> &Deps {
        &self.data.deps
    }

    /// What a region's row body reads outside its own item and position.
    pub fn row_dependencies(&self, region: RegionsId) -> RowDependencies {
        self.data.deps.row_dependencies(region.0 as usize)
    }

    pub fn children(&self, parent: Option<NodesId>, arm: Option<ArmsId>) -> &[(u32, Site)] {
        self.data
            .groups
            .binary_search_by_key(&(parent, arm), |(key, _)| *key)
            .map_or(&[], |i| &self.data.sites[self.data.groups[i].1.clone()])
    }
}
