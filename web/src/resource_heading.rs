//! Heading tag validation for resource-backed static-web projection.

use exact_kernel::PropId;
use exact_plan::BindingKind;

use crate::expr::Scope;
use crate::plan::Plan;

type Checked<T> = Result<T, String>;

pub(crate) fn heading_tag(
    plan: &Plan,
    node: &exact_plan::NodesRow,
    scope: &Scope,
) -> Checked<Option<String>> {
    let mut props = exact_kernel::PropList::default();
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Prop
            || ![
                PropId::AccessibilityRole as u16,
                PropId::AccessibilityHeadingLevel as u16,
            ]
            .contains(&b.id)
        {
            continue;
        }
        let value = match crate::lowering::lower(plan, b.expr).map(|body| body.value) {
            Ok(crate::lowering::Expr::Number(n)) => exact_plan::Value::Number(n),
            Ok(crate::lowering::Expr::Text(s)) => exact_plan::Value::str(&s),
            _ if b.id == PropId::AccessibilityRole as u16 => {
                let mut scope = scope.clone();
                scope.finite_items = true;
                crate::expr::finite(plan, b.expr, &scope, &mut |role| match role.as_str() {
                    Some(role) if role != "heading" => Ok(String::new()),
                    _ => Err("A heading role needs constant heading metadata".into()),
                })?;
                continue;
            }
            _ => return Err("Heading levels need constant numbers".into()),
        };
        let (id, value) = exact_plan_kernel_helpers::bridge::prop_value(b.id, &value)
            .map_err(|e| format!("{e:?}"))?;
        props.set(id, value);
    }
    crate::projection::heading_tag(&props)
}
