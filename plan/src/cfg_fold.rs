//! Single-pass `O(|bytes|)` SCNF control-flow folder and canonical bytecode
//! re-emitter (`LLP 1228.001` D3.3).
//!
//! Folds any prefix-preserving SCNF bytecode body into a structured [`CfgBody`]
//! while collecting per-local read/write/callback usage counts inline.
//! Re-emitting via [`emit`] reproduces exact input bytes (`emit(fold(c)) == c`).

use alloc::{boxed::Box, vec, vec::Vec};

use crate::asm::Asm;
use crate::scnf::{decode_insts, resolve_target, Inst, ScnfError};
use crate::{
    Code, DerivesId, MutationsId, Opcode, Plan, ResourcesId, SlotsId, Stdlib, StrId, TypesId,
};

/// Inline usage summary recorded for each local binding during [`fold`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalUse {
    /// Stack-relative local slot index (`0..max_locals`).
    pub slot: u16,
    /// Number of `LoadLocal` reads targeting this binding.
    pub reads: u32,
    /// Number of `StoreLocal` writes targeting this binding.
    pub writes: u32,
    /// Whether any `LoadLocal` read occurs inside a nested `Map`/`Filter` callback.
    pub in_callback: bool,
}

/// Structured representation of one SCNF-valid bytecode body.
#[derive(Clone, Debug, PartialEq)]
pub struct CfgBody {
    /// Top-level block.
    pub block: CfgBlock,
    /// Per-binding usage counts indexed by `binding_id`.
    pub local_uses: Vec<LocalUse>,
}

/// One structured sequence of statements plus an optional trailing expression
/// result (`delta == 1`), or an `AbortTurn` terminator.
#[derive(Clone, Debug, PartialEq)]
pub struct CfgBlock {
    /// Ordered statements executed before `result` or `AbortTurn`.
    pub stmts: Vec<CfgStmt>,
    /// Expression left on stack above entry height (`None` when `delta == 0`).
    pub result: Option<CfgExpr>,
    /// True iff this block terminates with `AbortTurn`.
    pub aborted: bool,
}

/// How an `IfSome` (`JumpIfNone`) branch consumes the peeked `Option`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfSomeKind {
    /// `Unwrap; BindLocal; <some>; DropLocal`.
    UnwrapBind {
        /// Binding id into [`CfgBody::local_uses`].
        binding: u32,
        /// Local slot index bound by `BindLocal`.
        slot: u16,
    },
    /// `Unwrap; <some>` where `<some>` starts with [`CfgExprKind::UnwrappedValue`].
    UnwrapValue,
    /// `Pop; <some>` (option truthiness check without unwrap).
    Discard,
}

/// One structured statement (`delta == 0` net stack effect) with its source `pc`.
#[derive(Clone, Debug, PartialEq)]
pub struct CfgStmt {
    /// Byte offset of the statement opcode in the original body.
    pub pc: usize,
    /// Statement payload.
    pub kind: CfgStmtKind,
}

/// Structured statement variants.
#[derive(Clone, Debug, PartialEq)]
pub enum CfgStmtKind {
    /// `BindLocal` in statement position: `(binding, slot, value)`.
    BindLocal(u32, u16, CfgExpr),
    /// `DropLocal` in statement position: `slot`.
    DropLocal(u16),
    /// `StoreLocal` (turn-only): `(binding, slot, value)`.
    StoreLocal(u32, u16, CfgExpr),
    /// `StoreSlot`: `(slot, value)`.
    StoreSlot(SlotsId, CfgExpr),
    /// `Send`: `(mutation, source, args)`.
    Send(MutationsId, StrId, Vec<CfgExpr>),
    /// `Command`: `(name, args)`.
    Command(StrId, Vec<CfgExpr>),
    /// `Refresh`: `resource`.
    Refresh(ResourcesId),
    /// `Pop`: discarded expression.
    Pop(CfgExpr),
    /// Single-arm statement `if cond { then_block }`.
    If(CfgExpr, CfgBlock),
    /// Two-arm statement `if cond { then_block } else { else_block }`.
    IfElse(CfgExpr, CfgBlock, CfgBlock),
    /// Statement-level `IfSome`: `(scrutinee, kind, some_block, optional_none_block)`.
    IfSome(CfgExpr, IfSomeKind, CfgBlock, Option<CfgBlock>),
}

/// One structured expression (`delta == 1` net stack effect) with its source `pc`.
#[derive(Clone, Debug, PartialEq)]
pub struct CfgExpr {
    /// Byte offset of the producing opcode in the original body.
    pub pc: usize,
    /// Expression payload.
    pub kind: CfgExprKind,
}

impl CfgExpr {
    fn new(pc: usize, kind: CfgExprKind) -> Self {
        Self { pc, kind }
    }
}

/// Structured expression variants.
#[derive(Clone, Debug, PartialEq)]
pub enum CfgExprKind {
    /// Numeric literal.
    Number(f64),
    /// Boolean literal.
    Bool(bool),
    /// String pool literal.
    Str(StrId),
    /// `none` literal.
    None,
    /// `unit` literal.
    Unit,
    /// Pre-turn state slot load.
    LoadSlot(SlotsId),
    /// Derived value load.
    LoadDerive(DerivesId),
    /// Resource value load.
    LoadResource(ResourcesId),
    /// Action parameter load.
    LoadParam(u16),
    /// Enclosing `for` item load.
    LoadItem(u16),
    /// Enclosing `for` index load.
    LoadIndex(u16),
    /// Enclosing `match` binding load.
    LoadBound(u16),
    /// Local variable load: `(binding, slot)`.
    LoadLocal(u32, u16),
    /// Resource status query (`Pending`/`Failed`/`Failure`/`Current`).
    ResourceStatus(Opcode, ResourcesId),
    /// Mutation status query (`Pending`/`Failed`/`Failure`).
    MutationStatus(Opcode, MutationsId),
    /// Packed collection/write-site status.
    CollectionStatus(u16),
    /// Read-only host environment value (`Opcode::LoadEnv`, `LLP 1228.002` D1.1).
    LoadEnv(crate::EnvKey),
    /// Origin collection write: `(site, payload)`.
    CollectionWrite(u16, Box<CfgExpr>),
    /// `some(arg)`.
    Some(Box<CfgExpr>),
    /// Explicit `Unwrap(arg)`.
    Unwrap(Box<CfgExpr>),
    /// Placeholder for the unwrapped value pushed by [`IfSomeKind::UnwrapValue`].
    UnwrappedValue,
    /// Record field projection: `(base, index)`.
    Field(Box<CfgExpr>, u16),
    /// Unary operator (`Neg` or `Not`).
    Unary(Opcode, Box<CfgExpr>),
    /// Binary operator (`Add`..`Ge`, `Concat`).
    Binary(Opcode, Box<CfgExpr>, Box<CfgExpr>),
    /// Record literal: `(ty, fields)`.
    Record(TypesId, Vec<CfgExpr>),
    /// List literal.
    List(Vec<CfgExpr>),
    /// Native props map of `(key, value)` pairs.
    NativeProps(Vec<(CfgExpr, CfgExpr)>),
    /// Stdlib call: `(func, args)`.
    Call(Stdlib, Vec<CfgExpr>),
    /// Expression-level `if cond { then } else { else }`.
    IfElse(Box<CfgExpr>, Box<CfgBlock>, Box<CfgBlock>),
    /// Expression-level `if let Some = scrutinee { some } else { none }`.
    IfSome(Box<CfgExpr>, IfSomeKind, Box<CfgBlock>, Box<CfgBlock>),
    /// Scoped `let` expression: `(binding, slot, value, body)`.
    Let(u32, u16, Box<CfgExpr>, Box<CfgBlock>),
    /// `Map` / `Filter` callback: `(op, list, item_binding, index_binding, body)`.
    Callback(Opcode, Box<CfgExpr>, u32, u32, Box<CfgBlock>),
    /// Value followed by trailing statements executed while it remains on stack.
    WithTail(Box<CfgExpr>, Vec<CfgStmt>),
}

#[derive(Clone, Copy)]
struct ActiveLocal {
    binding: u32,
    callback_depth: u32,
}

struct OpenLet {
    pc: usize,
    binding: u32,
    slot: u16,
    value: CfgExpr,
    outer_stack: Vec<CfgExpr>,
    outer_stmts: Vec<CfgStmt>,
}

struct SeqState {
    stack: Vec<CfgExpr>,
    stmts: Vec<CfgStmt>,
    open_lets: Vec<OpenLet>,
    outer_depth: usize,
}

impl SeqState {
    fn new(outer_depth: usize, init_expr: Option<CfgExpr>) -> Self {
        Self {
            stack: init_expr.into_iter().collect(),
            stmts: Vec::new(),
            open_lets: Vec::new(),
            outer_depth,
        }
    }

    fn height(&self) -> usize {
        self.outer_depth
            + self
                .open_lets
                .iter()
                .map(|f| f.outer_stack.len())
                .sum::<usize>()
            + self.stack.len()
    }

    fn push(&mut self, pc: usize, kind: CfgExprKind) {
        self.stack.push(CfgExpr::new(pc, kind));
    }

    fn push_stmt_onto(stack: &mut [CfgExpr], stmts: &mut Vec<CfgStmt>, stmt: CfgStmt) {
        if let Some(top) = stack.last_mut() {
            match &mut top.kind {
                CfgExprKind::WithTail(_, tail) => tail.push(stmt),
                _ => {
                    let pc = top.pc;
                    let prev = core::mem::replace(top, CfgExpr::new(pc, CfgExprKind::Unit));
                    *top = CfgExpr::new(pc, CfgExprKind::WithTail(Box::new(prev), vec![stmt]));
                }
            }
        } else {
            stmts.push(stmt);
        }
    }

    fn stmt(&mut self, pc: usize, kind: CfgStmtKind) {
        Self::push_stmt_onto(&mut self.stack, &mut self.stmts, CfgStmt { pc, kind });
    }

    fn unwind_one(&mut self) -> bool {
        let Some(frame) = self.open_lets.pop() else {
            return false;
        };
        let (mut os, mut ost) = (frame.outer_stack, frame.outer_stmts);
        Self::push_stmt_onto(
            &mut os,
            &mut ost,
            CfgStmt {
                pc: frame.pc,
                kind: CfgStmtKind::BindLocal(frame.binding, frame.slot, frame.value),
            },
        );
        for s in self.stmts.drain(..) {
            Self::push_stmt_onto(&mut os, &mut ost, s);
        }
        os.append(&mut self.stack);
        self.stack = os;
        self.stmts = ost;
        true
    }

    fn pop(&mut self, pc: usize) -> Result<CfgExpr, ScnfError> {
        while self.stack.is_empty() {
            if !self.unwind_one() {
                return Err(if self.outer_depth > 0 {
                    ScnfError::StackPrefixViolation {
                        pc,
                        height: self.outer_depth - 1,
                        entry_height: self.outer_depth,
                    }
                } else {
                    ScnfError::StackUnderflow { pc }
                });
            }
        }
        Ok(self.stack.pop().expect("non-empty stack"))
    }

    fn pop_n(&mut self, n: usize, pc: usize) -> Result<Vec<CfgExpr>, ScnfError> {
        let mut rev = Vec::with_capacity(n);
        for _ in 0..n {
            rev.push(self.pop(pc)?);
        }
        rev.reverse();
        Ok(rev)
    }

    fn close_let(&mut self, pc: usize, slot: u16) {
        let Some(frame) = self.open_lets.pop() else {
            self.stmt(pc, CfgStmtKind::DropLocal(slot));
            return;
        };
        if self.stack.len() == 1 {
            let body = CfgBlock {
                stmts: core::mem::take(&mut self.stmts),
                result: self.stack.pop(),
                aborted: false,
            };
            self.stack = frame.outer_stack;
            self.stmts = frame.outer_stmts;
            self.push(
                frame.pc,
                CfgExprKind::Let(
                    frame.binding,
                    frame.slot,
                    Box::new(frame.value),
                    Box::new(body),
                ),
            );
            return;
        }
        let (mut os, mut ost) = (frame.outer_stack, frame.outer_stmts);
        Self::push_stmt_onto(
            &mut os,
            &mut ost,
            CfgStmt {
                pc: frame.pc,
                kind: CfgStmtKind::BindLocal(frame.binding, frame.slot, frame.value),
            },
        );
        for s in self.stmts.drain(..) {
            Self::push_stmt_onto(&mut os, &mut ost, s);
        }
        os.append(&mut self.stack);
        Self::push_stmt_onto(
            &mut os,
            &mut ost,
            CfgStmt {
                pc,
                kind: CfgStmtKind::DropLocal(slot),
            },
        );
        self.stack = os;
        self.stmts = ost;
    }
}

struct Folder<'a> {
    plan: &'a Plan,
    insts: &'a [Inst],
    local_uses: Vec<LocalUse>,
    callback_depth: u32,
}

impl Folder<'_> {
    fn alloc_local(&mut self, slot: u16) -> u32 {
        let id = self.local_uses.len() as u32;
        self.local_uses.push(LocalUse {
            slot,
            reads: 0,
            writes: 0,
            in_callback: false,
        });
        id
    }

    fn resolve(&self, pc: usize, target: usize, limit: usize) -> Result<usize, ScnfError> {
        resolve_target(self.insts, pc, target, limit)
    }

    fn check_arms(
        pc: usize,
        cur_h: usize,
        expected_locals: usize,
        then_l: usize,
        else_l: usize,
        then_has_res: bool,
        else_has_res: bool,
    ) -> Result<bool, ScnfError> {
        if then_l != expected_locals || else_l != expected_locals {
            return Err(ScnfError::ArmLocalMismatch {
                pc,
                then_locals: then_l,
                else_locals: else_l,
            });
        }
        let (td, ed) = (usize::from(then_has_res), usize::from(else_has_res));
        if td != ed {
            return Err(ScnfError::ArmStackMismatch {
                pc,
                then_delta: td,
                else_delta: ed,
            });
        }
        if td == 0 && cur_h != 0 {
            return Err(ScnfError::StatementBranchNonZeroEntry { pc, height: cur_h });
        }
        Ok(td == 1)
    }

    fn fold_seq(
        &mut self,
        start_idx: usize,
        end_idx: usize,
        outer_depth: usize,
        init_expr: Option<CfgExpr>,
        entry_locals: &[ActiveLocal],
    ) -> Result<(CfgBlock, usize), ScnfError> {
        let mut st = SeqState::new(outer_depth, init_expr);
        let mut locals = entry_locals.to_vec();
        let entry_local_len = entry_locals.len();

        let mut idx = start_idx;
        while idx < end_idx {
            let inst = self.insts[idx];
            let (pc, a0) = (inst.pc, inst.args[0]);
            match inst.op {
                Opcode::Return => return Err(ScnfError::UnreachableTail { pc }),
                Opcode::AbortTurn => {
                    let h = st.height();
                    if h != outer_depth || h != 0 {
                        return Err(ScnfError::StatementBranchNonZeroEntry { pc, height: h });
                    }
                    if idx + 1 < end_idx {
                        return Err(ScnfError::UnreachableTail {
                            pc: self.insts[idx + 1].pc,
                        });
                    }
                    while st.unwind_one() {}
                    return Ok((
                        CfgBlock {
                            stmts: st.stmts,
                            result: None,
                            aborted: true,
                        },
                        entry_local_len,
                    ));
                }
                Opcode::Jump => {
                    return Err(ScnfError::UnexpectedJump {
                        pc,
                        target: a0 as usize,
                    });
                }
                Opcode::JumpIfFalse => {
                    idx = self.fold_if(idx, end_idx, &mut st, &locals)?;
                    continue;
                }
                Opcode::JumpIfNone => {
                    idx = self.fold_if_some(idx, end_idx, &mut st, &locals)?;
                    continue;
                }
                Opcode::Map | Opcode::Filter => {
                    idx = self.fold_callback(idx, end_idx, &mut st, &locals)?;
                    continue;
                }
                Opcode::BindLocal => {
                    let value = st.pop(pc)?;
                    let slot = locals.len() as u16;
                    let binding = self.alloc_local(slot);
                    locals.push(ActiveLocal {
                        binding,
                        callback_depth: self.callback_depth,
                    });
                    let (os, ost) = (
                        core::mem::take(&mut st.stack),
                        core::mem::take(&mut st.stmts),
                    );
                    st.open_lets.push(OpenLet {
                        pc,
                        binding,
                        slot,
                        value,
                        outer_stack: os,
                        outer_stmts: ost,
                    });
                }
                Opcode::DropLocal => {
                    if locals.is_empty() {
                        return Err(ScnfError::LocalUnderflow { pc });
                    }
                    if locals.len() == entry_local_len {
                        return Err(ScnfError::LocalPrefixViolation {
                            pc,
                            depth: locals.len() - 1,
                            entry_depth: entry_local_len,
                        });
                    }
                    locals.pop();
                    st.close_let(pc, locals.len() as u16);
                }
                Opcode::StoreLocal => {
                    let slot = a0 as u16;
                    let v = st.pop(pc)?;
                    let &active = locals
                        .get(slot as usize)
                        .ok_or(ScnfError::LocalUnderflow { pc })?;
                    let info = &mut self.local_uses[active.binding as usize];
                    info.writes = info.writes.saturating_add(1);
                    st.stmt(pc, CfgStmtKind::StoreLocal(active.binding, slot, v));
                }
                Opcode::Pop => {
                    let v = st.pop(pc)?;
                    st.stmt(pc, CfgStmtKind::Pop(v));
                }
                Opcode::StoreSlot => {
                    let v = st.pop(pc)?;
                    st.stmt(pc, CfgStmtKind::StoreSlot(SlotsId(a0), v));
                }
                Opcode::Send => {
                    let args = st.pop_n(inst.args[2] as usize, pc)?;
                    st.stmt(
                        pc,
                        CfgStmtKind::Send(MutationsId(a0), StrId(inst.args[1]), args),
                    );
                }
                Opcode::Command => {
                    let args = st.pop_n(inst.args[1] as usize, pc)?;
                    st.stmt(pc, CfgStmtKind::Command(StrId(a0), args));
                }
                Opcode::Refresh => st.stmt(pc, CfgStmtKind::Refresh(ResourcesId(a0))),
                other => {
                    let kind = self.fold_expr_op(other, inst, &mut st, &locals)?;
                    st.push(pc, kind);
                }
            }
            idx += 1;
        }

        while st.unwind_one() {}
        if st.stack.len() > 1 {
            return Err(ScnfError::ArmStackMismatch {
                pc: self.insts[start_idx].pc,
                then_delta: st.stack.len(),
                else_delta: 1,
            });
        }
        Ok((
            CfgBlock {
                stmts: st.stmts,
                result: st.stack.pop(),
                aborted: false,
            },
            locals.len(),
        ))
    }

    fn fold_callback(
        &mut self,
        idx: usize,
        end_idx: usize,
        st: &mut SeqState,
        locals: &[ActiveLocal],
    ) -> Result<usize, ScnfError> {
        let inst = self.insts[idx];
        let (pc, a0) = (inst.pc, inst.args[0]);
        let list = st.pop(pc)?;
        let cb_end = self.resolve(pc, a0 as usize, end_idx)?;
        if cb_end <= idx + 1 {
            return Err(ScnfError::CallbackInvalidExit {
                pc,
                stack: 0,
                locals: locals.len() + 2,
            });
        }
        let base_slot = locals.len() as u16;
        let (item_b, index_b) = (self.alloc_local(base_slot), self.alloc_local(base_slot + 1));
        let cb_depth = self.callback_depth + 1;
        let mut cb_locals = locals.to_vec();
        cb_locals.push(ActiveLocal {
            binding: item_b,
            callback_depth: cb_depth,
        });
        cb_locals.push(ActiveLocal {
            binding: index_b,
            callback_depth: cb_depth,
        });
        self.callback_depth = cb_depth;
        let res = self.fold_seq(idx + 1, cb_end, 0, None, &cb_locals);
        self.callback_depth -= 1;
        let (body, cb_l) = res?;
        if body.aborted || body.result.is_none() || cb_l != locals.len() + 2 {
            return Err(ScnfError::CallbackInvalidExit {
                pc,
                stack: usize::from(body.result.is_some()),
                locals: cb_l,
            });
        }
        st.push(
            pc,
            CfgExprKind::Callback(inst.op, Box::new(list), item_b, index_b, Box::new(body)),
        );
        Ok(cb_end)
    }

    fn fold_expr_op(
        &mut self,
        op: Opcode,
        inst: Inst,
        st: &mut SeqState,
        locals: &[ActiveLocal],
    ) -> Result<CfgExprKind, ScnfError> {
        use CfgExprKind as K;
        let (pc, a0) = (inst.pc, inst.args[0]);
        Ok(match op {
            Opcode::Number => K::Number(inst.number),
            Opcode::Bool => K::Bool(a0 != 0),
            Opcode::Str => K::Str(StrId(a0)),
            Opcode::None => K::None,
            Opcode::Unit => K::Unit,
            Opcode::LoadSlot => K::LoadSlot(SlotsId(a0)),
            Opcode::LoadDerive => K::LoadDerive(DerivesId(a0)),
            Opcode::LoadResource => K::LoadResource(ResourcesId(a0)),
            Opcode::LoadParam => K::LoadParam(a0 as u16),
            Opcode::LoadItem => K::LoadItem(a0 as u16),
            Opcode::LoadIndex => K::LoadIndex(a0 as u16),
            Opcode::LoadBound => K::LoadBound(a0 as u16),
            Opcode::LoadLocal => {
                let slot = a0 as u16;
                let &active = locals
                    .get(slot as usize)
                    .ok_or(ScnfError::LocalUnderflow { pc })?;
                let info = &mut self.local_uses[active.binding as usize];
                info.reads = info.reads.saturating_add(1);
                if self.callback_depth > active.callback_depth {
                    info.in_callback = true;
                }
                K::LoadLocal(active.binding, slot)
            }
            Opcode::PendingResource
            | Opcode::FailedResource
            | Opcode::FailureResource
            | Opcode::CurrentResource => K::ResourceStatus(op, ResourcesId(a0)),
            Opcode::PendingMutation | Opcode::FailedMutation | Opcode::FailureMutation => {
                K::MutationStatus(op, MutationsId(a0))
            }
            Opcode::CollectionStatus => K::CollectionStatus(a0 as u16),
            Opcode::LoadEnv => K::LoadEnv(
                crate::EnvKey::from_wire(a0 as u8).ok_or(ScnfError::MalformedBytecode { pc })?,
            ),
            Opcode::CollectionWrite => K::CollectionWrite(a0 as u16, Box::new(st.pop(pc)?)),
            Opcode::Some => K::Some(Box::new(st.pop(pc)?)),
            Opcode::Unwrap => K::Unwrap(Box::new(st.pop(pc)?)),
            Opcode::Field => K::Field(Box::new(st.pop(pc)?), a0 as u16),
            Opcode::Neg | Opcode::Not => K::Unary(op, Box::new(st.pop(pc)?)),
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
            | Opcode::Concat => {
                let (rhs, lhs) = (st.pop(pc)?, st.pop(pc)?);
                K::Binary(op, Box::new(lhs), Box::new(rhs))
            }
            Opcode::Record => {
                let ty = self
                    .plan
                    .types
                    .get(a0 as usize)
                    .ok_or(ScnfError::MalformedBytecode { pc })?;
                K::Record(TypesId(a0), st.pop_n(ty.fields.len as usize, pc)?)
            }
            Opcode::List => K::List(st.pop_n(a0 as usize, pc)?),
            Opcode::NativeProps => {
                let n = (a0 as usize)
                    .checked_mul(2)
                    .ok_or(ScnfError::MalformedBytecode { pc })?;
                let mut it = st.pop_n(n, pc)?.into_iter();
                let mut pairs = Vec::with_capacity(a0 as usize);
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    pairs.push((k, v));
                }
                K::NativeProps(pairs)
            }
            Opcode::Call => {
                let f = Stdlib::from_wire(a0 as u8).ok_or(ScnfError::MalformedBytecode { pc })?;
                K::Call(f, st.pop_n(f.arity(), pc)?)
            }
            _ => unreachable!("handled in fold_seq: {op:?}"),
        })
    }

    fn fold_if(
        &mut self,
        idx: usize,
        end_idx: usize,
        st: &mut SeqState,
        locals: &[ActiveLocal],
    ) -> Result<usize, ScnfError> {
        let inst = self.insts[idx];
        let pc = inst.pc;
        let cond = st.pop(pc)?;
        let cur_h = st.height();
        let target_pc = inst.args[0] as usize;
        if target_pc == inst.next_pc {
            return Err(ScnfError::VacuousJump { pc });
        }
        let else_idx = self.resolve(pc, target_pc, end_idx)?;
        if else_idx <= idx + 1 {
            return Err(ScnfError::VacuousJump { pc });
        }
        let prev = self.insts[else_idx - 1];
        if prev.op == Opcode::Jump {
            let join_pc = prev.args[0] as usize;
            if join_pc == prev.next_pc {
                return Err(ScnfError::VacuousJump { pc: prev.pc });
            }
            let join_idx = self.resolve(prev.pc, join_pc, end_idx)?;
            if join_idx <= else_idx {
                return Err(ScnfError::VacuousJump { pc: prev.pc });
            }
            let (then_b, then_l) = self.fold_seq(idx + 1, else_idx - 1, cur_h, None, locals)?;
            let (else_b, else_l) = self.fold_seq(else_idx, join_idx, cur_h, None, locals)?;
            if Self::check_arms(
                pc,
                cur_h,
                locals.len(),
                then_l,
                else_l,
                then_b.result.is_some(),
                else_b.result.is_some(),
            )? {
                st.push(
                    pc,
                    CfgExprKind::IfElse(Box::new(cond), Box::new(then_b), Box::new(else_b)),
                );
            } else {
                st.stmt(pc, CfgStmtKind::IfElse(cond, then_b, else_b));
            }
            Ok(join_idx)
        } else {
            let (then_b, then_l) = self.fold_seq(idx + 1, else_idx, cur_h, None, locals)?;
            let _ = Self::check_arms(
                pc,
                cur_h,
                locals.len(),
                then_l,
                locals.len(),
                then_b.result.is_some(),
                false,
            )?;
            st.stmt(pc, CfgStmtKind::If(cond, then_b));
            Ok(else_idx)
        }
    }

    fn fold_if_some(
        &mut self,
        idx: usize,
        end_idx: usize,
        st: &mut SeqState,
        locals: &[ActiveLocal],
    ) -> Result<usize, ScnfError> {
        let inst = self.insts[idx];
        let pc = inst.pc;
        let scrutinee = st.pop(pc)?;
        let arm_base = st.height();
        let none_pc = inst.args[0] as usize;
        if none_pc == inst.next_pc {
            return Err(ScnfError::VacuousJump { pc });
        }
        let none_idx = self.resolve(pc, none_pc, end_idx)?;
        if none_idx <= idx + 1 || none_idx >= end_idx || self.insts[none_idx].op != Opcode::Pop {
            return Err(ScnfError::InvalidIfSome { pc });
        }
        let first_some = self.insts[idx + 1];
        let prev_jump = self.insts[none_idx - 1];
        let (some_end, join_idx, has_else) = if prev_jump.op == Opcode::Jump {
            let join_pc = prev_jump.args[0] as usize;
            if join_pc == prev_jump.next_pc {
                return Err(ScnfError::VacuousJump { pc: prev_jump.pc });
            }
            let join_idx = self.resolve(prev_jump.pc, join_pc, end_idx)?;
            if join_idx <= none_idx {
                return Err(ScnfError::VacuousJump { pc: prev_jump.pc });
            }
            (none_idx - 1, join_idx, true)
        } else {
            (none_idx, none_idx + 1, false)
        };

        let (kind, some_b, then_l) = match first_some.op {
            Opcode::Unwrap => {
                let after = idx + 2;
                if after < some_end
                    && self.insts[after].op == Opcode::BindLocal
                    && self.insts[some_end - 1].op == Opcode::DropLocal
                {
                    let slot = locals.len() as u16;
                    let binding = self.alloc_local(slot);
                    let mut inner = locals.to_vec();
                    inner.push(ActiveLocal {
                        binding,
                        callback_depth: self.callback_depth,
                    });
                    let (b, l) = self.fold_seq(after + 1, some_end - 1, arm_base, None, &inner)?;
                    if l != inner.len() {
                        return Err(ScnfError::ArmLocalMismatch {
                            pc,
                            then_locals: l,
                            else_locals: inner.len(),
                        });
                    }
                    (IfSomeKind::UnwrapBind { binding, slot }, b, locals.len())
                } else {
                    let init = Some(CfgExpr::new(first_some.pc, CfgExprKind::UnwrappedValue));
                    let (b, l) = self.fold_seq(after, some_end, arm_base, init, locals)?;
                    (IfSomeKind::UnwrapValue, b, l)
                }
            }
            Opcode::Pop => {
                let (b, l) = self.fold_seq(idx + 2, some_end, arm_base, None, locals)?;
                (IfSomeKind::Discard, b, l)
            }
            _ => return Err(ScnfError::InvalidIfSome { pc }),
        };

        let (none_b, else_l) = if has_else {
            let (b, l) = self.fold_seq(none_idx + 1, join_idx, arm_base, None, locals)?;
            (Some(b), l)
        } else {
            (None, locals.len())
        };
        if Self::check_arms(
            pc,
            arm_base,
            locals.len(),
            then_l,
            else_l,
            some_b.result.is_some(),
            none_b.as_ref().is_some_and(|b| b.result.is_some()),
        )? {
            st.push(
                pc,
                CfgExprKind::IfSome(
                    Box::new(scrutinee),
                    kind,
                    Box::new(some_b),
                    Box::new(none_b.expect("expr IfSome none arm")),
                ),
            );
        } else {
            st.stmt(pc, CfgStmtKind::IfSome(scrutinee, kind, some_b, none_b));
        }
        Ok(join_idx)
    }
}

/// Fold a [`Code`] slice of `plan` into a structured [`CfgBody`] in one linear
/// `O(|bytes|)` pass, refusing any non-SCNF bytecode.
pub fn fold(plan: &Plan, code: Code) -> Result<CfgBody, ScnfError> {
    fold_bytes(plan, plan.code(code))
}

/// Fold raw bytecode bytes against `plan` into a structured [`CfgBody`].
pub fn fold_bytes(plan: &Plan, bytes: &[u8]) -> Result<CfgBody, ScnfError> {
    let insts = decode_insts(bytes)?;
    if insts.last().ok_or(ScnfError::Empty)?.op != Opcode::Return {
        return Err(ScnfError::MissingReturn);
    }
    let mut folder = Folder {
        plan,
        insts: &insts,
        local_uses: Vec::new(),
        callback_depth: 0,
    };
    let (block, exit_locals) = folder.fold_seq(0, insts.len() - 1, 0, None, &[])?;
    if exit_locals != 0 {
        return Err(ScnfError::InvalidResultHeight {
            height: usize::from(block.result.is_some()),
            locals: exit_locals,
        });
    }
    Ok(CfgBody {
        block,
        local_uses: folder.local_uses,
    })
}

/// Re-emit a [`CfgBody`] back to canonical Format-7 bytecode bytes.
pub fn emit(body: &CfgBody) -> Vec<u8> {
    let mut asm = Asm::new();
    emit_block(&mut asm, &body.block);
    asm.finish()
}

fn emit_block(asm: &mut Asm, block: &CfgBlock) {
    for stmt in &block.stmts {
        emit_stmt(asm, stmt);
    }
    if let Some(expr) = &block.result {
        emit_expr(asm, expr);
    }
    if block.aborted {
        asm.abort_turn();
    }
}

fn emit_stmt(asm: &mut Asm, stmt: &CfgStmt) {
    match &stmt.kind {
        CfgStmtKind::BindLocal(_, _, v) => {
            emit_expr(asm, v);
            asm.bind_local();
        }
        CfgStmtKind::DropLocal(_) => {
            asm.drop_local();
        }
        CfgStmtKind::StoreLocal(_, slot, v) => {
            emit_expr(asm, v);
            asm.store_local(*slot);
        }
        CfgStmtKind::StoreSlot(slot, v) => {
            emit_expr(asm, v);
            asm.store_slot(*slot);
        }
        CfgStmtKind::Send(m, src, args) => {
            args.iter().for_each(|a| emit_expr(asm, a));
            asm.send(*m, *src, args.len() as u16);
        }
        CfgStmtKind::Command(name, args) => {
            args.iter().for_each(|a| emit_expr(asm, a));
            asm.command(*name, args.len() as u16);
        }
        CfgStmtKind::Refresh(r) => {
            asm.refresh(*r);
        }
        CfgStmtKind::Pop(v) => {
            emit_expr(asm, v);
            asm.simple(Opcode::Pop);
        }
        CfgStmtKind::If(cond, then_b) => {
            let end = asm.label();
            emit_expr(asm, cond);
            asm.jump_if_false(end);
            emit_block(asm, then_b);
            asm.place(end);
        }
        CfgStmtKind::IfElse(cond, then_b, else_b) => {
            let (else_lbl, join_lbl) = (asm.label(), asm.label());
            emit_expr(asm, cond);
            asm.jump_if_false(else_lbl);
            emit_block(asm, then_b);
            asm.jump(join_lbl);
            asm.place(else_lbl);
            emit_block(asm, else_b);
            asm.place(join_lbl);
        }
        CfgStmtKind::IfSome(scrutinee, kind, some_b, none_b) => {
            emit_if_some(asm, scrutinee, *kind, some_b, none_b.as_ref());
        }
    }
}

fn emit_if_some(
    asm: &mut Asm,
    scrutinee: &CfgExpr,
    kind: IfSomeKind,
    some_b: &CfgBlock,
    none_b: Option<&CfgBlock>,
) {
    let none_lbl = asm.label();
    emit_expr(asm, scrutinee);
    asm.jump_if_none(none_lbl);
    match kind {
        IfSomeKind::UnwrapBind { .. } => {
            asm.simple(Opcode::Unwrap).bind_local();
            emit_block(asm, some_b);
            asm.drop_local();
        }
        IfSomeKind::UnwrapValue => {
            asm.simple(Opcode::Unwrap);
            emit_block(asm, some_b);
        }
        IfSomeKind::Discard => {
            asm.simple(Opcode::Pop);
            emit_block(asm, some_b);
        }
    }
    if let Some(nb) = none_b {
        let join_lbl = asm.label();
        asm.jump(join_lbl).place(none_lbl).simple(Opcode::Pop);
        emit_block(asm, nb);
        asm.place(join_lbl);
    } else {
        asm.place(none_lbl).simple(Opcode::Pop);
    }
}

fn emit_expr(asm: &mut Asm, expr: &CfgExpr) {
    let _ = match &expr.kind {
        CfgExprKind::Number(v) => asm.number(*v),
        CfgExprKind::Bool(v) => asm.bool(*v),
        CfgExprKind::Str(id) => asm.str(*id),
        CfgExprKind::None => asm.simple(Opcode::None),
        CfgExprKind::Unit => asm.simple(Opcode::Unit),
        CfgExprKind::LoadSlot(s) => asm.load_slot(*s),
        CfgExprKind::LoadDerive(d) => asm.load_derive(*d),
        CfgExprKind::LoadResource(r) => asm.load_resource(*r),
        CfgExprKind::LoadParam(i) => asm.load_param(*i),
        CfgExprKind::LoadItem(d) => asm.load_item(*d),
        CfgExprKind::LoadIndex(d) => asm.load_index(*d),
        CfgExprKind::LoadBound(d) => asm.load_bound(*d),
        CfgExprKind::LoadLocal(_, slot) => asm.load_local(*slot),
        CfgExprKind::ResourceStatus(Opcode::PendingResource, r) => asm.pending_resource(*r),
        CfgExprKind::ResourceStatus(Opcode::FailedResource, r) => asm.failed_resource(*r),
        CfgExprKind::ResourceStatus(Opcode::FailureResource, r) => asm.failure_resource(*r),
        CfgExprKind::ResourceStatus(Opcode::CurrentResource, r) => asm.current_resource(*r),
        CfgExprKind::ResourceStatus(op, _) => unreachable!("non-resource-status {op:?}"),
        CfgExprKind::MutationStatus(Opcode::PendingMutation, m) => asm.pending_mutation(*m),
        CfgExprKind::MutationStatus(Opcode::FailedMutation, m) => asm.failed_mutation(*m),
        CfgExprKind::MutationStatus(Opcode::FailureMutation, m) => asm.failure_mutation(*m),
        CfgExprKind::MutationStatus(op, _) => unreachable!("non-mutation-status {op:?}"),
        CfgExprKind::CollectionStatus(p) => asm.collection_status(*p),
        CfgExprKind::LoadEnv(k) => asm.load_env(*k),
        CfgExprKind::CollectionWrite(site, payload) => {
            emit_expr(asm, payload);
            asm.collection_write(*site)
        }
        CfgExprKind::Some(a) => {
            emit_expr(asm, a);
            asm.simple(Opcode::Some)
        }
        CfgExprKind::Unwrap(a) => {
            emit_expr(asm, a);
            asm.simple(Opcode::Unwrap)
        }
        CfgExprKind::UnwrappedValue => asm,
        CfgExprKind::Field(base, i) => {
            emit_expr(asm, base);
            asm.field(*i)
        }
        CfgExprKind::Unary(op, a) => {
            emit_expr(asm, a);
            asm.simple(*op)
        }
        CfgExprKind::Binary(op, l, r) => {
            emit_expr(asm, l);
            emit_expr(asm, r);
            asm.simple(*op)
        }
        CfgExprKind::Record(ty, fields) => {
            fields.iter().for_each(|f| emit_expr(asm, f));
            asm.record(*ty)
        }
        CfgExprKind::List(items) => {
            items.iter().for_each(|it| emit_expr(asm, it));
            asm.list(items.len() as u32)
        }
        CfgExprKind::NativeProps(pairs) => {
            for (k, v) in pairs {
                emit_expr(asm, k);
                emit_expr(asm, v);
            }
            asm.native_props(pairs.len() as u32)
        }
        CfgExprKind::Call(f, args) => {
            args.iter().for_each(|a| emit_expr(asm, a));
            asm.call(*f)
        }
        CfgExprKind::IfElse(cond, then_b, else_b) => {
            let (else_lbl, join_lbl) = (asm.label(), asm.label());
            emit_expr(asm, cond);
            asm.jump_if_false(else_lbl);
            emit_block(asm, then_b);
            asm.jump(join_lbl).place(else_lbl);
            emit_block(asm, else_b);
            asm.place(join_lbl)
        }
        CfgExprKind::IfSome(scrutinee, kind, some_b, none_b) => {
            emit_if_some(asm, scrutinee, *kind, some_b, Some(none_b));
            asm
        }
        CfgExprKind::Let(_, _, v, body) => {
            emit_expr(asm, v);
            asm.bind_local();
            emit_block(asm, body);
            asm.drop_local()
        }
        CfgExprKind::Callback(op, list, _, _, body) => {
            let end = asm.label();
            emit_expr(asm, list);
            asm.each_item(*op, end);
            emit_block(asm, body);
            asm.place(end)
        }
        CfgExprKind::WithTail(v, tail) => {
            emit_expr(asm, v);
            tail.iter().for_each(|s| emit_stmt(asm, s));
            asm
        }
    };
}
