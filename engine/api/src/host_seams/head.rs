//! The document head: active `head` elements' fields (LLP 1048.003 D1).
use exact_scene_schema::dom::{PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};

/// The active `head` elements' fields in one tree.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Head {
    /// `<title>`.
    pub title: Option<String>,
    /// `<meta name="description">`.
    pub description: Option<String>,
    /// `<meta property="og:image">`.
    pub image: Option<String>,
    /// `<link rel="canonical">`.
    pub canonical: Option<String>,
    /// `<meta name="robots">`.
    pub robots: Option<String>,
    /// HTTP response status for the route (LLP 1048.003 D4).
    pub status: Option<u16>,
    /// Whether the document has unsaved edits.
    pub edited: bool,
}

impl Head {
    /// Named string fields in order.
    pub fn fields(&self) -> [(&'static str, Option<&str>); 5] {
        [
            ("title", self.title.as_deref()),
            ("description", self.description.as_deref()),
            ("image", self.image.as_deref()),
            ("canonical", self.canonical.as_deref()),
            ("robots", self.robots.as_deref()),
        ]
    }
}

const FIELDS: [PropId; 5] = [
    PropId::HeadTitle,
    PropId::HeadDescription,
    PropId::HeadImage,
    PropId::HeadCanonical,
    PropId::HeadRobots,
];

/// A node as the head walk reads it: its type, props, and child ids.
pub type HeadNode<'a> = (NodeType, &'a PropList, &'a [ViewId]);

/// The active head of the tree under `roots`, skipping unselected navigation routes.
pub fn head_of<'a>(roots: Vec<ViewId>, node: impl Fn(ViewId) -> Option<HeadNode<'a>>) -> Head {
    let mut best: [Option<(usize, &str)>; 5] = [None; 5];
    let mut status: Option<(usize, u16)> = None;
    let mut edited: Option<(usize, bool)> = None;
    let mut off = std::collections::HashSet::new();
    let mut stack: Vec<(ViewId, usize)> = roots.into_iter().rev().map(|root| (root, 0)).collect();
    while let Some((id, depth)) = stack.pop() {
        if off.contains(&id) {
            continue;
        }
        let Some(at) = node(id) else {
            continue;
        };
        let props: &'a PropList = at.1;
        if at.0 == NodeType::Head {
            for (slot, prop) in best.iter_mut().zip(FIELDS) {
                if let Some(value) = props.str(prop) {
                    if slot.is_none_or(|(at, _)| depth >= at) {
                        *slot = Some((depth, value));
                    }
                }
            }
            if let Some(&PropValue::Bool(on)) = props.get(PropId::HeadEdited) {
                if edited.is_none_or(|(at, _)| depth >= at) {
                    edited = Some((depth, on));
                }
            }
            if let Some(&PropValue::Int(code)) = props.get(PropId::HeadStatus) {
                if status.is_none_or(|(at, _)| depth >= at) {
                    status = u16::try_from(code).ok().map(|code| (depth, code));
                }
            }
            continue;
        }
        off.extend(unselected(&node, &at));
        for &child in at.2.iter().rev() {
            stack.push((child, depth + 1));
        }
    }
    let [title, description, image, canonical, robots] =
        best.map(|slot| slot.map(|(_, value)| value.to_owned()));
    Head {
        title,
        description,
        image,
        canonical,
        robots,
        status: status.map(|(_, code)| code),
        edited: edited.is_some_and(|(_, on)| on),
    }
}

/// Whether `id` lies under a route unselected by a navigation root ancestor.
pub fn inactive_of<'a>(
    id: ViewId,
    parent_of: impl Fn(ViewId) -> Option<ViewId>,
    node: impl Fn(ViewId) -> Option<HeadNode<'a>>,
) -> bool {
    let mut path = vec![id];
    let mut parent = parent_of(id);
    while let Some(at_id) = parent {
        if let Some(n) = node(at_id) {
            let off = unselected(&node, &n);
            if off.iter().any(|off| path.contains(off)) {
                return true;
            }
        }
        path.push(at_id);
        parent = parent_of(at_id);
    }
    false
}

/// What a navigation root leaves unselected (LLP 1075.003 section 3.7).
pub fn unselected<'a>(
    node: &impl Fn(ViewId) -> Option<HeadNode<'a>>,
    at: &HeadNode<'a>,
) -> Vec<ViewId> {
    let Some(key) =
        at.1.str(PropId::NavigationBack)
            .and(at.1.str(PropId::NavigationKey))
    else {
        return Vec::new();
    };
    let key_of = |id: ViewId| node(id).and_then(|(_, p, _)| p.str(PropId::NavigationKey));
    let routes = |ids: &[ViewId]| -> Vec<ViewId> {
        ids.iter()
            .copied()
            .filter(|r| key_of(*r).is_some())
            .collect()
    };
    let panels = tab_panels(node, at.2);
    let stacks: Vec<Vec<ViewId>> = if panels.is_empty() {
        vec![routes(at.2)]
    } else {
        panels
            .iter()
            .map(|p| node(*p).map(|(_, _, c)| routes(c)).unwrap_or_default())
            .collect()
    };
    let Some(selected) = stacks
        .iter()
        .position(|rs| rs.iter().any(|r| key_of(*r) == Some(key)))
    else {
        return Vec::new();
    };
    let mut off: Vec<ViewId> = panels
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != selected)
        .map(|(_, p)| *p)
        .collect();
    off.extend(stacks[selected].iter().filter(|r| key_of(**r) != Some(key)));
    off
}

/// A navigation root's tabpanels, in tab order.
pub fn tab_panels<'a>(
    node: &impl Fn(ViewId) -> Option<HeadNode<'a>>,
    children: &[ViewId],
) -> Vec<ViewId> {
    let (mut lists, mut panels, mut stack) = (Vec::new(), Vec::new(), children.to_vec());
    stack.reverse();
    while let Some(id) = stack.pop() {
        let Some((_, props, kids)) = node(id) else {
            continue;
        };
        let role = props.str(PropId::AccessibilityRole);
        match role {
            Some("tabpanel") => panels.push((id, props.str(PropId::Id))),
            Some("tablist") => lists.push(kids),
            _ => {}
        }
        if props.str(PropId::NavigationKey).is_none() {
            stack.extend(kids.iter().rev().copied());
        }
    }
    lists
        .iter()
        .map(|tabs| -> Vec<ViewId> {
            tabs.iter()
                .copied()
                .filter_map(&node)
                .filter(|(_, p, _)| p.str(PropId::AccessibilityRole) == Some("tab"))
                .filter_map(|(_, p, _)| p.str(PropId::AccessibilityControls))
                .filter_map(|name| {
                    panels
                        .iter()
                        .find(|(_, id)| *id == Some(name))
                        .map(|(p, _)| *p)
                })
                .collect()
        })
        .find(|named| !named.is_empty())
        .unwrap_or_default()
}
