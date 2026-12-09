//! A text field whose `input` action may rewrite what was typed (a filter, a
//! cap): its bound text is tree.js's `fieldValue`, and the action runs through
//! events.js's `filterInput`, which shows the accepted text again whenever the
//! action's writes reach it, even text equal to what the field showed before
//! the edit. Only a plan with such a field links either.

use super::Em;
use exact_kernel::PropId;
use exact_plan::{BindingKind, EventKind, NodesId};
use exact_web::host::template::Parts;
use std::fmt::Write as _;

/// An element whose `value` is text the person edits in place.
fn text_field(parts: &Parts) -> bool {
    parts.tag == "textarea"
        || parts.tag == "input"
            && matches!(
                parts
                    .props
                    .get("type")
                    .map(String::as_str)
                    .unwrap_or("text"),
                "text" | "password" | "search" | "url" | "tel" | "email"
            )
}

impl Em<'_> {
    /// Whether node `i` filters what is typed: a text field whose `value` is
    /// bound, so it has a `$field` to show again, and whose `input` action
    /// writes state. Any other field links neither helper.
    pub(super) fn filters_input(&self, i: u32, parts: &Parts) -> bool {
        let plan = self.plan;
        let node = plan.node(NodesId(i));
        text_field(parts)
            && node
                .bindings
                .iter()
                .map(|b| plan.binding(b))
                .any(|b| b.kind == BindingKind::Prop && b.id == PropId::Value as u16)
            && node
                .handlers
                .iter()
                .map(|h| plan.handler(h))
                .any(|h| h.event == EventKind::Input && plan.action(h.action).writes.len != 0)
    }

    /// The field's bound text, kept where `filterInput` reads it.
    pub(super) fn field_value(&mut self, e: &str, f: &str) {
        let field = self.uses.rt("fieldValue");
        let _ = write!(self.out, "{e}.$field={field}({e},{f});");
    }

    /// The `input` handler, through `filterInput` where the field filters.
    pub(super) fn filter_input(&mut self, filters: bool, e: &str, handler: String) -> String {
        if !filters {
            return handler;
        }
        format!("{}({e},{handler})", self.uses.rt("filterInput"))
    }
}
