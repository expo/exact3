//! Pure form control kind classification (LLP 1069.001; LLP 1210.000 D1).

use crate::NodeType;

/// Which platform control a `Control` node is, by its `type` prop (and a
/// checkbox's role).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    Checkbox,
    Switch,
    Radio,
    File,
    Select,
    Range,
    Date,
    Time,
    DateTimeLocal,
    Button,
    Progress,
    ProgressBar,
}

impl ControlKind {
    /// The kind of a node from its type and `PropList`; `None` when it is not a `Control`.
    #[cfg(feature = "dom")]
    pub fn of(node_type: NodeType, props: &crate::dom::PropList) -> Option<ControlKind> {
        Self::of_fields(
            node_type,
            props.str(crate::PropId::Type),
            props.str(crate::PropId::AccessibilityRole),
            props.get(crate::PropId::Value).is_some() || props.get(crate::PropId::Start).is_some(),
        )
    }

    /// The kind of a node from its type, `type` prop, `accessibilityRole`,
    /// and whether `value` or `start` is set; `None` when it is not a `Control`.
    pub fn of_fields(
        node_type: NodeType,
        control_type: Option<&str>,
        role: Option<&str>,
        has_value_or_start: bool,
    ) -> Option<ControlKind> {
        if node_type != NodeType::Control {
            return None;
        }
        Some(match control_type {
            Some("button") => ControlKind::Button,
            Some("progress") if has_value_or_start => ControlKind::ProgressBar,
            Some("progress") => ControlKind::Progress,
            Some("file") => ControlKind::File,
            Some("select") => ControlKind::Select,
            Some("range") => ControlKind::Range,
            Some("date") => ControlKind::Date,
            Some("time") => ControlKind::Time,
            Some("datetime-local") => ControlKind::DateTimeLocal,
            Some("radio") => ControlKind::Radio,
            _ if role == Some("switch") => ControlKind::Switch,
            _ => ControlKind::Checkbox,
        })
    }
}
