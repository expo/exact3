//! Transitional non-SCNF legacy fallback for `web/src/lowering.rs`.
//! Invoked strictly when `exact_plan::cfg_fold::fold` rejects a pre-Format-7
//! non-SCNF body (e.g., stack-prefix-violating or arm-leaking legacy bytecode);
//! deleted in `LLP 1228.003` S4 once legacy lowering is retired.

use super::{all, branch_check, call, known_refusal, Body, Checked, Expr, Stage};
use crate::{expr, plan::Plan};
use exact_plan::{Code, Opcode, Stdlib};
use std::{collections::BTreeSet, rc::Rc};

type Args = Vec<Rc<Expr>>;

#[derive(Clone, Default)]
struct Frame {
    stack: Args,
    locals: Args,
    checks: Args,
    staging: Vec<Stage>,
}

struct Choice {
    test: Rc<Expr>,
    other: usize,
    start: Frame,
}

impl Frame {
    fn merge(
        &mut self,
        test: &Rc<Expr>,
        mut yes: Frame,
        prefix: (usize, usize),
        pc: usize,
        used: &mut BTreeSet<usize>,
    ) -> Checked<()> {
        let no_checks = all(self.checks.split_off(prefix.0));
        self.checks.extend(branch_check(
            test,
            all(yes.checks.split_off(prefix.0)),
            no_checks,
        ));
        let (mut yes_stages, mut no_stages) = (
            yes.staging.split_off(prefix.1),
            self.staging.split_off(prefix.1),
        );
        let staged = !yes_stages.is_empty() || !no_stages.is_empty();
        for (no_arm, yes_arm) in [(&mut self.stack, yes.stack), (&mut self.locals, yes.locals)] {
            if no_arm.len() != yes_arm.len() {
                return Err("conditional arms need equal stack and local shapes".into());
            }
            for (no, yes) in no_arm.iter_mut().zip(yes_arm) {
                if Rc::ptr_eq(no, &yes) {
                    continue;
                }
                let choice = Rc::new(Expr::Choose(test.clone(), yes.clone(), no.clone()));
                *no = if staged {
                    let id = super::temporary(used, pc);
                    yes_stages.push(Stage::Value(id, (*yes).clone()));
                    no_stages.push(Stage::Value(id, (**no).clone()));
                    Rc::new(Expr::Temporary(id, choice))
                } else {
                    choice
                };
            }
        }
        if staged {
            self.staging
                .push(Stage::Branch(test.clone(), yes_stages, no_stages));
        }
        Ok(())
    }
}

fn pop(stack: &mut Args) -> Checked<Rc<Expr>> {
    stack
        .pop()
        .ok_or_else(|| "expression stack underflow".into())
}

fn operands(stack: &mut Args, count: usize) -> Checked<Args> {
    let start = stack
        .len()
        .checked_sub(count)
        .ok_or("expression stack underflow")?;
    Ok(stack.split_off(start))
}

pub(super) fn lower_at_legacy(
    plan: &Plan,
    code: Code,
    args: &[Expr],
    depth: usize,
    checked: bool,
    used: &mut BTreeSet<usize>,
) -> Checked<Body> {
    let mut frame = Frame::default();
    let mut choices = Vec::<Choice>::new();
    let mut joins = Vec::<(usize, Rc<Expr>, Frame, (usize, usize))>::new();
    let mut writes = Vec::new();
    let ops = exact_runner::vm::instructions(plan.code(code))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{e:?}"))?;
    let routed = plan.router.is_some();
    for (index, i) in ops.iter().enumerate() {
        while joins.last().is_some_and(|(end, ..)| *end == i.pc) {
            let (_, test, yes, prefix) = joins.pop().unwrap();
            frame.merge(&test, yes, prefix, i.pc, used)?;
        }
        let list_length = checked
            && i.op == Opcode::List
            && i.args[0] == 1
            && ops.get(index + 1).is_some_and(|next| {
                next.op == Opcode::Call && next.args[0] == Stdlib::Length as u64
            });
        if !list_length {
            if let Some(why) = known_refusal(plan, i) {
                return Err(why);
            }
        }
        let id = i.args[0] as u32;
        let value = match i.op {
            Opcode::Number => Expr::Number(i.number),
            Opcode::Str => Expr::Text(plan.str(exact_plan::StrId(id)).into()),
            Opcode::Bool => Expr::Bool(id != 0),
            Opcode::Unit => Expr::Unit,
            Opcode::None => Expr::Option(None),
            Opcode::Some => {
                let value = pop(&mut frame.stack)?;
                if value.option() {
                    return Err("Some lowering (nested option)".into());
                }
                Expr::Option(Some(value))
            }
            Opcode::LoadSlot => Expr::Slot(id),
            Opcode::LoadParam => args
                .get(id as usize)
                .cloned()
                .ok_or("unbound action parameter")?,
            Opcode::LoadDerive => {
                let derive = &plan.derives[id as usize];
                let body = super::lower_at(plan, derive.body, args, depth + 1, checked, used)?;
                if !body.writes.is_empty() {
                    return Err("derive writes state".into());
                }
                frame.checks.extend(body.checks);
                frame.staging.extend(body.staging);
                body.value
            }
            Opcode::BindLocal => {
                let value = pop(&mut frame.stack)?;
                if routed {
                    frame.checks.extend(value.extent_check());
                }
                frame.locals.push(value);
                continue;
            }
            Opcode::LoadLocal => {
                frame.stack.push(
                    frame
                        .locals
                        .get(id as usize)
                        .cloned()
                        .ok_or("unbound local")?,
                );
                continue;
            }
            Opcode::DropLocal => {
                frame.locals.pop().ok_or("unbound local")?;
                continue;
            }
            Opcode::JumpIfFalse => {
                let test = pop(&mut frame.stack)?;
                choices.push(Choice {
                    test,
                    other: id as usize,
                    start: frame.clone(),
                });
                continue;
            }
            Opcode::Jump => {
                let choice = choices.pop().ok_or("Jump lowering (no conditional)")?;
                if ops.get(index + 1).map(|next| next.pc) != Some(choice.other)
                    || id as usize <= choice.other
                {
                    return Err("Jump lowering (conditional arms must join forward)".into());
                }
                let yes = std::mem::replace(&mut frame, choice.start);
                joins.push((
                    id as usize,
                    choice.test,
                    yes,
                    (frame.checks.len(), frame.staging.len()),
                ));
                continue;
            }
            Opcode::Call => {
                let f = Stdlib::from_wire(id as u8).ok_or("unknown standard function")?;
                call(plan, f, operands(&mut frame.stack, f.arity())?)
            }
            Opcode::List => Expr::List(operands(&mut frame.stack, id as usize)?),
            Opcode::StoreSlot => {
                if !choices.is_empty() || !joins.is_empty() {
                    return Err("StoreSlot lowering (write inside a conditional arm)".into());
                }
                if checked {
                    frame.staging.push(Stage::Write(writes.len()));
                }
                writes.push((id, (*pop(&mut frame.stack)?).clone()));
                continue;
            }
            Opcode::Return if index + 1 == ops.len() => break,
            op => {
                let arity = expr::primitive_arity(op).ok_or_else(|| format!("{op:?} lowering"))?;
                let args = operands(&mut frame.stack, arity)?;
                let bounded = op == Opcode::Concat && {
                    args[0]
                        .text_bound()
                        .zip(args[1].text_bound())
                        .and_then(|(a, b)| a.checked_add(b))
                        .is_some_and(|bytes| bytes <= exact_plan::strings::MAX_STRING)
                };
                let value = if op == Opcode::Concat && checked && !bounded {
                    Expr::CheckedConcat(args)
                } else {
                    if op == Opcode::Concat && !routed && !checked && !bounded {
                        frame.checks.push(Rc::new(Expr::Fits(args.clone())));
                    }
                    Expr::Op(op, args)
                };
                if matches!(value, Expr::CheckedConcat(_))
                    || checked && matches!(op, Opcode::Div | Opcode::Rem)
                {
                    let id = super::temporary(used, i.pc);
                    frame.staging.push(Stage::Value(id, value.clone()));
                    Expr::Temporary(id, Rc::new(value))
                } else {
                    value
                }
            }
        };
        frame.stack.push(Rc::new(value));
    }
    let mut stack = frame.stack;
    if stack.is_empty() && !writes.is_empty() {
        stack.push(Rc::new(Expr::Unit));
    }
    if stack.len() != 1 || !choices.is_empty() || !joins.is_empty() {
        return Err("one expression result required".into());
    }
    Ok(Body {
        value: (*stack.pop().unwrap()).clone(),
        writes,
        checks: frame.checks,
        staging: frame.staging,
        temporaries: used.iter().copied().collect(),
    })
}
