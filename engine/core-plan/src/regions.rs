use super::{
    catalog,
    support::{lookup, Field, Lower},
};
use exact_core::layout_seam::LayoutKind;
use exact_core_regions::template::Template;
use exact_plan::Plan;
/// The kind a node mounts as, before a text binding is read: a native button, a
/// button box, or the kind its node type lowers to.
pub fn layout_kind(p: &Plan, n: &exact_plan::NodesRow) -> Option<LayoutKind> {
    if crate::sites::button(p, n) {
        return Some(LayoutKind::Button);
    }
    if crate::sites::button_box(p, n) {
        return Some(LayoutKind::ButtonBox);
    }
    match lookup(&super::ordinal("node", catalog::NODES, n.node_type.into())) {
        Some(Lower::Node(kind)) => Some(kind),
        _ => None,
    }
}

pub fn shape(
    p: &Plan,
    unit: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<Template, &'static str> {
    Template::declared(
        p,
        |n| layout_kind(p, n),
        |b| match crate::rule_of(b, columns) {
            Some(Lower::ControlType | Lower::PlaceholderColour) => Ok(None),
            Some(Lower::Paint(_)) => {
                if super::literal_value(p, b).is_some() {
                    Ok(None)
                } else {
                    Err("regions.style-binding.computed")
                }
            }
            Some(rule) => {
                let f = rule.field(b.written).ok_or("regions.arm-bindings")?;
                if let Field::Style(property, _) = f {
                    if super::literal_value(p, b).is_none() {
                        super::code::closed_values(p, b, |v| {
                            crate::baked::region_value(p, b, property, &v, unit)
                        })
                        .ok_or("regions.style-binding.computed")?;
                        return Ok(Some(Field::border(b.id, property, b.written).unwrap_or(f)));
                    }
                }
                Ok(Some(f))
            }
            None => Err("regions.arm-bindings"),
        },
    )
}
