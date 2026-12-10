//! Pure HTML form control classification and value sanitization helpers
//! (`Range`, `Progress`, `Choice`, option & maxlength helpers) over
//! `exact_schema::ControlKind` and `PropList` (LLP 1069.001, LLP 1116 D8).

use crate::generated::{NodeType, PropId};
use crate::props::{PropList, PropValue};
pub use exact_schema::ControlKind;

/// Classify a node as a [`ControlKind`], or `None` when it is not a `Control`.
pub fn control_kind(node_type: NodeType, props: &PropList) -> Option<ControlKind> {
    ControlKind::from_parts(
        node_type,
        props.str(PropId::Type),
        props.str(PropId::AccessibilityRole),
        props.get(PropId::Value).is_some() || props.get(PropId::Start).is_some(),
    )
}

/// Default content size of a form control when the host reports none (LLP 1069.001 D3).
pub fn default_control_size(kind: ControlKind, em: f32) -> (f32, f32) {
    use crate::generated::metric;
    let look = |index| crate::style::metrics::length(index, em, em).unwrap_or(0.0);
    match kind {
        ControlKind::Checkbox | ControlKind::Radio => {
            (look(metric::MARK_SIZE), look(metric::MARK_SIZE))
        }
        ControlKind::Switch => (look(metric::SWITCH_WIDTH), look(metric::SWITCH_HEIGHT)),
        ControlKind::File => (347.0, 25.0),
        ControlKind::Select => (46.0, 36.0),
        ControlKind::Range => (129.0, look(metric::RANGE_HEIGHT)),
        ControlKind::Date => (164.0, 36.0),
        ControlKind::Time => (131.796_88, 36.0),
        ControlKind::DateTimeLocal => (247.0, 36.0),
        ControlKind::Button => exact_schema::metrics::BUTTON_DEFAULT_SIZE,
        ControlKind::Progress => (20.0, 20.0),
        ControlKind::ProgressBar => (160.0, 16.0),
    }
}

/// Whether `node_type` + `props` is an `option`: a text node the `option` tag made.
pub fn is_option_node(node_type: NodeType, props: &PropList) -> bool {
    node_type == NodeType::Text && props.str(PropId::SemanticTag) == Some("option")
}

/// Collapse HTML's ASCII whitespace in an option's text.
pub fn option_label(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// One `option` of a `select`, as a menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The option's node id.
    pub view: u32,
    /// Its `value`, or its text content with HTML whitespace collapsed, before CSS.
    pub value: String,
    /// Its display text, with HTML whitespace stripped and collapsed.
    pub label: String,
    /// Whether it may not be chosen.
    pub disabled: bool,
}

fn number(s: Option<&str>) -> Option<f64> {
    s.and_then(|s| exact_num::parse_f64(s.trim()).ok())
        .filter(|n| n.is_finite())
}

/// A range's `min`, `max` and `step` by HTML's rules (the value
/// sanitization algorithm of `input type=range`): `min` 0 and `max` 100 by
/// default, a `max` below `min` is `min`, `step` 1 by default and none for
/// `any`, an unusable one the default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    /// The least value.
    pub min: f64,
    /// The greatest value.
    pub max: f64,
    /// The step from `min`; `None` for `any`.
    pub step: Option<f64>,
}

impl Range {
    /// A range's bounds from its props.
    pub fn of(props: &PropList) -> Range {
        let min = number(props.str(PropId::Min)).unwrap_or(0.0);
        let max = number(props.str(PropId::Max)).unwrap_or(100.0).max(min);
        let step = match props.str(PropId::Step) {
            Some(s) if s.trim().eq_ignore_ascii_case("any") => None,
            s => Some(number(s).filter(|n| *n > 0.0).unwrap_or(1.0)),
        };
        Range { min, max, step }
    }

    /// `value` clamped and snapped as HTML sanitizes it: to the nearest
    /// step from `min` (half up), within `min` and `max`.
    pub fn sanitize(&self, value: f64) -> f64 {
        let clamped = value.clamp(self.min, self.max);
        let Some(step) = self.step else {
            return clamped;
        };
        let mut snapped = self.min + ((clamped - self.min) / step + 0.5).floor() * step;
        if snapped > self.max {
            snapped -= step;
        }
        // Tidy the float: a step of 0.01 lands on 0.85, not 0.8500000000000001.
        let tidy = (snapped * 1e9).round() / 1e9;
        tidy.clamp(self.min, self.max)
    }

    /// The value a range shows: its `value` sanitized, or with none (or an
    /// unreadable one) the midpoint, as HTML's default is.
    pub fn shown(&self, props: &PropList) -> f64 {
        let value =
            number(props.str(PropId::Value)).unwrap_or(self.min + (self.max - self.min) / 2.0);
        self.sanitize(value)
    }
}

/// A determinate progress's `value` and `max` by HTML's rules (the
/// `progress` element's current value and maximum): `max` is 1 unless it
/// reads as a number above 0; `value` is 0 unless it reads as one, and
/// then held to 0 and `max` (LLP 1116 D8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    /// The current value.
    pub value: f64,
    /// The maximum.
    pub max: f64,
}

impl Progress {
    /// A progress's value and maximum from its props.
    pub fn of(props: &PropList) -> Progress {
        let max = number(props.str(PropId::Max))
            .filter(|m| *m > 0.0)
            .unwrap_or(1.0);
        let value = number(props.str(PropId::Value))
            .unwrap_or(0.0)
            .clamp(0.0, max);
        Progress { value, max }
    }

    /// How much of the bar is filled, 0 to 1 (HTML's `position`).
    pub fn fraction(&self) -> f64 {
        self.value / self.max
    }
}

/// HTML's maxlength applies to text field types and textarea, not number or controls.
pub fn text_maxlength(props: &PropList) -> Option<usize> {
    if props.str(PropId::SemanticTag) != Some("textarea")
        && !matches!(
            props.str(PropId::Type).unwrap_or("text"),
            "text" | "search" | "url" | "tel" | "email" | "password"
        )
    {
        return None;
    }
    props
        .get(PropId::Maxlength)
        .and_then(PropValue::as_int)
        .and_then(|n| usize::try_from(n).ok())
}

/// A user-entered replacement truncated on a scalar boundary to the HTML UTF-16 limit.
/// Authored value updates never call this; they may be longer than maxlength.
pub fn limit_text<'a>(props: &PropList, text: &'a str) -> &'a str {
    let Some(limit) = text_maxlength(props) else {
        return text;
    };
    let mut length = 0;
    for (index, scalar) in text.char_indices() {
        length += scalar.len_utf16();
        if length > limit {
            return &text[..index];
        }
    }
    text
}
