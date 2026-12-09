//! Per-node-type rules that are semantics, not table data.

use crate::generated::NodeType;
use crate::kernel::NodeRef;
use crate::{PropList, StyleProps, ViewId};

/// A node's own facts, as a document projection reads them (LLP 1048.004):
/// a kernel node's ([`NodeRef::facts`]), or those of a node a render host
/// holds for a document it writes from the runner's instance tree, with no
/// kernel. Its children and the ids it references are the tree's to answer.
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
    /// nearest ancestor that sets one ([`NodeRef::symbol_color_said`]).
    pub symbol_color: bool,
}

impl NodeFacts<'_> {
    /// Whether the node is an inline run of its parent paragraph.
    pub fn is_inline_run(&self) -> bool {
        self.inline_run
    }
}

impl<'a> NodeRef<'a> {
    /// This node's [`NodeFacts`].
    pub fn facts(&self) -> NodeFacts<'a> {
        NodeFacts {
            id: self.id,
            node_type: self.node_type,
            style: self.style,
            props: self.props,
            has_looks: !self.looks().is_empty(),
            is_root: self.is_root,
            inline_run: self.is_inline_run(),
            symbol_color: self.symbol_color_said(),
        }
    }

    /// Whether this is a symbol image (`image "symbol:…"`) that draws in its
    /// `color` when it has no `-exact-tint-color` (LLP 1121 stage 9 B, D10):
    /// the author wrote `color` (a token or a role included) on it or on the
    /// nearest ancestor that sets one ([`NodeRef::says`]), not the inherited
    /// default label colour or a sheet's. A native control's face (a
    /// `Control`'s image) keeps the control's tint (D9, LLP 1115 D4).
    pub fn symbol_color_said(&self) -> bool {
        self.node_type == NodeType::Image
            && self
                .props
                .str(crate::PropId::ImageSource)
                .is_some_and(|s| s.starts_with("symbol:"))
            && self.arena.ink_said(self.slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_cover_every_type() {
        for t in NodeType::ALL {
            // Every type answers each question without panicking, and text leaves never hold layout children.
            let _ = (
                t.can_hold_children(),
                t.is_text_leaf(),
                t.scrolls_by_default(),
            );
            if t == NodeType::TextInput {
                assert!(!t.can_hold_children());
            }
        }
        assert!(NodeType::Text.can_hold_children());
        assert!(NodeType::Text.is_text_leaf());
        // An image is a replaced element: measured, never a container.
        assert!(NodeType::Image.is_measured_leaf());
        assert!(!NodeType::Image.is_text_leaf());
        assert!(!NodeType::Image.can_hold_children());
        // A form control is a measured leaf with no natural ratio.
        assert!(NodeType::Control.is_measured_leaf());
        assert!(!NodeType::Control.is_replaced());
        // Its children are a select's options or a native button's face, never laid out.
        assert!(NodeType::Control.can_hold_children());
        assert!(!NodeType::Control.lays_out_children());
        assert!(NodeType::ScrollView.scrolls_by_default());
        // A canvas holds children (LLP 1014 D1) and is measured as a
        // replaced element: its size is never its content's.
        assert!(NodeType::Canvas.can_hold_children());
        assert!(NodeType::Canvas.is_measured_leaf());
        assert!(!NodeType::WebView.can_hold_children());
        // A head is metadata: never a container, never measured.
        assert!(NodeType::Head.is_metadata());
        assert!(!NodeType::Head.can_hold_children());
        assert!(!NodeType::Head.is_measured_leaf());
        assert_eq!(NodeType::ALL.iter().filter(|t| t.is_metadata()).count(), 1);
    }
}
