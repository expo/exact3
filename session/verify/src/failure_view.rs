//! Observe a failure load through the runner's committed frames.
use exact_engine_interim::{Answering, Interim};
use exact_plan::{BindingKind, Code, Opcode, Plan, RegionKind};
use exact_runner::vm::{self, Demand, Env, Outcome, Read, Trap};
use exact_scene_schema::PropId;
use std::cell::Cell;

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

struct Observer {
    target: Target,
    hit: Cell<bool>,
    depth: Cell<u8>,
    remaining: Cell<u32>,
}

impl Demand for Observer {
    fn derive(&self, index: u32, env: &Env<'_>, pc: usize) -> Result<Outcome, Trap> {
        let depth = self.depth.get();
        if depth == 64 {
            return Err(Trap::CallDepth { pc });
        }
        let row = env.plan.derives.get(index as usize).ok_or(Trap::Malformed { pc })?;
        let frames = env
            .plan
            .owner_frames(env.frames, row.owner, |f| f.region)
            .ok_or(Trap::BadScope { pc, depth: 0 })?;
        let remaining = self.remaining.get().checked_sub(1).ok_or(Trap::CallLimit { pc })?;
        self.remaining.set(remaining);
        self.depth.set(depth + 1);
        let result = vm::eval(env.plan.code(row.body), &Env { frames, ..*env }, &[]);
        self.depth.set(depth);
        let mut outcome = result?;
        if !row.unsettled {
            // The scene reads the settled value. Re-evaluation serves only to trace its loads.
            outcome.value = env.derives[index as usize].clone().ok_or(Trap::Pending { pc })?;
        }
        Ok(outcome)
    }

    fn read(&self, (op, index): Read, env: &Env<'_>) {
        let failed = match self.target {
            Target::Resource(i) => {
                env.failed_resources.get(i as usize).is_some_and(Option::is_some)
            }
            Target::Mutation(i) => {
                env.failed_mutations.get(i as usize).is_some_and(Option::is_some)
            }
        };
        if failed && self.target.reads(op, index) {
            self.hit.set(true);
        }
    }
}

pub fn failure_read<S: Answering>(
    engine: &mut Interim<S>,
    target: Target,
    schema: crate::key::Schema,
) -> Result<bool, String> {
    let shown = schema.read(engine)?;
    engine.read_development(|runner, plan, _| {
        for node in shown.visible() {
            let Some((site, _)) = runner.site_of(node) else { continue };
            let row = plan.node(site);
            let observed = runner
                .read_at(node, |env| -> Result<bool, String> {
                    let observer = Observer {
                        target,
                        hit: Cell::new(false),
                        depth: Cell::new(0),
                        remaining: Cell::new(65_536),
                    };
                    let env = Env { demand: Some(&observer), ..*env };
                    let read = |code: Code, env: &Env<'_>| -> Result<bool, String> {
                        observer.hit.set(false);
                        match vm::eval(plan.code(code), env, &[]) {
                            Ok(_) => Ok(observer.hit.get()),
                            Err(Trap::CallLimit { .. } | Trap::CallDepth { .. }) => {
                                Err("a failure view exceeds the verifier's derive-read bound"
                                    .into())
                            }
                            Err(_) => Ok(false),
                        }
                    };
                    for binding in row.bindings.iter().map(|id| plan.binding(id)) {
                        if binding.kind == BindingKind::Prop && binding.id == PropId::TestId as u16
                        {
                            continue;
                        }
                        if read(binding.expr, &env)? {
                            return Ok(true);
                        }
                    }
                    let mut arm = row.arm;
                    while let Some(id) = arm {
                        let region = plan.region(plan.arm(id).region);
                        let Some(frames) = plan.owner_frames(env.frames, region.arm, |f| f.region)
                        else {
                            break;
                        };
                        if read(region.subject, &Env { frames, ..env })? {
                            return Ok(true);
                        }
                        arm = region.arm;
                    }
                    Ok(false)
                })
                .transpose()?;
            if observed == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

/// A literal test ID under the positive arm of a declared failure guard.
pub fn witness(plan: &Plan, target: Target) -> Option<&str> {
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
    plan.nodes.iter().find_map(|node| {
        let id = node
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .find(|b| b.kind == BindingKind::Prop && b.id == PropId::TestId as u16)?;
        let mut reader = exact_plan::bytes::Reader::new(plan.code(id.expr));
        let text = vm::decode(&mut reader).ok()?;
        let last = vm::decode(&mut reader).ok()?;
        if text.op != Opcode::Str || last.op != Opcode::Return || !reader.is_empty() {
            return None;
        }
        let (mut parent, mut arm) = (node.parent, node.arm);
        loop {
            if let Some(id) = arm {
                let region = plan.region(plan.arm(id).region);
                if region.kind == RegionKind::When
                    && region.arms.iter().next() == Some(id)
                    && positive(region.subject).is_some()
                {
                    return Some(plan.str(exact_plan::StrId(text.args[0] as u32)));
                }
                (parent, arm) = (region.parent, region.arm);
            } else if let Some(id) = parent {
                let p = plan.node(id);
                (parent, arm) = (p.parent, p.arm);
            } else {
                return None;
            }
        }
    })
}
