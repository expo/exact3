//! Table-driven structural, presentation, anchor, and event property lookups for
//! Contract Slate v1 (`P15`, `LLP 1229.001` D1.3, D5.1).
//!
//! Structural props and presentation styles are resolved directly against
//! `exact_kernel::{PropId, StyleId, NodeType}` with canonical CSS/HTML aliases.

use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::EventKind;

/// Closed table of physical unit suffixes admitted touching a numeric literal (`12px`, `2ch`, `1lh`).
pub const KNOWN_UNITS: &[&str] = &[
    "px", "ms", "s", "deg", "rem", "em", "vh", "vw", "dvh", "dvw", "fr", "ch", "lh",
];

/// True iff `suffix` is a valid physical unit suffix.
pub fn is_known_unit(suffix: &str) -> bool {
    KNOWN_UNITS.contains(&suffix)
}

/// True iff `word` (without leading `#`) is a valid CSS hex color (`3`, `4`, `6`, or `8` hex digits).
pub fn is_valid_hex_color(word: &str) -> bool {
    matches!(word.len(), 3 | 4 | 6 | 8) && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Closed set of anchor-typed attributes that admit `#id` (`HashWord`) values
/// directly and inside `? :` / `??` (`LLP 1229.001` D1.3).
pub fn is_anchor_prop(name: &str) -> bool {
    matches!(
        name,
        "aria-describedby" | "aria-labelledby" | "aria-controls" | "for"
    )
}

/// Closed set of CSS-inherited properties allowed in `with style(...):` (`LLP 1229.001` D2.3).
pub fn is_inherited_style_prop(name: &str) -> bool {
    matches!(
        name,
        "color" | "font-family" | "font-size" | "font-weight" | "line-height" | "text-align"
    )
}

/// Closed set of pure color properties where quoted `"light-dark(...)"` strings are refused
/// in favor of typed `light-dark(c1, c2)` (`LLP 1229.005` D4.4).
pub fn is_pure_color_prop(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "background-color"
            | "border-color"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "text-decoration-color"
            | "outline-color"
            | "stop-color"
            | "-exact-tint-color"
            | "fill"
            | "stroke"
            | "accent-color"
            | "caret-color"
            | "tint"
    )
}

/// True iff `name` is a presentation style prop (admitting `#hex` literals and `NumberUnit`s).
pub fn is_style_prop(name: &str) -> bool {
    lookup_style_id(name).is_some()
        || matches!(
            name,
            "color"
                | "background"
                | "background-color"
                | "padding"
                | "padding-x"
                | "padding-y"
                | "margin"
                | "margin-x"
                | "margin-y"
                | "gap"
                | "inset"
                | "border"
                | "border-top"
                | "border-right"
                | "border-bottom"
                | "border-left"
                | "border-color"
                | "border-top-color"
                | "border-right-color"
                | "border-bottom-color"
                | "border-left-color"
                | "border-width"
                | "border-top-width"
                | "border-right-width"
                | "border-bottom-width"
                | "border-left-width"
                | "border-style"
                | "border-top-style"
                | "border-right-style"
                | "border-bottom-style"
                | "border-left-style"
                | "border-radius"
                | "border-top-left-radius"
                | "border-top-right-radius"
                | "border-bottom-left-radius"
                | "border-bottom-right-radius"
                | "padding-top"
                | "padding-right"
                | "padding-bottom"
                | "padding-left"
                | "margin-top"
                | "margin-right"
                | "margin-bottom"
                | "margin-left"
                | "column-gap"
                | "row-gap"
                | "text-decoration"
                | "text-decoration-color"
                | "text-decoration-line"
                | "outline-color"
                | "stop-color"
                | "-exact-tint-color"
                | "shadow"
                | "box-shadow"
                | "flex"
                | "flex-direction"
                | "flex-wrap"
                | "align"
                | "align-items"
                | "align-self"
                | "justify"
                | "justify-content"
                | "grid-template-columns"
                | "grid-template-rows"
                | "grid-column"
                | "grid-row"
                | "grid-area"
                | "position"
                | "overflow"
                | "overflow-x"
                | "overflow-y"
                | "z-index"
                | "cursor"
                | "pointer-events"
                | "user-select"
                | "white-space"
                | "text-overflow"
                | "line-clamp"
                | "object-fit"
                | "outline"
                | "appearance"
                | "transform"
                | "transition"
                | "animation"
                | "aspect-ratio"
                | "fill"
                | "stroke"
                | "stroke-width"
                | "stroke-linecap"
                | "stroke-linejoin"
                | "stroke-dasharray"
                | "accent-color"
                | "caret-color"
                | "tint"
        )
}

/// Resolve a Slate element tag to its `exact_kernel::NodeType`.
pub fn lookup_node_type(tag: &str) -> NodeType {
    match tag {
        "text" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "span" | "label" | "code"
        | "pre" | "time" => NodeType::Text,
        "button" | "select" | "progress" => NodeType::Control,
        "link" | "a" => NodeType::Pressable,
        "input" | "textarea" | "checkbox" => NodeType::TextInput,
        "image" | "img" => NodeType::Image,
        "scroll" => NodeType::ScrollView,
        "list" => NodeType::List,
        "canvas" => NodeType::Canvas,
        other => NodeType::from_name(other).unwrap_or(NodeType::View),
    }
}

/// Resolve an event binding attribute name to `exact_plan::EventKind` (`LLP 1229.001` D5.1).
pub fn lookup_event_kind(name: &str) -> Option<EventKind> {
    match name {
        "press" | "click" => Some(EventKind::Press),
        "input" => Some(EventKind::Input),
        "change" => Some(EventKind::Change),
        "select" => Some(EventKind::Select),
        "submit" => Some(EventKind::Submit),
        "keydown" | "key" => Some(EventKind::Key),
        "reachend" => Some(EventKind::Reachend),
        "close" => Some(EventKind::Close),
        "blur" => Some(EventKind::Blur),
        "focus" => Some(EventKind::Focus),
        "scroll" => Some(EventKind::Scroll),
        "longpress" => Some(EventKind::Longpress),
        _ => None,
    }
}

/// Resolve a structural/accessibility prop name directly from `exact_kernel::PropId` (`P15`).
pub fn lookup_prop_id(name: &str) -> Option<PropId> {
    if let Some(pid) = PropId::from_name(name) {
        return Some(pid);
    }
    let snake = name.replace('-', "_");
    if let Some(pid) = PropId::from_name(&snake) {
        return Some(pid);
    }
    match name {
        "id" => Some(PropId::Id),
        "testId" | "test-id" => Some(PropId::TestId),
        "text" => Some(PropId::Text),
        "value" => Some(PropId::Value),
        "disabled" => Some(PropId::Disabled),
        "readOnly" | "readonly" => PropId::from_name("read_only").or(Some(PropId::Disabled)),
        "aria-label" => Some(PropId::AccessibilityLabel),
        "aria-hint" => Some(PropId::AccessibilityHint),
        "aria-describedby" => Some(PropId::AccessibilityDescribedBy),
        "aria-labelledby" => Some(PropId::AccessibilityLabelledBy),
        "aria-controls" => Some(PropId::AccessibilityControls),
        "role" => Some(PropId::AccessibilityRole),
        "placeholder" => Some(PropId::Placeholder),
        "href" | "to" => Some(PropId::Href),
        "src" => Some(PropId::Src),
        "alt" => PropId::from_name("alt").or(Some(PropId::AccessibilityLabel)),
        "checked" => Some(PropId::Checked),
        _ => None,
    }
}

/// Resolve a presentation style attribute name directly from `exact_kernel::StyleId` (`P15`).
pub fn lookup_style_id(name: &str) -> Option<StyleId> {
    if let Some(sid) = StyleId::from_name(name) {
        return Some(sid);
    }
    let snake = name.replace('-', "_");
    if let Some(sid) = StyleId::from_name(&snake) {
        return Some(sid);
    }
    match name {
        "color" => Some(StyleId::TextColor),
        "background" => Some(StyleId::BackgroundColor),
        "padding" => Some(StyleId::PaddingTop),
        "margin" => Some(StyleId::MarginTop),
        "gap" => Some(StyleId::RowGap),
        "border-radius" => StyleId::from_name("border_radius")
            .or_else(|| StyleId::from_name("border_top_left_radius")),
        _ => None,
    }
}
