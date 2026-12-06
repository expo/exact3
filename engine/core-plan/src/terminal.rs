//! Terminal-only admission rules and surface helpers (LLP 1211).
//!
//! Kept outside the shared admission table so non-terminal web, iOS, and Android
//! plans retain their exact admission ledger and zero-cost boundary (P9).

use crate::support::{Field, Lower};
use exact_core::layout_seam::LayoutKind;
use exact_core::scene_delta::StringProperty;
use exact_core::style_ir::StylePropId as P;
use exact_plan::{Plan, ResourcesRow};

/// Style rows admitted only on terminal sessions.
pub(crate) fn style(key: &str) -> Option<Lower> {
    match key {
        "style.white_space" => Some(Lower::Style(P::WHITE_SPACE)),
        "style.text_overflow" => Some(Lower::Style(P::TEXT_OVERFLOW)),
        "style.text_decoration_line" => Some(Lower::Style(P::TEXT_DECORATION_LINE)),
        "style.opacity" => Some(Lower::Style(P::OPACITY)),
        _ => None,
    }
}

/// Constructs admitted only when `StyleColumn::Terminal` is selected.
pub(crate) fn lookup(key: &str) -> Option<Lower> {
    style(key).or_else(|| match key {
        "handlers.event.key"
        | "handlers.event.cancel"
        | "command.showModal"
        | "command.close"
        | "command.openURL"
        | "command.scrollIntoView"
        | "command.scrollBy"
        | "command.focus"
        | "layout.image-intrinsics"
        | "layout.image-paint-order"
        | "layout.positioned-paint-order"
        | "value.prop.href" => Some(Lower::Metadata),
        "node.Image" => Some(Lower::Node(LayoutKind::Container)),
        "prop.imageSource" => Some(Lower::Property(Field::String(StringProperty::ImageSource))),
        _ => None,
    })
}

/// Whether a declared `exactSurface("terminal")` resource matches the terminal surface schema.
pub(crate) fn surface_fields_ok(
    p: &Plan,
    r: &ResourcesRow,
    project: Option<exact_core_data::terminal_surface::Project>,
) -> bool {
    r.args.len == 1
        && r.each.len == 0
        && project
            .and_then(|f| {
                f(
                    p,
                    r.ty,
                    &exact_core_data::terminal_surface::Sample::default(),
                )
            })
            .is_some()
}
