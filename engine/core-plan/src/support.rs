//! A positive row means this format-6 construct has a lowering at boot.
//! Value, shape and ownership restrictions are checked per occurrence.
use exact_core::{layout_seam::LayoutKind, style_ir::StylePropId as P};

#[derive(Clone, Copy)]
pub(crate) enum Lower {
    Metadata,
    Literal,
    Text,
    TestId,
    Node(LayoutKind),
    Style(P),
    Edge(P, usize),
}
use Lower::*;

pub(crate) const SUPPORT: &[(&str, Lower)] = &[
    ("header.router", Metadata),
    ("table.routes", Metadata),
    ("table.query_params", Metadata),
    ("header.app_id", Metadata),
    ("header.surface", Metadata),
    ("pool.strings", Metadata),
    ("pool.code", Metadata),
    ("table.stacks", Metadata),
    ("table.stack_members", Metadata),
    ("table.arms", Metadata),
    ("table.regions", Metadata),
    ("table.nodes", Metadata),
    ("table.bindings", Metadata),
    ("table.types", Metadata),
    ("table.fields", Metadata),
    ("table.slots", Metadata),
    ("table.derives", Metadata),
    ("table.actions", Metadata),
    ("table.params", Metadata),
    ("table.writes", Metadata),
    ("prop.text", Text),
    ("prop.testId", TestId),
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
    if let Some(name) = key.strip_prefix("stdlib.") {
        return exact_plan::Stdlib::ALL
            .iter()
            .find(|f| f.name() == name)
            .copied()
            .filter(|f| exact_core_eval::calls::supports(*f))
            .map(|_| Literal);
    }
    if let Some(name) = key.strip_prefix("opcode.") {
        return exact_core_eval::supports(name).then_some(Literal);
    }
    if matches!(
        key,
        "routes.pattern.root"
            | "routes.pattern.parameter"
            | "routes.pattern.literal"
            | "routes.tab"
            | "routes.notfound"
            | "routes.parent"
            | "routes.activate.inferred"
            | "routes.paint.settled"
            | "routes.render.client"
    ) {
        return Some(Metadata);
    }
    if matches!(key, "regions.kind.when" | "regions.kind.each" | "nodes.arm") {
        return Some(Metadata);
    }
    if key == "slots.init"
        || key
            .strip_prefix("types.kind.")
            .is_some_and(|name| exact_plan::TypeKind::ALL.iter().any(|k| k.name() == name))
    {
        return Some(Metadata);
    }
    SUPPORT.iter().find(|(name, _)| *name == key).map(|r| r.1)
}
