//! Observe a failure load through the runner's committed frames.
use exact_core_engine::{CoreEngine, DataPath};
use exact_engine_api::host_seams::failure::{Failure, FailureCode};
use exact_engine_api::host_seams::format::formatting;
use exact_engine_api::host_seams::held::Held;
use exact_engine_api::host_seams::router::RouterEval;
use exact_engine_api::host_seams::vm::{self, Column, Demand, Env, Outcome, Read, Strings, Trap};
use exact_engine_api::host_seams::web_runtime::checked_router;
use exact_plan::{BindingKind, Code, NodesId, Opcode, Plan, RegionKind, Value};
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

pub fn failure_read<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
    engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    target: Target,
    schema: crate::key::Schema,
) -> Result<bool, String>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let shown = schema.read(engine)?;
    let Some(session) = engine.session() else {
        return Ok(false);
    };
    let plan = engine.plan();
    let slots: Vec<Value> = (0..plan.slots.len())
        .map(|i| session.slot(exact_plan::SlotsId(i as u32)).cloned().unwrap_or(Value::Unit))
        .collect();
    let derives: Vec<Option<Value>> = (0..plan.derives.len())
        .map(|i| session.derive(exact_plan::DerivesId(i as u32)).cloned())
        .collect();
    let resources: Vec<Option<Held>> = (0..plan.resources.len())
        .map(|i| engine.resource_value(i).cloned().map(Held::new))
        .collect();
    let failed_resources: Vec<Option<Vec<Value>>> =
        (0..plan.resources.len()).map(|i| engine.failed_resource(i).map(|_| Vec::new())).collect();
    let mk_failure = |m: &str| Failure {
        code: FailureCode::Error,
        message: m.to_string(),
        reason: String::new(),
    };
    let failed_mutations: Vec<Option<Failure>> =
        (0..plan.mutations.len()).map(|i| engine.failed_mutation(i).map(mk_failure)).collect();
    let failed_why: Vec<Option<Failure>> =
        (0..plan.resources.len()).map(|i| engine.failed_resource(i).map(mk_failure)).collect();
    let strings = Strings::new(plan);
    let router = checked_router(plan).map_err(|e| format!("{e:?}"))?;
    let base_env = Env {
        demand: None,
        plan,
        strings: &strings,
        router: router.as_ref().map(|r| r as &dyn RouterEval),
        format: Some(formatting),
        geometry: None,
        slots: &slots,
        derives: &derives,
        resources: Column::from(&resources),
        params: &[],
        frames: &[],
        now_ms: session.now(),
        pending_resources: Column::from(&[][..]),
        current_resources: Column::from(&[][..]),
        failed_resources: Column::from(&failed_resources),
        failed_why: Column::from(&failed_why),
        pending_mutations: &[],
        failed_mutations: &failed_mutations,
        store_dependent_derives: &[],
        store_dependent_resources: Column::from(&[][..]),
    };
    for node in shown.visible() {
        let Some(site) = engine.site_of(node) else {
            continue;
        };
        let row = plan.node(NodesId(site));
        let observer = Observer {
            target,
            hit: Cell::new(false),
            depth: Cell::new(0),
            remaining: Cell::new(65_536),
        };
        let env = Env { demand: Some(&observer), ..base_env };
        let read = |code: Code, env: &Env<'_>| -> Result<bool, String> {
            observer.hit.set(false);
            match vm::eval(plan.code(code), env, &[]) {
                Ok(_) => Ok(observer.hit.get()),
                Err(Trap::CallLimit { .. } | Trap::CallDepth { .. }) => {
                    Err("a failure view exceeds the verifier's derive-read bound".into())
                }
                Err(_) => Ok(false),
            }
        };
        for binding in row.bindings.iter().map(|id| plan.binding(id)) {
            if binding.kind == BindingKind::Prop && binding.id == PropId::TestId as u16 {
                continue;
            }
            if read(binding.expr, &env)? {
                return Ok(true);
            }
        }
        let mut arm = row.arm;
        while let Some(id) = arm {
            let region = plan.region(plan.arm(id).region);
            if read(region.subject, &env)? {
                return Ok(true);
            }
            arm = region.arm;
        }
    }
    Ok(false)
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
