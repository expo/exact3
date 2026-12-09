//! Pure `#![no_std]` metric and type-ramp lookups over the generated schema
//! tables (zero process-wide mutable state, P12).

use crate::{Metric, MetricKind, MetricValue, METRICS, TEXT_STYLES, TEXT_STYLE_BODIES};

/// The metric table's columns: a platform or a look whose shapes Exact draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The `web` column (LLP 1116 D1's first look): read only by a process
    /// that says no column (headless and test runs), and as Material's
    /// fallback for a row it lacks.
    Web,
    /// iOS's (and tvOS's, visionOS's and watchOS's, which draw as it does).
    Ios,
    /// The Mac's.
    Mac,
    /// The neutral look's (LLP 1115.000 D4 part B, D17): the browser's (every
    /// web build), and a host's that paints its own controls.
    Neutral,
    /// Android's Material look (LLP 1115.001.001 D2.4), which Android's
    /// reader reads: Compose Material 3's values at the pinned version, and
    /// the `web` column's where a row has none of its own.
    Material,
    /// The terminal's (LLP 1121 stage 11 B), which its host says: the `web`
    /// column's in every metric, and its own in the base scale.
    Terminal,
}

/// The metric `text` names, written `-exact-<name>` exactly: a compiler
/// wrote it, so it has no other spelling. Only a `style` row has a name a
/// sheet can write.
pub fn named(text: &str) -> Option<&'static Metric> {
    let name = text.strip_prefix("-exact-")?;
    METRICS
        .iter()
        .find(|m| m.kind == MetricKind::Style && m.name == name)
}

/// A metric's value in a column.
pub fn value(metric: &Metric, column: Column) -> MetricValue {
    match column {
        Column::Web => metric.web,
        Column::Ios => metric.ios,
        Column::Mac => metric.macos,
        Column::Neutral => metric.neutral,
        Column::Material => metric.material,
        Column::Terminal => metric.terminal,
    }
}

/// A `length` metric in `column`, in pixels: `index` is its place in
/// [`METRICS`] (`metric::*`), `em` the font size of the control it is read
/// for and `rem` the root's. `None` where the column has no value.
pub fn length_in(index: usize, column: Column, em: f32, rem: f32) -> Option<f32> {
    let metric = &METRICS[index];
    debug_assert_eq!(metric.kind, MetricKind::Length, "{}", metric.name);
    match value(metric, column) {
        MetricValue::Number(px) => Some(px as f32),
        MetricValue::Em(n) => Some(n as f32 * em),
        MetricValue::Rem(n) => Some(n as f32 * rem),
        MetricValue::Text(_) => None,
    }
}

/// A `number` metric in `column`: a ratio, a weight or an opacity.
/// `None` where the column has no value.
pub fn number_in(index: usize, column: Column) -> Option<f32> {
    let metric = &METRICS[index];
    debug_assert_eq!(metric.kind, MetricKind::Number, "{}", metric.name);
    match value(metric, column) {
        MetricValue::Number(n) => Some(n as f32),
        _ => None,
    }
}

/// Index into a 4-column text-style weight/leading table (`[Web, Ios, Mac, Neutral]`).
pub fn column_index(column: Column) -> usize {
    match column {
        // Android's type is the device's reported ramp, never a table's
        // (LLP 1115.001.001 D2.5): its look reads the web's until that lands.
        Column::Web | Column::Material | Column::Terminal => 0,
        Column::Ios => 1,
        Column::Mac => 2,
        Column::Neutral => 3,
    }
}

/// Text style `id`'s weight in `column`, CSS's number (LLP 1115.000 D12.2).
pub fn text_style_weight(id: u8, column: Column) -> u16 {
    TEXT_STYLES
        .get(usize::from(id))
        .map_or(400, |s| s.weights[column_index(column)])
}

/// The size of text style `id` where the root font size is `root`: the
/// schema's ramp read at `root` (LLP 1115 D3).
pub fn text_style_size(id: u8, root: f32) -> f32 {
    TEXT_STYLES
        .get(usize::from(id))
        .map_or(root, |style| ramp(style.sizes, root))
}

/// A ramp of sizes, one per [`TEXT_STYLE_BODIES`] body size, read where the
/// root font size is `root`: between two body sizes it interpolates; below
/// the first or above the last, the nearest size scales with the root.
pub fn ramp(sizes: &[f32], root: f32) -> f32 {
    let bodies = TEXT_STYLE_BODIES;
    let last = bodies.len() - 1;
    if root <= bodies[0] {
        return sizes[0] * root / bodies[0];
    }
    if root >= bodies[last] {
        return sizes[last] * root / bodies[last];
    }
    let i = bodies.iter().position(|&b| b >= root).unwrap_or(last);
    let (b0, b1) = (bodies[i - 1], bodies[i]);
    let t = (root - b0) / (b1 - b0);
    sizes[i - 1] + (sizes[i] - sizes[i - 1]) * t
}

/// UIKit's medium button default size (`64 × 34`, LLP 1069.011 §2): frame one
/// until a host reports its own button control size.
pub const BUTTON_DEFAULT_SIZE: (f32, f32) = (64.0, 34.0);

/// Packed RGBA (`#eeeeeeff`) used when an `inset` or `outset` border side has
/// `currentcolor` (Blink's `colorIncludingFallback` base).
pub const INSET_CURRENT_RGBA: u32 = 0xee_ee_ee_ff;

/// Packed RGBA (`#9a9a9aff`) of the shadowed top/left `inset` border side
/// shaded from [`INSET_CURRENT_RGBA`].
pub const INSET_DEFAULT_SHADOWED_RGBA: u32 = 0x9a_9a_9a_ff;

/// A color role by id; `None` past the generated [`crate::COLOR_ROLES`] table.
pub fn role_of(id: u8) -> Option<&'static crate::ColorRole> {
    crate::COLOR_ROLES.get(usize::from(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metric, NodeType, Overflow, PropId, StyleId, StyleMask};

    #[test]
    fn schema_vocabulary_and_metrics_work_without_kernel_runtime() {
        assert!(NodeType::List.scrolls_by_default());
        assert!(!NodeType::View.scrolls_by_default());
        assert_eq!(
            NodeType::from_wire(NodeType::Text as u8),
            Some(NodeType::Text)
        );
        assert_eq!(PropId::from_name("testId"), Some(PropId::TestId));
        assert_eq!(StyleId::from_name("width"), Some(StyleId::Width));
        assert_eq!(Overflow::Visible.computed(Overflow::Scroll), Overflow::Auto);
        let mut mask = StyleMask::EMPTY;
        mask.set(StyleId::Width);
        assert!(mask.has(StyleId::Width));
        assert_eq!(
            mask.iter().collect::<alloc::vec::Vec<_>>(),
            [StyleId::Width]
        );
        assert!(length_in(metric::LIST_ROW_INSET, Column::Ios, 17.0, 17.0).is_some());
        assert!(text_style_size(0, 17.0) > 0.0);
    }
}
