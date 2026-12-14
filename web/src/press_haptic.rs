//! Pointer-down feedback for the pressed control, including controls mounted after startup.

use crate::{plan::Plan, projection::Page};
use exact_kernel_style::StyleId;
use exact_plan::{BindingKind, BindingsRow, EventKind, NodesId};

fn has_cue(plan: &Plan, binding: &BindingsRow) -> bool {
    binding.kind == BindingKind::Style
        && binding.id == StyleId::PressHaptic as u16
        && crate::routes::split::literal_value(plan, binding.expr) != Some("none")
}

pub(crate) fn marker(plan: &Plan, id: NodesId, tag: &str) -> Option<&'static str> {
    let native = matches!(
        tag,
        "button" | "a" | "input" | "select" | "textarea" | "summary"
    );
    let node = plan.node(id);
    if !native
        && !node
            .handlers
            .iter()
            .any(|h| plan.handler(h).event == EventKind::Press)
    {
        return None;
    }
    if node
        .bindings
        .iter()
        .any(|id| has_cue(plan, &plan.binding(id)))
    {
        plan.facts.emitted_press_haptic.set(true);
        return Some("data-exact-press-haptic");
    }
    // A nested press handler owns the down even when only its parent declares a cue.
    (!native
        && *plan
            .facts
            .has_press_haptic
            .get_or_init(|| plan.view_bindings().any(|b| has_cue(plan, &b))))
    .then_some("data-exact-press-owner")
}

pub(crate) fn install(arguments: &str) -> String {
    format!("({})({arguments});", include_str!("press-haptic.js"))
}

pub(crate) fn publish(page: &mut Page) {
    page.html.push_str("<script>");
    page.html
        .push_str(&install("document.currentScript.parentElement"));
    page.html.push_str("</script>");
    page.has_inline_script = true;
}
