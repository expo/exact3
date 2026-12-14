//! Collect the rules a document's animation shorthands can name (LLP 1055 D5).
use crate::{lowering, plan::Plan};
use exact_kernel_style::StyleId;
use exact_motion::animation::Animations;
use exact_plan::BindingKind;
use std::collections::BTreeSet;

fn names(value: &lowering::Expr, used: &mut BTreeSet<String>) -> Option<()> {
    match value {
        lowering::Expr::Text(text) => {
            used.extend(Animations::parse(text).ok()?.0.into_iter().map(|a| a.name));
            Some(())
        }
        lowering::Expr::Choose(_, yes, no) => {
            names(yes, used)?;
            names(no, used)
        }
        _ => None,
    }
}

pub(crate) fn stylesheet(plan: &Plan) -> String {
    if plan.keyframes.is_empty() {
        return String::new();
    }
    let looks = plan
        .looks
        .iter()
        .filter(|look| plan.baked_site(&plan.node(look.node)))
        .flat_map(|look| look.bindings.iter().map(|id| plan.binding(id)));
    let mut used = BTreeSet::new();
    let dynamic = plan
        .view_bindings()
        .chain(looks)
        .filter(|b| b.kind == BindingKind::Style && b.id == StyleId::Animation as u16)
        .any(|b| {
            lowering::lower(plan, b.expr)
                .ok()
                .and_then(|body| names(&body.value, &mut used))
                .is_none()
        });
    let mut css = String::new();
    for rule in &plan.keyframes {
        let name = plan.str(rule.name);
        if dynamic || used.contains(name) {
            css.push_str("@keyframes ");
            cssparser::serialize_identifier(name, &mut css).expect("write to string");
            css.push('{');
            css.push_str(plan.str(rule.css));
            css.push('}');
        }
    }
    css
}
