//! A positive row means this format-6 construct has a lowering at boot.
//! Value, shape and ownership restrictions are checked per occurrence.
use exact_core::{layout_seam::LayoutKind, style_ir::StylePropId as P};

#[derive(Clone, Copy)]
pub(crate) enum Lower {
    Metadata,
    Literal,
    Text,
    Node(LayoutKind),
    Style(P),
    Edge(P, usize),
}
use Lower::*;

pub(crate) const SUPPORT: &[(&str, Lower)] = &[
    ("header.app_id", Metadata),
    ("header.surface", Metadata),
    ("pool.strings", Metadata),
    ("pool.code", Metadata),
    ("table.stacks", Metadata),
    ("table.stack_members", Metadata),
    ("table.nodes", Metadata),
    ("table.bindings", Metadata),
    ("opcode.Str", Literal),
    ("opcode.Number", Literal),
    ("opcode.Return", Literal),
    ("prop.text", Text),
    ("node.Text", Node(LayoutKind::Text)),
    ("node.View", Node(LayoutKind::Container)),
    ("style.width", Style(P::WIDTH)),
    ("style.height", Style(P::HEIGHT)),
    ("style.font_size", Style(P::FONT_SIZE)),
    ("style.text_color", Style(P::COLOR)),
    ("style.direction", Style(P::DIRECTION)),
    ("style.display", Style(P::DISPLAY)),
    ("style.flex_direction", Style(P::FLEX_DIRECTION)),
    ("style.align_items", Style(P::ALIGN)),
    ("style.padding_top", Edge(P::PADDING, 0)),
    ("style.padding_right", Edge(P::PADDING, 1)),
    ("style.padding_bottom", Edge(P::PADDING, 2)),
    ("style.padding_left", Edge(P::PADDING, 3)),
    ("style.border_width_top", Edge(P::BORDER, 0)),
    ("style.border_width_right", Edge(P::BORDER, 1)),
    ("style.border_width_bottom", Edge(P::BORDER, 2)),
    ("style.border_width_left", Edge(P::BORDER, 3)),
    ("style.row_gap", Edge(P::GAP, 0)),
    ("style.column_gap", Edge(P::GAP, 1)),
];

pub(crate) fn lookup(key: &str) -> Option<Lower> {
    SUPPORT.iter().find(|(name, _)| *name == key).map(|r| r.1)
}
