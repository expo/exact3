//! Stateless HTML form control classification (LLP 1069.001).

use crate::NodeType;

/// Which platform control a `Control` node is, by its `type` prop (and a
/// checkbox's role).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    /// `input type="checkbox"`.
    Checkbox,
    /// `input type="checkbox" switch`.
    Switch,
    /// `input type="radio"`.
    Radio,
    /// `input type="file"` (LLP 1069.002).
    File,
    /// `select`, its options the node's children.
    Select,
    /// `input type="range"`.
    Range,
    /// `input type="date"`: `yyyy-mm-dd`.
    Date,
    /// `input type="time"`: `hh:mm`, or with seconds.
    Time,
    /// `input type="datetime-local"`: a date, `T`, a time; no zone.
    DateTimeLocal,
    /// `button appearance="auto"`: the platform's button (LLP 1069.011).
    Button,
    /// `progress` with no `value`: indeterminate activity indicator.
    Progress,
    /// `progress` with a `value`: determinate progress bar (LLP 1116 D8).
    ProgressBar,
}

impl ControlKind {
    /// Classify a node without constructing a `PropList`.
    pub fn from_parts(
        node_type: NodeType,
        control_type: Option<&str>,
        role: Option<&str>,
        has_value_or_start: bool,
    ) -> Option<Self> {
        if node_type != NodeType::Control {
            return None;
        }
        Some(match control_type {
            Some("button") => Self::Button,
            Some("progress") if has_value_or_start => Self::ProgressBar,
            Some("progress") => Self::Progress,
            Some("file") => Self::File,
            Some("select") => Self::Select,
            Some("range") => Self::Range,
            Some("date") => Self::Date,
            Some("time") => Self::Time,
            Some("datetime-local") => Self::DateTimeLocal,
            Some("radio") => Self::Radio,
            _ if role == Some("switch") => Self::Switch,
            _ => Self::Checkbox,
        })
    }
}
