use super::sites::selected_layout_kind;
use super::support::{Field, Lower};
use crate::prelude::*;
use exact_core_regions::template::Template;
use exact_plan::Plan;

/// The template of a plan's regions. `ROWS` are the rows with no unit an arm may declare:
/// the bits of [`crate::UNREAD_ROWS`] its product selects.
fn shape<const LISTS: bool, const ROWS: u16>(
    p: &Plan,
    unit: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<Template, &'static str> {
    Template::declared(
        p,
        |n| selected_layout_kind::<LISTS>(p, n),
        |b| {
            // A literal no host here reads is nobody's: an arm publishes none, and the
            // row's ordinal is asked before a key or a value is made of it. The constant
            // comes first, so a shape that selects no row is compiled without the check.
            if const { ROWS & crate::UNREAD_ROWS != 0 }
                && b.kind == exact_plan::BindingKind::Style
                && super::support::unread_style::<ROWS>(b.id)
            {
                let literal = crate::code::Scan::default().literal(p.code(b.expr));
                return literal
                    .map(|_| None)
                    .or(Err("regions.style-binding.computed"));
            }
            match crate::rule_of(b, columns) {
                Some(Lower::ControlType | Lower::PlaceholderColour) => Ok(None),
                // A paint row's literal is the host's: an arm publishes none.
                // A computed paint row with closed alternatives publishes its choice index.
                Some(Lower::Paint(id)) => {
                    if super::literal_value(p, b).is_some() {
                        Ok(None)
                    } else {
                        let unit = unit.ok_or("regions.style-binding.computed")?;
                        if unit.paint.and_then(|paint| paint.bind).is_none() {
                            return Err("regions.style-binding.computed");
                        }
                        super::code::guarded_values::<ROWS>(p, b, |v| {
                            let decl = (unit.parse)(p, b, &v)?;
                            matches!(
                                decl,
                                crate::Declaration::Paint(_)
                                    | crate::Declaration::Shadows(_)
                                    | crate::Declaration::EmptyShadow
                            )
                            .then_some(())
                        })
                        .ok_or("regions.style-binding.computed")?;
                        Ok(Some(Field::HostStyle(id)))
                    }
                }
                Some(rule) => {
                    let f = rule.field(b.written).ok_or("regions.arm-bindings")?;
                    if let Field::Style(property, _) = f {
                        if super::literal_value(p, b).is_none() {
                            super::code::guarded_values::<ROWS>(p, b, |v| {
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
            }
        },
    )
}

pub(super) fn check<const LISTS: bool, const ROWS: u16>(
    p: &Plan,
    styles: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<(), &'static str> {
    shape::<LISTS, ROWS>(p, styles, columns).map(drop)
}

pub(super) fn lower<const LISTS: bool, const ROWS: u16>(
    p: &Plan,
    body: crate::BodyLink,
    styles: Option<&'static crate::StyleUnit>,
    columns: Option<&'static crate::ColumnLink>,
) -> Result<Box<dyn core::any::Any>, String> {
    Ok(Box::new(
        shape::<LISTS, ROWS>(p, styles, columns)?.lower_forest(p, body)?,
    ))
}

impl crate::RegionLinks {
    /// This link for a plan that declares the rows with no unit `ROWS` names. Not the
    /// panel link's, whose lowering wraps this one ([`crate::tab_regions_with`]).
    pub(crate) const fn with_rows<const ROWS: u16>(self) -> Self {
        Self {
            shape: check::<false, ROWS>,
            lower: lower::<false, ROWS>,
            ..self
        }
    }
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
                .any(|n| n.node_type == exact_scene_schema::NodeType::List as u8)
        {
            region.shape = check::<true, SELECT>;
            region.lower = if SELECT & self.property_mask & crate::TABS != 0 {
                |p, body, styles, columns| {
                    crate::tabs::wrap(lower::<true, SELECT>(p, body, styles, columns)?, p, body)
                }
            } else {
                lower::<true, SELECT>
            };
        }
        Some(region)
    }
}
