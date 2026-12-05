//! Pure bar projection rules (LLP 1115.001 D11, LLP 1035.001 D9, LLP 1153 D8).

use super::node_facts::NodeFacts;
use crate::{Appearance, Display, StyleId};
use exact_scene_schema::dom::PropValue;
use exact_scene_schema::{NodeType, PropId};

/// What the rule asks of a node: bits, with a heading's level above them ([`fact::LEVEL`]).
pub mod fact {
    use super::{Appearance, Display, NodeFacts, NodeType, PropId, PropValue, StyleId};

    /// A text whose role is `heading`.
    pub const HEADING: u32 = 1;
    /// An `input type="search"`.
    pub const SEARCH: u32 = 1 << 1;
    /// Its role is `tablist`.
    pub const TABLIST: u32 = 1 << 2;
    /// It hears `press`.
    pub const PRESS: u32 = 1 << 3;
    /// A button whose invocation opens a popover or modal dialog.
    pub const OPENS: u32 = 1 << 4;
    /// Its `id` is the navigation root's `navigationBack`.
    pub const BACK: u32 = 1 << 5;
    /// A `header`.
    pub const HEADER: u32 = 1 << 6;
    /// Unshown: `display: none` or effective non-visible `visibility`.
    pub const HIDDEN: u32 = 1 << 7;
    /// A route that says `navigationBar="none"`.
    pub const NO_BAR: u32 = 1 << 8;
    /// The author wrote `appearance: none` on it.
    pub const AUTHORED: u32 = 1 << 9;
    /// Its role is `status`.
    pub const STATUS: u32 = 1 << 10;
    /// A `popover` or a `dialog`.
    pub const LAYER: u32 = 1 << 11;
    /// A disabled button.
    pub const DISABLED: u32 = 1 << 12;
    /// A site's `nav`.
    pub const NAV: u32 = 1 << 13;
    /// An `href` or `role="link"`.
    pub const LINK: u32 = 1 << 14;
    /// A plain box (`View`).
    pub const BOX: u32 = 1 << 15;
    /// A heading's `aria-level`, 1 to 6, shifted this far.
    pub const LEVEL: u32 = 16;

    /// A node's facts from its own facts and three tree-supplied booleans/ids.
    pub fn of(node: &NodeFacts<'_>, press: bool, opens: bool, back: Option<&str>) -> u32 {
        let props = node.props;
        let role = props.str(PropId::AccessibilityRole);
        let heading = node.node_type == NodeType::Text && role == Some("heading");
        let level = match props.get(PropId::AccessibilityHeadingLevel) {
            Some(PropValue::Int(level @ 1..=6)) if heading => *level as u32,
            _ => 0,
        };
        [
            (heading, HEADING),
            (
                node.node_type == NodeType::TextInput && props.str(PropId::Type) == Some("search"),
                SEARCH,
            ),
            (role == Some("tablist"), TABLIST),
            (role == Some("status"), STATUS),
            (props.str(PropId::SemanticTag) == Some("nav"), NAV),
            (
                props.str(PropId::Href).is_some() || role == Some("link"),
                LINK,
            ),
            (
                props.str(PropId::Popover).is_some()
                    || props.str(PropId::SemanticTag) == Some("dialog"),
                LAYER,
            ),
            (press, PRESS),
            (opens, OPENS),
            (back.is_some() && props.str(PropId::Id) == back, BACK),
            (props.str(PropId::SemanticTag) == Some("header"), HEADER),
            (node.style.display == Display::None, HIDDEN),
            (
                node.style.appearance == Appearance::None
                    && node.style.written.has(StyleId::Appearance),
                AUTHORED,
            ),
            (props.str(PropId::NavigationBar) == Some("none"), NO_BAR),
            (node.node_type == NodeType::View, BOX),
            (
                (node.node_type == NodeType::Pressable
                    || (node.node_type == NodeType::Control
                        && props.str(PropId::Type) == Some("button")))
                    && role == Some("button")
                    && props.bool(PropId::Disabled) == Some(true),
                DISABLED,
            ),
        ]
        .into_iter()
        .fold(
            level << LEVEL,
            |facts, (on, bit)| if on { facts | bit } else { facts },
        )
    }
}

/// A tree the rule can read.
pub trait Tree {
    /// One of its nodes.
    type Node: Copy + PartialEq;
    /// The node's facts ([`fact`]).
    fn facts(&self, node: Self::Node) -> u32;
    /// Its children, in order.
    fn children(&self, node: Self::Node) -> Vec<Self::Node>;
}

/// LLP 1153 D8: a site's header holds a `nav` anywhere, or more than one link outside a popover or dialog.
pub fn site_header<T: Tree>(tree: &T, header: T::Node) -> bool {
    fn holds<T: Tree>(tree: &T, node: T::Node, menu: bool, links: &mut u32) -> bool {
        tree.children(node).into_iter().any(|child| {
            let facts = tree.facts(child);
            let menu = menu || facts & fact::LAYER != 0;
            if facts & fact::LINK != 0 && !menu {
                *links += 1;
            }
            facts & fact::NAV != 0 || *links > 1 || holds(tree, child, menu, links)
        })
    }
    holds(tree, header, false, &mut 0)
}

/// A header-shaped route's header, as a bar shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderShape<N> {
    /// The `header`.
    pub header: N,
    /// Its one heading: the bar's title.
    pub heading: Option<N>,
    /// The heading's level (0 with no heading).
    pub level: u32,
    /// Items before the heading.
    pub leading: Vec<N>,
    /// Items after the heading.
    pub trailing: Vec<N>,
    /// Every button of the header.
    pub items: Vec<N>,
    /// Its `input type="search"`, the first.
    pub search: Option<N>,
    /// Its `tablist`, the first.
    pub segments: Option<N>,
    /// The pressable around the heading.
    pub tap: Option<N>,
}

/// What a route shows of the platform's bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    /// The route's `header`, projected.
    Header = 0,
    /// The platform's Back alone, with no title.
    Back = 1,
    /// No bar.
    Hidden = 2,
}

impl Bar {
    /// LLP 1115.000 D5.2, D5.3.
    pub fn of(asked_none: bool, header: bool, pushed: bool, back_button: bool) -> Bar {
        if asked_none {
            return Bar::Hidden;
        }
        if header {
            return Bar::Header;
        }
        if pushed && back_button {
            Bar::Back
        } else {
            Bar::Hidden
        }
    }
}

const UNSHOWN: u32 = fact::LAYER | fact::HIDDEN;

/// Whether any shown node under `node` is a heading.
pub fn holds_heading<T: Tree>(tree: &T, node: T::Node) -> bool {
    tree.children(node).into_iter().any(|child| {
        let facts = tree.facts(child);
        facts & UNSHOWN == 0 && (facts & fact::HEADING != 0 || holds_heading(tree, child))
    })
}

struct Walk<N> {
    headings: Vec<N>,
    unplaced: bool,
    leading: Vec<N>,
    trailing: Vec<N>,
    items: Vec<N>,
    search: Option<N>,
    segments: Option<N>,
    tap: Option<N>,
}

impl<N: Copy + PartialEq> Walk<N> {
    fn place(&mut self, item: N) {
        match self.headings.is_empty() {
            true => self.leading.push(item),
            false => self.trailing.push(item),
        }
    }

    fn walk<T: Tree<Node = N>>(&mut self, tree: &T, node: N, back_is_platforms: bool) {
        for child in tree.children(node) {
            let facts = tree.facts(child);
            if facts & UNSHOWN != 0 {
                continue;
            }
            if facts & fact::HEADING != 0 {
                self.headings.push(child);
            } else if facts & fact::SEARCH != 0 {
                self.unplaced |= self.search.is_some();
                self.search.get_or_insert(child);
            } else if facts & fact::TABLIST != 0 {
                self.unplaced |= self.segments.is_some();
                self.segments.get_or_insert(child);
            } else if facts & (fact::PRESS | fact::OPENS) != 0
                || (facts & fact::DISABLED != 0 && !holds_heading(tree, child))
            {
                if self.tap.is_none() && facts & fact::PRESS != 0 && holds_heading(tree, child) {
                    self.tap = Some(child);
                    self.walk(tree, child, back_is_platforms);
                    continue;
                }
                self.items.push(child);
                if back_is_platforms && facts & fact::BACK != 0 {
                    continue;
                }
                self.place(child);
            } else if facts & fact::STATUS != 0 && !holds_heading(tree, child) {
                self.place(child);
            } else {
                self.unplaced |= facts & fact::BOX == 0;
                self.walk(tree, child, back_is_platforms);
            }
        }
    }
}

/// The header of `route` as a bar shows it, or `None` for a route that is not header-shaped.
pub fn header_shape<T: Tree>(
    tree: &T,
    route: T::Node,
    back_is_platforms: bool,
) -> Option<HeaderShape<T::Node>> {
    let header = tree.children(route).into_iter().next()?;
    if tree.facts(header) & fact::HEADER == 0 {
        return None;
    }
    let mut walk = Walk {
        headings: Vec::new(),
        unplaced: false,
        leading: Vec::new(),
        trailing: Vec::new(),
        items: Vec::new(),
        search: None,
        segments: None,
        tap: None,
    };
    walk.walk(tree, header, back_is_platforms);
    let (heading, level) = match walk.headings[..] {
        [heading] => match tree.facts(heading) >> fact::LEVEL {
            level @ 1..=6 => (Some(heading), level),
            _ => (Some(heading), 2),
        },
        [] if !walk.unplaced
            && (!walk.items.is_empty()
                || !walk.leading.is_empty()
                || walk.search.is_some()
                || walk.segments.is_some()) =>
        {
            let (back, rest): (Vec<T::Node>, Vec<T::Node>) = std::mem::take(&mut walk.leading)
                .into_iter()
                .partition(|item| tree.facts(*item) & fact::BACK != 0);
            walk.leading = back;
            walk.trailing.splice(0..0, rest);
            (None, 0)
        }
        _ => return None,
    };
    Some(HeaderShape {
        header,
        heading,
        level,
        leading: walk.leading,
        trailing: walk.trailing,
        items: walk.items,
        search: walk.search,
        segments: walk.segments,
        tap: walk.tap,
    })
}

/// The header a route's bar is projected from in the app.
pub fn header_bar<T: Tree>(
    tree: &T,
    route: T::Node,
    back_is_platforms: bool,
) -> Option<HeaderShape<T::Node>> {
    if tree.facts(route) & fact::NO_BAR != 0 {
        return None;
    }
    header_shape(tree, route, back_is_platforms).filter(|shape| {
        tree.facts(shape.header) & (fact::HIDDEN | fact::AUTHORED | fact::LAYER) == 0
    })
}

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
        let mut open: Vec<(u32, u32)> = Vec::new();
        for (index, node) in words.chunks_exact(2).enumerate() {
            let index = index as u32;
            match open.last_mut() {
                Some((parent, owed)) => {
                    out.children[*parent as usize].push(index);
                    *owed -= 1;
                }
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

/// [`header_shape_words`]'s flags: the platform's own Back stands for the stack's Back control.
pub const BACK_IS_PLATFORMS: u32 = 1;
/// The header as the route's bar is projected from it ([`header_bar`]).
pub const PROJECTED: u32 = 2;

/// [`header_shape`] (or, with [`PROJECTED`], [`header_bar`]) over preorder word pairs.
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
