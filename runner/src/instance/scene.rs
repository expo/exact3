//! Every view the instance tree owns with its plan site and instance path, in
//! one traversal: what [`Tree::site`] answers for one view, for all of them at
//! once, so a reader of the whole scene is linear in it.

use super::collection::Collection;
use super::*;

pub type SitePath = (ViewId, NodesId, Vec<InstanceStep>);
/// One mounted node with its instance path and, for shared bodies, its use.
pub type MountedSite = (SitePath, Option<exact_plan::ComponentUsesId>);

impl Tree {
    /// Each owned view, its site, and the keyed rows and arms crossed to reach it.
    pub fn sites_all(&self) -> Vec<SitePath> {
        let mut out = Vec::new();
        collect(&self.children, &mut Vec::new(), (), &mut out);
        out
    }

    /// Collect every development site and the shared use that mounted it.
    pub fn sites_with_uses(&self) -> Vec<MountedSite> {
        let mut out = Vec::new();
        children(&self.children, &mut Vec::new(), None, &mut out);
        out
    }

    /// Active branches in the committed tree, including arms with no views.
    pub fn active_regions(
        &self,
    ) -> std::collections::BTreeSet<(RegionsId, usize, Option<exact_plan::ComponentUsesId>)> {
        let mut active = std::collections::BTreeSet::new();
        let mut stack: Vec<_> = self.children.iter().map(|child| (child, None)).collect();
        while let Some((child, use_id)) = stack.pop() {
            match child {
                Child::Node(node) => {
                    stack.extend(node.children.iter().map(|child| (child, use_id)));
                    if let Some(collection) = node.collection() {
                        for (_, row) in collection.mounted_rows() {
                            let region = RegionsId(
                                row.frame.region.expect("a mounted list row has a region"),
                            );
                            active.insert((region, 0, use_id));
                            stack.extend(row.roots.iter().map(|child| (child, use_id)));
                        }
                    }
                }
                Child::Region(region) => match &region.active {
                    Active::Arm { roots, .. } if region.is_component() => {
                        let caller = WithUses::caller(region.region);
                        stack.extend(roots.iter().map(|child| (child, caller)));
                    }
                    Active::Arm {
                        roots,
                        arm: Some(arm),
                        ..
                    } => {
                        active.insert((region.region, *arm, use_id));
                        stack.extend(roots.iter().map(|child| (child, use_id)));
                    }
                    Active::Arm { arm: None, .. } => {}
                    Active::Rows { rows, .. } => {
                        for row in rows {
                            active.insert((region.region, 0, use_id));
                            stack.extend(row.roots.iter().map(|child| (child, use_id)));
                        }
                    }
                },
            }
        }
        active
    }
}

pub(in crate::instance) fn children(
    list: &[Child],
    path: &mut Vec<InstanceStep>,
    use_id: Option<exact_plan::ComponentUsesId>,
    out: &mut Vec<MountedSite>,
) {
    collect(list, path, use_id, &mut WithUses(out));
}

trait Sites {
    type Caller: Copy;
    fn caller(region: RegionsId) -> Self::Caller;
    fn push(&mut self, site: SitePath, caller: Self::Caller);
    fn collection(
        &mut self,
        collection: &Collection,
        path: &mut Vec<InstanceStep>,
        caller: Self::Caller,
    );
}

impl Sites for Vec<SitePath> {
    type Caller = ();
    fn caller(_: RegionsId) {}
    fn push(&mut self, site: SitePath, _: ()) {
        Vec::push(self, site);
    }
    fn collection(&mut self, collection: &Collection, path: &mut Vec<InstanceStep>, _: ()) {
        for (_, row) in collection.mounted_rows() {
            let region = RegionsId(row.frame.region.expect("a mounted list row has a region"));
            collect_row(row, region, path, (), self);
        }
    }
}

struct WithUses<'a>(&'a mut Vec<MountedSite>);

impl Sites for WithUses<'_> {
    type Caller = Option<exact_plan::ComponentUsesId>;
    fn caller(region: RegionsId) -> Self::Caller {
        Some(exact_plan::ComponentUsesId(
            region.0 & !component::COMPONENT_REGION_BIT,
        ))
    }
    fn push(&mut self, site: SitePath, caller: Self::Caller) {
        self.0.push((site, caller));
    }
    fn collection(
        &mut self,
        collection: &Collection,
        path: &mut Vec<InstanceStep>,
        caller: Self::Caller,
    ) {
        collection.sites_all(path, caller, self.0);
    }
}

fn collect<P: Sites>(list: &[Child], path: &mut Vec<InstanceStep>, caller: P::Caller, out: &mut P) {
    for child in list {
        match child {
            Child::Node(node) => {
                out.push((node.view, node.node, path.clone()), caller);
                if let Some(collection) = node.collection() {
                    out.collection(collection, path, caller);
                }
                collect(&node.children, path, caller, out);
            }
            Child::Region(region) => match &region.active {
                Active::Arm { roots, .. } if region.is_component() => {
                    collect(roots, path, P::caller(region.region), out);
                }
                Active::Arm { roots, arm, .. } => {
                    path.push(InstanceStep::Arm {
                        region: region.region,
                        arm: *arm,
                    });
                    collect(roots, path, caller, out);
                    path.pop();
                }
                Active::Rows { rows, .. } => {
                    for row in rows {
                        collect_row(row, region.region, path, caller, out);
                    }
                }
            },
        }
    }
}

fn collect_row<P: Sites>(
    row: &Row,
    region: RegionsId,
    path: &mut Vec<InstanceStep>,
    caller: P::Caller,
    out: &mut P,
) {
    path.push(InstanceStep::Row {
        region,
        key: row.key.clone(),
    });
    collect(&row.roots, path, caller, out);
    path.pop();
}

impl Tree {
    pub(super) fn site_in(&self, view: ViewId) -> Option<(NodesId, u32, Vec<InstanceStep>)> {
        let mut path = Vec::new();
        site_children(&self.children, view, &mut path).map(|(node, tuple)| (node, tuple, path))
    }
}

pub(super) fn site_children(
    list: &[Child],
    view: ViewId,
    path: &mut Vec<InstanceStep>,
) -> Option<(NodesId, u32)> {
    list.iter().find_map(|child| match child {
        Child::Node(n) if n.view == view => Some((n.node, n.tuple)),
        Child::Node(n) => n
            .collection()
            .and_then(|c| c.site(view, path))
            .or_else(|| site_children(&n.children, view, path)),
        Child::Region(r) => match &r.active {
            Active::Arm { roots, .. } if r.is_component() => site_children(roots, view, path),
            Active::Arm { roots, arm, .. } => site_under(
                roots,
                view,
                path,
                InstanceStep::Arm {
                    region: r.region,
                    arm: *arm,
                },
            ),
            Active::Rows { rows, .. } => rows.iter().find_map(|row| {
                site_under(
                    &row.roots,
                    view,
                    path,
                    InstanceStep::Row {
                        region: r.region,
                        key: row.key.clone(),
                    },
                )
            }),
        },
    })
}

pub(super) fn site_under(
    roots: &[Child],
    view: ViewId,
    path: &mut Vec<InstanceStep>,
    step: InstanceStep,
) -> Option<(NodesId, u32)> {
    path.push(step);
    let found = site_children(roots, view, path);
    if found.is_none() {
        path.pop();
    }
    found
}

impl Tree {
    /// [`Tree::sites_all`] for a reader that tells apart the rows of a repeated key: each
    /// owned view with its site and the `for` rows crossed to reach it, outermost first,
    /// each as its key and which repeat of that key the row is in its list, 0 for the
    /// first. It is generic in what it gives each view to, so only a caller's build holds
    /// it.
    pub fn rows_all<F: FnMut(ViewId, NodesId, &[(Value, u32)])>(&self, mut each: F) {
        rows_in(&self.children, &mut Vec::new(), &mut each);
    }

    /// Each row holder and spacer owned by a windowed collection in the tree, as the tree
    /// itself holds them (`Collection::windowed_children`). Generic in its reader, so only
    /// a caller's build holds it.
    pub fn windowed_children_all<F: FnMut(ViewId, ViewId, Result<(&Value, u32), usize>)>(
        &self,
        mut each: F,
    ) {
        windowed_in(&self.children, &mut each);
    }
}

fn windowed_in<F: FnMut(ViewId, ViewId, Result<(&Value, u32), usize>)>(
    list: &[Child],
    each: &mut F,
) {
    for c in list {
        match c {
            Child::Node(n) => {
                windowed_in(&n.children, each);
                if let Some(c) = n.collection() {
                    c.windowed_children(each);
                    for (_, row) in c.mounted_rows() {
                        windowed_in(&row.roots, each);
                    }
                }
            }
            Child::Region(r) => match &r.active {
                Active::Arm { roots, .. } => windowed_in(roots, each),
                Active::Rows { rows, .. } => {
                    for row in rows {
                        windowed_in(&row.roots, each);
                    }
                }
            },
        }
    }
}

fn rows_in<F: FnMut(ViewId, NodesId, &[(Value, u32)])>(
    list: &[Child],
    path: &mut Vec<(Value, u32)>,
    each: &mut F,
) {
    for c in list {
        let rows: Vec<&Row> = match c {
            Child::Node(n) => {
                each(n.view, n.node, path);
                rows_in(&n.children, path, each);
                let mounted = n.collection().map(|c| c.mounted_rows());
                mounted.into_iter().flatten().map(|(_, row)| row).collect()
            }
            Child::Region(r) => match &r.active {
                Active::Arm { roots, .. } => {
                    rows_in(roots, path, each);
                    Vec::new()
                }
                Active::Rows { rows, .. } => rows.iter().collect(),
            },
        };
        for row in rows {
            path.push((row.key.clone(), row.dup));
            rows_in(&row.roots, path, each);
            path.pop();
        }
    }
}
