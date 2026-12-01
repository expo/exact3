use super::sites::selected_layout_kind;
use super::support::{Field, Lower};
use exact_core_regions::template::Template;
use exact_plan::Plan;

fn shape<const LISTS: bool>(
    p: &Plan,
    unit: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<Template, &'static str> {
    Template::declared(
        p,
        |n| selected_layout_kind::<LISTS>(p, n),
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
            None if LISTS && crate::lists::owned_option(b) => Ok(None),
            None => Err("regions.arm-bindings"),
        },
    )
}

pub(super) fn check<const LISTS: bool>(
    p: &Plan,
    styles: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<(), &'static str> {
    shape::<LISTS>(p, styles, columns).map(drop)
}

pub(super) fn lower<const LISTS: bool>(
    p: &Plan,
    body: crate::BodyLink,
    styles: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<Box<dyn std::any::Any>, String> {
    Ok(Box::new(
        shape::<LISTS>(p, styles, columns)?.lower_forest(p, body)?,
    ))
}

impl crate::Links {
    pub(super) fn selected_regions<const SELECT: u16>(
        self,
        p: &Plan,
    ) -> Option<crate::RegionLinks> {
        let mut region = self.regions?;
        if SELECT & self.property_mask & crate::LISTS != 0
            && p.nodes
                .iter()
                .any(|n| n.node_type == exact_kernel::NodeType::List as u8)
        {
            region.shape = check::<true>;
            region.lower = lower::<true>;
        }
        Some(region)
    }
}
