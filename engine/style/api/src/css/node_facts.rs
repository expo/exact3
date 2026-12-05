//! Pure node-facts record and top-layer position rule (LLP 1048.004).

use super::StyleProps;
use crate::{PositionType, StyleId};
use exact_scene_schema::dom::{PropList, ViewId};
use exact_scene_schema::{NodeType, PropId};

/// A node's own facts, as a document projection reads them (LLP 1048.004).
#[derive(Debug, Clone, Copy)]
pub struct NodeFacts<'a> {
    /// Wire id.
    pub id: ViewId,
    /// Type.
    pub node_type: NodeType,
    /// Style rows.
    pub style: &'a StyleProps,
    /// Props.
    pub props: &'a PropList,
    /// Whether the node has host-known state looks (LLP 1121 D8).
    pub has_looks: bool,
    /// Whether the node is a root.
    pub is_root: bool,
    /// A `Text` inside a `Text`: an inline run of its paragraph.
    pub inline_run: bool,
    /// A symbol image whose `color` its author wrote, on it or on the
    /// nearest ancestor that sets one.
    pub symbol_color: bool,
}

impl NodeFacts<'_> {
    /// Whether the node is an inline run of its parent paragraph.
    pub fn is_inline_run(&self) -> bool {
        self.inline_run
    }
}

/// Effective `position` from a node's rows and props, with top-layer popover
/// lifting unless `position: sticky` was explicitly authored.
pub fn top_layer_position(style: &StyleProps, props: &PropList) -> PositionType {
    top_layer_position_popover(style, props.str(PropId::Popover).is_some())
}

/// [`top_layer_position`], with whether the node says `popover`.
pub fn top_layer_position_popover(style: &StyleProps, popover: bool) -> PositionType {
    let authored = style.position_type;
    let sticky = authored == PositionType::Sticky && style.written.has(StyleId::PositionType);
    if popover && !sticky {
        PositionType::Absolute
    } else {
        authored
    }
}
