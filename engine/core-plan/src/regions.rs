use super::{binding_name, catalog, support};
use exact_core_regions::template::{Property, Template};
use exact_plan::Plan;
pub fn shape(p: &Plan) -> Result<Template, &'static str> {
    Template::read(
        p,
        |id| catalog::name(catalog::NODES, u16::from(id)),
        |b| match support::lookup(&binding_name(b)) {
            Some(support::Lower::Text) => Some(Property::Text),
            Some(support::Lower::TestId) => Some(Property::TestId),
            _ => None,
        },
    )
}
