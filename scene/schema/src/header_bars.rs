//! Pure route header-bar projection rules (LLP 1115.001 D11; LLP 1210.000 D1).

use alloc::vec::Vec;

/// What the bar rule asks of a node: bits, with a heading's level above them.
pub mod fact {
    use crate::NodeType;

    pub const HEADING: u32 = 1;
    pub const SEARCH: u32 = 1 << 1;
    pub const TABLIST: u32 = 1 << 2;
    pub const PRESS: u32 = 1 << 3;
    pub const OPENS: u32 = 1 << 4;
    pub const BACK: u32 = 1 << 5;
    pub const HEADER: u32 = 1 << 6;
    pub const HIDDEN: u32 = 1 << 7;
    pub const NO_BAR: u32 = 1 << 8;
    pub const AUTHORED: u32 = 1 << 9;
    pub const STATUS: u32 = 1 << 10;
    pub const LAYER: u32 = 1 << 11;
    pub const DISABLED: u32 = 1 << 12;
    pub const NAV: u32 = 1 << 13;
    pub const LINK: u32 = 1 << 14;
    pub const BOX: u32 = 1 << 15;
    pub const LEVEL: u32 = 16;

    /// Pure per-node inputs to the bar fact classifier.
    #[derive(Debug, Clone, Copy)]
    pub struct NodeInputs<'a> {
        pub node_type: NodeType,
        pub control_type: Option<&'a str>,
        pub role: Option<&'a str>,
        pub heading_level: Option<u32>,
        pub semantic_tag: Option<&'a str>,
        pub href: Option<&'a str>,
        pub popover: Option<&'a str>,
        pub id: Option<&'a str>,
        pub navigation_bar: Option<&'a str>,
        pub disabled: bool,
        pub hidden: bool,
        pub authored_appearance_none: bool,
        pub press: bool,
        pub opens: bool,
        pub back: Option<&'a str>,
    }

    /// Classify one node's bar facts from its pure schema values.
    pub fn of_fields(n: &NodeInputs<'_>) -> u32 {
        let heading = n.node_type == NodeType::Text && n.role == Some("heading");
        let level = match n.heading_level {
            Some(level @ 1..=6) if heading => level,
            _ => 0,
        };
        [
            (heading, HEADING),
            (n.node_type == NodeType::TextInput && n.control_type == Some("search"), SEARCH),
            (n.role == Some("tablist"), TABLIST),
            (n.role == Some("status"), STATUS),
            (n.semantic_tag == Some("nav"), NAV),
            (n.href.is_some() || n.role == Some("link"), LINK),
            (n.popover.is_some() || n.semantic_tag == Some("dialog"), LAYER),
            (n.press, PRESS),
            (n.opens, OPENS),
            (n.back.is_some() && n.id == n.back, BACK),
            (n.semantic_tag == Some("header"), HEADER),
            (n.hidden, HIDDEN),
            (n.authored_appearance_none, AUTHORED),
            (n.navigation_bar == Some("none"), NO_BAR),
            (n.node_type == NodeType::View, BOX),
            (
                (n.node_type == NodeType::Pressable
                    || (n.node_type == NodeType::Control && n.control_type == Some("button")))
                    && n.role == Some("button")
                    && n.disabled,
                DISABLED,
            ),
        ]
        .into_iter()
        .fold(level << LEVEL, |facts, (on, bit)| if on { facts | bit } else { facts })
    }
}

/// A tree the bar rule can read.
pub trait Tree {
    type Node: Copy + PartialEq;
    fn facts(&self, node: Self::Node) -> u32;
    fn children(&self, node: Self::Node) -> Vec<Self::Node>;
}

/// A header-shaped route's header, as a bar shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderShape<N> {
    pub header: N,
    pub heading: Option<N>,
    pub level: u32,
    pub leading: Vec<N>,
    pub trailing: Vec<N>,
    pub items: Vec<N>,
    pub search: Option<N>,
    pub segments: Option<N>,
    pub tap: Option<N>,
}

/// What a route shows of the platform's bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Header = 0,
    Back = 1,
    Hidden = 2,
}

impl Bar {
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

fn holds_heading<T: Tree>(tree: &T, node: T::Node) -> bool {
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

/// The header of `route` as a bar shows it, or `None` when not header-shaped.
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
            let (back, rest): (Vec<T::Node>, Vec<T::Node>) = core::mem::take(&mut walk.leading)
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
