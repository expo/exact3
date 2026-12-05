//! The looks Exact draws itself, as data (LLP 1115.002 D6, D8.4; LLP
//! 1115.000 D17): the schema's `metrics`, each a name, a kind and its value
//! in each column.
//!
//! A `style` row is one a sheet the compiler writes (the grouped list's,
//! `contract/lower/src/grouped.rs`) names, `-exact-<name>`, where it used to
//! hold a number. The kernel reads the name as its value in this process's
//! column when the row is set: a number, a keyword, a text style or a colour
//! role by its own name, or `unset`, which leaves the row unset. So every
//! reader and the wire see the value, as they see the pixels of a `rem`, and
//! a column does not change while a process runs, so nothing is resolved
//! again. No author writes such a name: lowering refuses it in an authored
//! value, and the runner refuses it on a row its author wrote, whatever
//! built the value (`exact_runner::bridge::set_binding_style`).
//!
//! A `length` or `number` row is one code reads ([`length`], [`number`]): the
//! size of a control no host measured (`ControlKind::default_size`), and the
//! shapes a host paints where it has no platform control to show.
//!
//! The column is the host's to say, once, before it boots a plan. An Apple
//! host says its platform ([`set_column`]). A process that shows the neutral
//! look says so with the role table's switch (`roles::set_column`), the one
//! switch for that look's colours and its metrics: every web build (the wasm
//! host and the JS target), so the browser reads the neutral column, and a
//! host that paints its own controls (D17). Android's reader reads its own
//! Material column (LLP 1115.001.001), with `web` only as that column's
//! fallback for a row it lacks. The `web` column is read only by a process
//! that says no column (headless and test runs; D17 as corrected).
//! The terminal's column (LLP 1121 stage 11 B) is the `web` column's in
//! every metric, as it read before it had one; it differs in the base scale
//! (`style::scale`), whose spacings it reads in cells.
//! @ref LLP 1115.002 D6, D8.4
//! @ref LLP 1115.000 D17

use super::{roles, StyleValue};
use crate::{Metric, MetricKind, MetricValue, StyleCodec, StyleId, METRICS};
use std::sync::atomic::{AtomicU8, Ordering};

pub use crate::metrics::Column;

/// The column this process said. One platform a process, so one switch.
static COLUMN: AtomicU8 = AtomicU8::new(0);

/// Say which column this process shows: an Apple host's platform, once,
/// before it boots a plan. A row set before it keeps the value it was read
/// as.
pub fn set_column(column: Column) {
    let index = match column {
        Column::Web => 0,
        Column::Ios => 1,
        Column::Mac => 2,
        Column::Neutral => 3,
        Column::Material => 4,
        Column::Terminal => 5,
    };
    COLUMN.store(index, Ordering::Release);
}

/// The column this process shows: the one it said ([`set_column`]), and
/// where it said none, the neutral look's when its colours are that look's
/// (`roles::set_column`).
pub fn column() -> Column {
    match COLUMN.load(Ordering::Acquire) {
        1 => Column::Ios,
        2 => Column::Mac,
        3 => Column::Neutral,
        4 => Column::Material,
        5 => Column::Terminal,
        _ if roles::column() == roles::Column::Neutral => Column::Neutral,
        _ => Column::Web,
    }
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

/// A `length` metric in this process's column, in pixels: `index` is its
/// place in the table (`generated::metric`), `em` the font size of the
/// control it is read for and `rem` the root's. `None` where the column has
/// no value: a look that leaves the size to its host.
pub fn length(index: usize, em: f32, rem: f32) -> Option<f32> {
    length_in(index, column(), em, rem)
}

/// [`length`] in a column.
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

/// A `number` metric in this process's column: a ratio, a weight or an
/// opacity. `None` where the column has no value.
pub fn number(index: usize) -> Option<f32> {
    number_in(index, column())
}

/// [`number`] in a column.
pub fn number_in(index: usize, column: Column) -> Option<f32> {
    let metric = &METRICS[index];
    debug_assert_eq!(metric.kind, MetricKind::Number, "{}", metric.name);
    match value(metric, column) {
        MetricValue::Number(n) => Some(n as f32),
        _ => None,
    }
}

/// The CSS text `text` stands for when it names a metric whose value in
/// this process's column is text (a keyword, a role, `unset`).
pub fn text(text: &str) -> Option<&'static str> {
    match value(named(text)?, column()) {
        MetricValue::Text(t) => Some(t),
        _ => None,
    }
}

/// What row `id` is given when `value` names a metric: `None` when it names
/// none; `Some(None)` when the metric has no row in this process's column
/// (`unset`); else its value there, as a producer would have written it.
pub fn of(id: StyleId, value: &StyleValue) -> Option<Option<StyleValue<'static>>> {
    let StyleValue::Text(text) = value else {
        return None;
    };
    let metric = named(text)?;
    let column = column();
    let mut value = self::value(metric, column);
    if column == Column::Mac {
        // These measured AppKit surfaces differ from the roles' defaults;
        // a theme replaces them without changing an unthemed form.
        let role = match metric.name {
            "grouped-card-fill" => Some("-exact-secondary-grouped-background"),
            "grouped-separator" => Some("-exact-separator"),
            _ => None,
        };
        if let Some(role) =
            role.filter(|name| roles::role(name).and_then(roles::overridden).is_some())
        {
            value = MetricValue::Text(role);
        }
    }
    Some(as_written(id, value))
}

/// A `style` metric's value as the value a producer hands a row (the
/// runner's bridge, the compiler): `auto` on a dimension row and a lone
/// percentage are their own kinds; `unset` is no row.
pub fn as_written(id: StyleId, value: MetricValue) -> Option<StyleValue<'static>> {
    Some(match value {
        MetricValue::Number(n) => StyleValue::Number(n),
        MetricValue::Text("unset") => return None,
        MetricValue::Text("auto") if id.codec() == StyleCodec::Dimension => StyleValue::Auto,
        MetricValue::Text(t) => match t.strip_suffix('%').and_then(|p| p.parse::<f64>().ok()) {
            Some(percent) => StyleValue::Percent(percent),
            None => StyleValue::Text(t.into()),
        },
        // A `length` row's, and no sheet names a `length` row.
        MetricValue::Em(_) | MetricValue::Rem(_) => return None,
    })
}
