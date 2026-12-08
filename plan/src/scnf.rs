//! Prefix-preserving Structured Control-Flow Normal Form (SCNF) checker
//! (LLP 1228.001 D3.2).
//!
//! Validates that a bytecode body parses uniquely under closed structured
//! control-flow productions (`Seq`, `If`, `IfElse`, `IfSomeUnwrap`,
//! `IfSomeDiscard`, `Let`, `Map`/`Filter` callback) without dipping operand
//! stack height or local depth below any arm's entry depth.

use alloc::vec::Vec;

use crate::{bytes::Reader, Code, Opcode, Operand, Plan, Stdlib};

/// Why a bytecode body is not in prefix-preserving SCNF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScnfError {
    /// Body has zero bytes.
    Empty,
    /// Bytecode framing or opcode operand failed to decode.
    MalformedBytecode {
        /// Byte offset inside the body.
        pc: usize,
    },
    /// Body does not end with a `Return` terminator.
    MissingReturn,
    /// Unconditional `Jump` outside a structured `IfElse` / `IfSome*` join.
    UnexpectedJump {
        /// Byte offset of the `Jump`.
        pc: usize,
        /// Target byte offset.
        target: usize,
    },
    /// Vacuous jump (`target == next_pc`, i.e., `Jump(+0)` or empty `else`).
    VacuousJump {
        /// Byte offset of the jump.
        pc: usize,
    },
    /// Jump target is not strictly forward, does not align with an instruction
    /// boundary, or crosses out of the current structured block/callback.
    BackwardOrCrossJump {
        /// Byte offset of the jump.
        pc: usize,
        /// Target byte offset.
        target: usize,
    },
    /// Instruction popped more values than were on the operand stack.
    StackUnderflow {
        /// Byte offset of the offending instruction.
        pc: usize,
    },
    /// Instruction inside a branch arm dipped below the arm's entry stack height.
    StackPrefixViolation {
        /// Byte offset of the offending instruction.
        pc: usize,
        /// Minimum stack height reached.
        height: usize,
        /// Entry stack height of the enclosing arm.
        entry_height: usize,
    },
    /// `DropLocal` or `LoadLocal` exceeded the live local depth.
    LocalUnderflow {
        /// Byte offset of the offending instruction.
        pc: usize,
    },
    /// Instruction inside a branch arm dropped locals below its entry local depth.
    LocalPrefixViolation {
        /// Byte offset of the offending instruction.
        pc: usize,
        /// Local depth reached.
        depth: usize,
        /// Entry local depth of the enclosing arm.
        entry_depth: usize,
    },
    /// Statement-only branch (`If`, or `IfElse`/`IfSome*` with `delta == 0`)
    /// entered with non-zero operand stack height.
    StatementBranchNonZeroEntry {
        /// Byte offset of the branch.
        pc: usize,
        /// Stack height after consuming the branch condition.
        height: usize,
    },
    /// Arms of a branch disagree on stack height delta or produce `delta > 1`.
    ArmStackMismatch {
        /// Byte offset of the branch.
        pc: usize,
        /// Stack delta produced by the first arm.
        then_delta: usize,
        /// Stack delta produced by the second arm.
        else_delta: usize,
    },
    /// Arms of a branch disagree on exit local depth or fail to restore entry depth.
    ArmLocalMismatch {
        /// Byte offset of the branch.
        pc: usize,
        /// Local depth at end of first arm.
        then_locals: usize,
        /// Local depth at end of second arm.
        else_locals: usize,
    },
    /// `JumpIfNone` does not match `IfSomeUnwrap` or `IfSomeDiscard`.
    InvalidIfSome {
        /// Byte offset of `JumpIfNone`.
        pc: usize,
    },
    /// `Map` / `Filter` callback violated bounds, contained `Return`, or did
    /// not exit at `stack == 1, locals == base + 2`.
    CallbackInvalidExit {
        /// Byte offset of `Map` / `Filter`.
        pc: usize,
        /// Stack height at callback end.
        stack: usize,
        /// Local depth at callback end.
        locals: usize,
    },
    /// `Return` appeared before the end of the body or inside a callback.
    UnreachableTail {
        /// Byte offset of the early `Return`.
        pc: usize,
    },
    /// Top-level `Return` exited with stack height other than `0` or `1`,
    /// or non-zero un-dropped locals.
    InvalidResultHeight {
        /// Stack height at `Return`.
        height: usize,
        /// Live locals remaining at `Return`.
        locals: usize,
    },
}

/// Summary of an SCNF-verified body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScnfSummary {
    /// Result arity left on the stack at `Return` (`0` for turn, `1` for expr).
    pub result_arity: usize,
    /// Maximum operand stack height observed.
    pub max_stack: usize,
    /// Maximum local depth observed (including callback item/index pairs).
    pub max_locals: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Inst {
    pub(crate) pc: usize,
    pub(crate) next_pc: usize,
    pub(crate) op: Opcode,
    pub(crate) arg0: u32,
    pub(crate) arg1: u32,
    pub(crate) args: [u32; 3],
    pub(crate) number: f64,
}

pub(crate) fn decode_insts(bytes: &[u8]) -> Result<Vec<Inst>, ScnfError> {
    if bytes.is_empty() {
        return Err(ScnfError::Empty);
    }
    let mut r = Reader::new(bytes);
    let mut out = Vec::new();
    while !r.is_empty() {
        let pc = r.position();
        let b = r.u8().map_err(|_| ScnfError::MalformedBytecode { pc })?;
        let op = Opcode::from_wire(b).ok_or(ScnfError::MalformedBytecode { pc })?;
        let mut args = [0u32; 3];
        let mut number = 0.0;
        for (i, operand) in op.operands().iter().enumerate() {
            let val = match operand {
                Operand::U8 | Operand::Enum(_) => {
                    u32::from(r.u8().map_err(|_| ScnfError::MalformedBytecode { pc })?)
                }
                Operand::U16 => {
                    u32::from(r.u16().map_err(|_| ScnfError::MalformedBytecode { pc })?)
                }
                Operand::U32 | Operand::Str | Operand::Idx(_) => {
                    r.u32().map_err(|_| ScnfError::MalformedBytecode { pc })?
                }
                Operand::F64 => {
                    number = r.f64().map_err(|_| ScnfError::MalformedBytecode { pc })?;
                    0
                }
            };
            if i < args.len() {
                args[i] = val;
            }
        }
        let next_pc = r.position();
        let arg1 = match op {
            Opcode::Send => args[2],
            _ => args[1],
        };
        out.push(Inst {
            pc,
            next_pc,
            op,
            arg0: args[0],
            arg1,
            args,
            number,
        });
    }
    Ok(out)
}

pub(crate) fn resolve_target(
    insts: &[Inst],
    pc: usize,
    target_pc: usize,
    limit_idx: usize,
) -> Result<usize, ScnfError> {
    let limit_pc = if limit_idx < insts.len() {
        insts[limit_idx].pc
    } else {
        insts.last().map_or(0, |i| i.next_pc)
    };
    if target_pc <= pc || target_pc > limit_pc {
        return Err(ScnfError::BackwardOrCrossJump {
            pc,
            target: target_pc,
        });
    }
    if target_pc == limit_pc {
        return Ok(limit_idx);
    }
    find_pc(insts, target_pc).ok_or(ScnfError::BackwardOrCrossJump {
        pc,
        target: target_pc,
    })
}

fn find_pc(insts: &[Inst], target_pc: usize) -> Option<usize> {
    insts.binary_search_by_key(&target_pc, |i| i.pc).ok()
}

fn straight_effect(plan: &Plan, inst: &Inst) -> Result<(usize, usize), ScnfError> {
    let pair = match inst.op {
        Opcode::Number
        | Opcode::Bool
        | Opcode::Str
        | Opcode::None
        | Opcode::Unit
        | Opcode::LoadSlot
        | Opcode::LoadDerive
        | Opcode::LoadResource
        | Opcode::LoadParam
        | Opcode::LoadItem
        | Opcode::LoadBound
        | Opcode::LoadLocal
        | Opcode::LoadIndex
        | Opcode::PendingResource
        | Opcode::PendingMutation
        | Opcode::FailedResource
        | Opcode::FailureResource
        | Opcode::FailedMutation
        | Opcode::FailureMutation
        | Opcode::CurrentResource
        | Opcode::CollectionStatus
        | Opcode::LoadEnv => (0, 1),
        Opcode::Some
        | Opcode::Field
        | Opcode::Neg
        | Opcode::Not
        | Opcode::Unwrap
        | Opcode::CollectionWrite => (1, 1),
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        | Opcode::Eq
        | Opcode::Ne
        | Opcode::Lt
        | Opcode::Le
        | Opcode::Gt
        | Opcode::Ge
        | Opcode::Concat => (2, 1),
        Opcode::Record => {
            let ty = plan
                .types
                .get(inst.arg0 as usize)
                .ok_or(ScnfError::MalformedBytecode { pc: inst.pc })?;
            (ty.fields.len as usize, 1)
        }
        Opcode::List => (inst.arg0 as usize, 1),
        Opcode::NativeProps => (
            (inst.arg0 as usize)
                .checked_mul(2)
                .ok_or(ScnfError::MalformedBytecode { pc: inst.pc })?,
            1,
        ),
        Opcode::Call => {
            let stdlib = Stdlib::from_wire(inst.arg0 as u8)
                .ok_or(ScnfError::MalformedBytecode { pc: inst.pc })?;
            (stdlib.arity(), 1)
        }
        Opcode::Pop | Opcode::StoreSlot | Opcode::BindLocal | Opcode::StoreLocal => (1, 0),
        Opcode::Command | Opcode::Send => (inst.arg1 as usize, 0),
        Opcode::Refresh | Opcode::DropLocal => (0, 0),
        Opcode::Jump
        | Opcode::JumpIfFalse
        | Opcode::JumpIfNone
        | Opcode::Map
        | Opcode::Filter
        | Opcode::Return
        | Opcode::AbortTurn => unreachable!("handled by structured parser"),
    };
    Ok(pair)
}

struct State<'a> {
    plan: &'a Plan,
    insts: &'a [Inst],
    max_stack: usize,
    max_locals: usize,
}

impl State<'_> {
    fn resolve_target(
        &self,
        pc: usize,
        target_pc: usize,
        limit_idx: usize,
    ) -> Result<usize, ScnfError> {
        let limit_pc = if limit_idx < self.insts.len() {
            self.insts[limit_idx].pc
        } else {
            self.insts.last().map_or(0, |i| i.next_pc)
        };
        if target_pc <= pc || target_pc > limit_pc {
            return Err(ScnfError::BackwardOrCrossJump {
                pc,
                target: target_pc,
            });
        }
        if target_pc == limit_pc {
            return Ok(limit_idx);
        }
        find_pc(self.insts, target_pc).ok_or(ScnfError::BackwardOrCrossJump {
            pc,
            target: target_pc,
        })
    }

    fn check_seq(
        &mut self,
        start_idx: usize,
        end_idx: usize,
        entry_stack: usize,
        min_stack: usize,
        entry_locals: usize,
    ) -> Result<(usize, usize), ScnfError> {
        let mut stack = entry_stack;
        let mut locals = entry_locals;
        self.max_stack = self.max_stack.max(stack);
        self.max_locals = self.max_locals.max(locals);
        let mut idx = start_idx;
        while idx < end_idx {
            let inst = self.insts[idx];
            match inst.op {
                Opcode::Return => {
                    return Err(ScnfError::UnreachableTail { pc: inst.pc });
                }
                Opcode::AbortTurn => {
                    if stack != min_stack || stack != 0 {
                        return Err(ScnfError::StatementBranchNonZeroEntry {
                            pc: inst.pc,
                            height: stack,
                        });
                    }
                    if idx + 1 < end_idx {
                        return Err(ScnfError::UnreachableTail {
                            pc: self.insts[idx + 1].pc,
                        });
                    }
                    return Ok((entry_stack, entry_locals));
                }
                Opcode::Jump => {
                    return Err(ScnfError::UnexpectedJump {
                        pc: inst.pc,
                        target: inst.arg0 as usize,
                    });
                }
                Opcode::JumpIfFalse => {
                    if stack < 1 {
                        return Err(ScnfError::StackUnderflow { pc: inst.pc });
                    }
                    stack -= 1;
                    if stack < min_stack {
                        return Err(ScnfError::StackPrefixViolation {
                            pc: inst.pc,
                            height: stack,
                            entry_height: min_stack,
                        });
                    }
                    let target_pc = inst.arg0 as usize;
                    if target_pc == inst.next_pc {
                        return Err(ScnfError::VacuousJump { pc: inst.pc });
                    }
                    let else_idx = self.resolve_target(inst.pc, target_pc, end_idx)?;
                    if else_idx <= idx + 1 {
                        return Err(ScnfError::VacuousJump { pc: inst.pc });
                    }
                    let prev = self.insts[else_idx - 1];
                    if prev.op == Opcode::Jump {
                        let join_pc = prev.arg0 as usize;
                        if join_pc == prev.next_pc {
                            return Err(ScnfError::VacuousJump { pc: prev.pc });
                        }
                        let join_idx = self.resolve_target(prev.pc, join_pc, end_idx)?;
                        if join_idx <= else_idx {
                            return Err(ScnfError::VacuousJump { pc: prev.pc });
                        }
                        let (then_s, then_l) =
                            self.check_seq(idx + 1, else_idx - 1, stack, stack, locals)?;
                        let (else_s, else_l) =
                            self.check_seq(else_idx, join_idx, stack, stack, locals)?;
                        if then_l != locals || else_l != locals {
                            return Err(ScnfError::ArmLocalMismatch {
                                pc: inst.pc,
                                then_locals: then_l,
                                else_locals: else_l,
                            });
                        }
                        let then_delta = then_s - stack;
                        let else_delta = else_s - stack;
                        if then_delta != else_delta || then_delta > 1 {
                            return Err(ScnfError::ArmStackMismatch {
                                pc: inst.pc,
                                then_delta,
                                else_delta,
                            });
                        }
                        if then_delta == 0 && stack != 0 {
                            return Err(ScnfError::StatementBranchNonZeroEntry {
                                pc: inst.pc,
                                height: stack,
                            });
                        }
                        stack += then_delta;
                        self.max_stack = self.max_stack.max(stack);
                        idx = join_idx;
                    } else {
                        // Statement-only `If`: requires H == 0 and delta == 0.
                        if stack != 0 {
                            return Err(ScnfError::StatementBranchNonZeroEntry {
                                pc: inst.pc,
                                height: stack,
                            });
                        }
                        let (then_s, then_l) =
                            self.check_seq(idx + 1, else_idx, stack, stack, locals)?;
                        if then_l != locals {
                            return Err(ScnfError::ArmLocalMismatch {
                                pc: inst.pc,
                                then_locals: then_l,
                                else_locals: locals,
                            });
                        }
                        if then_s != stack {
                            return Err(ScnfError::ArmStackMismatch {
                                pc: inst.pc,
                                then_delta: then_s - stack,
                                else_delta: 0,
                            });
                        }
                        idx = else_idx;
                    }
                }
                Opcode::JumpIfNone => {
                    // Peeks top-of-stack Option without popping yet.
                    if stack < 1 {
                        return Err(ScnfError::StackUnderflow { pc: inst.pc });
                    }
                    let arm_base = stack - 1;
                    if arm_base < min_stack {
                        return Err(ScnfError::StackPrefixViolation {
                            pc: inst.pc,
                            height: arm_base,
                            entry_height: min_stack,
                        });
                    }
                    let none_pc = inst.arg0 as usize;
                    if none_pc == inst.next_pc {
                        return Err(ScnfError::VacuousJump { pc: inst.pc });
                    }
                    let none_idx = self.resolve_target(inst.pc, none_pc, end_idx)?;
                    if none_idx <= idx + 1 || none_idx >= end_idx {
                        return Err(ScnfError::InvalidIfSome { pc: inst.pc });
                    }
                    // None arm must start with `Pop` (discarding the peeked `None`).
                    if self.insts[none_idx].op != Opcode::Pop {
                        return Err(ScnfError::InvalidIfSome { pc: inst.pc });
                    }
                    let first_some = self.insts[idx + 1];
                    let prev_jump = self.insts[none_idx - 1];
                    let has_jump = prev_jump.op == Opcode::Jump;
                    let (some_end, join_idx, has_else_body) = if has_jump {
                        let join_pc = prev_jump.arg0 as usize;
                        if join_pc == prev_jump.next_pc {
                            return Err(ScnfError::VacuousJump { pc: prev_jump.pc });
                        }
                        let join_idx = self.resolve_target(prev_jump.pc, join_pc, end_idx)?;
                        if join_idx <= none_idx {
                            return Err(ScnfError::VacuousJump { pc: prev_jump.pc });
                        }
                        (none_idx - 1, join_idx, true)
                    } else {
                        // Single-arm statement `if let Some(x) = opt { ... }` (none arm is just `Pop`).
                        (none_idx, none_idx + 1, false)
                    };

                    let (then_s, then_l) = match first_some.op {
                        Opcode::Unwrap => {
                            // Unwrap replaces Option<T> with T (stack remains arm_base + 1).
                            let after_unwrap = idx + 2;
                            if after_unwrap < some_end
                                && self.insts[after_unwrap].op == Opcode::BindLocal
                                && self.insts[some_end - 1].op == Opcode::DropLocal
                            {
                                // IfSomeUnwrap with explicit BindLocal ... DropLocal.
                                let (s, l) = self.check_seq(
                                    after_unwrap + 1,
                                    some_end - 1,
                                    arm_base,
                                    arm_base,
                                    locals + 1,
                                )?;
                                if l != locals + 1 {
                                    return Err(ScnfError::ArmLocalMismatch {
                                        pc: inst.pc,
                                        then_locals: l,
                                        else_locals: locals + 1,
                                    });
                                }
                                (s, locals)
                            } else {
                                // IfSomeUnwrap keeping unwrapped T on stack (e.g. `opt ?? fallback`).
                                self.check_seq(
                                    after_unwrap,
                                    some_end,
                                    arm_base + 1,
                                    arm_base,
                                    locals,
                                )?
                            }
                        }
                        Opcode::Pop => {
                            // IfSomeDiscard: discards Option<T> on both arms.
                            self.check_seq(idx + 2, some_end, arm_base, arm_base, locals)?
                        }
                        _ => return Err(ScnfError::InvalidIfSome { pc: inst.pc }),
                    };

                    let (else_s, else_l) = if has_else_body {
                        self.check_seq(none_idx + 1, join_idx, arm_base, arm_base, locals)?
                    } else {
                        (arm_base, locals)
                    };
                    if then_l != locals || else_l != locals {
                        return Err(ScnfError::ArmLocalMismatch {
                            pc: inst.pc,
                            then_locals: then_l,
                            else_locals: else_l,
                        });
                    }
                    let then_delta = then_s - arm_base;
                    let else_delta = else_s - arm_base;
                    if then_delta != else_delta || then_delta > 1 {
                        return Err(ScnfError::ArmStackMismatch {
                            pc: inst.pc,
                            then_delta,
                            else_delta,
                        });
                    }
                    if then_delta == 0 && arm_base != 0 {
                        return Err(ScnfError::StatementBranchNonZeroEntry {
                            pc: inst.pc,
                            height: arm_base,
                        });
                    }
                    stack = arm_base + then_delta;
                    self.max_stack = self.max_stack.max(stack);
                    idx = join_idx;
                }
                Opcode::Map | Opcode::Filter => {
                    if stack < 1 {
                        return Err(ScnfError::StackUnderflow { pc: inst.pc });
                    }
                    let popped = stack - 1;
                    if popped < min_stack {
                        return Err(ScnfError::StackPrefixViolation {
                            pc: inst.pc,
                            height: popped,
                            entry_height: min_stack,
                        });
                    }
                    let cb_end_pc = inst.arg0 as usize;
                    if cb_end_pc <= inst.next_pc {
                        return Err(ScnfError::BackwardOrCrossJump {
                            pc: inst.pc,
                            target: cb_end_pc,
                        });
                    }
                    let cb_end_idx = self.resolve_target(inst.pc, cb_end_pc, end_idx)?;
                    let cb_base_locals = locals + 2;
                    let (cb_s, cb_l) = self.check_seq(idx + 1, cb_end_idx, 0, 0, cb_base_locals)?;
                    if cb_s != 1 || cb_l != cb_base_locals {
                        return Err(ScnfError::CallbackInvalidExit {
                            pc: inst.pc,
                            stack: cb_s,
                            locals: cb_l,
                        });
                    }
                    // Net stack effect: pops list (1), pushes mapped/filtered list (1).
                    self.max_stack = self.max_stack.max(stack);
                    idx = cb_end_idx;
                }
                _ => {
                    let (pop, push) = straight_effect(self.plan, &inst)?;
                    if stack < pop {
                        return Err(ScnfError::StackUnderflow { pc: inst.pc });
                    }
                    let after_pop = stack - pop;
                    if after_pop < min_stack {
                        return Err(ScnfError::StackPrefixViolation {
                            pc: inst.pc,
                            height: after_pop,
                            entry_height: min_stack,
                        });
                    }
                    stack = after_pop + push;
                    self.max_stack = self.max_stack.max(stack);
                    match inst.op {
                        Opcode::BindLocal => {
                            locals += 1;
                            self.max_locals = self.max_locals.max(locals);
                        }
                        Opcode::DropLocal => {
                            if locals == 0 {
                                return Err(ScnfError::LocalUnderflow { pc: inst.pc });
                            }
                            locals -= 1;
                            if locals < entry_locals {
                                return Err(ScnfError::LocalPrefixViolation {
                                    pc: inst.pc,
                                    depth: locals,
                                    entry_depth: entry_locals,
                                });
                            }
                        }
                        Opcode::LoadLocal | Opcode::StoreLocal => {
                            if inst.arg0 as usize >= locals {
                                return Err(ScnfError::LocalUnderflow { pc: inst.pc });
                            }
                        }
                        _ => {}
                    }
                    idx += 1;
                }
            }
        }
        Ok((stack, locals))
    }
}

/// Verify that `code` in `plan` conforms to prefix-preserving SCNF (LLP 1228.001 D3.2).
pub fn check_scnf(plan: &Plan, code: Code) -> Result<ScnfSummary, ScnfError> {
    let bytes = plan.code(code);
    check_scnf_bytes(plan, bytes)
}

/// Verify that raw bytecode `bytes` (resolved against `plan`'s types table)
/// conforms to prefix-preserving SCNF (LLP 1228.001 D3.2).
pub fn check_scnf_bytes(plan: &Plan, bytes: &[u8]) -> Result<ScnfSummary, ScnfError> {
    let insts = decode_insts(bytes)?;
    let last = insts.last().ok_or(ScnfError::Empty)?;
    if last.op != Opcode::Return {
        return Err(ScnfError::MissingReturn);
    }
    let mut state = State {
        plan,
        insts: &insts,
        max_stack: 0,
        max_locals: 0,
    };
    let (stack, locals) = state.check_seq(0, insts.len() - 1, 0, 0, 0)?;
    if locals != 0 || stack > 1 {
        return Err(ScnfError::InvalidResultHeight {
            height: stack,
            locals,
        });
    }
    Ok(ScnfSummary {
        result_arity: stack,
        max_stack: state.max_stack,
        max_locals: state.max_locals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asm::{Arg, Asm};

    fn empty_plan() -> Plan {
        Plan::decode(
            &crate::builder::PlanBuilder::new(0, 0)
                .finish()
                .unwrap()
                .encode(),
        )
        .unwrap()
    }

    #[test]
    fn prefix_violation_seed_is_rejected() {
        let plan = empty_plan();
        // Seed: push 1, push true, JumpIfFalse(else), Pop, push 2, Jump(end), else: Pop, push 3, end: Return
        let mut a = Asm::new();
        let l_else = a.label();
        let l_end = a.label();
        a.number(1.0);
        a.bool(true);
        a.jump_if_false(l_else);
        a.op(Opcode::Pop, &[]);
        a.number(2.0);
        a.jump(l_end);
        a.place(l_else);
        a.op(Opcode::Pop, &[]);
        a.number(3.0);
        a.place(l_end);
        let bytes = a.finish();
        assert!(
            matches!(
                check_scnf_bytes(&plan, &bytes),
                Err(ScnfError::StackPrefixViolation { .. })
            ),
            "expected StackPrefixViolation, got {:?}",
            check_scnf_bytes(&plan, &bytes)
        );
    }

    #[test]
    fn vacuous_jump_and_statement_branch_nonzero_entry_are_rejected() {
        let plan = empty_plan();
        // Statement-only `If` with H == 1 at entry must fail.
        let mut a = Asm::new();
        let l_end = a.label();
        a.number(1.0);
        a.bool(true);
        a.jump_if_false(l_end);
        a.number(2.0);
        a.op(Opcode::Pop, &[]);
        a.place(l_end);
        let bytes = a.finish();
        assert!(matches!(
            check_scnf_bytes(&plan, &bytes),
            Err(ScnfError::StatementBranchNonZeroEntry { .. })
        ));

        // Vacuous `Jump(+0)` (empty else arm) must fail.
        let mut a = Asm::new();
        let l_else = a.label();
        let l_end = a.label();
        a.bool(true);
        a.jump_if_false(l_else);
        a.number(1.0);
        a.jump(l_end);
        a.place(l_else);
        a.place(l_end);
        let bytes = a.finish();
        assert!(matches!(
            check_scnf_bytes(&plan, &bytes),
            Err(ScnfError::VacuousJump { .. })
        ));
    }

    #[test]
    fn valid_if_else_if_some_and_callback_pass() {
        let plan = empty_plan();
        // Clean value diamond + IfSomeUnwrap (`Some(42) ?? 0`).
        let mut a = Asm::new();
        let l_none = a.label();
        let l_end = a.label();
        a.number(42.0);
        a.op(Opcode::Some, &[]);
        a.jump_if_none(l_none);
        a.op(Opcode::Unwrap, &[]);
        a.jump(l_end);
        a.place(l_none);
        a.op(Opcode::Pop, &[]);
        a.number(0.0);
        a.place(l_end);
        let bytes = a.finish();
        assert_eq!(
            check_scnf_bytes(&plan, &bytes),
            Ok(ScnfSummary {
                result_arity: 1,
                max_stack: 1,
                max_locals: 0,
            })
        );

        // Clean Map callback reading item local (base=0, item=0, idx=1).
        let mut a = Asm::new();
        let l_cb = a.label();
        a.op(Opcode::List, &[Arg::U32(0)]);
        a.each_item(Opcode::Map, l_cb);
        a.op(Opcode::LoadLocal, &[Arg::U16(0)]);
        a.place(l_cb);
        let bytes = a.finish();
        assert_eq!(
            check_scnf_bytes(&plan, &bytes),
            Ok(ScnfSummary {
                result_arity: 1,
                max_stack: 1,
                max_locals: 2,
            })
        );
    }
}
