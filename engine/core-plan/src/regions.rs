use super::sites::layout_kind;
use super::support::{Field, Lower};
use exact_core_regions::template::Template;
use exact_plan::Plan;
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
