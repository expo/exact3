//! Observe a failure load through the engine's committed frames.
use contract::resolved_use::UseViews;
use exact_core_engine::CoreEngine;
use exact_plan::{Code, Opcode, Plan, RegionKind};
use exact_runner::vm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Resource(u64),
    Mutation(u64),
}

impl Target {
    pub fn of(plan: &Plan, name: &str) -> Option<Self> {
        if let Some(index) = plan.resources.iter().position(|r| plan.str(r.name) == name) {
            return Some(Self::Resource(index as u64));
        }
        plan.mutations
            .iter()
            .position(|m| plan.str(m.name) == name)
            .map(|index| Self::Mutation(index as u64))
    }

    fn reads(self, op: Opcode, index: u64) -> bool {
        match self {
            Self::Resource(i) => {
                i == index && matches!(op, Opcode::FailedResource | Opcode::FailureResource)
            }
            Self::Mutation(i) => {
                i == index && matches!(op, Opcode::FailedMutation | Opcode::FailureMutation)
            }
        }
    }
}

pub fn failure_read(
    engine: &mut CoreEngine,
    target: Target,
    schema: crate::key::Schema,
) -> Result<bool, String> {
    let shown = schema.read(engine)?;
    let visible = shown.visible();
    let (resource, mutation) = match target {
        Target::Resource(index) => (Some(index as usize), None),
        Target::Mutation(index) => (None, Some(index as usize)),
    };
    engine.failure_read(&visible, resource, mutation)
}

/// A literal test ID under the positive arm of a declared failure guard.
pub fn witness(plan: &Plan, target: Target) -> Option<String> {
    let positive = |code: Code| {
        let mut reader = exact_plan::bytes::Reader::new(plan.code(code));
        let first = vm::decode(&mut reader).ok()?;
        let last = vm::decode(&mut reader).ok()?;
        let exact = matches!(first.op, Opcode::FailedResource | Opcode::FailedMutation)
            && target.reads(first.op, first.args[0])
            && last.op == Opcode::Return
            && reader.is_empty();
        exact.then_some(())
    };
    let view = exact_plan::PlanView::new(plan);
    UseViews::new(plan).nodes().find_map(|node| {
        let id = node.test_id()?;
        node.arms()
            .iter()
            .any(|arm| {
                let region_id = plan.arm(arm.id).region;
                let region = plan.region(region_id);
                region.kind == RegionKind::When
                    && view.region_arms(region_id).first().copied() == Some(arm.id)
                    && (positive(region.subject).is_some()
                        || (arm.use_id.is_some()
                            && node
                                .argument_alias_in(region.subject, view.region_arm(region_id))
                                .is_some_and(|(_, code)| positive(code).is_some())))
            })
            .then_some(id)
    })
}
