use super::{
    binding_name, catalog,
    support::{lookup, Field, Lower},
};
use exact_core::layout_seam::LayoutKind;
use exact_core_regions::template::Template;
use exact_plan::Plan;
pub fn shape(p: &Plan) -> Result<Template, &'static str> {
    Template::declared(
        p,
        |n| {
            if crate::sites::button(p, n) {
                return Some(LayoutKind::Button);
            }
            match lookup(&super::ordinal("node", catalog::NODES, n.node_type.into())) {
                Some(Lower::Node(kind)) => Some(kind),
                _ => None,
            }
        },
        |b| match lookup(&binding_name(b)) {
            Some(Lower::ControlType) => Ok(None),
            Some(rule) => {
                let f = rule.field(b.written).ok_or("regions.arm-bindings")?;
                if matches!(f, Field::Style(..))
                    && super::code::Scan::default()
                        .literal(p.code(b.expr))
                        .is_err()
                {
                    return Err("regions.style-binding.computed");
                }
                Ok(Some(f))
            }
            None => Err("regions.arm-bindings"),
        },
    )
}
