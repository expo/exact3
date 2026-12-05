//! LLP 1115.000 D4.15 — a page built ahead of time marks the header that is
//! its route's bar `data-exact-bar`, by the kernel's rule
//! (`exact_style_api::css::bars::header_bar`), as navigation.js marks it (`barItems`).
//! The mark sizes the bar's symbols (neutral.css), so they are the bar's size
//! before the page adopts. A site's header is marked `data-exact-site`
//! instead ([`site_header`]), so it is drawn as written before then too.

use super::Source;
use exact_plan::EventKind;
use exact_scene_schema::dom::{SortedMap, SortedSet, ViewId};
use exact_scene_schema::PropId;
use exact_style_api::css::NodeFacts;
use exact_style_api::{StyleId, Visibility};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The page's nodes and which hear `press`, as the kernel's header rule reads
/// a tree ([`exact_style_api::css::bars::Tree`]), with each node's effective
/// `visibility` as the rule reaches it from the route: one the page does not
/// show is unshown (`fact::HIDDEN`), as `NodeRef::bar_facts` says of it.
struct BarTree<'t, S: Source> {
    src: &'t S,
    handlers: &'t SortedMap<ViewId, Vec<EventKind>>,
    seen: RefCell<BTreeMap<ViewId, Visibility>>,
}

/// `id`'s effective `visibility`: its own where it sets one, else `inherited`.
pub(super) fn visibility<S: Source>(src: &S, id: ViewId, inherited: Visibility) -> Visibility {
    src.facts(id)
        .filter(|n| n.style.mask.has(StyleId::Visibility))
        .map_or(inherited, |n| n.style.visibility)
}

impl<S: Source> exact_style_api::css::bars::Tree for BarTree<'_, S> {
    type Node = ViewId;
    fn facts(&self, id: ViewId) -> u32 {
        let Some(node) = self.src.facts(id) else {
            return 0;
        };
        let unseen = (self.seen.borrow().get(&id)).is_some_and(|v| *v != Visibility::Visible);
        let unseen = if unseen {
            exact_style_api::css::bars::fact::HIDDEN
        } else {
            0
        };
        let props = node.props;
        let press = self
            .handlers
            .get(&id)
            .is_some_and(|kinds| kinds.contains(&EventKind::Press));
        // A button that shows or toggles a popover, or shows a dialog
        // modally: `Invocation::opens` restated over the source's names,
        // since `Invocation::of` resolves a name through a kernel and a
        // render's tree (`DocTree`) has none.
        let named = |prop| {
            let name = props.str(prop).filter(|name| !name.is_empty())?;
            self.src.facts(self.src.resolve(id, name)?)
        };
        let button = node.node_type == exact_scene_schema::NodeType::Pressable
            || exact_scene_schema::controls::ControlKind::of(node.node_type, props)
                == Some(exact_scene_schema::controls::ControlKind::Button);
        let is = |prop, words: &[&str]| {
            props
                .str(prop)
                .is_some_and(|w| words.iter().any(|v| w.eq_ignore_ascii_case(v)))
        };
        let opens = button
            && match named(PropId::Commandfor) {
                Some(commanded) => {
                    (commanded.props.get(PropId::Popover).is_some()
                        && is(PropId::Command, &["show-popover", "toggle-popover"]))
                        || (commanded.props.str(PropId::SemanticTag) == Some("dialog")
                            && is(PropId::Command, &["show-modal"]))
                }
                None => {
                    named(PropId::Popovertarget)
                        .is_some_and(|t| t.props.get(PropId::Popover).is_some())
                        && !is(PropId::Popovertargetaction, &["hide"])
                }
            };
        exact_style_api::css::bars::fact::of(&node, press, opens, None) | unseen
    }
    fn children(&self, id: ViewId) -> Vec<ViewId> {
        let children = self.src.children(id).into_owned();
        let mut seen = self.seen.borrow_mut();
        let parent = seen.get(&id).copied().unwrap_or(Visibility::Visible);
        for &child in &children {
            seen.insert(child, visibility(self.src, child, parent));
        }
        children
    }
}

/// The header iOS makes `route`'s bar of, if any, unless it is a site's
/// ([`site_header`]), which the web draws as written. `inherited` is the
/// effective `visibility` of the route's parent.
pub(super) fn bar_header<S: Source>(
    src: &S,
    handlers: &SortedMap<ViewId, Vec<EventKind>>,
    route: ViewId,
    inherited: Visibility,
) -> Option<ViewId> {
    let seen = BTreeMap::from([(route, visibility(src, route, inherited))]);
    let tree = BarTree {
        src,
        handlers,
        seen: RefCell::new(seen),
    };
    exact_style_api::css::bars::header_bar(&tree, route, false)
        .map(|shape| shape.header)
        .filter(|header| !site_header(src, *header))
}

/// LLP 1153 D8 — whether `header` is a site's: it holds a `nav` anywhere,
/// a popover's too, or more than one link outside any `popover` or
/// `dialog` in it (a menu's links are its button's, as an app bar's are).
/// The shell draws it as written, with no app bar (`data-exact-site`), as
/// navigation.js `siteHeader` decides on a live page.
pub(super) fn site_header<S: Source>(src: &S, header: ViewId) -> bool {
    exact_style_api::css::bars::site_header(
        &BarTree {
            src,
            handlers: &SortedMap::new(),
            seen: Default::default(),
        },
        header,
    )
}

/// Mark the headers of `node` that are a site's ([`site_header`]) when it
/// is a route, as `navigation.project` marks them: any node with a
/// `navigationKey`, whether or not its root names a Back control.
pub(super) fn mark_sites<S: Source>(
    src: &S,
    node: &NodeFacts<'_>,
    children: &[ViewId],
    sites: &mut SortedSet<ViewId>,
) {
    if node.props.str(PropId::NavigationKey).is_none() {
        return;
    }
    for &child in children {
        let header = src
            .facts(child)
            .is_some_and(|c| c.props.str(PropId::SemanticTag) == Some("header"));
        if header && site_header(src, child) {
            sites.insert(child);
        }
    }
}

#[cfg(test)]
#[path = "document_bars_tests.rs"]
mod tests;
