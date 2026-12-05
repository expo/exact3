//! A literal Back name on `routes ... back="..."` with no matching `id` in the view.
//! @ref LLP 1116.010 D5 — a provable miswiring warns and names its repair.

use super::literal;
use crate::LowerError;
use contract_syntax::{Expr, Node};
use contract_types::Checked;
use std::collections::BTreeSet;

pub(super) fn unnamed(checked: &Checked<'_>, out: &mut Vec<LowerError>) {
    let Some(routes) = &checked.file.routes else {
        return;
    };
    let Some(back) = routes.fields.iter().rev().find(|a| a.name == "back") else {
        return;
    };
    let Expr::Str(name, _) = &back.value else {
        return;
    };
    if name.is_empty() {
        return;
    }
    let view = &checked.expanded.root.view;
    let (mut ids, mut test_ids) = (BTreeSet::new(), BTreeSet::new());
    for node in Node::walk(view) {
        match node {
            Node::Element { attrs, .. } => {
                if let Some(id) = attrs.iter().rev().find(|a| a.name == "id") {
                    let Expr::Str(id, _) = &id.value else {
                        return;
                    };
                    ids.insert(id.as_str());
                }
                if let Some(id) = literal(attrs, "testId") {
                    test_ids.insert(id);
                }
            }
            Node::Use { .. } | Node::Children { .. } => return,
            _ => {}
        }
    }
    if ids.contains(name.as_str()) {
        return;
    }
    let repair = if test_ids.contains(name.as_str()) {
        format!("`testId=\"{name}\"` names a control for tests and the agent; give it `id=\"{name}\"` as well")
    } else if let Some(near) = contract_syntax::suggestion(name, ids.iter().copied()) {
        format!("did you mean `back=\"{near}\"`? Otherwise give the intended control `id=\"{name}\"` and a `press` handler")
    } else {
        format!("give the intended control `id=\"{name}\"` and a `press` handler, or omit `back=` to use the fallback")
    };
    out.push(LowerError {
        id: "lower-navigation-back-id",
        message: format!("`back=\"{name}\"` names a control's `id`, not an action, but no element in the view has that id. Back falls back to the root's `navigate` handler, or to the router's Back when there is no handler; {repair}. The control must be in the active route or outside every route, and enabled, for Back to press it (docs/recipes/navigation-stack.md)"),
        span: back.span,
    });
}
