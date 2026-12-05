//! Every view the instance tree owns with its plan site and instance path, in
//! one traversal: what [`Tree::site`] answers for one view, for all of them at
//! once, so a reader of the whole scene is linear in it.

use super::*;

impl Tree {
    /// Each owned view, its site and the `for` keys and active arms crossed to
    /// reach it, in the order [`Tree::site`] searches.
    pub fn sites_all(&self) -> Vec<(ViewId, NodesId, Vec<InstanceStep>)> {
        let mut out = Vec::new();
        children(&self.children, &mut Vec::new(), &mut out);
        out
    }
}

type Sites = Vec<(ViewId, NodesId, Vec<InstanceStep>)>;

pub(in crate::instance) fn children(list: &[Child], path: &mut Vec<InstanceStep>, out: &mut Sites) {
    for c in list {
        match c {
            Child::Node(n) => node(n, path, out),
            Child::Region(r) => region(r, path, out),
        }
    }
}

fn node(n: &NodeInst, path: &mut Vec<InstanceStep>, out: &mut Sites) {
    out.push((n.view, n.node, path.clone()));
    if let Some(collection) = n.collection() {
        collection.sites_all(path, out);
    }
    children(&n.children, path, out);
}

fn region(r: &RegionInst, path: &mut Vec<InstanceStep>, out: &mut Sites) {
    match &r.active {
        Active::Arm { roots, arm, .. } => {
            if !r.is_component() {
                path.push(InstanceStep::Arm {
                    region: r.region,
                    arm: *arm,
                });
            }
            children(roots, path, out);
            if !r.is_component() {
                path.pop();
            }
        }
        Active::Rows { rows, .. } => {
            for row in rows {
                path.push(InstanceStep::Row {
                    region: r.region,
                    key: row.key.clone(),
                });
                children(&row.roots, path, out);
                path.pop();
            }
        }
    }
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
