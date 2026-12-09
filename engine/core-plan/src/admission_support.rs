use super::*;

/// A refused boot's detail: a solver's refusal by its public name, which the host maps to
/// its fix, and any other by its verdict.
pub(crate) fn boot_refused(e: exact_core::CoreVerdict) -> String {
    use exact_core::{CoreFault, CoreVerdict, RefusalCause};
    match e {
        CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) => {
            key.key().into()
        }
        e => format!("core boot refused: {e:?}"),
    }
}

/// A resource or fetch declaration needs a work book independently of action bodies.
pub fn needs_data(plan: &Plan) -> bool {
    !plan.resources.is_empty() || !plan.fetches.is_empty()
}

/// The work book is also needed when a decoded action sends to an app source or uses Slate async tables.
pub fn uses_data(plan: &Plan, used: &Counts) -> bool {
    needs_data(plan)
        || used.contains_key("opcode.Send")
        || !plan.mutation_policies.is_empty()
        || !plan.load_settlements.is_empty()
}

/// Compile a complete admitted stateless plan to the core wire format with the
/// product's links. Root constraints are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints, links: Links) -> Result<Vec<u8>, String> {
    translate::with_support(
        plan,
        space,
        links.lookup::<{ u32::MAX }>(),
        &mut code::Scan::default(),
        links,
    )
}
