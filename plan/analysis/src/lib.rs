//! Zero-kernel static plan scanners and capability tables (LLP 1230 D2).
//!
//! Strictly zero `exact-kernel`, zero `taffy`, and zero `exact-runner` dependencies.

#![forbid(unsafe_code)]

pub mod canvas_performance;
pub mod delivery;
pub mod device;
pub mod page;
pub mod rows;
pub mod surface_record;
pub mod tools;
pub mod viewport;
pub mod viewport_reads;

/// Maximum timer fires allowed in one advance step before refusing as a runaway loop.
pub const TIMER_FIRE_LIMIT: usize = 10_000;

/// Whether any `Press` handler in `plan` writes to the plan's router slot.
pub fn press_writes_router(plan: &exact_plan::Plan) -> bool {
    let Some(router) = plan.router else {
        return false;
    };
    plan.handlers.iter().any(|handler| {
        handler.event == exact_plan::EventKind::Press
            && plan
                .action(handler.action)
                .writes
                .iter()
                .any(|w| plan.write(w).slot == router)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_plan_has_no_press_router_writes() {
        assert!(!press_writes_router(&exact_plan::Plan::default()));
        assert_eq!(TIMER_FIRE_LIMIT, 10_000);
    }

    #[test]
    fn seeded_oversize_surface_record_message_names_limit() {
        let msg = surface_record::oversize(surface_record::MAX_BYTES + 1);
        assert!(msg.contains("16 MiB"), "{msg}");
    }
}
