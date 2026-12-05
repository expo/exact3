//! Form control value helpers extracted from `kernel/src/control.rs` (LLP 1210.000 D1).

use super::id::ViewId;
use super::props::PropList;
use crate::{NodeType, PropId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub step: Option<f64>,
}

fn number(s: Option<&str>) -> Option<f64> {
    s.and_then(|s| exact_num::parse_f64(s.trim()).ok()).filter(|n| n.is_finite())
}

impl Range {
    pub fn of(props: &PropList) -> Range {
        let min = number(props.str(PropId::Min)).unwrap_or(0.0);
        let max = number(props.str(PropId::Max)).unwrap_or(100.0).max(min);
        let step = match props.str(PropId::Step) {
            Some(s) if s.trim().eq_ignore_ascii_case("any") => None,
            s => Some(number(s).filter(|n| *n > 0.0).unwrap_or(1.0)),
        };
        Range { min, max, step }
    }

    pub fn sanitize(&self, value: f64) -> f64 {
        let clamped = value.clamp(self.min, self.max);
        let Some(step) = self.step else {
            return clamped;
        };
        let mut snapped = self.min + ((clamped - self.min) / step + 0.5).floor() * step;
        if snapped > self.max {
            snapped -= step;
        }
        let tidy = (snapped * 1e9).round() / 1e9;
        tidy.clamp(self.min, self.max)
    }

    pub fn shown(&self, props: &PropList) -> f64 {
        let value =
            number(props.str(PropId::Value)).unwrap_or(self.min + (self.max - self.min) / 2.0);
        self.sanitize(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub value: f64,
    pub max: f64,
}

impl Progress {
    pub fn of(props: &PropList) -> Progress {
        let max = number(props.str(PropId::Max)).filter(|m| *m > 0.0).unwrap_or(1.0);
        let value = number(props.str(PropId::Value)).unwrap_or(0.0).clamp(0.0, max);
        Progress { value, max }
    }

    pub fn fraction(&self) -> f64 {
        self.value / self.max
    }
}

pub fn is_option_node(node_type: NodeType, props: &PropList) -> bool {
    node_type == NodeType::Text && props.str(PropId::SemanticTag) == Some("option")
}

pub fn option_label(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleStep {
    pub group: ViewId,
    pub role: &'static str,
    pub order: Vec<ViewId>,
    pub press: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleStop {
    pub group: ViewId,
    pub role: &'static str,
    pub held: bool,
    pub order: Vec<ViewId>,
}
