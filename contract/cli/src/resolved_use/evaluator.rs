//! Constant evaluation for a resolved node and its caller.
use super::ResolvedNode;
use exact_plan::*;
use exact_runner::vm::{self, Demand, Env, Frame, Outcome, Trap};
use std::cell::Cell;

impl ResolvedNode<'_, '_> {
    /// Prove a value from constants without consulting live state or services.
    pub fn literal_value(&self, code: Code) -> Option<Value> {
        let plan = self.views.plan;
        let demand = Constants {
            node: self,
            fuel: Cell::new(65_536),
            depth: Cell::new(0),
        };
        let empty = [].as_slice();
        let env = Env {
            demand: Some(&demand),
            plan,
            strings: self.views.strings.get_or_init(|| vm::intern(plan)),
            router: None,
            lists: None,
            format: None,
            geometry: None,
            slots: &[],
            derives: &[],
            resources: empty.into(),
            params: &[],
            frames: &[],
            now_ms: 0.0,
            pending_resources: [].as_slice().into(),
            current_resources: [].as_slice().into(),
            failed_resources: [].as_slice().into(),
            failed_why: [].as_slice().into(),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: [].as_slice().into(),
        };
        let mut frames = Vec::new();
        let mut entered = false;
        for arm in self.arms() {
            if arm.use_id.is_some() && !entered {
                frames.push(self.component_frame()?);
                entered = true;
            }
            let region = plan.arm(arm.id).region;
            let row = plan.region(region);
            let mut frame = Frame {
                region: Some(region.0),
                ..Frame::default()
            };
            if row.kind != RegionKind::When {
                let subject = evaluate(
                    row.subject,
                    &Env {
                        frames: &frames,
                        ..env
                    },
                )
                .ok()
                .map(|o| o.value);
                match subject {
                    Some(Value::List(values)) if values.len() == 1 => {
                        frame.item = values.first().cloned()
                    }
                    Some(Value::Option(value)) => frame.bound = value.as_deref().cloned(),
                    _ => {}
                }
            }
            frames.push(frame);
        }
        if self.use_id.is_some() && !entered {
            frames.push(self.component_frame()?);
        }
        evaluate(
            code,
            &Env {
                frames: &frames,
                ..env
            },
        )
        .ok()
        .map(|o| o.value)
    }
}

fn evaluate(code: Code, env: &Env<'_>) -> Result<Outcome, Trap> {
    let code = env.plan.code(code);
    if !vm::instructions(code).all(|i| {
        i.is_ok_and(|i| match i.op {
            Opcode::Str
            | Opcode::Number
            | Opcode::Bool
            | Opcode::Unit
            | Opcode::List
            | Opcode::None
            | Opcode::Some
            | Opcode::Concat
            | Opcode::LoadDerive
            | Opcode::LoadItem
            | Opcode::LoadBound
            | Opcode::Return
            | Opcode::Add
            | Opcode::Sub
            | Opcode::Mul
            | Opcode::Div
            | Opcode::Rem
            | Opcode::Neg
            | Opcode::Eq
            | Opcode::Ne
            | Opcode::Lt
            | Opcode::Le
            | Opcode::Gt
            | Opcode::Ge
            | Opcode::Not
            | Opcode::Record
            | Opcode::Field
            | Opcode::Jump
            | Opcode::JumpIfFalse
            | Opcode::JumpIfNone
            | Opcode::Unwrap
            | Opcode::Pop
            | Opcode::BindLocal
            | Opcode::LoadLocal
            | Opcode::DropLocal => true,
            Opcode::Call => i.args[0] == Stdlib::ToString as u64,
            _ => false,
        })
    }) {
        return Err(Trap::Malformed { pc: 0 });
    }
    vm::eval(code, env, &[])
}

struct Constants<'a, 'p> {
    node: &'a ResolvedNode<'a, 'p>,
    fuel: Cell<u32>,
    depth: Cell<u32>,
}

impl Demand for Constants<'_, '_> {
    fn read(&self, _: vm::Read, _: &Env<'_>) {}

    fn derive(&self, index: u32, env: &Env<'_>, pc: usize) -> Result<Outcome, Trap> {
        let depth = self.depth.get();
        if depth == 64 {
            return Err(Trap::CallDepth { pc });
        }
        self.fuel.set(
            self.fuel
                .get()
                .checked_sub(1)
                .ok_or(Trap::CallLimit { pc })?,
        );
        let plan = env.plan;
        let (code, frames) = if let Some((_, arg)) = self.node.argument(index) {
            (arg, self.node.caller_frames(env.frames))
        } else {
            let derive = plan.derive(DerivesId(index));
            (
                derive.body,
                plan.owner_frames(env.frames, derive.owner, |f| f.region),
            )
        };
        let frames = frames.ok_or(Trap::BadScope { pc, depth: 0 })?;
        self.depth.set(depth + 1);
        let result = evaluate(code, &Env { frames, ..*env });
        self.depth.set(depth);
        result
    }
}
