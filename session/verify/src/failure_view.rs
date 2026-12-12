//! Observe a failure load through the engine's committed frames.
use contract::resolved_use::UseViews;
use exact_core_engine::CoreEngine;
use exact_plan::{bytecode, Code, Opcode, Plan, RegionKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Resource(u64),
    Tail(u64),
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

    pub fn at_release(self, engine: &impl crate::walk::Inspect, name: &str) -> Self {
        match self {
            Self::Resource(i) if engine.pending_more(name) => Self::Tail(i),
            _ => self,
        }
    }

    fn guards(self, op: Opcode, index: u64) -> bool {
        match self {
            Self::Resource(i) => i == index && op == Opcode::FailedResource,
            Self::Tail(i) => i == index && op == Opcode::FailedMoreResource,
            Self::Mutation(i) => i == index && op == Opcode::FailedMutation,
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
        Target::Resource(index) | Target::Tail(index) => (Some(index as usize), None),
        Target::Mutation(index) => (None, Some(index as usize)),
    };
    engine.failure_read(&visible, resource, mutation)
}

/// A literal test ID under the positive arm of a declared failure guard.
pub fn witness(plan: &Plan, target: Target) -> Option<String> {
    let positive = |code: Code| {
        let mut reader = exact_plan::bytes::Reader::new(plan.code(code));
        let first = bytecode::decode(&mut reader).ok()?;
        let last = bytecode::decode(&mut reader).ok()?;
        let exact = target.guards(first.op, first.args[0])
            && last.op == Opcode::Return
            && reader.is_empty();
        exact.then_some(())
    };
    UseViews::new(plan).nodes().find_map(|node| {
        let id = node.test_id()?;
        node.arms()
            .iter()
            .any(|arm| {
                let region = plan.region(plan.arm(arm.id).region);
                region.kind == RegionKind::When
                    && region.arms.iter().next() == Some(arm.id)
                    && (positive(region.subject).is_some()
                        || (arm.use_id.is_some()
                            && node
                                .argument_alias_in(region.subject, region.arm)
                                .is_some_and(|(_, code)| positive(code).is_some())))
            })
            .then_some(id)
    })
}
