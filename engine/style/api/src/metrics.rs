//! Pure platform metric columns and lookup helpers (LLP 1115.002 D6; LLP 1210.000 D1).
//!
//! Zero process-wide mutable state (P12): callers supply the session's [`Column`] explicitly.

use crate::schema::{Metric, MetricKind, MetricValue, METRICS, TEXT_STYLES, TEXT_STYLE_BODIES};

/// The metric table's columns: a platform or look whose shapes Exact draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// Headless/default web look, and Material's fallback for rows it lacks.
    Web,
    /// iOS (and tvOS, visionOS, watchOS).
    Ios,
    /// macOS.
    Mac,
    /// Neutral look (browser web builds and hosts that paint their own controls).
    Neutral,
    /// Android Material 3 look.
    Material,
    /// Terminal look.
    Terminal,
}

/// The index of `column` among a text style's columns (the metric table's).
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

/// The `style` metric named `-exact-<name>`, if present.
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

/// Resolve a `length` metric in pixels for a given `column`, `em`, and `rem`.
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

/// Resolve a `number` metric in a column.
pub fn number_in(index: usize, column: Column) -> Option<f32> {
    let metric = &METRICS[index];
    debug_assert_eq!(metric.kind, MetricKind::Number, "{}", metric.name);
    match value(metric, column) {
        MetricValue::Number(n) => Some(n as f32),
        MetricValue::Text(_) | MetricValue::Em(_) | MetricValue::Rem(_) => None,
    }
}

/// Resolve a named text style's size at a body size by interpolating `TEXT_STYLE_BODIES`.
pub fn text_style_size(id: u8, body: f32) -> Option<f32> {
    let style = TEXT_STYLES.get(usize::from(id))?;
    let bodies = TEXT_STYLE_BODIES;
    let last = bodies.len() - 1;
    if body <= bodies[0] {
        return Some(style.sizes[0]);
    }
    if body >= bodies[last] {
        return Some(style.sizes[last]);
    }
    for i in 0..last {
        let (lo, hi) = (bodies[i], bodies[i + 1]);
        if body <= hi {
            let t = (body - lo) / (hi - lo);
            return Some(style.sizes[i] + (style.sizes[i + 1] - style.sizes[i]) * t);
        }
    }
    Some(style.sizes[last])
}
