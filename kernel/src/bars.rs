//! What of an app's structure a host projects into its platform's bars
//! (LLP 1115.001 D11): a route's `header` as its navigation bar or top app
//! bar, and a navigation root's `tablist` as its tab bar or navigation bar.
//! One rule for every host that has such bars, beside the grouped list's
//! (`grouped.rs`): what each bar looks like is the platform's (UIKit's on
//! iOS, Material's on Android), and what counts as one is decided here.
//!
//! **A header-shaped route** (LLP 1035.001 D9) is one whose first child is a
//! `header` holding exactly one heading. The heading is the bar's title, at
//! its level; the header's buttons are the bar's items, those before the
//! heading leading and those after it trailing, and so is a readout (an
//! element whose role is `status`, which nothing presses: a "● Clock" the
//! bar shows as written, LLP 1075.003 §9.15); its `input type="search"`
//! is the bar's search field and its `tablist` the title's segments. A
//! pressable around the heading is the title itself, tapped. The stack's
//! Back control is the platform's own Back where the platform has one for
//! that route, and an item like the others where it has not.
//!
//! **A header with no heading** is the bar too, with no title, when the bar
//! places everything it shows: buttons, readouts, a search field, a
//! tablist, and plain boxes around them or empty between them.
//! A text, an image or anything else in it is the page's, so such a header
//! stays as written rather than lose it. With no heading to stand between
//! them, its items trail, as SwiftUI's `ToolbarItemPlacement.automatic`
//! places an action in a bar, except the stack's Back control, which leads.
//!
//! **Two trees.** The rule is written once, over [`Tree`]: a node's facts
//! ([`fact`]) and its children. A host that reads the kernel's tree calls
//! [`Kernel::header_shape`]. A host that keeps a mirror of the tree (the
//! Apple hosts' views, which UIKit also rearranges) hands the same facts
//! about its own nodes as words ([`header_shape_words`]), so the two cannot
//! disagree about the rule, only about a fact.
//!
//! **The root's tabs** (LLP 1075.003 §3.7) are the tabpanels the root's own
//! tablist's tabs name with `aria-controls`, in tab order
//! ([`Kernel::root_tabs`]). A tablist or a panel inside a route is that
//! route's, never the root's.

use crate::generated::{Appearance, Display, NodeType, PropId, StyleId, Visibility};
use crate::id::ViewId;
use crate::kernel::{Kernel, NodeRef};
use crate::props::PropValue;

mod symbols;

// Paint predicates are broader than the projection rules below.
impl NodeRef<'_> {
    /// The neutral sheet removes an ordinary bar button's edge anywhere
    /// below a direct route header, including nested authored containers.
    pub fn inside_neutral_header(&self) -> bool {
        self.arena.inside_neutral_header(self.slot)
    }

    /// A sheet-header symbol whose accessible name is the Neutral web face
    /// (LLP 1116.020 D2). It keeps the ordinary button's clipping.
    pub fn is_neutral_sheet_word(&self) -> bool {
        self.arena.neutral_sheet_word(self.slot)
    }

    /// A direct controlled tab of the neutral sheet, independently of
    /// whether a navigation host projects its tablist or resolves its target.
    pub fn is_neutral_tab(&self) -> bool {
        self.arena.is_neutral_tab(self.slot)
    }

    /// The node's facts as the bar rule reads them ([`fact::of`]), with its
    /// effective `visibility`, which is inherited: a node the web does not
    /// show for it is [`fact::HIDDEN`] as one with `display: none` is.
    pub fn bar_facts(&self, press: bool, opens: bool, back: Option<&str>) -> u32 {
        let unseen =
            self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible;
        fact::of(&self.facts(), press, opens, back) | if unseen { fact::HIDDEN } else { 0 }
    }
}

/// What the rule asks of a node: bits, with a heading's level above them
/// ([`fact::LEVEL`]).
pub mod fact {
    use super::{Appearance, Display, PropId, PropValue, StyleId};
    pub use exact_schema::bars::fact::*;

    /// A node's facts, from its own facts and three that a tree supplies:
    /// whether it hears `press` (the runner's), whether it is a button whose
    /// invocation opens what it names (`Invocation::opens`, which resolves
    /// the name it gives), and the `id` the navigation root names as its
    /// Back control.
    pub fn of(node: &crate::NodeFacts<'_>, press: bool, opens: bool, back: Option<&str>) -> u32 {
        let props = node.props;
        let heading_level = match props.get(PropId::AccessibilityHeadingLevel) {
            Some(PropValue::Int(level)) => Some(*level),
            _ => None,
        };
        from_attrs(BarAttrs {
            node_type: Some(node.node_type),
            role: props.str(PropId::AccessibilityRole),
            heading_level,
            control_type: props.str(PropId::Type),
            semantic_tag: props.str(PropId::SemanticTag),
            has_href: props.str(PropId::Href).is_some(),
            has_popover: props.str(PropId::Popover).is_some(),
            id: props.str(PropId::Id),
            navigation_bar: props.str(PropId::NavigationBar),
            display_none: node.style.display == Display::None,
            authored_appearance_none: node.style.appearance == Appearance::None
                && node.style.written.has(StyleId::Appearance),
            disabled: props.bool(PropId::Disabled) == Some(true),
            press,
            opens,
            back,
        })
    }
}

pub use exact_schema::bars::{
    header_bar, header_shape, holds_heading, site_header, Bar, HeaderShape, Tree,
};

/// A host's own mirror of a route, as words: the route, then the subtree of
/// its first child, in preorder, two words a node (its facts, the count of
/// its children). The route's other children are left out: the rule reads
/// none of them.
struct Words {
    facts: Vec<u32>,
    children: Vec<Vec<u32>>,
}

impl Words {
    fn read(words: &[u32]) -> Option<Words> {
        if words.is_empty() || !words.len().is_multiple_of(2) {
            return None;
        }
        let count = words.len() / 2;
        let mut out = Words {
            facts: Vec::with_capacity(count),
            children: vec![Vec::new(); count],
        };
        // The nodes still owed children, innermost last.
        let mut open: Vec<(u32, u32)> = Vec::new();
        for (index, node) in words.chunks_exact(2).enumerate() {
            let index = index as u32;
            match open.last_mut() {
                Some((parent, owed)) => {
                    out.children[*parent as usize].push(index);
                    *owed -= 1;
                }
                // A second root: not one tree.
                None if index > 0 => return None,
                None => {}
            }
            while open.last().is_some_and(|(_, owed)| *owed == 0) {
                open.pop();
            }
            out.facts.push(node[0]);
            if node[1] > 0 {
                open.push((index, node[1]));
            }
        }
        open.is_empty().then_some(out)
    }
}

impl Tree for Words {
    type Node = u32;
    fn facts(&self, node: u32) -> u32 {
        self.facts[node as usize]
    }
    fn children(&self, node: u32) -> Vec<u32> {
        self.children[node as usize].clone()
    }
}

/// [`header_shape_words`]'s flags: the platform's own Back stands for the
/// stack's Back control on this route.
pub const BACK_IS_PLATFORMS: u32 = 1;
/// The header as the route's bar is projected from it ([`header_bar`]),
/// not its shape alone ([`header_shape`]).
pub const PROJECTED: u32 = 2;

/// [`header_shape`] (or, with [`PROJECTED`], [`header_bar`]) for a host
/// that keeps its own mirror of the tree: `words` is the route and its
/// first child's subtree in preorder, two words a node (facts, child
/// count). The answer names nodes by their place in that order: the
/// header, then one more than the heading (0: none), its level, one more
/// than the pressable around the heading, the search field and the
/// tablist (0: none), the
/// counts of leading items, trailing items (readouts among them) and
/// buttons, and those three lists. `None` for a route that is not header-shaped, or words that are
/// not one tree.
pub fn header_shape_words(words: &[u32], flags: u32) -> Option<Vec<u32>> {
    let tree = Words::read(words)?;
    let back_is_platforms = flags & BACK_IS_PLATFORMS != 0;
    let shape = match flags & PROJECTED != 0 {
        true => header_bar(&tree, 0, back_is_platforms),
        false => header_shape(&tree, 0, back_is_platforms),
    }?;
    let optional = |node: Option<u32>| node.map_or(0, |node| node + 1);
    let mut out = vec![
        shape.header,
        optional(shape.heading),
        shape.level,
        optional(shape.tap),
        optional(shape.search),
        optional(shape.segments),
        shape.leading.len() as u32,
        shape.trailing.len() as u32,
        shape.items.len() as u32,
    ];
    out.extend(shape.leading);
    out.extend(shape.trailing);
    out.extend(shape.items);
    Some(out)
}

/// The kernel's own tree, with what the kernel does not hold: which nodes
/// hear `press` (the runner's), and the stack's Back control's `id`.
struct Live<'a> {
    kernel: &'a Kernel,
    back: Option<&'a str>,
    pressed: &'a dyn Fn(ViewId) -> bool,
}

impl Tree for Live<'_> {
    type Node = ViewId;
    fn facts(&self, id: ViewId) -> u32 {
        let Some(node) = self.kernel.node(id) else {
            return 0;
        };
        let opens = crate::Invocation::of(self.kernel, &node).is_some_and(|i| i.opens());
        node.bar_facts((self.pressed)(id), opens, self.back)
    }
    fn children(&self, id: ViewId) -> Vec<ViewId> {
        self.kernel
            .node(id)
            .map(|node| node.children())
            .unwrap_or_default()
    }
}

/// A navigation root's tabs: its own tablist, the tabs of it that name a
/// panel, and those panels, in tab order.
#[derive(Debug, Clone, PartialEq)]
pub struct RootTabs {
    /// The `tablist`.
    pub tablist: ViewId,
    /// Its tabs that name one of the root's tabpanels with `aria-controls`.
    pub tabs: Vec<ViewId>,
    /// The panel each names: one tab's stack.
    pub panels: Vec<ViewId>,
    /// The app's search tab, as an index into `tabs` (LLP 1141.002 D1): the
    /// first whose `rel` holds the token `search`, as SwiftUI takes the first
    /// tab with the search role. Known from the first frame, before the tab's
    /// panel is built.
    pub search: Option<usize>,
}

/// Whether a `rel` value holds `token`: HTML's set of space-separated
/// tokens, compared ASCII case-insensitively.
pub fn rel_has(rel: &str, token: &str) -> bool {
    rel.split(|c: char| c.is_ascii_whitespace())
        .any(|t| t.eq_ignore_ascii_case(token))
}

impl Kernel {
    /// The header of `route` as its bar is projected from it
    /// ([`header_bar`]), read from the tree as it now stands. `back` is the
    /// `id` the navigation root names as its Back control; `pressed` says
    /// whether a node hears `press`.
    pub fn header_shape(
        &self,
        route: ViewId,
        back: Option<&str>,
        back_is_platforms: bool,
        pressed: &dyn Fn(ViewId) -> bool,
    ) -> Option<HeaderShape<ViewId>> {
        let tree = Live {
            kernel: self,
            back,
            pressed,
        };
        header_bar(&tree, route, back_is_platforms)
    }

    /// Whether `id` is a route, whose bar a host projects (LLP 1116 D6,
    /// LLP 1115 D5): it has a `navigationKey` and an outlet holds it, an
    /// ancestor that names the stack's Back control (`navigationBack`), as
    /// the scene binds a route to its outlet. A keyed root no outlet holds is
    /// no route, so a `header` first in it stays on the page; a keyed child
    /// that names its own Back control is still its outlet's route. Layout,
    /// the scene and input ask this one question, with [`header_bar`].
    pub fn is_route(&self, id: ViewId) -> bool {
        let Some(node) = self.node(id) else {
            return false;
        };
        if !node.props.contains(PropId::NavigationKey) {
            return false;
        }
        let mut at = node.parent;
        while let Some(parent) = at.and_then(|p| self.node(p)) {
            if parent.props.contains(PropId::NavigationBack) {
                return true;
            }
            at = parent.parent;
        }
        false
    }

    /// Whether any node can be a route ([`Kernel::is_route`]): one names a
    /// Back control, and a node that is not a root has a `navigationKey`.
    /// Where none can, no route's bar need be looked for.
    pub fn may_hold_routes(&self) -> bool {
        let keyed = self.arena().prop_count(PropId::NavigationKey);
        let keyed_roots = (self.roots().into_iter())
            .filter(|&root| {
                (self.node(root)).is_some_and(|n| n.props.contains(PropId::NavigationKey))
            })
            .count();
        self.has_prop(PropId::NavigationBack) && keyed > keyed_roots
    }

    /// The header the bar of `route` is projected from, or `None` where
    /// `route` is no route ([`Kernel::is_route`]) or its header is no bar's
    /// ([`header_bar`]): what layout covers whole and the scene reports
    /// covered. `pressed` says whether a node hears `press`.
    pub fn route_bar(
        &self,
        route: ViewId,
        pressed: &dyn Fn(ViewId) -> bool,
    ) -> Option<HeaderShape<ViewId>> {
        if !self.is_route(route) {
            return None;
        }
        self.header_shape(route, None, true, pressed)
    }

    /// The tabs of the navigation root `root` (LLP 1075.003 §3.7), or
    /// `None` when it has none (one stack): the first of its own tablists,
    /// in tree order, with a tab that names one of its own tabpanels. What
    /// is inside a route is that route's; a panel inside a tablist still
    /// belongs to the root.
    pub fn root_tabs(&self, root: ViewId) -> Option<RootTabs> {
        fn walk(
            kernel: &Kernel,
            ids: &[ViewId],
            lists: &mut Vec<ViewId>,
            panels: &mut Vec<ViewId>,
        ) {
            for id in ids {
                let Some(node) = kernel.node(*id) else {
                    continue;
                };
                let role = node.props.str(PropId::AccessibilityRole);
                if role == Some("tabpanel") {
                    panels.push(*id);
                }
                if role == Some("tablist") {
                    lists.push(*id);
                }
                if node.props.str(PropId::NavigationKey).is_none() {
                    walk(kernel, &node.children(), lists, panels);
                }
            }
        }
        let (mut lists, mut panels) = (Vec::new(), Vec::new());
        walk(self, &self.node(root)?.children(), &mut lists, &mut panels);
        lists.into_iter().find_map(|tablist| {
            let (tabs, named): (Vec<ViewId>, Vec<ViewId>) = self
                .node(tablist)?
                .children()
                .into_iter()
                .filter_map(|tab| {
                    let node = self.node(tab)?;
                    if node.props.str(PropId::AccessibilityRole) != Some("tab") {
                        return None;
                    }
                    let name = node.props.str(PropId::AccessibilityControls)?;
                    let panel = panels.iter().copied().find(|panel| {
                        self.node(*panel)
                            .is_some_and(|n| n.props.str(PropId::Id) == Some(name))
                    })?;
                    Some((tab, panel))
                })
                .unzip();
            let search = tabs.iter().position(|tab| {
                self.node(*tab)
                    .and_then(|n| n.props.str(PropId::Rel).map(|rel| rel_has(rel, "search")))
                    .unwrap_or(false)
            });
            (!named.is_empty()).then_some(RootTabs {
                tablist,
                tabs,
                panels: named,
                search,
            })
        })
    }

    /// A text node's words as a bar sets them (a title, a label): its
    /// runs, white space collapsed as its `white-space` has the web
    /// collapse it; `None` when blank or no text.
    pub fn bar_text(&self, view: ViewId) -> Option<String> {
        crate::grouped::text_of(&self.node(view)?)
    }
}
